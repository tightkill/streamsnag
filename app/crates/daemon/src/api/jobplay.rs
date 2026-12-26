//! 任务内「边下边播」：本地已完成分片优先，未完成分片回源（必要时 AES-128 解密）。
//!
//! 播放列表直接由任务工作目录的 meta_selected.json 生成完整时间轴，因此任意 seek
//! 都不受下载进度限制：已落盘的分片读 `tmp/<saveName>/<轨道序号>_*/`，还没落盘的
//! 分片按需从上游拉取并在 daemon 内解密，保证清单里始终是不带 KEY 的明文分片。

use crate::api::play::{self, escape_attr, fetch_resource, retry_tls};
use crate::decrypt;
use crate::error::{ApiError, ApiResult};
use crate::model::{PlaySegment, PlayTrack};
use crate::proxy::Choice;
use crate::state::{now_ms, AppState, JobPlaySession};
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

const PLAY_PREFIX: &str = "/api/jobs";
const MAX_SESSIONS: usize = 24;
const WAIT_LOCAL_TIMEOUT: Duration = Duration::from_secs(20);
const WAIT_META_TIMEOUT: Duration = Duration::from_millis(4000);

struct JobSnap {
    url: String,
    work_dir: PathBuf,
    argv: Vec<String>,
    is_live: bool,
    state: String,
    selected_urls: Vec<String>,
}

fn job_snapshot(st: &AppState, id: &str) -> ApiResult<JobSnap> {
    let jobs = st.jobs.lock().map_err(|_| ApiError::Internal("锁中毒".into()))?;
    let job = jobs
        .get(id)
        .ok_or_else(|| ApiError::NotFound(format!("任务 {id} 不存在")))?;
    Ok(JobSnap {
        url: job.url.clone(),
        work_dir: job.work_dir.clone(),
        argv: job.argv.clone(),
        is_live: job.is_live,
        state: job.state.clone(),
        selected_urls: job.selected_urls.clone(),
    })
}

fn headers_from_argv(argv: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < argv.len() {
        if argv[i] == "-H" && i + 1 < argv.len() {
            out.push(argv[i + 1].clone());
            i += 2;
            continue;
        }
        i += 1;
    }
    out
}

fn proxy_from_argv(argv: &[String]) -> Choice {
    let mut i = 0;
    while i < argv.len() {
        match argv[i].as_str() {
            "--custom-proxy" if i + 1 < argv.len() => {
                return Choice::Custom {
                    url: argv[i + 1].clone(),
                };
            }
            "--use-system-proxy"
                if i + 1 < argv.len() && argv[i + 1].eq_ignore_ascii_case("false") =>
            {
                return Choice::Direct;
            }
            _ => {}
        }
        i += 1;
    }
    Choice::System
}

fn read_filtered_tracks(meta_path: &FsPath, selected_urls: &[String]) -> Vec<PlayTrack> {
    let mut tracks = crate::kernel::meta::parse_play_tracks_file(meta_path).unwrap_or_default();
    if !selected_urls.is_empty() {
        tracks.retain(|t| selected_urls.iter().any(|u| u == &t.url));
    }
    tracks
}

fn selected_complete(tracks: &[PlayTrack], selected: &[String]) -> bool {
    !tracks.is_empty()
        && selected
            .iter()
            .all(|u| tracks.iter().any(|t| &t.url == u))
}

fn is_terminal_state(s: &str) -> bool {
    matches!(s, "done" | "failed" | "canceled" | "interrupted")
}

fn meta_mtime(path: &FsPath) -> Option<SystemTime> {
    std::fs::metadata(path).ok().and_then(|m| m.modified().ok())
}

