use crate::error::{ApiError, ApiResult};
use crate::kernel::args;
use crate::model::{CreateJobReq, JobView, StreamDto};
use crate::proxy;
use crate::state::{now_ms, AppState, JobRecord};
use axum::extract::{Path, State};
use axum::Json;
use serde_json::{json, Value};
use std::io::Write;
use std::path::PathBuf;
use uuid::Uuid;

pub async fn list(State(st): State<AppState>) -> Json<Value> {
    let queue: Vec<String> = st.queue.lock().map(|q| q.iter().cloned().collect()).unwrap_or_default();
    let mut jobs: Vec<JobView> = st
        .jobs
        .lock()
        .map(|m| {
            m.values()
                .map(|j| {
                    let mut view = j.to_view();
                    if view.state == "queued" {
                        view.queue_position = queue.iter().position(|x| x == &view.id).map(|p| p + 1);
                    }
                    view
                })
                .collect()
        })
        .unwrap_or_default();
    jobs.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    Json(json!({ "jobs": jobs }))
}

pub async fn get_one(State(st): State<AppState>, Path(id): Path<String>) -> ApiResult<Json<JobView>> {
    st.job_view(&id)
        .map(Json)
        .ok_or_else(|| ApiError::NotFound(format!("任务 {id} 不存在")))
}

