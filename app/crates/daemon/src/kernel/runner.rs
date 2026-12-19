use crate::kernel::{meta, progress};
use crate::model::LogLine;
use crate::state::{now_ms, AppState};
use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use serde_json::json;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub struct RunSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub work_dir: PathBuf,
}

/// 驱动一次下载：PTY 里跑内核，同时用文件系统字节数刷新进度。
pub async fn run(state: AppState, job_id: String, spec: RunSpec) {
    set_state(&state, &job_id, "downloading");

    let st = state.clone();
    let jid = job_id.clone();
    let program = spec.program.clone();
    let args = spec.args.clone();
    let cwd = spec.cwd.clone();
    let mut handle = tokio::task::spawn_blocking(move || run_pty(st, jid, program, args, cwd));

    let mut ticker = tokio::time::interval(Duration::from_millis(700));
    let code = loop {
        tokio::select! {
            _ = ticker.tick() => tick_progress(&state, &job_id, &spec.work_dir),
            result = &mut handle => break result.unwrap_or(-1),
        }
    };

    finalize(&state, &job_id, code);

    // 让出并发名额，然后看队列里还有没有能启动的
    state.active.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    crate::scheduler::pump(&state);
}

fn run_pty(state: AppState, job_id: String, program: PathBuf, args: Vec<String>, cwd: PathBuf) -> i32 {
    let pty = native_pty_system();
    let pair = match pty.openpty(PtySize {
        rows: 40,
        cols: 200,
        pixel_width: 0,
        pixel_height: 0,
    }) {
        Ok(p) => p,
        Err(e) => {
            state.push_log(&job_id, "ERROR", &format!("创建 PTY 失败: {e}"));
            return -1;
        }
    };

    let mut cmd = CommandBuilder::new(&program);
    for a in &args {
        cmd.arg(a);
    }
    cmd.cwd(&cwd);
    cmd.env("TERM", "xterm-256color");
    cmd.env("LANG", "en_US.UTF-8");

    state.push_log(
        &job_id,
        "DEBUG",
        &format!("$ {} {}", program.display(), args.join(" ")),
    );

    let mut child = match pair.slave.spawn_command(cmd) {
        Ok(c) => c,
        Err(e) => {
            state.push_log(&job_id, "ERROR", &format!("启动内核失败: {e}"));
            return -1;
        }
    };
    drop(pair.slave);

    let reader = pair.master.try_clone_reader();
    let writer = pair.master.take_writer();
    if let Ok(w) = writer {
        state.update_job(&job_id, |job| job.writer = Some(w));
    }
    let mut reader = match reader {
        Ok(r) => r,
        Err(e) => {
            state.push_log(&job_id, "ERROR", &format!("读取 PTY 失败: {e}"));
            let _ = child.kill();
            return -1;
        }
    };

    let reader_state = state.clone();
    let reader_job = job_id.clone();
    let reader_thread = std::thread::spawn(move || {
        let mut buf = [0u8; 16384];
        let mut acc = String::new();
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    acc.push_str(&String::from_utf8_lossy(&buf[..n]));
                    while let Some(pos) = acc.find(['\r', '\n']) {
                        let line: String = acc[..pos].to_string();
                        acc.replace_range(..=pos, "");
                        on_line(&reader_state, &reader_job, &line);
                    }
                    if acc.len() > 200_000 {
                        acc.clear();
                    }
                }
                Err(_) => break,
            }
        }
        if !acc.trim().is_empty() {
            on_line(&reader_state, &reader_job, &acc);
        }
    });

    let status = child.wait();
    let _ = reader_thread.join();
    match status {
        Ok(s) => s.exit_code() as i32,
        Err(e) => {
            state.push_log(&job_id, "ERROR", &format!("等待内核退出失败: {e}"));
            -1
        }
    }
}