pub async fn create(
    State(st): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let snap = job_snapshot(&st, &id)?;
    let headers = headers_from_argv(&snap.argv);
    let choice = proxy_from_argv(&snap.argv);
    let agent = Arc::new(crate::net::agent_for_choice_timeout(
        &snap.url,
        &choice,
        Duration::from_secs(120),
    ));

    let meta_path = snap.work_dir.join("meta_selected.json");
    let deadline = Instant::now() + WAIT_META_TIMEOUT;
    let tracks = loop {
        let tracks = read_filtered_tracks(&meta_path, &snap.selected_urls);
        if snap.selected_urls.is_empty()
            || selected_complete(&tracks, &snap.selected_urls)
            || is_terminal_state(&snap.state)
            || Instant::now() >= deadline
        {
            break tracks;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };

    if !snap.selected_urls.is_empty() && !selected_complete(&tracks, &snap.selected_urls) {
        return Err(ApiError::Conflict(
            "任务轨道信息尚未准备完成（任务可能仍在排队或刚刚启动），请稍后再试".into(),
        ));
    }
    if tracks.is_empty() {
        return Err(ApiError::BadRequest(
            "该任务没有可用的轨道信息，无法边下边播".into(),
        ));
    }

    let live = snap.is_live || tracks.iter().any(|t| t.is_live);
    let session = Arc::new(JobPlaySession {
        job_id: id.clone(),
        tracks: tracks.clone(),
        selected_urls: snap.selected_urls.clone(),
        headers,
        agent,
        work_dir: snap.work_dir.clone(),
        live,
        meta_mtime: meta_mtime(&meta_path),
        created_at: now_ms(),
    });
    {
        let mut map = st
            .job_plays
            .lock()
            .map_err(|_| ApiError::Internal("锁中毒".into()))?;
        if map.len() >= MAX_SESSIONS && !map.contains_key(&id) {
            let mut items: Vec<(String, u64)> = map
                .iter()
                .map(|(k, v)| (k.clone(), v.created_at))
                .collect();
            items.sort_by_key(|(_, at)| *at);
            for (k, _) in items.into_iter().take(map.len().saturating_sub(MAX_SESSIONS - 1)) {
                map.remove(&k);
            }
        }
        map.insert(id.clone(), session);
    }

    let track_views: Vec<serde_json::Value> = tracks
        .iter()
        .map(|t| {
            json!({
                "id": t.id,
                "kind": t.kind,
                "url": format!("{PLAY_PREFIX}/{id}/play/media/{}.m3u8", t.id),
            })
        })
        .collect();
    Ok(Json(json!({
        "jobId": id,
        "url": format!("{PLAY_PREFIX}/{id}/play/index.m3u8"),
        "tracks": track_views,
        "live": live,
    })))
}

fn current_session(st: &AppState, id: &str) -> ApiResult<Arc<JobPlaySession>> {
    st.job_plays
        .lock()
        .map_err(|_| ApiError::Internal("锁中毒".into()))?
        .get(id)
        .cloned()
        .ok_or_else(|| ApiError::NotFound("播放会话已过期，请重新打开边下边播".into()))
}

/// 取会话；如果内核刚把 meta_selected 改写成了真实选择结果，就重建轨道时间轴。
async fn session_for(st: &AppState, id: &str) -> ApiResult<Arc<JobPlaySession>> {
    let cur = current_session(st, id)?;
    let meta_path = cur.work_dir.join("meta_selected.json");
    let mtime = meta_mtime(&meta_path);
    if mtime.is_none() || mtime == cur.meta_mtime {
        return Ok(cur);
    }
    let selected = cur.selected_urls.clone();
    let mp = meta_path.clone();
    let new_tracks = tokio::task::spawn_blocking(move || read_filtered_tracks(&mp, &selected))
        .await
        .map_err(|e| ApiError::Internal(format!("刷新轨道信息失败: {e}")))?;
    if new_tracks.is_empty() {
        return Ok(cur);
    }
    if !cur.selected_urls.is_empty() && !selected_complete(&new_tracks, &cur.selected_urls) {
        return Ok(cur);
    }
    let live = cur.live || new_tracks.iter().any(|t| t.is_live);
    let next = Arc::new(JobPlaySession {
        job_id: cur.job_id.clone(),
        tracks: new_tracks,
        selected_urls: cur.selected_urls.clone(),
        headers: cur.headers.clone(),
        agent: cur.agent.clone(),
        work_dir: cur.work_dir.clone(),
        live,
        meta_mtime: mtime,
        created_at: cur.created_at,
    });
    if let Ok(mut map) = st.job_plays.lock() {
        if map.contains_key(id) {
            map.insert(id.to_string(), next.clone());
        }
    }
    Ok(next)
}

fn text_response(body: String) -> ApiResult<Response> {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(body))
        .map_err(|e| ApiError::Internal(e.to_string()))
}