pub async fn create(
    State(st): State<AppState>,
    Json(req): Json<CreateJobReq>,
) -> ApiResult<Json<Value>> {
    let url = req.url.trim().to_string();
    // 本地播放列表（拖拽 .m3u8/.mpd 文件解析产生）：url 是 daemon 写出的 local-input
    // 文件路径。没有网络出口一说，强制直连；内核输入改用任务工作目录里的副本。
    let local_input = is_local_playlist(&url);
    if !local_input && !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(ApiError::BadRequest("URL 非法".into()));
    }
    // 代理分流在这里定：规则表命中就用规则，否则用全局设置；
    // 请求里带了 proxy 则覆盖（system/direct/具体地址）。
    let settings = st.settings.lock().map(|s| s.clone()).unwrap_or_default();
    let choice = if local_input {
        crate::proxy::Choice::Direct
    } else {
        let resolved = proxy::resolve(&url, &settings);
        proxy::apply_override(&resolved, req.proxy.as_deref()).map_err(ApiError::BadRequest)?
    };
    let proxy_label = choice.label();

    // 高级参数：任务级覆盖优先，否则用全局默认；旧版 maxSpeed 字段仍然兼容
    let mut advanced = req
        .advanced
        .clone()
        .unwrap_or_else(|| settings.advanced.clone());
    if let Some(ms) = req
        .max_speed
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        advanced.max_speed = ms.to_string();
    }
    advanced.normalize();
    advanced.validate().map_err(ApiError::BadRequest)?;

    let probe_id = req
        .probe_id
        .clone()
        .ok_or_else(|| ApiError::BadRequest("缺少 probeId，请先解析链接".into()))?;

    let probe = {
        let probes = st.probes.lock().map_err(|_| ApiError::Internal("锁中毒".into()))?;
        probes
            .get(&probe_id)
            .map(|p| {
                (
                    p.streams.clone(),
                    p.save_name.clone(),
                    p.tmp_dir.clone(),
                    p.is_live,
                )
            })
            .ok_or_else(|| ApiError::NotFound("解析结果已过期，请重新解析".into()))?
    };
    let (all_streams, probe_save_name, probe_tmp, probe_is_live) = probe;

    let video = pick(&all_streams, &req.video);
    let audio = pick(&all_streams, &req.audio);
    let subtitle = pick(&all_streams, &req.subtitle);
    if video.is_empty() && audio.is_empty() && subtitle.is_empty() {
        return Err(ApiError::BadRequest("至少要选择一条轨道".into()));
    }
    let selected_urls: Vec<String> = video
        .iter()
        .chain(audio.iter())
        .chain(subtitle.iter())
        .map(|s| s.url.clone())
        .collect();
    let is_live = probe_is_live
        || video
            .iter()
            .chain(audio.iter())
            .chain(subtitle.iter())
            .any(|s| s.is_live == Some(true));

    let program = st
        .kernel_bin()
        .ok_or_else(|| ApiError::BadRequest("未找到内核二进制".into()))?;

    let save_dir = PathBuf::from(&req.save_dir);
    if req.save_dir.trim().is_empty() {
        return Err(ApiError::BadRequest("缺少保存目录".into()));
    }
    std::fs::create_dir_all(&save_dir)?;

    // 允许用户直接写 "片子.mkv"：扩展名决定混流格式，主体作为 save-name
    let (raw_name, ext_hint) = match req.save_name.clone() {
        Some(v) if !v.trim().is_empty() => split_extension(&v),
        _ => (probe_save_name, None),
    };
    let save_name = args::sanitize_name(&raw_name);
    let settings_merge = st
        .settings
        .lock()
        .map(|s| s.merge.clone())
        .unwrap_or_default();
    let mux_format = req
        .mux_format
        .clone()
        .or_else(|| ext_hint.clone())
        .unwrap_or_else(|| settings_merge.mux_format.clone());
    if !matches!(mux_format.as_str(), "mp4" | "mkv" | "none") {
        return Err(ApiError::BadRequest("muxFormat 只能是 mp4 / mkv / none".into()));
    }
    if !advanced.mux_imports.is_empty() && mux_format == "none" {
        return Err(ApiError::BadRequest(
            "引入外部媒体需要开启混流（混流格式不能为 none）".into(),
        ));
    }
    let job_id = Uuid::new_v4().to_string();
    let job_root = st.cfg.jobs_dir().join(&job_id);
    let tmp_dir = job_root.join("tmp");
    std::fs::create_dir_all(&tmp_dir)?;

    // 把解析阶段拿到的 raw.m3u8/meta.json 搬进内核的工作目录（<tmp>/<saveName>），
    // 省一次拉清单。注意必须落在 saveName 子目录里 —— 内核只认这个位置。
    let kernel_work_dir = tmp_dir.join(&save_name);
    std::fs::create_dir_all(&kernel_work_dir)?;
    copy_dir_contents(&probe_tmp, &kernel_work_dir);

    // 本地播放列表：内核读任务目录内的副本（probe 目录可能被 clean_tmp 清掉，
    // 而任务 tmp 在 done/failed/canceled 前都会保留，续传才走得通）。
    let kernel_url = if local_input {
        let copy = find_local_input(&kernel_work_dir)
            .ok_or_else(|| ApiError::Internal("本地播放列表副本缺失".into()))?;
        copy.display().to_string()
    } else {
        url.clone()
    };

    let threads = req.threads.unwrap_or(settings.jobs.threads.max(1)).max(1);
    let ffmpeg = args::ffmpeg_bin(&st.cfg.data_dir, program.parent());
    let spec = args::DownloadSpec {
        url: &kernel_url,
        tmp_dir: &tmp_dir,
        save_name: &save_name,
        save_dir: &save_dir,
        headers: &req.headers,
        ffmpeg: ffmpeg.as_deref(),
        proxy: &choice,
        video: &video,
        audio: &audio,
        subtitle: &subtitle,
        threads: Some(threads),
        advanced: &advanced,
        mux_format: mux_format.clone(),
        del_after_done: req.del_after_done.unwrap_or(true),
        use_demuxer: settings_merge.use_demuxer,
        binary_merge: settings_merge.binary_merge,
    };
    let argv = args::download_args(&spec);

    let record = JobRecord {
        id: job_id.clone(),
        url: kernel_url.clone(),
        save_name: save_name.clone(),
        save_dir: save_dir.clone(),
        tmp_dir: tmp_dir.clone(),
        work_dir: kernel_work_dir.clone(),
        state: "queued".to_string(),
        created_at: now_ms(),
        finished_at: None,
        exit_code: None,
        error: None,
        bytes: 0,
        total_bytes: 0,
        speed: 0.0,
        eta: None,
        percent: 0.0,
        outputs: Vec::new(),
        proxy: proxy_label.clone(),
        threads,
        is_live,
        selected_urls,
        logs: Vec::new(),
        argv: argv.clone(),
        raw_tail: Vec::new(),
        canceled: false,
        writer: None,
        last_sample: None,
    };
    {
        let mut jobs = st.jobs.lock().map_err(|_| ApiError::Internal("锁中毒".into()))?;
        jobs.insert(job_id.clone(), record);
    }

    st.persist_job(&job_id);
    // 记住本次下载目录：下次新建任务自动预填，并出现在最近目录下拉里
    {
        let mut current = st
            .settings
            .lock()
            .map_err(|_| ApiError::Internal("锁中毒".into()))?;
        current
            .storage
            .record_recent_save_dir(&save_dir.display().to_string());
        if let Err(e) = crate::settings::save(&st.cfg.data_dir, &current) {
            tracing::warn!("保存最近下载目录失败: {e}");
        }
    }
    st.emit(json!({ "type": "job.state", "jobId": job_id, "state": "queued" }));
    st.push_log(&job_id, "DEBUG", &format!("$ {} {}", program.display(), argv.join(" ")));
    st.push_log(&job_id, "INFO", &format!("网络代理：{proxy_label}"));

    // 入队即可，由调度器在并发上限内决定何时真正启动
    st.enqueue(&job_id);
    crate::scheduler::pump(&st);

    Ok(Json(json!({
        "jobId": job_id,
        "saveName": save_name,
        "threads": threads,
        "queued": st.queue_len(),
    })))
}

