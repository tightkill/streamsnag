//! 轻量 HLS 播放列表抓取/解析：解析阶段为未被内核选中的变体补齐分片信息。

use crate::kernel::meta::MediaInfo;
use crate::model::SegmentDto;
use crate::proxy::Choice;

/// 用解析阶段的代理与请求头抓取文本内容（播放列表等）。
pub fn fetch_text(url: &str, headers: &[String], proxy: &Choice) -> Result<String, String> {
    let agent = crate::net::agent_for_choice(url, proxy);
    fetch_text_with(&agent, url, headers)
}

/// 把 ureq 的错误整理成可读原因：HTTP 状态码单独标出，避免只看到裸 404/502。
pub fn ureq_error(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(code, _) => format!("上游返回 HTTP {code}"),
        other => other.to_string(),
    }
}

/// 复用已有 agent 抓取文本（在线播放会话共用连接池）。
pub fn fetch_text_with(
    agent: &ureq::Agent,
    url: &str,
    headers: &[String],
) -> Result<String, String> {
    let req = apply_headers(agent.get(url), headers);
    let resp = req.call().map_err(ureq_error)?;
    if !(200..300).contains(&resp.status()) {
        return Err(format!("上游返回 HTTP {}", resp.status()));
    }
    resp.into_string().map_err(|e| e.to_string())
}

pub(crate) fn apply_headers(mut req: ureq::Request, headers: &[String]) -> ureq::Request {
    for raw in headers {
        let Some((name, value)) = raw.split_once(':') else {
            continue;
        };
        let name = name.trim();
        let value = value.trim();
        if name.is_empty() || value.is_empty() || name.starts_with(':') {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "host" | "content-length" | "connection" | "accept-encoding"
        ) {
            continue;
        }
        req = req.set(name, value);
    }
    req
}

/// 抓取一个媒体播放列表并解析分片。失败返回可读原因，由调用方静默降级。
pub fn fetch_media_playlist(
    url: &str,
    headers: &[String],
    proxy: &Choice,
) -> Result<MediaInfo, String> {
    let text = fetch_text(url, headers, proxy)?;
    parse_media_playlist(&text, url).ok_or_else(|| "不是媒体播放列表".to_string())
}