fn binary_response(bytes: Vec<u8>, content_type: &str) -> ApiResult<Response> {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(bytes))
        .map_err(|e| ApiError::Internal(e.to_string()))
}

pub async fn index(State(st): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    let session = session_for(&st, &id).await?;
    text_response(build_master_playlist(&session.tracks))
}

pub async fn media(
    State(st): State<AppState>,
    Path((id, track_file)): Path<(String, String)>,
) -> ApiResult<Response> {
    let track_id = track_file
        .strip_suffix(".m3u8")
        .unwrap_or(&track_file)
        .to_string();
    let session = session_for(&st, &id).await?;
    let track = session
        .tracks
        .iter()
        .find(|t| t.id == track_id)
        .cloned()
        .ok_or_else(|| ApiError::NotFound("播放轨道不存在".into()))?;

    if session.live || track.kind == "subtitle" {
        let headers = session.headers.clone();
        let agent = session.agent.clone();
        let url = track.url.clone();
        let url_for_err = url.clone();
        let text = tokio::task::spawn_blocking(move || {
            retry_tls(|| crate::hls::fetch_text_with(&agent, &url, &headers))
        })
        .await
        .map_err(|e| ApiError::Internal(format!("拉取播放列表失败: {e}")))?
        .map_err(|e| ApiError::Upstream(format!("拉取播放列表失败（{url_for_err}）：{e}")))?;
        if !text.contains("#EXTM3U") {
            return Err(ApiError::Upstream(
                "该轨道不是 HLS 播放列表，暂不支持在线播放".into(),
            ));
        }
        let prefix = format!("{PLAY_PREFIX}/{id}/play");
        let body = play::rewrite_media_playlist_base(&text, &track.url, &prefix);
        return text_response(body);
    }

    text_response(build_static_media_playlist(&id, &track))
}

