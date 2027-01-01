use crate::error::{ApiError, ApiResult};
use crate::kernel::args;
use crate::model::{CreateJobReq, EngineKind, EngineRequest, JobKind, JobView, StreamDto};
use crate::proxy;
use crate::state::{now_ms, AppState, JobRecord};
use axum::extract::{Path, State};
use axum::Json;
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path as FsPath, PathBuf};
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
    match req.kind {
        JobKind::Stream => create_stream(st, req).await,
        JobKind::Http | JobKind::Magnet => create_aria2(st, req).await,
    }
}

async fn create_stream(st: AppState, req: CreateJobReq) -> ApiResult<Json<Value>> {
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
        kind: JobKind::Stream,
        engine: EngineKind::Nm3u8dl,
        engine_id: None,
        request: None,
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
        upload_speed: 0.0,
        eta: None,
        percent: 0.0,
        peers: None,
        seeders: None,
        status_detail: None,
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
    record_recent_dir(&st, &save_dir)?;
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

/// 记住本次下载目录：下次新建任务自动预填，并出现在最近目录下拉里。
fn record_recent_dir(st: &AppState, save_dir: &FsPath) -> ApiResult<()> {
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
    Ok(())
}

/// 校验并规范化用户填写的请求头（每行 `Name: value`，禁止换行注入）。
fn validate_headers(headers: &[String]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for raw in headers {
        let header = raw.trim();
        if header.is_empty() {
            continue;
        }
        if header.chars().any(|c| c == '\r' || c == '\n' || c == '\0') {
            return Err("请求头不能包含换行或控制字符".into());
        }
        let Some((name, value)) = header.split_once(':') else {
            return Err(format!("请求头缺少冒号：{header}"));
        };
        let name = name.trim();
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '!' | '#' | '$' | '%' | '&' | '\'' | '*' | '+' | '-' | '.' | '^' | '_' | '`' | '|' | '~'))
        {
            return Err(format!("请求头名称非法：{name}"));
        }
        if value.chars().any(|c| c == '\0') {
            return Err("请求头值包含非法字符".into());
        }
        out.push(format!("{}:{}", name, value.trim()));
    }
    Ok(out)
}

fn is_sensitive_header(header: &str) -> bool {
    let name = header.split(':').next().unwrap_or("").trim().to_ascii_lowercase();
    matches!(name.as_str(), "cookie" | "authorization" | "proxy-authorization")
}

/// 选择真正交给 aria2 的 HTTP 地址：带鉴权头时，只允许同源重定向后的最终地址。
fn resolve_http_download_url(
    original: &str,
    final_url: Option<&str>,
    headers: &[String],
) -> Result<String, String> {
    let original_parsed = url::Url::parse(original).map_err(|_| "URL 非法".to_string())?;
    if !matches!(original_parsed.scheme(), "http" | "https") {
        return Err("普通文件下载只支持 http:// 或 https://".into());
    }
    let Some(final_url) = final_url.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(original.to_string());
    };
    let parsed = url::Url::parse(final_url).map_err(|_| "最终下载地址非法".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("最终下载地址只支持 http:// 或 https://".into());
    }
    let same_origin = parsed.scheme() == original_parsed.scheme()
        && parsed.host_str().map(str::to_lowercase) == original_parsed.host_str().map(str::to_lowercase)
        && parsed.port_or_known_default() == original_parsed.port_or_known_default();
    if !same_origin && headers.iter().any(|h| is_sensitive_header(h)) {
        return Err(
            "带 Cookie/Authorization 的请求不能跳到不同源地址；请直接使用最终下载地址并去掉无关请求头".into(),
        );
    }
    Ok(final_url.to_string())
}

