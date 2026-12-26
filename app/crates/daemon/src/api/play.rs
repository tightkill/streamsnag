//! 在线播放：把选中轨道合成一个本地 HLS 入口，并代理播放列表/分片请求。
//!
//! 由 daemon 代发上游请求，播放器不直接接触源站：Cookie / Referer / UA 与代理出口
//! 全部沿用解析阶段会话，播放列表里的分片、密钥、init map 地址改写到本机代理。

use crate::error::{ApiError, ApiResult};
use crate::model::{PlayReq, StreamDto};
use crate::proxy;
use crate::state::{now_ms, AppState, PlaySession};
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;
use std::io::Read;
use std::time::Duration;
use uuid::Uuid;

fn is_http(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

fn is_dash(url: &str) -> bool {
    let path = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url)
        .to_ascii_lowercase();
    path.ends_with(".mpd")
}

pub async fn create(
    State(st): State<AppState>,
    Json(req): Json<PlayReq>,
) -> ApiResult<Json<serde_json::Value>> {
    let probe = {
        let probes = st.probes.lock().map_err(|_| ApiError::Internal("锁中毒".into()))?;
        probes
            .get(&req.probe_id)
            .cloned()
            .ok_or_else(|| ApiError::NotFound("解析结果已过期，请重新解析".into()))?
    };
    let pick = |ids: &[String]| -> Vec<StreamDto> {
        probe
            .streams
            .iter()
            .filter(|s| ids.iter().any(|id| id == &s.id))
            .cloned()
            .collect()
    };
    let video = pick(&req.video).into_iter().next();
    let audio = pick(&req.audio);
    let mut subtitle = pick(&req.subtitle);
    let subtitle_count = subtitle.len();
    subtitle.retain(|s| is_http(&s.url) && !is_dash(&s.url));

    if video.is_none() && audio.is_empty() {
        return Err(ApiError::BadRequest("至少选择一条视频或音频轨道".into()));
    }
    for s in video.iter().chain(audio.iter()) {
        if !is_http(&s.url) {
            return Err(ApiError::BadRequest(
                "仅支持网络 HLS 流在线播放，本地播放列表请直接下载".into(),
            ));
        }
        if is_dash(&s.url) {
            return Err(ApiError::BadRequest(
                "DASH (.mpd) 暂不支持在线播放，请直接下载后观看".into(),
            ));
        }
    }
    if video.is_none() && audio.iter().all(|s| is_dash(&s.url)) {
        return Err(ApiError::BadRequest("当前轨道不支持在线播放".into()));
    }
    let _ = subtitle_count;

    let settings = st.settings.lock().map(|s| s.clone()).unwrap_or_default();
    let resolved = proxy::resolve(&probe.url, &settings);
    let choice = proxy::apply_override(&resolved, req.proxy.as_deref())
        .map_err(ApiError::BadRequest)?;

    let play_id = Uuid::new_v4().to_string();
    let url = format!("/api/play/{play_id}/index.m3u8");
    let mut tracks: Vec<serde_json::Value> = Vec::new();
    if let Some(v) = &video {
        tracks.push(json!({
            "id": v.id,
            "kind": "video",
            "url": format!("/api/play/{play_id}/media/{}.m3u8", v.id),
        }));
    }
    for a in &audio {
        tracks.push(json!({
            "id": a.id,
            "kind": "audio",
            "url": format!("/api/play/{play_id}/media/{}.m3u8", a.id),
        }));
    }
    for s in &subtitle {
        tracks.push(json!({
            "id": s.id,
            "kind": "subtitle",
            "url": format!("/api/play/{play_id}/media/{}.m3u8", s.id),
        }));
    }
    let agent = std::sync::Arc::new(crate::net::agent_for_choice_timeout(
        &probe.url,
        &choice,
        Duration::from_secs(120),
    ));
    let session = PlaySession {
        video,
        audio,
        subtitle,
        headers: probe.headers,
        agent,
        created_at: now_ms(),
    };
    {
        let mut plays = st.plays.lock().map_err(|_| ApiError::Internal("锁中毒".into()))?;
        if plays.len() >= 24 {
            let mut items: Vec<(String, u64)> =
                plays.iter().map(|(k, v)| (k.clone(), v.created_at)).collect();
            items.sort_by_key(|(_, at)| *at);
            for (k, _) in items.into_iter().take(plays.len().saturating_sub(23)) {
                plays.remove(&k);
            }
        }
        plays.insert(play_id.clone(), session);
    }

    Ok(Json(json!({
        "playId": play_id,
        "url": url,
        "tracks": tracks,
    })))
}

