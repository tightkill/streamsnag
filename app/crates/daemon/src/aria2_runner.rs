use crate::model::{EngineRequest, JobKind};
use crate::settings::P2POptions;
use crate::state::{now_ms, AppState};
use anyhow::{anyhow, Result};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

const STATUS_KEYS: [&str; 18] = [
    "gid",
    "status",
    "totalLength",
    "completedLength",
    "downloadSpeed",
    "uploadSpeed",
    "connections",
    "numSeeders",
    "infoHash",
    "dir",
    "files",
    "bittorrent",
    "followedBy",
    "errorCode",
    "errorMessage",
    "seeder",
    "verifiedLength",
    "verifyIntegrityPending",
];

struct Completed {
    outputs: Vec<String>,
}

enum Outcome {
    Done(Completed),
    Paused,
}

pub async fn run(state: AppState, job_id: String, request: EngineRequest) {
    let result = execute(&state, &job_id, &request).await;
    match result {
        Ok(Outcome::Done(done)) => finalize_done(&state, &job_id, done.outputs),
        Ok(Outcome::Paused) => finalize_paused(&state, &job_id),
        Err(error) => finalize_failed(&state, &job_id, crate::text::redact_secrets(&format!("{error:#}"))),
    }
    state.active.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    crate::scheduler::pump(&state);
}

async fn tell_status(state: &AppState, gid: &str) -> Result<Value> {
    state
        .aria2
        .call("aria2.tellStatus", json!([gid, STATUS_KEYS]))
        .await
}

async fn execute(state: &AppState, job_id: &str, request: &EngineRequest) -> Result<Outcome> {
    // 新建磁力 / .torrent 任务前，若订阅的 Tracker 列表已到期则先刷新一次（失败不阻塞任务）
    if matches!(
        request,
        EngineRequest::Magnet { .. } | EngineRequest::Torrent { .. }
    ) {
        let settings = state
            .settings
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default();
        if state.trackers.needs_refresh(&settings.p2p) {
            if let Err(error) = state.trackers.refresh(&settings, false).await {
                tracing::warn!("刷新 Tracker 列表失败（继续使用现有列表）: {error:#}");
            }
        }
    }

    let (existing_gid, save_dir, save_name, kind) = {
        let jobs = state.jobs.lock().map_err(|_| anyhow!("任务表锁中毒"))?;
        let job = jobs.get(job_id).ok_or_else(|| anyhow!("任务不存在"))?;
        (
            job.engine_id.clone(),
            job.save_dir.clone(),
            job.save_name.clone(),
            job.kind,
        )
    };

    let mut gid = resolve_existing_gid(
        state,
        existing_gid.as_deref(),
        request,
        &save_dir,
        &save_name,
    )
    .await;
    if let Some(found) = gid.as_deref() {
        match tell_status(state, found).await {
            Ok(status) => match status_str(&status) {
                "error" | "removed" => {
                    // 上次失败/被移除的控制结果会挡住同一个 infoHash 重新入队，先清掉再重新添加
                    let _ = state
                        .aria2
                        .call("aria2.removeDownloadResult", json!([found]))
                        .await;
                    gid = None;
                }
                "paused" => {
                    state.aria2.call("aria2.unpause", json!([found])).await?;
                }
                _ => {}
            },
            Err(_) => {
                // GID 丢了（session 没来得及落盘等），走重新添加
                gid = None;
            }
        }
    }
    let mut gid = match gid {
        Some(gid) => gid,
        None => add(state, job_id, request).await?,
    };
    persist_engine_id(state, job_id, &gid);

    loop {
        let canceled = state
            .jobs
            .lock()
            .ok()
            .and_then(|jobs| jobs.get(job_id).map(|job| job.canceled))
            .unwrap_or(false);
        if canceled {
            let _ = state.aria2.call("aria2.pause", json!([gid])).await;
        }

        let status = tell_status(state, &gid).await?;
        if let Some(next) = status
            .get("followedBy")
            .and_then(Value::as_array)
            .and_then(|items| items.first())
            .and_then(Value::as_str)
            .filter(|next| *next != gid)
        {
            // 磁力元数据阶段完成：aria2 用 followedBy 指向真正的 BT 下载任务，
            // 此时元数据 GID 的 complete 不能当成任务完成。
            gid = next.to_string();
            persist_engine_id(state, job_id, &gid);
            state.update_job(job_id, |job| {
                job.status_detail = Some("已获取元数据，开始下载".to_string());
            });
            state.push_log(job_id, "INFO", "已获取磁力元数据，开始 BT 下载");
            continue;
        }

        // 只有 magnet URI 任务才有元数据阶段；.torrent 导入的 BT 任务一开始就有完整元数据。
        let is_magnet_uri = matches!(request, EngineRequest::Magnet { .. });
        let waiting_metadata =
            is_magnet_uri && kind == JobKind::Magnet && number(&status, "totalLength") == 0;
        match status_str(&status) {
            "active" | "waiting" => {
                update_progress(state, job_id, kind, &status, waiting_metadata, canceled);
            }
            "paused" => return Ok(Outcome::Paused),
            "complete" => {
                if is_magnet_uri && status.get("bittorrent").is_none() {
                    return Err(anyhow!("磁力元数据已获取，但 aria2 没有创建 BT 下载"));
                }
                update_progress(state, job_id, kind, &status, false, false);
                let outputs = collect_outputs(state, job_id, &status)?;
                return Ok(Outcome::Done(Completed { outputs }));
            }
            "error" => {
                if canceled {
                    return Ok(Outcome::Paused);
                }
                let message = status
                    .get("errorMessage")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("aria2 下载失败");
                let code = status
                    .get("errorCode")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if code.is_empty() || code == "0" {
                    return Err(anyhow!(message.to_string()));
                }
                return Err(anyhow!("{message}（aria2 错误码 {code}）"));
            }
            "removed" if canceled => return Ok(Outcome::Paused),
            "removed" => return Err(anyhow!("aria2 任务已被移除")),
            other => return Err(anyhow!("未知 aria2 任务状态: {other}")),
        }
        tokio::time::sleep(Duration::from_millis(if canceled { 200 } else { 700 })).await;
    }
}