async fn create_aria2(st: AppState, req: CreateJobReq) -> ApiResult<Json<Value>> {
    let url = req.url.trim().to_string();
    if req.save_dir.trim().is_empty() {
        return Err(ApiError::BadRequest("缺少保存目录".into()));
    }
    if crate::aria2::resolve_binary(&st.cfg).is_none() {
        return Err(ApiError::BadRequest(
            "未找到 aria2c：可执行 brew install aria2，或把二进制放到数据目录 bin/aria2c".into(),
        ));
    }
    let save_dir = PathBuf::from(&req.save_dir);
    std::fs::create_dir_all(&save_dir)?;
    let settings = st.settings.lock().map(|s| s.clone()).unwrap_or_default();
    let resolved = proxy::resolve(&url, &settings);
    let choice = proxy::apply_override(&resolved, req.proxy.as_deref()).map_err(ApiError::BadRequest)?;
    let proxy_label = crate::text::redact_secrets(&choice.label());
    let (proxy_url, _) = crate::net::proxy_url_for_choice(&url, &choice);
    if let Some(proxy) = proxy_url.as_deref() {
        if !proxy.to_ascii_lowercase().starts_with("http://") {
            return Err(ApiError::BadRequest(format!(
                "aria2 任务只支持 HTTP 代理，当前为 {}；请改用直连或 HTTP 代理",
                crate::text::redact_secrets(proxy)
            )));
        }
    }

    let raw_speed = req
        .max_speed
        .clone()
        .or_else(|| {
            req.advanced
                .as_ref()
                .map(|advanced| advanced.max_speed.clone())
                .filter(|speed| !speed.trim().is_empty())
        })
        .unwrap_or_default();
    let max_speed = crate::settings::normalize_aria2_speed(&raw_speed).map_err(ApiError::BadRequest)?;
    let threads = req.threads.unwrap_or(settings.jobs.threads.max(1)).clamp(1, 16);

    let mut display_url = url.clone();
    let (request, suggested_name, job_threads) = match req.kind {
        JobKind::Http => {
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return Err(ApiError::BadRequest("普通文件下载只支持 http:// 或 https://".into()));
            }
            let headers = validate_headers(&req.headers).map_err(ApiError::BadRequest)?;
            let download_url =
                resolve_http_download_url(&url, req.final_url.as_deref(), &headers)
                    .map_err(ApiError::BadRequest)?;
            (
                EngineRequest::Http {
                    url: download_url,
                    headers,
                    connections: threads,
                    proxy_url,
                    max_speed,
                    overwrite: req.overwrite,
                },
                crate::api::inspect::file_name_from_url(&url),
                threads,
            )
        }
        JobKind::Magnet => {
            if let Some(torrent_b64) = req
                .torrent_base64
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                // 本地 .torrent 导入：解析校验后保留原始种子内容，交给 aria2.addTorrent
                let info = crate::torrent::parse_base64(torrent_b64).map_err(ApiError::BadRequest)?;
                if let Some(existing) = find_duplicate(&st, |request| match request {
                    EngineRequest::Magnet { info_hash, .. }
                    | EngineRequest::Torrent { info_hash, .. } => {
                        info_hash.eq_ignore_ascii_case(&info.info_hash)
                    }
                    _ => false,
                }) {
                    return Err(ApiError::Conflict(format!("该 BT 任务已存在：{existing}")));
                }
                display_url = format!("torrent://{}", info.info_hash);
                (
                    EngineRequest::Torrent {
                        torrent_b64: torrent_b64.to_string(),
                        info_hash: info.info_hash.clone(),
                        name: info.name.clone(),
                        proxy_url,
                        max_speed,
                    },
                    info.name.clone(),
                    0,
                )
            } else {
                let magnet = crate::magnet::parse(&url).map_err(ApiError::BadRequest)?;
                if let Some(existing) = find_duplicate(&st, |request| match request {
                    EngineRequest::Magnet { info_hash, .. }
                    | EngineRequest::Torrent { info_hash, .. } => {
                        info_hash.eq_ignore_ascii_case(&magnet.info_hash)
                    }
                    _ => false,
                }) {
                    return Err(ApiError::Conflict(format!("该磁力任务已存在：{existing}")));
                }
                (
                    EngineRequest::Magnet {
                        uri: url.clone(),
                        info_hash: magnet.info_hash.clone(),
                        proxy_url,
                        max_speed,
                    },
                    magnet
                        .display_name
                        .unwrap_or_else(|| format!("磁力 {}", &magnet.info_hash[..12])),
                    0,
                )
            }
        }
        _ => return Err(ApiError::BadRequest("任务类型与执行引擎不匹配".into())),
    };

    let requested_name = req.save_name.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let raw_name = requested_name.map(str::to_string).unwrap_or(suggested_name);
    let sanitized = args::sanitize_name(&raw_name);
    let save_name = if req.kind == JobKind::Http && !req.overwrite {
        unique_http_name(&save_dir, &sanitized)
    } else {
        sanitized
    };

    let job_id = Uuid::new_v4().to_string();
    let job_root = st.cfg.jobs_dir().join(&job_id);
    let tmp_dir = job_root.join("tmp");
    std::fs::create_dir_all(&tmp_dir)?;
    let record = JobRecord {
        id: job_id.clone(),
        kind: req.kind,
        engine: EngineKind::Aria2,
        engine_id: None,
        request: Some(request),
        url: display_url.clone(),
        save_name: save_name.clone(),
        save_dir: save_dir.clone(),
        tmp_dir: tmp_dir.clone(),
        work_dir: tmp_dir,
        state: "queued".to_string(),
        created_at: now_ms(),
        finished_at: None,
        exit_code: None,
        error: None,
        bytes: 0,
        total_bytes: 0,
        speed: 0.0,
        upload_speed: 0.0,
        eta: None,
        percent: 0.0,
        peers: None,
        seeders: None,
        status_detail: None,
        outputs: Vec::new(),
        proxy: proxy_label.clone(),
        threads: job_threads,
        is_live: false,
        selected_urls: Vec::new(),
        logs: Vec::new(),
        argv: Vec::new(),
        raw_tail: Vec::new(),
        canceled: false,
        writer: None,
        last_sample: None,
    };
    st.jobs
        .lock()
        .map_err(|_| ApiError::Internal("锁中毒".into()))?
        .insert(job_id.clone(), record);
    st.persist_job(&job_id);
    record_recent_dir(&st, &save_dir)?;
    st.push_log(&job_id, "INFO", "使用 aria2 下载引擎");
    st.push_log(&job_id, "INFO", &format!("网络代理：{proxy_label}"));
    if let Some(EngineRequest::Torrent { name, info_hash, .. }) = st
        .jobs
        .lock()
        .ok()
        .and_then(|jobs| jobs.get(&job_id).and_then(|job| job.request.clone()))
    {
        st.push_log(
            &job_id,
            "INFO",
            &format!("导入种子：{name}（BTIH {}）", &info_hash[..12.min(info_hash.len())]),
        );
    }
    if req.kind == JobKind::Magnet {
        st.push_log(&job_id, "WARN", "HTTP 代理只作用于 Tracker/网页请求，P2P peer 流量不走代理，可能暴露本机 IP");
    }
    st.emit(json!({"type":"job.state","jobId":job_id,"state":"queued"}));
    st.enqueue(&job_id);
    crate::scheduler::pump(&st);
    Ok(Json(json!({
        "jobId": job_id,
        "saveName": save_name,
        "threads": job_threads,
        "queued": st.queue_len()
    })))
}