fn get_session(st: &AppState, id: &str) -> ApiResult<PlaySession> {
    let plays = st.plays.lock().map_err(|_| ApiError::Internal("锁中毒".into()))?;
    plays
        .get(id)
        .cloned()
        .ok_or_else(|| ApiError::NotFound("播放会话已过期，请重新解析后再播放".into()))
}

fn find_stream<'a>(session: &'a PlaySession, id: &str) -> Option<&'a StreamDto> {
    session
        .video
        .iter()
        .chain(session.audio.iter())
        .chain(session.subtitle.iter())
        .find(|s| s.id == id)
}

pub(crate) fn escape_attr(s: &str) -> String {
    s.replace('"', "'").replace(['\r', '\n'], " ")
}

/// 生成给播放器的合成主清单：视频变体 + 选中的音频/字幕组。
pub fn build_master_playlist(session: &PlaySession) -> String {
    let mut lines: Vec<String> = vec![
        "#EXTM3U".to_string(),
        "#EXT-X-VERSION:7".to_string(),
        "#EXT-X-INDEPENDENT-SEGMENTS".to_string(),
    ];
    if let Some(video) = &session.video {
        for (i, a) in session.audio.iter().enumerate() {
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
        for (i, s) in session.subtitle.iter().enumerate() {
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
        let mut attrs = format!(
            "BANDWIDTH={}",
            video.bandwidth.unwrap_or(1_000_000).max(1)
        );
        if let Some(res) = &video.resolution {
            attrs.push_str(&format!(",RESOLUTION={}", escape_attr(res)));
        }
        if let Some(codecs) = &video.codecs {
            attrs.push_str(&format!(",CODECS=\"{}\"", escape_attr(codecs)));
        }
        if !session.audio.is_empty() {
            attrs.push_str(",AUDIO=\"aud\"");
        }
        if !session.subtitle.is_empty() {
            attrs.push_str(",SUBTITLES=\"sub\"");
        }
        lines.push(format!("#EXT-X-STREAM-INF:{attrs}"));
        lines.push(format!("media/{}.m3u8", video.id));
    } else if let Some(a) = session.audio.first() {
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

/// 百分号编码（URL 查询参数值）。
pub fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        let keep = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn proxy_resource_url(prefix: &str, abs: &str) -> String {
    format!("{prefix}/resource?u={}", url_encode(abs))
}

fn rewrite_uri_attr(line: &str, base_url: &str, prefix: &str) -> String {
    let Some(idx) = line.find("URI=\"") else {
        return line.to_string();
    };
    let start = idx + 5;
    let rest = &line[start..];
    let Some(end) = rest.find('"') else {
        return line.to_string();
    };
    let uri = &rest[..end];
    let abs = crate::hls::resolve_url(base_url, uri);
    format!(
        "{}{}{}",
        &line[..start],
        proxy_resource_url(prefix, &abs),
        &rest[end..]
    )
}

/// 重写媒体播放列表：分片 URI、KEY URI、MAP URI 全部指向本地代理。
pub fn rewrite_media_playlist(text: &str, base_url: &str, play_id: &str) -> String {
    let prefix = format!("/api/play/{play_id}");
    rewrite_media_playlist_base(text, base_url, &prefix)
}

/// 同 [`rewrite_media_playlist`]，但代理前缀可指定（在线播放 / 任务边下边播共用）。
pub(crate) fn rewrite_media_playlist_base(text: &str, base_url: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    for raw in text.lines() {
        let line = raw.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() {
            out.push('\n');
            continue;
        }
        if trimmed.starts_with('#') {
            if trimmed.contains("URI=\"") {
                out.push_str(&rewrite_uri_attr(trimmed, base_url, prefix));
            } else {
                out.push_str(line);
            }
            out.push('\n');
        } else {
            let abs = crate::hls::resolve_url(base_url, trimmed);
            out.push_str(&proxy_resource_url(prefix, &abs));
            out.push('\n');
        }
    }
    out
}

pub async fn index(
    State(st): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let session = get_session(&st, &id)?;
    let body = build_master_playlist(&session);
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(body))
        .map_err(|e| ApiError::Internal(e.to_string()))
}

pub async fn media(
    State(st): State<AppState>,
    Path((id, stream_seg)): Path<(String, String)>,
) -> ApiResult<Response> {
    let stream_id = stream_seg
        .strip_suffix(".m3u8")
        .unwrap_or(&stream_seg)
        .to_string();
    let session = get_session(&st, &id)?;
    let stream = find_stream(&session, &stream_id)
        .cloned()
        .ok_or_else(|| ApiError::NotFound("播放轨道不存在".into()))?;
    let headers = session.headers.clone();
    let agent = session.agent.clone();
    let orig_url = stream.url.clone();
    let fetch_url = orig_url.clone();
    let text = tokio::task::spawn_blocking(move || {
        retry_tls(|| crate::hls::fetch_text_with(&agent, &fetch_url, &headers))
    })
    .await
    .map_err(|e| ApiError::Internal(format!("拉取播放列表失败: {e}")))?
    .map_err(|e| {
        ApiError::Upstream(format!("拉取播放列表失败（{orig_url}）：{e}"))
    })?;
    if !text.contains("#EXTM3U") {
        return Err(ApiError::Upstream("该轨道不是 HLS 播放列表，暂不支持在线播放".into()));
    }
    let body = rewrite_media_playlist(&text, &orig_url, &id);
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(body))
        .map_err(|e| ApiError::Internal(e.to_string()))
}

#[derive(serde::Deserialize)]
pub struct ResourceQuery {
    pub u: String,
}

pub(crate) struct Fetched {
    pub status: u16,
    pub content_type: Option<String>,
    pub content_range: Option<String>,
    pub accept_ranges: Option<String>,
    pub body: Vec<u8>,
}

pub(crate) fn retry_tls<T>(f: impl Fn() -> Result<T, String>) -> Result<T, String> {
    let mut last = String::new();
    for _ in 0..3 {
        match f() {
            Ok(v) => return Ok(v),
            Err(e) => {
                let lower = e.to_ascii_lowercase();
                let retryable = lower.contains("tls")
                    || lower.contains("connection failed")
                    || lower.contains("timed out")
                    || lower.contains("timeout")
                    || lower.contains("unexpected end of file")
                    || lower.contains("reset");
                if !retryable {
                    return Err(e);
                }
                last = e;
                std::thread::sleep(Duration::from_millis(150));
            }
        }
    }
    Err(last)
}

pub(crate) fn fetch_resource(
    agent: &ureq::Agent,
    url: &str,
    headers: &[String],
    range: Option<&str>,
) -> Result<Fetched, String> {
    let req = crate::hls::apply_headers(agent.get(url), headers);
    let req = match range {
        Some(r) => req.set("Range", r),
        None => req,
    };
    let resp = req.call().map_err(crate::hls::ureq_error)?;
    let status = resp.status();
    let content_type = resp.header("Content-Type").map(str::to_string);
    let content_range = resp.header("Content-Range").map(str::to_string);
    let accept_ranges = resp.header("Accept-Ranges").map(str::to_string);
    let mut body = Vec::new();
    resp.into_reader()
        .read_to_end(&mut body)
        .map_err(|e| e.to_string())?;
    Ok(Fetched {
        status,
        content_type,
        content_range,
        accept_ranges,
        body,
    })
}

pub async fn resource(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<ResourceQuery>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let session = get_session(&st, &id)?;
    let target = q.u.trim().to_string();
    if !is_http(&target) {
        return Err(ApiError::BadRequest("非法的资源地址".into()));
    }
    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let session_headers = session.headers.clone();
    let agent = session.agent.clone();
    let fetched = tokio::task::spawn_blocking(move || {
        retry_tls(|| fetch_resource(&agent, &target, &session_headers, range.as_deref()))
    })
    .await
    .map_err(|e| ApiError::Internal(format!("拉取分片失败: {e}")))?
    .map_err(|e| ApiError::Upstream(format!("拉取分片失败: {e}")))?;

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

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(id: &str, url: &str) -> StreamDto {
        StreamDto {
            id: id.into(),
            media_type: "video".into(),
            group_id: None,
            resolution: Some("1920x1080".into()),
            bandwidth: Some(5_000_000),
            codecs: Some("avc1.640028".into()),
            frame_rate: Some(30.0),
            language: None,
            name: None,
            channels: None,
            role: None,
            url: url.into(),
            segments_count: None,
            total_duration: None,
            is_live: None,
            encrypted: None,
            selector: String::new(),
        }
    }

    #[test]
    fn rewrites_segments_and_key_uris() {
        let text = "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"key.bin\"\n#EXTINF:4,\nseg0.ts\n#EXT-X-ENDLIST\n";
        let out = rewrite_media_playlist(text, "https://cdn.test/v/a/index.m3u8?t=1", "p1");
        assert!(out.contains("URI=\"/api/play/p1/resource?u=https%3A%2F%2Fcdn.test%2Fv%2Fa%2Fkey.bin\""));
        assert!(out.contains("/api/play/p1/resource?u=https%3A%2F%2Fcdn.test%2Fv%2Fa%2Fseg0.ts"));
        assert!(out.contains("#EXTINF:4,"));
        assert!(out.contains("#EXT-X-ENDLIST"));
    }

    #[test]
    fn master_includes_audio_and_subtitle_groups() {
        let mut sb = stream("bw5000", "https://cdn.test/v.m3u8");
        sb.media_type = "video".into();
        let session = PlaySession {
            video: Some(sb),
            audio: vec![StreamDto {
                media_type: "audio".into(),
                language: Some("zh".into()),
                name: Some("中文".into()),
                ..stream("aud", "https://cdn.test/a.m3u8")
            }],
            subtitle: vec![StreamDto {
                media_type: "subtitle".into(),
                language: Some("en".into()),
                name: Some("English".into()),
                ..stream("sub1", "https://cdn.test/s.m3u8")
            }],
            headers: vec![],
            agent: std::sync::Arc::new(ureq::AgentBuilder::new().build()),
            created_at: 0,
        };
        let out = build_master_playlist(&session);
        assert!(out.contains("#EXT-X-MEDIA:TYPE=AUDIO"));
        assert!(out.contains("URI=\"media/aud.m3u8\""));
        assert!(out.contains("TYPE=SUBTITLES"));
        assert!(out.contains("URI=\"media/sub1.m3u8\""));
        assert!(out.contains("AUDIO=\"aud\""));
        assert!(out.contains("SUBTITLES=\"sub\""));
        assert!(out.contains("media/bw5000.m3u8"));
    }

    #[test]
    fn url_encode_encodes_query_chars() {
        assert_eq!(
            url_encode("https://a.test/x?y=1&z=2"),
            "https%3A%2F%2Fa.test%2Fx%3Fy%3D1%26z%3D2"
        );
    }
}