/// 解析 HLS 媒体播放列表（流级别）。主清单或没有分片时返回 None。
pub fn parse_media_playlist(text: &str, base_url: &str) -> Option<MediaInfo> {
    let mut segments: Vec<SegmentDto> = Vec::new();
    let mut pending_duration: Option<f64> = None;
    let mut pending_bytes: Option<u64> = None;
    let mut pending_range: Option<String> = None;
    let mut encryption: Option<String> = None;
    let mut endlist = false;
    let mut vod = false;
    let mut is_master = false;
    let mut index = 0u64;

    for raw in text.lines() {
        let line = raw.trim().trim_end_matches('\r').trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("#EXT-X-STREAM-INF") {
            is_master = true;
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXTINF:") {
            let dur = rest.split(',').next().unwrap_or("").trim();
            pending_duration = dur.parse::<f64>().ok();
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            let value = rest.trim().trim_matches('"');
            pending_range = Some(value.to_string());
            pending_bytes = value
                .split('@')
                .next()
                .and_then(|v| v.trim().parse::<u64>().ok());
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-KEY:") {
            if let Some(method) = attr_value(rest, "METHOD") {
                if method.eq_ignore_ascii_case("NONE") {
                    encryption = None;
                } else {
                    encryption = Some(method);
                }
            }
            continue;
        }
        if line.starts_with("#EXT-X-ENDLIST") {
            endlist = true;
            continue;
        }
        if line.starts_with("#EXT-X-PLAYLIST-TYPE:") && line.to_ascii_uppercase().contains("VOD") {
            vod = true;
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        let Some(duration) = pending_duration.take() else {
            // 没有 EXTINF 的裸 URI 不是标准媒体分片，忽略
            pending_bytes = None;
            pending_range = None;
            continue;
        };
        let encrypted = encryption.is_some();
        segments.push(SegmentDto {
            index,
            duration: Some(duration),
            bytes: pending_bytes.take(),
            url: resolve_url(base_url, line),
            encrypted,
            encryption: encryption.clone(),
            byte_range: pending_range.take(),
        });
        index += 1;
    }

    if is_master || segments.is_empty() {
        return None;
    }
    let total: f64 = segments.iter().filter_map(|s| s.duration).sum();
    Some(MediaInfo {
        segments,
        total_duration: if total > 0.0 { Some(total) } else { None },
        is_live: Some(!(endlist || vod)),
    })
}

fn attr_value(line: &str, key: &str) -> Option<String> {
    for part in line.split(',') {
        let Some((k, v)) = part.split_once('=') else {
            continue;
        };
        if k.trim().eq_ignore_ascii_case(key) {
            return Some(v.trim().trim_matches('"').to_string());
        }
    }
    None
}

/// 解析相对路径（含 ../、./、/ 开头、// 协议相对）。
pub fn resolve_url(base: &str, rel: &str) -> String {
    let rel = rel.trim();
    if rel.starts_with("http://") || rel.starts_with("https://") {
        return rel.to_string();
    }
    let Some((scheme, rest)) = base.split_once("://") else {
        return rel.to_string();
    };
    if let Some(stripped) = rel.strip_prefix("//") {
        return format!("{scheme}://{stripped}");
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if rel.starts_with('/') {
        return format!("{scheme}://{authority}{rel}");
    }
    let path_part = rest[authority.len()..]
        .split(['?', '#'])
        .next()
        .unwrap_or("");
    let base_dir = match path_part.rfind('/') {
        Some(pos) => &path_part[..=pos],
        None => "/",
    };
    let joined = format!("{base_dir}{rel}");
    let mut stack: Vec<&str> = Vec::new();
    let trailing_slash = joined.ends_with('/');
    for seg in joined.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            other => stack.push(other),
        }
    }
    let mut path = format!("/{}", stack.join("/"));
    if trailing_slash && !path.ends_with('/') {
        path.push('/');
    }
    format!("{scheme}://{authority}{path}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_media_playlist_and_resolves_urls() {
        let text = "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:4\n#EXT-X-KEY:METHOD=AES-128,URI=\"key.bin\"\n#EXTINF:4.0,\nseg0.ts\n#EXTINF:3.5,\n/abs/seg1.ts\n#EXT-X-ENDLIST\n";
        let info = parse_media_playlist(text, "https://cdn.example.com/video/720/index.m3u8?token=1").unwrap();
        assert_eq!(info.segments.len(), 2);
        assert_eq!(info.segments[0].url, "https://cdn.example.com/video/720/seg0.ts");
        assert_eq!(info.segments[1].url, "https://cdn.example.com/abs/seg1.ts");
        assert!(info.segments[0].encrypted);
        assert_eq!(info.segments[0].encryption.as_deref(), Some("AES-128"));
        assert_eq!(info.total_duration, Some(7.5));
        assert_eq!(info.is_live, Some(false));
    }

    #[test]
    fn live_playlist_without_endlist_is_live() {
        let text = "#EXTM3U\n#EXTINF:2,\na.ts\n";
        let info = parse_media_playlist(text, "https://x.test/live/a.m3u8").unwrap();
        assert_eq!(info.is_live, Some(true));
    }

    #[test]
    fn master_playlist_is_ignored() {
        let text = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=100\nlow.m3u8\n";
        assert!(parse_media_playlist(text, "https://x.test/master.m3u8").is_none());
    }

    #[test]
    fn resolves_relative_paths() {
        assert_eq!(
            resolve_url("https://a.test/x/y/z.m3u8?q=1", "../s.ts"),
            "https://a.test/x/s.ts"
        );
        assert_eq!(
            resolve_url("https://a.test/x/y/z.m3u8", "//b.test/s.ts"),
            "https://b.test/s.ts"
        );
    }
}