pub async fn segment(
    State(st): State<AppState>,
    Path((id, track_id, seg_key)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    let session = session_for(&st, &id).await?;
    let track = session
        .tracks
        .iter()
        .find(|t| t.id == track_id)
        .cloned()
        .ok_or_else(|| ApiError::NotFound("播放轨道不存在".into()))?;
    if session.live || track.kind == "subtitle" {
        return Err(ApiError::NotFound("该轨道不支持本地分片请求".into()));
    }

    let seg = if seg_key == "init" {
        track
            .init
            .clone()
            .ok_or_else(|| ApiError::NotFound("该轨道没有初始化分片".into()))?
    } else {
        let idx: i64 = seg_key
            .parse()
            .map_err(|_| ApiError::BadRequest("分片序号非法".into()))?;
        track
            .segments
            .iter()
            .find(|s| s.index == idx)
            .cloned()
            .ok_or_else(|| ApiError::NotFound("分片不存在".into()))?
    };

    // 1) 已落盘的本地分片（内核写完后重命名，内容已解密）
    if let Some((bytes, path)) = find_local_segment(&session.work_dir, track.index, seg.index).await
    {
        return binary_response(bytes, content_type_for_ext(&track.kind, &ext_of(&path)));
    }

    // 2) 未落盘：回源拉取（必要时用 meta 里的 Key/IV 解密）
    match fetch_upstream_segment(&session, &seg).await {
        Ok((bytes, ct)) => {
            let ct = ct
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let ct = ct
                .as_deref()
                .unwrap_or_else(|| default_content_type(&track.kind, &seg.url));
            return binary_response(bytes, ct);
        }
        Err(upstream_err) => {
            // 3) 回源失败且任务还在下载：等内核把这个分片写完再读本地
            if job_downloading(&st, &id) {
                let deadline = Instant::now() + WAIT_LOCAL_TIMEOUT;
                loop {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    if let Some((bytes, path)) =
                        find_local_segment(&session.work_dir, track.index, seg.index).await
                    {
                        return binary_response(bytes, content_type_for_ext(&track.kind, &ext_of(&path)));
                    }
                    if Instant::now() >= deadline || !job_downloading(&st, &id) {
                        break;
                    }
                }
            }
            return Err(ApiError::Upstream(format!(
                "分片 {} 尚未下载完成且回源失败：{upstream_err}",
                seg.index
            )));
        }
    }
}

fn job_downloading(st: &AppState, id: &str) -> bool {
    st.jobs
        .lock()
        .ok()
        .and_then(|jobs| {
            jobs.get(id)
                .map(|j| matches!(j.state.as_str(), "preparing" | "downloading"))
        })
        .unwrap_or(false)
}

#[derive(serde::Deserialize)]
pub struct ResourceQuery {
    pub u: String,
}

/// 直播与字幕轨道的上游资源代理（播放列表经 [`play::rewrite_media_playlist_base`] 改写后指向这里）。
pub async fn resource(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<ResourceQuery>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let session = current_session(&st, &id)?;
    let target = q.u.trim().to_string();
    if !(target.starts_with("http://") || target.starts_with("https://")) {
        return Err(ApiError::BadRequest("非法的资源地址".into()));
    }
    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let agent = session.agent.clone();
    let hs = session.headers.clone();
    let fetched = tokio::task::spawn_blocking(move || {
        retry_tls(|| fetch_resource(&agent, &target, &hs, range.as_deref()))
    })
    .await
    .map_err(|e| ApiError::Internal(format!("拉取资源失败: {e}")))?
    .map_err(|e| ApiError::Upstream(format!("拉取资源失败: {e}")))?;

    let status = StatusCode::from_u16(fetched.status).unwrap_or(StatusCode::OK);
    let mut builder = Response::builder()
        .status(status)
        .header(header::CACHE_CONTROL, "no-store");
    if let Some(ct) = fetched.content_type {
        builder = builder.header(header::CONTENT_TYPE, ct);
    } else {
        builder = builder.header(header::CONTENT_TYPE, "application/octet-stream");
    }
    if let Some(cr) = fetched.content_range {
        builder = builder.header(header::CONTENT_RANGE, cr);
    }
    if let Some(ar) = fetched.accept_ranges {
        builder = builder.header(header::ACCEPT_RANGES, ar);
    }
    builder
        .body(Body::from(fetched.body))
        .map_err(|e| ApiError::Internal(e.to_string()))
        .map(|r| r.into_response())
}

fn build_master_playlist(tracks: &[PlayTrack]) -> String {
    let mut lines: Vec<String> = vec![
        "#EXTM3U".to_string(),
        "#EXT-X-VERSION:7".to_string(),
        "#EXT-X-INDEPENDENT-SEGMENTS".to_string(),
    ];
    let videos: Vec<&PlayTrack> = tracks.iter().filter(|t| t.kind == "video").collect();
    let audios: Vec<&PlayTrack> = tracks.iter().filter(|t| t.kind == "audio").collect();
    let subs: Vec<&PlayTrack> = tracks.iter().filter(|t| t.kind == "subtitle").collect();

    if let Some(video) = videos.first() {
        for (i, a) in audios.iter().enumerate() {
            let name = a
                .name
                .clone()
                .or_else(|| a.language.clone())
                .unwrap_or_else(|| format!("Audio {}", i + 1));
            let mut attrs = format!(
                "TYPE=AUDIO,GROUP-ID=\"aud\",NAME=\"{}\",DEFAULT={},AUTOSELECT=YES",
                escape_attr(&name),
                if i == 0 { "YES" } else { "NO" }
            );
            if let Some(lang) = &a.language {
                attrs.push_str(&format!(",LANGUAGE=\"{}\"", escape_attr(lang)));
            }
            if let Some(ch) = &a.channels {
                attrs.push_str(&format!(",CHANNELS=\"{}\"", escape_attr(ch)));
            }
            attrs.push_str(&format!(",URI=\"media/{}.m3u8\"", a.id));
            lines.push(format!("#EXT-X-MEDIA:{attrs}"));
        }
        for (i, s) in subs.iter().enumerate() {
            let name = s
                .name
                .clone()
                .or_else(|| s.language.clone())
                .unwrap_or_else(|| format!("Subtitle {}", i + 1));
            let mut attrs = format!(
                "TYPE=SUBTITLES,GROUP-ID=\"sub\",NAME=\"{}\",DEFAULT=NO,FORCED=NO,AUTOSELECT=YES",
                escape_attr(&name)
            );
            if let Some(lang) = &s.language {
                attrs.push_str(&format!(",LANGUAGE=\"{}\"", escape_attr(lang)));
            }
            attrs.push_str(&format!(",URI=\"media/{}.m3u8\"", s.id));
            lines.push(format!("#EXT-X-MEDIA:{attrs}"));
        }
        let mut attrs = format!("BANDWIDTH={}", video.bandwidth.unwrap_or(1_000_000).max(1));
        if let Some(res) = &video.resolution {
            attrs.push_str(&format!(",RESOLUTION={}", escape_attr(res)));
        }
        if let Some(codecs) = &video.codecs {
            attrs.push_str(&format!(",CODECS=\"{}\"", escape_attr(codecs)));
        }
        if !audios.is_empty() {
            attrs.push_str(",AUDIO=\"aud\"");
        }
        if !subs.is_empty() {
            attrs.push_str(",SUBTITLES=\"sub\"");
        }
        lines.push(format!("#EXT-X-STREAM-INF:{attrs}"));
        lines.push(format!("media/{}.m3u8", video.id));
    } else if let Some(a) = audios.first() {
        lines.push(format!(
            "#EXT-X-STREAM-INF:BANDWIDTH={}",
            a.bandwidth.unwrap_or(128_000).max(1)
        ));
        lines.push(format!("media/{}.m3u8", a.id));
    }

    let mut out = lines.join("\n");
    out.push('\n');
    out
}

fn build_static_media_playlist(job_id: &str, track: &PlayTrack) -> String {
    let mut out = String::new();
    out.push_str("#EXTM3U\n");
    out.push_str(if track.init.is_some() {
        "#EXT-X-VERSION:7\n"
    } else {
        "#EXT-X-VERSION:3\n"
    });
    let max_dur = track
        .segments
        .iter()
        .map(|s| s.duration)
        .fold(0.0_f64, f64::max);
    let target = track
        .target_duration
        .map(|v| v.ceil() as u64)
        .unwrap_or(0)
        .max(max_dur.ceil() as u64)
        .max(1);
    out.push_str(&format!("#EXT-X-TARGETDURATION:{target}\n"));
    out.push_str("#EXT-X-MEDIA-SEQUENCE:0\n");
    out.push_str("#EXT-X-PLAYLIST-TYPE:VOD\n");
    out.push_str("#EXT-X-INDEPENDENT-SEGMENTS\n");
    if track.init.is_some() {
        out.push_str(&format!(
            "#EXT-X-MAP:URI=\"{PLAY_PREFIX}/{job_id}/play/seg/{}/init\"\n",
            track.id
        ));
    }
    for seg in &track.segments {
        out.push_str(&format!("#EXTINF:{:.3},\n", seg.duration.max(0.0)));
        out.push_str(&format!(
            "{PLAY_PREFIX}/{job_id}/play/seg/{}/{}\n",
            track.id, seg.index
        ));
    }
    out.push_str("#EXT-X-ENDLIST\n");
    out
}

async fn find_local_segment(
    work_dir: &FsPath,
    stream_index: usize,
    seg_index: i64,
) -> Option<(Vec<u8>, PathBuf)> {
    let work_dir = work_dir.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let dir = find_track_dir(&work_dir, stream_index)?;
        let file = find_local_file(&dir, seg_index)?;
        let bytes = std::fs::read(&file).ok()?;
        Some((bytes, file))
    })
    .await
    .ok()
    .flatten()
}