fn persist_engine_id(state: &AppState, job_id: &str, gid: &str) {
    state.update_job(job_id, |job| {
        if job.engine_id.as_deref() != Some(gid) {
            job.engine_id = Some(gid.to_string());
        }
    });
    state.persist_job(job_id);
}

/// 在 aria2 的 active/waiting/stopped 列表里按任务身份找回已有 GID（daemon/aria2 重启后兜底）。
async fn resolve_existing_gid(
    state: &AppState,
    stored_gid: Option<&str>,
    request: &EngineRequest,
    save_dir: &Path,
    save_name: &str,
) -> Option<String> {
    if let Some(gid) = stored_gid {
        if tell_status(state, gid).await.is_ok() {
            return Some(gid.to_string());
        }
    }
    let expected_path = save_dir.join(save_name).display().to_string();
    let expected_hash = match request {
        EngineRequest::Magnet { info_hash, .. } | EngineRequest::Torrent { info_hash, .. } => {
            Some(info_hash.to_ascii_uppercase())
        }
        _ => None,
    };
    let mut candidates: Vec<Value> = Vec::new();
    for (method, params) in [
        ("aria2.tellActive", json!([["gid", "status", "files", "infoHash"]])),
        (
            "aria2.tellWaiting",
            json!(["0", "1000", ["gid", "status", "files", "infoHash"]]),
        ),
        (
            "aria2.tellStopped",
            json!(["0", "1000", ["gid", "status", "files", "infoHash"]]),
        ),
    ] {
        if let Ok(Value::Array(items)) = state.aria2.call(method, params).await {
            candidates.extend(items);
        }
    }
    let mut fallback = None;
    for item in candidates {
        let gid = item.get("gid").and_then(Value::as_str).unwrap_or("");
        if gid.is_empty() {
            continue;
        }
        let matched = if let Some(hash) = &expected_hash {
            item.get("infoHash")
                .and_then(Value::as_str)
                .map(|value| value.eq_ignore_ascii_case(hash))
                .unwrap_or(false)
        } else {
            item.get("files")
                .and_then(Value::as_array)
                .and_then(|files| files.first())
                .and_then(|file| file.get("path"))
                .and_then(Value::as_str)
                .map(|path| path == expected_path)
                .unwrap_or(false)
        };
        if !matched {
            continue;
        }
        match item.get("status").and_then(Value::as_str).unwrap_or("") {
            "error" | "removed" => {
                let _ = state
                    .aria2
                    .call("aria2.removeDownloadResult", json!([gid]))
                    .await;
            }
            // 已完成的旧结果可能是同名文件的历史任务（overwrite=true 时路径相同），
            // 不能拿来复用，否则新任务会被误判为直接完成。
            "complete" => {}
            _ if fallback.is_none() => fallback = Some(gid.to_string()),
            _ => {}
        }
    }
    fallback
}