fn on_line(state: &AppState, job_id: &str, raw: &str) {
    let clean = progress::strip_ansi(raw);
    let text = clean.trim();
    if text.is_empty() {
        return;
    }

    // 内核日志行形如 `17:40:34.775 INFO : 正文`；其余都是进度条重绘，直接丢弃。
    let (level, message) = match split_level(text) {
        Some(v) => v,
        None => {
            // 进度条重绘和 .NET 异常栈都落在这里：只留最近若干行，失败时兜底展示。
            let line: String = text.chars().take(300).collect();
            state.update_job(job_id, |job| {
                job.raw_tail.push(line);
                let overflow = job.raw_tail.len().saturating_sub(30);
                if overflow > 0 {
                    job.raw_tail.drain(0..overflow);
                }
            });
            return;
        }
    };
    if message.is_empty() {
        return;
    }

    state.push_log(job_id, level, message);

    if level == "ERROR" {
        state.update_job(job_id, |job| {
            if job.error.is_none() {
                job.error = Some(message.to_string());
            }
        });
    }

    if message.contains("已选择的流") {
        set_state(state, job_id, "preparing");
    } else if message.contains("开始下载") {
        set_state(state, job_id, "downloading");
    } else if message.contains("合并") || message.contains("Merging") {
        set_state(state, job_id, "merging");
    } else if message.contains("混流") || message.contains("mux") {
        set_state(state, job_id, "muxing");
    }
}

fn split_level(text: &str) -> Option<(&'static str, &str)> {
    for (marker, level) in [
        (" ERROR : ", "ERROR"),
        (" WARN : ", "WARN"),
        (" INFO : ", "INFO"),
        (" DEBUG : ", "DEBUG"),
    ] {
        if let Some(idx) = text.find(marker) {
            return Some((level, text[idx + marker.len()..].trim()));
        }
    }
    None
}

fn set_state(state: &AppState, job_id: &str, next: &str) {
    let changed = state
        .jobs
        .lock()
        .ok()
        .and_then(|jobs| jobs.get(job_id).map(|j| j.state != next))
        .unwrap_or(false);
    if !changed {
        return;
    }
    state.update_job(job_id, |job| job.state = next.to_string());
    state.persist_job(job_id);
    state.emit(json!({ "type": "job.state", "jobId": job_id, "state": next }));
}

fn tick_progress(state: &AppState, job_id: &str, work_dir: &Path) {
    let bytes = progress::work_dir_bytes(work_dir);
    let mut snapshot: Option<(String, u64, u64, f64, Option<u64>, f64)> = None;

    state.update_job(job_id, |job| {
        // 合并/混流阶段内核会删掉临时分片，不能让归零的字节数覆盖已有进度。
        if matches!(job.state.as_str(), "done" | "failed" | "canceled") {
            return;
        }
        // 分母每次都重新算：没有 ExpectLength 的流，第一帧的 .tmp 只有几十 KB，
        // 只算一次会把总数永久锁死在十几 MB，后面已下载量反而超过分母。
        if let Some(total) = meta::total_expected_bytes(work_dir) {
            job.total_bytes = total;
        } else if let Some(seg_total) = meta::total_segments(work_dir) {
            let seg_done = progress::count_segments(work_dir);
            let seg_bytes = progress::completed_bytes(work_dir);
            // 用「已完成分片」的平均体积外推，未写完的 .tmp 不参与，避免样本偏小。
            // 随着完成片数增加，估算会逐步收敛到接近真实值。
            if seg_done > 0 && seg_bytes > 0 {
                let estimate = (seg_bytes as f64 / seg_done as f64 * seg_total as f64) as u64;
                job.total_bytes = estimate.max(bytes);
            }
        }
        let now = Instant::now();
        if let Some((prev_at, prev_bytes)) = job.last_sample {
            let dt = now.duration_since(prev_at).as_secs_f64().max(0.001);
            let instant = bytes.saturating_sub(prev_bytes) as f64 / dt;
            job.speed = if job.speed <= 0.0 {
                instant
            } else {
                job.speed * 0.6 + instant * 0.4
            };
        }
        job.last_sample = Some((now, bytes));
        job.bytes = job.bytes.max(bytes);
        if job.total_bytes > 0 {
            job.percent = ((job.bytes as f64 / job.total_bytes as f64) * 100.0).clamp(0.0, 100.0);
            if job.speed > 1024.0 {
                let remain = job.total_bytes.saturating_sub(job.bytes) as f64;
                job.eta = Some((remain / job.speed) as u64);
            }
        }
        snapshot = Some((
            job.state.clone(),
            job.bytes,
            job.total_bytes,
            job.speed,
            job.eta,
            job.percent,
        ));
    });

    if let Some((state_name, bytes, total, speed, eta, percent)) = snapshot {
        state.emit(json!({
            "type": "job.progress",
            "jobId": job_id,
            "state": state_name,
            "bytes": bytes,
            "totalBytes": total,
            "speed": speed,
            "eta": eta,
            "percent": (percent * 10.0).round() / 10.0,
            "human": {
                "bytes": progress::human_bytes(bytes as f64),
                "total": progress::human_bytes(total as f64),
                "speed": format!("{}/s", progress::human_bytes(speed)),
            }
        }));
    }
}