fn unique_http_name(dir: &FsPath, desired: &str) -> String {
    let first = dir.join(desired);
    if !first.exists() && !PathBuf::from(format!("{}.aria2", first.display())).exists() {
        return desired.to_string();
    }
    let path = FsPath::new(desired);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("download");
    let extension = path.extension().and_then(|s| s.to_str());
    for index in 1..10000 {
        let name = match extension {
            Some(ext) => format!("{stem} ({index}).{ext}"),
            None => format!("{stem} ({index})"),
        };
        let candidate = dir.join(&name);
        if !candidate.exists() && !PathBuf::from(format!("{}.aria2", candidate.display())).exists() {
            return name;
        }
    }
    format!("download-{}", Uuid::new_v4())
}

fn find_duplicate<F>(st: &AppState, predicate: F) -> Option<String>
where
    F: Fn(&EngineRequest) -> bool,
{
    st.jobs.lock().ok()?.values().find_map(|job| {
        let request = job.request.as_ref()?;
        if predicate(request) {
            Some(format!("{}（{}）", job.save_name, job.id))
        } else {
            None
        }
    })
}

pub async fn cancel(
    State(st): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let mut was_queued = false;
    let mut aria2_gid = None;
    {
        let mut jobs = st.jobs.lock().map_err(|_| ApiError::Internal("锁中毒".into()))?;
        let job = jobs
            .get_mut(&id)
            .ok_or_else(|| ApiError::NotFound(format!("任务 {id} 不存在")))?;
        if matches!(job.state.as_str(), "done" | "failed" | "canceled") {
            // 终态任务再点暂停是幂等操作，不能改状态也不能重发信号
            return Ok(Json(json!({ "ok": true })));
        }
        job.canceled = true;
        if job.state == "queued" {
            // 还没启动，出队即可，不用发信号
            was_queued = true;
            job.state = "canceled".to_string();
            job.finished_at = Some(now_ms());
            job.status_detail = Some("已取消".to_string());
        } else {
            if job.state != "canceling" {
                job.state = "canceling".to_string();
                if job.engine == EngineKind::Nm3u8dl {
                    if let Some(w) = job.writer.as_mut() {
                        // 向 PTY 写入 Ctrl-C：内核注册了 CancelKeyPress，会走优雅退出
                        let _ = w.write_all(&[3u8]);
                        let _ = w.flush();
                    }
                }
            }
            if job.engine == EngineKind::Aria2 {
                aria2_gid = job.engine_id.clone();
            }
        }
    }
    if let Some(gid) = aria2_gid {
        // 真正暂停由 runner 在下一轮循环确认并收尾；这里的 RPC 只是为了更快响应。
        // gid 可能刚好被磁力 followedBy 替换或任务已结束，失败不能阻塞取消。
        if let Err(error) = st.aria2.call("aria2.pause", json!([gid])).await {
            tracing::warn!("暂停 aria2 GID {gid} 失败（由运行器继续处理）: {error:#}");
        }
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
    match job.engine {
        EngineKind::Aria2 => {
            if let Some(gid) = job.engine_id.as_deref() {
                let _ = st.aria2.call("aria2.remove", json!([gid])).await;
                let _ = st
                    .aria2
                    .call("aria2.removeDownloadResult", json!([gid]))
                    .await;
            }
        }
        EngineKind::Nm3u8dl => {}
    }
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
    {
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
        match job.kind {
            JobKind::Stream => {
                if job.argv.is_empty() {
                    return Err(ApiError::Conflict("该任务没有留存命令行，无法继续".into()));
                }
                if st.kernel_bin().is_none() {
                    return Err(ApiError::BadRequest("未找到内核二进制".into()));
                }
            }
            JobKind::Http | JobKind::Magnet => {
                if job.request.is_none() {
                    return Err(ApiError::Conflict("该任务没有留存引擎请求，无法继续".into()));
                }
                if crate::aria2::resolve_binary(&st.cfg).is_none() {
                    return Err(ApiError::BadRequest(
                        "未找到 aria2c，无法继续 HTTP/BT 任务".into(),
                    ));
                }
            }
        }
        if let Some(fmt) = body.as_ref().and_then(|b| b.0.mux_format.as_deref()) {
            if job.kind != JobKind::Stream {
                return Err(ApiError::BadRequest("只有流媒体任务可以更换混流格式".into()));
            }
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
        job.upload_speed = 0.0;
        job.eta = None;
        job.peers = None;
        job.seeders = None;
        job.status_detail = None;
        job.last_sample = None;
        job.writer = None;
        job.raw_tail.clear();
        job.outputs.clear();
    }

    st.persist_job(&id);
    st.emit(json!({ "type": "job.state", "jobId": id, "state": "queued" }));
    match kind_for_log(&st, &id) {
        JobKind::Stream => st.push_log(&id, "INFO", "继续下载（复用已落盘分片）"),
        JobKind::Http => st.push_log(&id, "INFO", "继续下载（aria2 断点续传）"),
        JobKind::Magnet => st.push_log(&id, "INFO", "继续下载（aria2 复用已下载数据）"),
    }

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

fn kind_for_log(st: &AppState, id: &str) -> JobKind {
    st.jobs
        .lock()
        .ok()
        .and_then(|jobs| jobs.get(id).map(|job| job.kind))
        .unwrap_or(JobKind::Stream)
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