async fn add(state: &AppState, job_id: &str, request: &EngineRequest) -> Result<String> {
    let options = add_options(state, job_id, request)?;
    let (method, params) = match request {
        EngineRequest::Http { url, .. } => ("aria2.addUri", json!([[url], options])),
        EngineRequest::Magnet { uri, .. } => ("aria2.addUri", json!([[uri], options])),
        EngineRequest::Torrent { torrent_b64, .. } => {
            ("aria2.addTorrent", json!([torrent_b64, [], options]))
        }
    };
    let result = state.aria2.call(method, params).await?;
    let gid = result
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| anyhow!("{method} 没有返回 GID"))?;
    let is_magnet_uri = matches!(request, EngineRequest::Magnet { .. });
    let is_bt = matches!(
        request,
        EngineRequest::Magnet { .. } | EngineRequest::Torrent { .. }
    );
    state.update_job(job_id, |job| {
        job.engine_id = Some(gid.clone());
        job.state = if is_magnet_uri {
            "preparing".to_string()
        } else {
            "downloading".to_string()
        };
        job.status_detail = Some(if is_magnet_uri {
            "正在获取磁力元数据".to_string()
        } else if is_bt {
            "已提交 aria2（种子文件）".to_string()
        } else {
            "已提交 aria2".to_string()
        });
    });
    state.persist_job(job_id);
    state.push_log(job_id, "INFO", &format!("aria2 任务 GID：{gid}"));
    state.emit(json!({"type":"job.state","jobId":job_id,"state": if is_magnet_uri { "preparing" } else { "downloading" }}));
    Ok(gid)
}

fn add_options(state: &AppState, job_id: &str, request: &EngineRequest) -> Result<Value> {
    let (save_dir, save_name) = state
        .jobs
        .lock()
        .ok()
        .and_then(|jobs| jobs.get(job_id).map(|job| (job.save_dir.clone(), job.save_name.clone())))
        .ok_or_else(|| anyhow!("任务不存在"))?;
    let base = state
        .settings
        .lock()
        .map(|s| s.p2p.clone())
        .unwrap_or_default();
    // 手动 Tracker + 动态订阅缓存合并去重后注入 bt-tracker
    let merged = state.trackers.merged(&base.trackers, &base);
    let mut p2p = base;
    p2p.trackers = merged;
    build_add_options(request, &save_dir, &save_name, &p2p)
}