pub async fn cancel(
    State(st): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let mut found = false;
    let mut was_queued = false;
    {
        let mut jobs = st.jobs.lock().map_err(|_| ApiError::Internal("锁中毒".into()))?;
        if let Some(job) = jobs.get_mut(&id) {
            found = true;
            job.canceled = true;
            if job.state == "queued" {
                // 还没启动，出队即可，不用发信号
                was_queued = true;
                job.state = "canceled".to_string();
                job.finished_at = Some(now_ms());
            } else if !matches!(job.state.as_str(), "done" | "failed" | "canceled") {
                job.state = "canceling".to_string();
                // 向 PTY 写入 Ctrl-C：内核注册了 CancelKeyPress，会走优雅退出
                if let Some(w) = job.writer.as_mut() {
                    let _ = w.write_all(&[3u8]);
                    let _ = w.flush();
                }
            }
        }
    }
    if !found {
        return Err(ApiError::NotFound(format!("任务 {id} 不存在")));
    }

    if was_queued {
        st.dequeue(&id);
        st.persist_job(&id);
        st.emit(json!({ "type": "job.done", "jobId": id, "state": "canceled", "exitCode": 0, "outputs": [] }));
        crate::scheduler::pump(&st);
    } else {
        st.persist_job(&id);
        st.emit(json!({ "type": "job.state", "jobId": id, "state": "canceling" }));
    }
    Ok(Json(json!({ "ok": true })))
}

pub async fn delete(State(st): State<AppState>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    {
        let jobs = st.jobs.lock().map_err(|_| ApiError::Internal("锁中毒".into()))?;
        if let Some(job) = jobs.get(&id) {
            if matches!(
                job.state.as_str(),
                "downloading" | "merging" | "muxing" | "preparing" | "canceling" | "queued"
            ) {
                return Err(ApiError::Conflict("任务还在运行，请先停止再移除".into()));
            }
        }
    }
    let removed = st
        .jobs
        .lock()
        .map_err(|_| ApiError::Internal("锁中毒".into()))?
        .remove(&id);
    let job = match removed {
        Some(j) => j,
        None => return Err(ApiError::NotFound(format!("任务 {id} 不存在"))),
    };
    let _ = crate::store::remove(&st.cfg.jobs_dir(), &id);
    if let Ok(mut plays) = st.job_plays.lock() {
        plays.remove(&id);
    }
    // 终态任务：连临时分片目录一起清掉，把磁盘还回去；
    // 非终态（interrupted 等）只删记录，保留分片以便继续。
    let terminal = matches!(job.state.as_str(), "done" | "failed" | "canceled");
    let freed = if terminal {
        crate::sysinfo::remove_dir(&st.cfg.jobs_dir().join(&id))
    } else {
        0
    };
    Ok(Json(json!({ "ok": true, "freedBytes": freed })))
}

fn pick(streams: &[StreamDto], ids: &[String]) -> Vec<StreamDto> {
    if ids.is_empty() {
        return Vec::new();
    }
    streams
        .iter()
        .filter(|s| ids.iter().any(|id| id == &s.id))
        .cloned()
        .collect()
}

/// url 是否是 daemon 在解析阶段写出的本地播放列表文件（拖拽文件链路）。
fn is_local_playlist(url: &str) -> bool {
    if !url.starts_with('/') {
        return false;
    }
    let p = std::path::Path::new(url);
    let ext_ok = p
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| matches!(e.to_ascii_lowercase().as_str(), "m3u8" | "m3u" | "mpd"))
        .unwrap_or(false);
    ext_ok && p.is_file()
}