fn finalize(state: &AppState, job_id: &str, code: i32) {
    let canceled = state
        .jobs
        .lock()
        .ok()
        .and_then(|jobs| jobs.get(job_id).map(|j| j.canceled))
        .unwrap_or(false);

    let (save_dir, save_name) = state
        .jobs
        .lock()
        .ok()
        .and_then(|jobs| jobs.get(job_id).map(|j| (j.save_dir.clone(), j.save_name.clone())))
        .unwrap_or_default();

    // 关键：内核存在「退出码 0 但没有产物」的情况（混流失败、跳过下载等），
    // 不能只看退出码就宣布成功。
    let outputs = if code == 0 && !canceled {
        collect_outputs(&save_dir, &save_name)
    } else {
        Vec::new()
    };

    let next = decide_state(code, canceled, !outputs.is_empty());
    // 实时合并/边录边删分片时，进度统计可能没累计到最终体积；
    // 完成时用产物文件大小兜底，避免卡片显示 0B / 0B。
    let output_bytes: u64 = outputs
        .iter()
        .filter_map(|p| std::fs::metadata(p).ok())
        .map(|m| m.len())
        .sum();

    state.update_job(job_id, |job| {
        job.state = next.to_string();
        job.exit_code = Some(code);
        job.finished_at = Some(now_ms());
        job.writer = None;
        job.outputs = outputs.clone();

        if next == "done" {
            job.bytes = job.bytes.max(output_bytes);
            job.percent = 100.0;
            // 估算分母可能略低于实际落盘量，完成时以实际值兜底，
            // 免得任务完成后仍显示「200MB / 14MB」这种自相矛盾的数字。
            job.total_bytes = job.bytes.max(job.total_bytes);
            job.speed = 0.0;
            job.eta = Some(0);
        } else {
            // 失败时把内核最后几行原始输出（往往是 ffmpeg 报错）带进日志，
            // 否则用户只看到一条堆栈或什么都没有。
            let tail: Vec<String> = job.raw_tail.iter().rev().take(8).cloned().collect();
            for line in tail.into_iter().rev() {
                if !job.logs.iter().any(|l| l.text == line) {
                    job.logs.push(LogLine {
                        at: now_ms(),
                        level: "WARN".to_string(),
                        text: line,
                    });
                }
            }
            if job.error.is_none() {
                job.error = Some(if code == 0 {
                    "内核退出码 0，但没有产出文件：合并/混流大概率失败了（常见原因是 ffmpeg 缺失或目标容器不支持某个轨道）。临时分片已保留，可「继续」或换混流格式重试。".to_string()
                } else {
                    format!("内核退出码 {code}{}", pick_reason(&job.raw_tail))
                });
            }
        }
    });

    state.emit(json!({
        "type": "job.done",
        "jobId": job_id,
        "state": next,
        "exitCode": code,
        "outputs": outputs,
    }));
    state.update_job(job_id, |job| job.last_sample = None);
    state.persist_job(job_id);

    // 成功收尾后把该任务的临时目录清掉（失败/取消保留，续传要用）
    if next == "done" {
        let clean = state
            .settings
            .lock()
            .map(|s| s.storage.clean_tmp_on_done)
            .unwrap_or(true);
        if clean {
            let jobs_dir = state.cfg.jobs_dir();
            let tmp = jobs_dir.join(job_id).join("tmp");
            if tmp.exists() {
                let freed = crate::sysinfo::remove_dir(&tmp);
                if freed > 0 {
                    state.push_log(job_id, "INFO", &format!("已清理临时文件，释放 {}", progress::human_bytes(freed as f64)));
                }
            }
        }
    }
}