/// 构造 aria2.addUri 的 options 对象（独立函数便于单测）。
pub fn build_add_options(
    request: &EngineRequest,
    save_dir: &Path,
    save_name: &str,
    p2p: &P2POptions,
) -> Result<Value> {
    let mut options = Map::new();
    let dir = save_dir.display().to_string();
    options.insert("dir".into(), json!(dir));
    options.insert("continue".into(), json!("true"));
    options.insert("always-resume".into(), json!("true"));
    options.insert("check-certificate".into(), json!("true"));
    options.insert("file-allocation".into(), json!("none"));
    options.insert("remote-time".into(), json!("true"));

    match request {
        EngineRequest::Http {
            headers,
            connections,
            proxy_url,
            max_speed,
            overwrite,
            ..
        } => {
            let connections = (*connections).clamp(1, 16);
            options.insert("out".into(), json!(save_name));
            options.insert("split".into(), json!(connections.to_string()));
            options.insert(
                "max-connection-per-server".into(),
                json!(connections.to_string()),
            );
            options.insert("min-split-size".into(), json!("1M"));
            options.insert("max-tries".into(), json!("5"));
            options.insert("retry-wait".into(), json!("2"));
            options.insert("connect-timeout".into(), json!("20"));
            options.insert("timeout".into(), json!("60"));
            options.insert(
                "allow-overwrite".into(),
                json!(if *overwrite { "true" } else { "false" }),
            );
            options.insert("auto-file-renaming".into(), json!("false"));
            if !headers.is_empty() {
                options.insert("header".into(), json!(headers));
            }
            apply_proxy(&mut options, proxy_url);
            apply_max_speed(&mut options, max_speed)?;
        }
        EngineRequest::Magnet {
            proxy_url,
            max_speed,
            ..
        }
        | EngineRequest::Torrent {
            proxy_url,
            max_speed,
            ..
        } => {
            options.insert("follow-torrent".into(), json!("true"));
            options.insert("check-integrity".into(), json!("true"));
            options.insert("seed-time".into(), json!(p2p.seed_time.to_string()));
            options.insert("bt-max-peers".into(), json!(p2p.max_peers.to_string()));
            let trackers = p2p.normalized_trackers();
            if !trackers.is_empty() {
                options.insert("bt-tracker".into(), json!(trackers.join(",")));
            }
            apply_proxy(&mut options, proxy_url);
            apply_max_speed(&mut options, max_speed)?;
        }
    }
    Ok(Value::Object(options))
}

fn apply_proxy(map: &mut Map<String, Value>, proxy: &Option<String>) {
    match proxy {
        Some(url) if !url.trim().is_empty() => {
            map.insert("all-proxy".into(), json!(url.trim()));
        }
        _ => {
            map.insert("all-proxy".into(), json!(""));
            map.insert("http-proxy".into(), json!(""));
            map.insert("https-proxy".into(), json!(""));
        }
    }
}

fn apply_max_speed(map: &mut Map<String, Value>, speed: &Option<String>) -> Result<()> {
    let Some(speed) = speed.as_deref() else {
        return Ok(());
    };
    if let Some(normalized) = crate::settings::normalize_aria2_speed(speed)
        .map_err(|e| anyhow!(e))?
    {
        map.insert("max-download-limit".into(), json!(normalized));
    }
    Ok(())
}

fn status_str(status: &Value) -> &str {
    status.get("status").and_then(Value::as_str).unwrap_or("")
}