/// 任务工作目录里 find 解析阶段搬进来的 local-input.* 副本。
fn find_local_input(dir: &std::path::Path) -> Option<PathBuf> {
    std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| {
        p.is_file()
            && p.file_name()
                .map(|n| n.to_string_lossy().starts_with("local-input"))
                .unwrap_or(false)
    })
}

fn copy_dir_contents(src: &std::path::Path, dst: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(src) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            let _ = std::fs::create_dir_all(&target);
            copy_dir_contents(&path, &target);
        } else if path.is_file() && !target.exists() {
            let _ = std::fs::copy(&path, &target);
        }
    }
}

/// 继续下载：用当初那套 argv 原样重跑。
///
/// 内核的临时目录是 `<tmpDir>/<saveName>`，同名重跑会复用已落盘的分片
/// （实测：中断后重跑，已有分片 mtime 不变），所以续传不需要额外机制。
#[derive(Debug, serde::Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ResumeReq {
    /// mp4 | mkv | none：覆盖原任务的混流格式后继续
    #[serde(default)]
    pub mux_format: Option<String>,
}

/// 把 argv 里的 `-M format=xxx` 换成新格式，保留同一条 -M 里的其他选项
/// （muxer / bin_path / skip_sub / keep 等）；没有 -M 时插在 --del-after-done 之前。
fn rewrite_mux_format(argv: &mut Vec<String>, format: &str) {
    let mut out: Vec<String> = Vec::with_capacity(argv.len());
    let mut existing: Option<String> = None;
    let mut i = 0;
    while i < argv.len() {
        if argv[i] == "-M" && i + 1 < argv.len() {
            existing.get_or_insert_with(|| argv[i + 1].clone());
            i += 2; // 丢掉原来的 -M 与它的值
            continue;
        }
        out.push(argv[i].clone());
        i += 1;
    }
    if format != "none" {
        let value = merge_mux_format(existing.as_deref(), format);
        if let Some(pos) = out.iter().position(|a| a == "--del-after-done") {
            out.insert(pos, value);
            out.insert(pos, "-M".to_string());
        } else {
            out.push("-M".to_string());
            out.push(value);
        }
    }
    *argv = out;
}

fn merge_mux_format(existing: Option<&str>, format: &str) -> String {
    let mut parts: Vec<String> = existing
        .unwrap_or("")
        .split(':')
        .filter(|s| !s.is_empty() && !s.starts_with("format="))
        .map(str::to_string)
        .collect();
    parts.insert(0, format!("format={format}"));
    parts.join(":")
}

pub async fn resume(
    State(st): State<AppState>,
    Path(id): Path<String>,
    body: Option<Json<ResumeReq>>,
) -> ApiResult<Json<Value>> {
    let program = st
        .kernel_bin()
        .ok_or_else(|| ApiError::BadRequest("未找到内核二进制".into()))?;

    let (argv, save_dir, work_dir) = {
        let mut jobs = st.jobs.lock().map_err(|_| ApiError::Internal("锁中毒".into()))?;
        let job = jobs
            .get_mut(&id)
            .ok_or_else(|| ApiError::NotFound(format!("任务 {id} 不存在")))?;

        if !matches!(job.state.as_str(), "interrupted" | "failed" | "canceled") {
            return Err(ApiError::Conflict(format!(
                "当前状态 {} 不需要继续",
                job.state
            )));
        }
        if job.argv.is_empty() {
            return Err(ApiError::Conflict("该任务没有留存命令行，无法继续".into()));
        }
        if let Some(fmt) = body.as_ref().and_then(|b| b.0.mux_format.as_deref()) {
            if !matches!(fmt, "mp4" | "mkv" | "none") {
                return Err(ApiError::BadRequest("muxFormat 只能是 mp4 / mkv / none".into()));
            }
            rewrite_mux_format(&mut job.argv, fmt);
        }

        job.state = "queued".to_string();
        job.error = None;
        job.canceled = false;
        job.exit_code = None;
        job.finished_at = None;
        job.speed = 0.0;
        job.eta = None;
        job.last_sample = None;
        job.writer = None;
        job.raw_tail.clear();
        job.outputs.clear();

        (job.argv.clone(), job.save_dir.clone(), job.work_dir.clone())
    };

    st.persist_job(&id);
    st.emit(json!({ "type": "job.state", "jobId": id, "state": "queued" }));
    st.push_log(&id, "INFO", "继续下载（复用已落盘分片）");

    let _ = (program, argv, save_dir, work_dir);
    st.enqueue(&id);
    crate::scheduler::pump(&st);

    Ok(Json(json!({ "ok": true, "jobId": id, "queued": st.queue_len() })))
}