/// 终态判定。**产物为空绝不等于成功** —— 内核存在退出码 0 但什么都没产出的情况
/// （混流失败、容器不收某个轨道、跳过下载等）。
fn decide_state(code: i32, canceled: bool, has_output: bool) -> &'static str {
    if canceled {
        "canceled"
    } else if code != 0 {
        "failed"
    } else if has_output {
        "done"
    } else {
        "failed"
    }
}

fn first_segment(line: &str) -> String {
    const MARKS: [&str; 4] = [" INFO : ", " WARN : ", " ERROR : ", " DEBUG : "];
    let mut cut = line.len();
    // 找到第一条日志的级别标记，再找它之后的下一个标记，从那里切断
    if let Some(first) = MARKS.iter().filter_map(|m| line.find(m)).min() {
        let from = first + 1;
        if let Some(next) = MARKS
            .iter()
            .filter_map(|m| line[from..].find(m).map(|p| from + p))
            .min()
        {
            cut = next.min(cut);
        }
    }
    strip_trailing_ts(line[..cut].trim()).chars().take(180).collect()
}

/// 丢掉结尾残留的 `HH:MM:SS.mmm`（下一行日志的时间戳被切进来时会出现）
fn strip_trailing_ts(s: &str) -> &str {
    let b = s.as_bytes();
    if b.len() >= 12 {
        let t = &b[b.len() - 12..];
        let ok = t[0].is_ascii_digit()
            && t[1].is_ascii_digit()
            && t[2] == b':'
            && t[3].is_ascii_digit()
            && t[4].is_ascii_digit()
            && t[5] == b':'
            && t[6].is_ascii_digit()
            && t[7].is_ascii_digit()
            && t[8] == b'.'
            && t[9].is_ascii_digit()
            && t[10].is_ascii_digit()
            && t[11].is_ascii_digit();
        if ok {
            return s[..s.len() - 12].trim_end();
        }
    }
    s
}


fn pick_reason(lines: &[String]) -> String {
    const KEYS: [&str; 8] = [
        "Exception:", "refused", "ERROR", "错误", "失败", "超时", "403", "404",
    ];
    for line in lines.iter().rev() {
        let lower = line.to_lowercase();
        if KEYS.iter().any(|k| lower.contains(&k.to_lowercase())) {
            return format!(": {}", first_segment(line));
        }
    }
    match lines.last() {
        Some(last) if !last.trim().is_empty() => format!(": {}", first_segment(last)),
        _ => String::new(),
    }
}

fn collect_outputs(save_dir: &Path, save_name: &str) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(save_dir) else {
        return Vec::new();
    };
    let mut out: Vec<String> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            name.starts_with(save_name) && !name.ends_with(".json") && !name.ends_with(".log")
        })
        .filter(|p| p.is_file())
        .map(|p| p.display().to_string())
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_zero_without_output_is_failure() {
        assert_eq!(decide_state(0, false, true), "done");
        assert_eq!(decide_state(0, false, false), "failed");
        assert_eq!(decide_state(1, false, false), "failed");
        assert_eq!(decide_state(0, true, false), "canceled");
        // 即使残留了旧产物，取消也不算成功
        assert_eq!(decide_state(0, true, true), "canceled");
    }
}