fn update_progress(
    state: &AppState,
    job_id: &str,
    kind: JobKind,
    status: &Value,
    waiting_metadata: bool,
    canceled: bool,
) {
    let bytes = number(status, "completedLength");
    let total = number(status, "totalLength");
    let speed = number(status, "downloadSpeed") as f64;
    let upload_speed = number(status, "uploadSpeed") as f64;
    let connections = number(status, "connections") as u32;
    let seeders = number(status, "numSeeders") as u32;
    let seeding = kind == JobKind::Magnet
        && !waiting_metadata
        && total > 0
        && bytes >= total;
    let detail = if waiting_metadata {
        "正在获取磁力元数据".to_string()
    } else if seeding {
        format!("做种中 · ↑ {}/s", crate::kernel::progress::human_bytes(upload_speed))
    } else if kind == JobKind::Magnet {
        if connections == 0 {
            "等待节点/资源".to_string()
        } else if seeders > 0 {
            format!("{connections} 个连接 · {seeders} 个做种")
        } else {
            format!("{connections} 个连接")
        }
    } else if total == 0 {
        "服务器未提供文件大小，按已下载字节显示".to_string()
    } else if connections > 1 {
        format!("{connections} 个连接")
    } else {
        String::new()
    };
    let target_state = if canceled {
        "canceling"
    } else if waiting_metadata {
        "preparing"
    } else {
        "downloading"
    };
    let mut changed = false;
    let mut snapshot = None;
    state.update_job(job_id, |job| {
        // 取消流程中不要用进度更新把 canceling 覆盖回 downloading
        let next_state = if job.state == "canceling" {
            "canceling"
        } else {
            target_state
        };
        changed = job.state != next_state;
        job.state = next_state.to_string();
        job.bytes = bytes;
        job.total_bytes = total;
        job.speed = speed;
        job.upload_speed = upload_speed;
        if kind == JobKind::Magnet {
            job.peers = Some(connections);
            job.seeders = Some(seeders);
        } else {
            job.peers = None;
            job.seeders = None;
        }
        job.status_detail = if detail.is_empty() {
            None
        } else {
            Some(detail.clone())
        };
        job.percent = if total > 0 {
            (bytes as f64 / total as f64 * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        };
        job.eta = if seeding {
            None
        } else if total > bytes && speed > 0.0 {
            Some(((total - bytes) as f64 / speed) as u64)
        } else {
            None
        };
        snapshot = Some((job.percent, job.eta, next_state));
    });
    if changed {
        state.persist_job(job_id);
        if let Some((_, _, next_state)) = &snapshot {
            state.emit(json!({"type":"job.state","jobId":job_id,"state":next_state}));
        }
    }
    if let Some((percent, eta, state_name)) = snapshot {
        let mut event = json!({
            "type": "job.progress",
            "jobId": job_id,
            "state": state_name,
            "bytes": bytes,
            "totalBytes": total,
            "speed": speed,
            "uploadSpeed": upload_speed,
            "statusDetail": detail,
            "eta": eta,
            "percent": (percent * 10.0).round() / 10.0,
        });
        if kind == JobKind::Magnet {
            if let Some(object) = event.as_object_mut() {
                object.insert("peers".into(), json!(connections));
                object.insert("seeders".into(), json!(seeders));
            }
        }
        state.emit(event);
    }
}

fn collect_outputs(state: &AppState, job_id: &str, status: &Value) -> Result<Vec<String>> {
    let save_dir = state
        .jobs
        .lock()
        .ok()
        .and_then(|jobs| jobs.get(job_id).map(|job| job.save_dir.clone()))
        .ok_or_else(|| anyhow!("任务不存在"))?;
    let mut outputs = Vec::new();
    for file in status
        .get("files")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if file.get("selected").and_then(Value::as_str) == Some("false") {
            continue;
        }
        let Some(path) = file
            .get("path")
            .and_then(Value::as_str)
            .filter(|p| !p.is_empty())
        else {
            continue;
        };
        let path = PathBuf::from(path);
        let path = if path.is_absolute() {
            path
        } else {
            save_dir.join(path)
        };
        if path.is_file() && is_inside(&save_dir, &path) {
            outputs.push(path.display().to_string());
        }
    }
    outputs.sort();
    outputs.dedup();
    if outputs.is_empty() {
        return Err(anyhow!("aria2 已结束，但没有找到有效产物"));
    }
    Ok(outputs)
}

fn is_inside(parent: &Path, path: &Path) -> bool {
    match (parent.canonicalize(), path.canonicalize()) {
        (Ok(parent), Ok(path)) => path.starts_with(parent),
        _ => false,
    }
}