#[cfg(test)]
mod tests {
    use super::rewrite_mux_format;

    fn base() -> Vec<String> {
        vec![
            "u".into(), "--save-name".into(), "n".into(),
            "-M".into(), "format=mp4".into(),
            "--del-after-done".into(), "true".into(),
        ]
    }

    #[test]
    fn replaces_existing_mux() {
        let mut argv = base();
        rewrite_mux_format(&mut argv, "mkv");
        assert!(argv.contains(&"format=mkv".to_string()));
        assert!(!argv.contains(&"format=mp4".to_string()));
        // 只应保留一组 -M
        assert_eq!(argv.iter().filter(|a| *a == "-M").count(), 1);
        // 仍保留删除临时文件开关
        assert!(argv.contains(&"--del-after-done".to_string()));
    }

    #[test]
    fn none_removes_mux() {
        let mut argv = base();
        rewrite_mux_format(&mut argv, "none");
        assert!(!argv.iter().any(|a| a.starts_with("format=")));
        assert!(!argv.contains(&"-M".to_string()));
    }

    #[test]
    fn keeps_extended_mux_options_when_switching_format() {
        use super::rewrite_mux_format as rewrite;
        let mut argv = vec![
            "u".into(),
            "-M".into(),
            "format=mp4:muxer=mkvmerge:bin_path=/opt/mkvmerge:keep=true".into(),
            "--del-after-done".into(),
            "true".into(),
        ];
        rewrite(&mut argv, "mkv");
        assert!(argv.contains(&"format=mkv:muxer=mkvmerge:bin_path=/opt/mkvmerge:keep=true".to_string()));
        assert_eq!(argv.iter().filter(|a| *a == "-M").count(), 1);
    }
}

/// 在 Finder 里打开某个任务的产物目录（有产物就定位到文件）。
pub async fn reveal(State(st): State<AppState>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let (dir, output) = {
        let jobs = st.jobs.lock().map_err(|_| ApiError::Internal("锁中毒".into()))?;
        let job = jobs
            .get(&id)
            .ok_or_else(|| ApiError::NotFound(format!("任务 {id} 不存在")))?;
        (job.save_dir.clone(), job.outputs.first().cloned())
    };

    let mut cmd = std::process::Command::new("open");
    match output {
        Some(file) => {
            cmd.arg("-R").arg(&file);
        }
        None => {
            if !dir.exists() {
                return Err(ApiError::NotFound(format!("目录不存在: {}", dir.display())));
            }
            cmd.arg(&dir);
        }
    }
    let status = cmd.status().map_err(|e| ApiError::Internal(format!("调用 open 失败: {e}")))?;
    if !status.success() {
        return Err(ApiError::Internal("Finder 打开失败".into()));
    }
    Ok(Json(json!({ "ok": true })))
}

/// 把 "名字.mkv" 拆成 ("名字", Some("mkv"))；只认我们支持的容器。
fn split_extension(name: &str) -> (String, Option<String>) {
    let trimmed = name.trim();
    let lower = trimmed.to_lowercase();
    for (ext, mux) in [("mp4", "mp4"), ("m4v", "mp4"), ("mkv", "mkv"), ("ts", "none")] {
        let suffix = format!(".{ext}");
        if lower.ends_with(&suffix) {
            let stem = trimmed[..trimmed.len() - suffix.len()].to_string();
            if !stem.is_empty() {
                return (stem, Some(mux.to_string()));
            }
        }
    }
    (trimmed.to_string(), None)
}

/// 清空某个任务的日志（内存 + job.json）。任务记录、产物、临时分片都不动。
pub async fn clear_logs(State(st): State<AppState>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let cleared = {
        let mut jobs = st
            .jobs
            .lock()
            .map_err(|_| ApiError::Internal("锁中毒".into()))?;
        let job = jobs
            .get_mut(&id)
            .ok_or_else(|| ApiError::NotFound(format!("任务 {id} 不存在")))?;
        let n = job.logs.len();
        job.logs.clear();
        n
    };
    st.persist_job(&id);
    st.emit(json!({ "type": "logs.cleared", "jobId": id }));
    Ok(Json(json!({ "ok": true, "linesCleared": cleared })))
}