fn find_track_dir(work_dir: &FsPath, stream_index: usize) -> Option<PathBuf> {
    let prefix = format!("{stream_index}_");
    let exact = stream_index.to_string();
    let mut fallback: Option<PathBuf> = None;
    for entry in std::fs::read_dir(work_dir).ok()?.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with(&prefix) {
            return Some(path);
        }
        if fallback.is_none() && name == exact {
            fallback = Some(path);
        }
    }
    fallback
}

/// 在轨道目录里找已完成的分片：`<index>.<ext>`（补零位数不固定），`.tmp` 视为未完成。
/// init 段（index < 0）对应 `_init.*`。
fn find_local_file(dir: &FsPath, seg_index: i64) -> Option<PathBuf> {
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.ends_with(".tmp") {
            continue;
        }
        if seg_index < 0 {
            if name.starts_with("_init.") {
                return Some(path);
            }
            continue;
        }
        let digits_end = name
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(name.len());
        if digits_end == 0 {
            continue;
        }
        if let Ok(n) = name[..digits_end].parse::<i64>() {
            if n == seg_index && name[digits_end..].starts_with('.') {
                return Some(path);
            }
        }
    }
    None
}

async fn fetch_upstream_segment(
    session: &JobPlaySession,
    seg: &PlaySegment,
) -> Result<(Vec<u8>, Option<String>), String> {
    if !(seg.url.starts_with("http://") || seg.url.starts_with("https://")) {
        return Err("分片地址不是网络地址".into());
    }
    let agent = session.agent.clone();
    let headers = session.headers.clone();
    let url = seg.url.clone();
    let range = match (seg.start_range, seg.stop_range) {
        (Some(a), Some(b)) if b >= a => Some(format!("bytes={a}-{b}")),
        _ => None,
    };
    let fetched = tokio::task::spawn_blocking(move || {
        retry_tls(|| fetch_resource(&agent, &url, &headers, range.as_deref()))
    })
    .await
    .map_err(|e| format!("回源任务失败: {e}"))??;
    if fetched.status >= 400 {
        return Err(format!("上游返回 HTTP {}", fetched.status));
    }
    let mut body = fetched.body;
    if let Some(method) = &seg.encryption {
        if method.eq_ignore_ascii_case("AES_128") || method.eq_ignore_ascii_case("AES-128") {
            let key = seg
                .key_b64
                .as_deref()
                .ok_or_else(|| "缺少 AES-128 密钥，无法回源解密".to_string())?;
            body = decrypt::decrypt_aes128_cbc(&body, key, seg.iv_b64.as_deref(), seg.index)?;
        } else {
            return Err(format!(
                "加密方式 {method} 暂不支持回源解密，等待本地分片完成"
            ));
        }
    }
    Ok((body, fetched.content_type))
}