fn number(value: &Value, key: &str) -> u64 {
    value
        .get(key)
        .and_then(Value::as_str)
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

fn finalize_done(state: &AppState, job_id: &str, outputs: Vec<String>) {
    let output_bytes: u64 = outputs
        .iter()
        .filter_map(|path| std::fs::metadata(path).ok())
        .map(|meta| meta.len())
        .sum();
    state.update_job(job_id, |job| {
        job.state = "done".to_string();
        job.finished_at = Some(now_ms());
        job.exit_code = Some(0);
        job.error = None;
        job.outputs = outputs.clone();
        job.bytes = job.bytes.max(output_bytes);
        job.total_bytes = job.total_bytes.max(job.bytes);
        job.percent = 100.0;
        job.speed = 0.0;
        job.upload_speed = 0.0;
        job.eta = Some(0);
        job.status_detail = None;
    });
    state.persist_job(job_id);
    state.emit(json!({"type":"job.done","jobId":job_id,"state":"done","exitCode":0,"outputs":outputs}));
}

fn finalize_paused(state: &AppState, job_id: &str) {
    state.update_job(job_id, |job| {
        job.state = "canceled".to_string();
        job.finished_at = Some(now_ms());
        job.speed = 0.0;
        job.upload_speed = 0.0;
        job.eta = None;
        job.status_detail = Some("已暂停，可从现有进度继续".to_string());
    });
    state.persist_job(job_id);
    state.emit(json!({"type":"job.done","jobId":job_id,"state":"canceled","exitCode":0,"outputs":[]}));
}

fn finalize_failed(state: &AppState, job_id: &str, error: String) {
    state.push_log(job_id, "ERROR", &error);
    state.update_job(job_id, |job| {
        job.state = "failed".to_string();
        job.finished_at = Some(now_ms());
        job.exit_code = Some(1);
        job.error = Some(error);
        job.speed = 0.0;
        job.upload_speed = 0.0;
        job.eta = None;
        job.status_detail = None;
    });
    state.persist_job(job_id);
    state.emit(json!({"type":"job.done","jobId":job_id,"state":"failed","exitCode":1,"outputs":[]}));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_aria2_string_numbers() {
        let value = json!({"completedLength":"123","totalLength":"456"});
        assert_eq!(number(&value, "completedLength"), 123);
        assert_eq!(number(&value, "totalLength"), 456);
        assert_eq!(number(&value, "missing"), 0);
    }

    #[test]
    fn http_options_map_expected_fields() {
        let request = EngineRequest::Http {
            url: "https://example.com/a.zip".into(),
            headers: vec!["Cookie: a=b".into(), "Referer: https://example.com".into()],
            connections: 8,
            proxy_url: Some("http://127.0.0.1:7890".into()),
            max_speed: Some("500K".into()),
            overwrite: false,
        };
        let options = build_add_options(
            &request,
            Path::new("/tmp/out dir"),
            "a.zip",
            &P2POptions::default(),
        )
        .unwrap();
        assert_eq!(options["dir"], "/tmp/out dir");
        assert_eq!(options["out"], "a.zip");
        assert_eq!(options["split"], "8");
        assert_eq!(options["max-connection-per-server"], "8");
        assert_eq!(options["allow-overwrite"], "false");
        assert_eq!(options["max-download-limit"], "500K");
        assert_eq!(options["all-proxy"], "http://127.0.0.1:7890");
        assert_eq!(options["header"], json!(["Cookie: a=b", "Referer: https://example.com"]));
    }

    #[test]
    fn magnet_options_use_p2p_settings() {
        let request = EngineRequest::Magnet {
            uri: "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567".into(),
            info_hash: "0123456789ABCDEF0123456789ABCDEF01234567".into(),
            proxy_url: None,
            max_speed: None,
        };
        let p2p = P2POptions {
            seed_time: 15,
            max_peers: 77,
            trackers: vec![
                " udp://tracker.example:1337/announce ".into(),
                "".into(),
                "https://tracker2.example/announce".into(),
            ],
            ..Default::default()
        };
        let options = build_add_options(&request, Path::new("/tmp/dl"), "name", &p2p).unwrap();
        assert_eq!(options["follow-torrent"], "true");
        assert_eq!(options["seed-time"], "15");
        assert_eq!(options["bt-max-peers"], "77");
        assert_eq!(
            options["bt-tracker"],
            "udp://tracker.example:1337/announce,https://tracker2.example/announce"
        );
        assert!(options.get("out").is_none());
        // 磁力任务不强制关闭自动改名，避免已有种子目录时直接报错
        assert!(options.get("auto-file-renaming").is_none());
    }

    #[test]
    fn rejects_invalid_speed() {
        let request = EngineRequest::Magnet {
            uri: "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567".into(),
            info_hash: "0123456789ABCDEF0123456789ABCDEF01234567".into(),
            proxy_url: None,
            max_speed: Some("fast".into()),
        };
        assert!(build_add_options(&request, Path::new("/tmp"), "n", &P2POptions::default()).is_err());
    }
}