fn ext_of(path: &FsPath) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn content_type_for_ext(kind: &str, ext: &str) -> &'static str {
    match ext {
        "ts" => "video/mp2t",
        "m4s" | "mp4" => {
            if kind == "audio" {
                "audio/mp4"
            } else {
                "video/mp4"
            }
        }
        "vtt" => "text/vtt",
        "aac" => "audio/aac",
        "mp3" => "audio/mpeg",
        _ => "application/octet-stream",
    }
}

fn default_content_type(kind: &str, url: &str) -> &'static str {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    content_type_for_ext(kind, &ext)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str, kind: &str) -> PlayTrack {
        PlayTrack {
            index: 0,
            id: id.into(),
            kind: kind.into(),
            resolution: Some("1920x1080".into()),
            bandwidth: Some(5_000_000),
            codecs: Some("avc1.640028".into()),
            language: None,
            name: None,
            channels: None,
            url: "https://x.test/v.m3u8".into(),
            is_live: false,
            target_duration: Some(6.0),
            init: None,
            segments: vec![
                PlaySegment {
                    index: 0,
                    duration: 4.0,
                    url: "https://x.test/0.ts".into(),
                    start_range: None,
                    stop_range: None,
                    encryption: None,
                    key_b64: None,
                    iv_b64: None,
                },
                PlaySegment {
                    index: 1,
                    duration: 4.5,
                    url: "https://x.test/1.ts".into(),
                    start_range: None,
                    stop_range: None,
                    encryption: None,
                    key_b64: None,
                    iv_b64: None,
                },
            ],
        }
    }

    #[test]
    fn static_playlist_lists_all_segments() {
        let t = track("v0", "video");
        let out = build_static_media_playlist("job1", &t);
        assert!(out.contains("#EXT-X-TARGETDURATION:6"));
        assert!(out.contains("#EXTINF:4.000,"));
        assert!(out.contains("/api/jobs/job1/play/seg/v0/0"));
        assert!(out.contains("/api/jobs/job1/play/seg/v0/1"));
        assert!(out.contains("#EXT-X-ENDLIST"));
        assert!(!out.contains("#EXT-X-MAP"));
    }

    #[test]
    fn static_playlist_includes_map_for_fmp4() {
        let mut t = track("v0", "video");
        t.init = Some(PlaySegment {
            index: -1,
            duration: 0.0,
            url: "https://x.test/init.mp4".into(),
            start_range: Some(0),
            stop_range: Some(720),
            encryption: None,
            key_b64: None,
            iv_b64: None,
        });
        let out = build_static_media_playlist("job1", &t);
        assert!(out.contains("#EXT-X-VERSION:7"));
        assert!(out.contains("#EXT-X-MAP:URI=\"/api/jobs/job1/play/seg/v0/init\""));
    }

    #[test]
    fn master_playlist_has_audio_and_sub_groups() {
        let mut audio = track("a0", "audio");
        audio.language = Some("en".into());
        audio.bandwidth = Some(128_000);
        let mut sub = track("s0", "subtitle");
        sub.language = Some("zh".into());
        let out = build_master_playlist(&[track("v0", "video"), audio, sub]);
        assert!(out.contains("TYPE=AUDIO"));
        assert!(out.contains("URI=\"media/a0.m3u8\""));
        assert!(out.contains("TYPE=SUBTITLES"));
        assert!(out.contains("URI=\"media/s0.m3u8\""));
        assert!(out.contains("AUDIO=\"aud\""));
        assert!(out.contains("SUBTITLES=\"sub\""));
        assert!(out.contains("media/v0.m3u8"));
    }

    #[test]
    fn local_lookup_skips_tmp_and_handles_padding() {
        let dir = std::env::temp_dir().join(format!("nm3-jobplay-{}", uuid::Uuid::new_v4()));
        let track_dir = dir.join("0__avc1_123");
        std::fs::create_dir_all(&track_dir).unwrap();
        std::fs::write(track_dir.join("0007.ts.tmp"), b"partial").unwrap();
        assert!(find_local_file(&track_dir, 7).is_none());
        std::fs::write(track_dir.join("0007.ts"), b"ready").unwrap();
        assert_eq!(
            find_local_file(&track_dir, 7).unwrap().file_name().unwrap(),
            "0007.ts"
        );
        std::fs::write(track_dir.join("_init.mp4"), b"init").unwrap();
        assert_eq!(
            find_local_file(&track_dir, -1)
                .unwrap()
                .file_name()
                .unwrap(),
            "_init.mp4"
        );
        assert_eq!(find_track_dir(&dir, 0).unwrap(), track_dir);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_headers_and_proxy_from_argv() {
        let argv: Vec<String> = [
            "u",
            "-H",
            "Referer: https://a.test/",
            "-H",
            "User-Agent: UA",
            "--custom-proxy",
            "http://127.0.0.1:7890",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(headers_from_argv(&argv).len(), 2);
        assert_eq!(
            proxy_from_argv(&argv),
            Choice::Custom {
                url: "http://127.0.0.1:7890".into()
            }
        );
        assert_eq!(
            proxy_from_argv(&["u".into(), "--use-system-proxy".into(), "false".into()]),
            Choice::Direct
        );
        assert_eq!(proxy_from_argv(&["u".into()]), Choice::System);
    }
}
