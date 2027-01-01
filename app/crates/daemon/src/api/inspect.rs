use crate::error::{ApiError, ApiResult};
use crate::kernel::args;
use crate::model::ProbeReq;
use crate::state::AppState;
use crate::text::percent_decode;
use axum::{extract::State, Json};
use serde_json::{json, Value};
use std::io::Read;
use std::time::Duration;

/// 识别顺序：magnet → http(s)（先判断是否流媒体，其余当普通文件）。
///
/// 网络请求放在 spawn_blocking 里，避免慢站点阻塞 daemon 的异步运行时。
pub async fn inspect(
    State(st): State<AppState>,
    Json(req): Json<ProbeReq>,
) -> ApiResult<Json<Value>> {
    tokio::task::spawn_blocking(move || inspect_blocking(&st, req))
        .await
        .map_err(|e| ApiError::Internal(format!("识别任务失败: {e}")))?
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TorrentInspectReq {
    #[serde(default)]
    pub file_name: Option<String>,
    pub content_base64: String,
}

/// 解析本地 .torrent：返回 info_hash / 名称 / 文件清单 / 总大小。
pub async fn inspect_torrent(
    State(st): State<AppState>,
    Json(req): Json<TorrentInspectReq>,
) -> ApiResult<Json<Value>> {
    let info = crate::torrent::parse_base64(&req.content_base64).map_err(ApiError::BadRequest)?;
    let (ready, message) = aria2_readiness(&st);
    let files: Vec<Value> = info
        .files
        .iter()
        .take(500)
        .map(|file| json!({ "path": file.path, "size": file.size }))
        .collect();
    Ok(Json(json!({
        "kind": "torrent",
        "url": req.file_name.unwrap_or_else(|| format!("{}.torrent", info.name)),
        "saveName": info.name,
        "infoHash": info.info_hash,
        "totalBytes": info.total_size,
        "fileCount": info.files.len(),
        "files": files,
        "filesTruncated": info.files.len() > files.len(),
        "engineReady": ready,
        "engineMessage": message,
    })))
}

fn inspect_blocking(st: &AppState, req: ProbeReq) -> ApiResult<Json<Value>> {
    let url = req.url.trim().to_string();
    if has_scheme_prefix(&url, "magnet:") {
        let magnet = crate::magnet::parse(&url).map_err(ApiError::BadRequest)?;
        let save_name = magnet
            .display_name
            .as_deref()
            .map(args::sanitize_name)
            .unwrap_or_else(|| format!("磁力 {}", &magnet.info_hash[..12]));
        let (ready, message) = aria2_readiness(st);
        return Ok(Json(json!({
            "kind": "magnet",
            "url": url,
            "saveName": save_name,
            "infoHash": magnet.info_hash,
            "engineReady": ready,
            "engineMessage": message,
        })));
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(ApiError::BadRequest(
            "只支持 http(s) 或 magnet 链接".into(),
        ));
    }

    let parsed = url::Url::parse(&url).map_err(|_| ApiError::BadRequest("URL 非法".into()))?;
    let settings = st.settings.lock().map(|s| s.clone()).unwrap_or_default();
    let resolved = crate::proxy::resolve(&url, &settings);
    let choice =
        crate::proxy::apply_override(&resolved, req.proxy.as_deref()).map_err(ApiError::BadRequest)?;
    let agent = crate::net::agent_for_choice_redirects(&url, &choice, Duration::from_secs(20), 0);

    let summary = probe_http(&agent, &parsed, &req.headers)?;
    let (ready, message) = aria2_readiness(st);
    Ok(Json(summary.into_json(&url, req.save_name.as_deref(), ready, message)))
}

/// 大小写不敏感地判断 ASCII scheme 前缀；按 get 切片避免 UTF-8 边界 panic。
pub(crate) fn has_scheme_prefix(value: &str, prefix: &str) -> bool {
    value
        .get(..prefix.len())
        .map(|head| head.eq_ignore_ascii_case(prefix))
        .unwrap_or(false)
}

fn aria2_readiness(st: &AppState) -> (bool, Option<String>) {
    match crate::aria2::resolve_binary(&st.cfg) {
        Some(_) => (true, None),
        None => (
            false,
            Some("未找到 aria2c：可执行 brew install aria2，或把二进制放到数据目录 bin/aria2c".to_string()),
        ),
    }
}

#[derive(Debug, Default)]
struct HttpSummary {
    final_url: String,
    mime: String,
    total_bytes: u64,
    accept_ranges: bool,
    disposition_name: Option<String>,
    is_stream: bool,
    is_html: bool,
}

impl HttpSummary {
    fn into_json(
        self,
        original_url: &str,
        requested_name: Option<&str>,
        engine_ready: bool,
        engine_message: Option<String>,
    ) -> Value {
        let save_name = requested_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(args::sanitize_name)
            .or(self.disposition_name)
            .unwrap_or_else(|| file_name_from_url(&self.final_url));
        json!({
            "kind": if self.is_stream { "stream" } else { "http" },
            "url": original_url,
            "finalUrl": self.final_url,
            "saveName": save_name,
            "mime": self.mime,
            "totalBytes": self.total_bytes,
            "acceptRanges": self.accept_ranges,
            "isHtml": self.is_html,
            "engineReady": engine_ready,
            "engineMessage": engine_message,
        })
    }
}

/// 发请求 + 手动跟随重定向。带 Cookie/Authorization 的请求一旦跨 origin 跳转就终止，
/// 绝不把凭据发给另一个站点。
fn request_following_redirects(
    agent: &ureq::Agent,
    method: &str,
    url: &url::Url,
    headers: &[String],
    range: Option<&str>,
) -> ApiResult<(ureq::Response, url::Url)> {
    let mut current = url.clone();
    for hop in 0..=5 {
        let response = send(agent, method, current.as_str(), headers, range)?;
        let status = response.status();
        if matches!(status, 301 | 302 | 303 | 307 | 308) && hop < 5 {
            if let Some(location) = response.header("location") {
                let next = current
                    .join(location)
                    .map_err(|_| ApiError::Upstream("服务器返回了无法解析的重定向地址".into()))?;
                if !matches!(next.scheme(), "http" | "https") {
                    return Err(ApiError::BadRequest("重定向到了不支持的协议".into()));
                }
                if !same_origin(&current, &next) && has_sensitive_headers(headers) {
                    return Err(ApiError::BadRequest(
                        "带 Cookie/Authorization 的链接发生了跨域重定向，为避免凭据泄漏已停止；请使用最终下载地址".into(),
                    ));
                }
                current = next;
                continue;
            }
        }
        return Ok((response, current));
    }
    Err(ApiError::Upstream("重定向次数过多".into()))
}

fn send(
    agent: &ureq::Agent,
    method: &str,
    url: &str,
    headers: &[String],
    range: Option<&str>,
) -> ApiResult<ureq::Response> {
    let mut request = agent.request(method, url);
    for header in headers {
        let (name, value) = header
            .split_once(':')
            .ok_or_else(|| ApiError::BadRequest(format!("请求头缺少冒号：{header}")))?;
        request = request.set(name.trim(), value.trim());
    }
    if let Some(range) = range {
        request = request.set("Range", range);
    }
    match request.call() {
        Ok(response) => Ok(response),
        Err(ureq::Error::Status(_, response)) => Ok(response),
        Err(error) => Err(ApiError::Upstream(format!("请求失败: {error}"))),
    }
}

fn probe_http(agent: &ureq::Agent, url: &url::Url, headers: &[String]) -> ApiResult<HttpSummary> {
    // 先 HEAD：省流量，也能拿到 Content-Disposition / Content-Length。
    let head = request_following_redirects(agent, "HEAD", url, headers, None).ok();
    let head_ok = head
        .as_ref()
        .map(|(response, _)| (200..400).contains(&response.status()))
        .unwrap_or(false);
    let head_response = head.filter(|_| head_ok);

    let mut summary = HttpSummary::default();
    let mut have_meta = false;
    if let Some((response, final_url)) = &head_response {
        fill_meta(&mut summary, response, final_url);
        have_meta = true;
        if summary.clearly_stream_by_header() {
            summary.is_stream = true;
            return Ok(summary);
        }
    }

    // 再做一次 Range GET：既能嗅探正文魔数（#EXTM3U / <MPD），又能确认是否支持分段。
    let range = "bytes=0-4095";
    let ranged = request_following_redirects(agent, "GET", url, headers, Some(range));
    match ranged {
        Ok((response, final_url)) => {
            let status = response.status();
            if (200..300).contains(&status) || status == 416 {
                if !have_meta {
                    fill_meta(&mut summary, &response, &final_url);
                } else {
                    summary.final_url = final_url.as_str().to_string();
                }
                if status == 206 {
                    summary.accept_ranges = true;
                    if let Some(total) = content_range_total(response.header("content-range")) {
                        summary.total_bytes = total;
                    }
                } else if status == 416 {
                    summary.accept_ranges = true;
                    summary.total_bytes = content_range_total(response.header("content-range")).unwrap_or(0);
                }
                let sniff = if status == 206 || status == 200 {
                    read_prefix(response)
                } else {
                    Vec::new()
                };
                if looks_like_stream(&summary.mime, &summary.final_url, &sniff) {
                    summary.is_stream = true;
                }
                return Ok(summary);
            }
            // Range GET 失败但 HEAD 成功：部分站点禁 Range/GET 嗅探但 HEAD 可用，按 HEAD 元数据继续。
            if have_meta {
                summary.is_stream = summary.clearly_stream_by_header();
                return Ok(summary);
            }
            return Err(ApiError::Upstream(format!("服务器返回 HTTP {status}")));
        }
        Err(error) => {
            if have_meta {
                summary.is_stream = summary.clearly_stream_by_header();
                return Ok(summary);
            }
            return Err(error);
        }
    }
}

fn fill_meta(summary: &mut HttpSummary, response: &ureq::Response, final_url: &url::Url) {
    summary.final_url = final_url.as_str().to_string();
    summary.mime = response.header("content-type").unwrap_or("").to_string();
    let mime_main = mime_main(&summary.mime);
    summary.is_html = matches!(mime_main.as_str(), "text/html" | "application/xhtml+xml");
    summary.accept_ranges = response
        .header("accept-ranges")
        .map(|value| value.eq_ignore_ascii_case("bytes"))
        .unwrap_or(false);
    summary.total_bytes = content_range_total(response.header("content-range"))
        .or_else(|| response.header("content-length").and_then(|v| v.parse::<u64>().ok()))
        .unwrap_or(0);
    summary.disposition_name = response
        .header("content-disposition")
        .and_then(file_name_from_disposition);
}

impl HttpSummary {
    fn clearly_stream_by_header(&self) -> bool {
        let mime = mime_main(&self.mime);
        if matches!(
            mime.as_str(),
            "application/vnd.apple.mpegurl" | "application/x-mpegurl" | "application/dash+xml" | "audio/mpegurl"
        ) {
            return true;
        }
        url_is_playlist(&self.final_url)
    }
}

fn mime_main(mime: &str) -> String {
    mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase()
}

fn url_is_playlist(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase();
    path.ends_with(".m3u8") || path.ends_with(".m3u") || path.ends_with(".mpd")
}

fn looks_like_stream(mime: &str, url: &str, sniff: &[u8]) -> bool {
    let mime = mime_main(mime);
    if matches!(
        mime.as_str(),
        "application/vnd.apple.mpegurl" | "application/x-mpegurl" | "application/dash+xml" | "audio/mpegurl"
    ) {
        return true;
    }
    if url_is_playlist(url) {
        return true;
    }
    // 文本嗅探只看开头一小段；二进制文件可能碰巧包含关键字，要求从第一个非空白字符开始。
    let text = String::from_utf8_lossy(sniff);
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    if trimmed.starts_with("#EXTM3U") {
        return true;
    }
    if trimmed.starts_with("<MPD") || (trimmed.starts_with("<?xml") && trimmed.contains("<MPD")) {
        return true;
    }
    false
}

fn read_prefix(response: ureq::Response) -> Vec<u8> {
    let mut reader = response.into_reader();
    let mut buffer = vec![0u8; 4096];
    let mut filled = 0;
    while filled < buffer.len() {
        match reader.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(_) => break,
        }
    }
    buffer.truncate(filled);
    buffer
}

fn content_range_total(value: Option<&str>) -> Option<u64> {
    let value = value?;
    let total = value.rsplit('/').next()?.trim();
    if total == "*" {
        return None;
    }
    total.parse().ok()
}

fn same_origin(a: &url::Url, b: &url::Url) -> bool {
    a.scheme().eq_ignore_ascii_case(b.scheme())
        && a.host_str().map(str::to_ascii_lowercase) == b.host_str().map(str::to_ascii_lowercase)
        && a.port_or_known_default() == b.port_or_known_default()
}

fn has_sensitive_headers(headers: &[String]) -> bool {
    headers.iter().any(|header| {
        let name = header.split(':').next().unwrap_or("").trim().to_ascii_lowercase();
        matches!(name.as_str(), "cookie" | "authorization" | "proxy-authorization")
    })
}

/// 解析 Content-Disposition 里的文件名。优先 `filename*=`（RFC 5987），其次 `filename=`。
pub(crate) fn file_name_from_disposition(value: &str) -> Option<String> {
    let mut plain: Option<String> = None;
    let mut extended: Option<String> = None;
    for (key, raw) in split_params(value) {
        let key = key.trim().to_ascii_lowercase();
        let raw = raw.trim();
        if key == "filename*" {
            // charset'lang'percent-encoded
            let mut parts = raw.trim_matches('"').splitn(3, '\'');
            let _charset = parts.next();
            let _lang = parts.next();
            let encoded = parts.next().unwrap_or(raw.trim_matches('"'));
            let decoded = percent_decode(encoded, false);
            let cleaned = args::sanitize_name(&decoded);
            if cleaned != "download" || !decoded.trim().is_empty() {
                extended = Some(cleaned);
            }
        } else if key == "filename" {
            let unquoted = unquote(raw);
            let unquoted = percent_decode(&unquoted, false);
            let cleaned = args::sanitize_name(&unquoted);
            if !unquoted.trim().is_empty() {
                plain = Some(cleaned);
            }
        }
    }
    extended.or(plain)
}

/// 按分号拆参数，但忽略引号里的分号（例如 filename="a;b.zip"）。
fn split_params(value: &str) -> Vec<(String, String)> {
    let mut params = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut escaped = false;
    let mut chunks = Vec::new();
    for ch in value.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_quotes => {
                current.push(ch);
                escaped = true;
            }
            '"' => {
                in_quotes = !in_quotes;
                current.push(ch);
            }
            ';' if !in_quotes => {
                chunks.push(std::mem::take(&mut current));
            }
            _ => current.push(ch),
        }
    }
    chunks.push(current);
    for chunk in chunks {
        if let Some((key, value)) = chunk.split_once('=') {
            params.push((key.to_string(), value.to_string()));
        }
    }
    params
}

fn unquote(raw: &str) -> String {
    let trimmed = raw.trim();
    let inner = trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(trimmed);
    inner.replace("\\\"", "\"").replace("\\\\", "\\")
}

pub(crate) fn file_name_from_url(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let last = path.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let decoded = percent_decode(last, false);
    let cleaned = args::sanitize_name(&decoded);
    if decoded.trim().is_empty() {
        "download".to_string()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_content_disposition_names() {
        assert_eq!(
            file_name_from_disposition("attachment; filename=\"a.zip\"").as_deref(),
            Some("a.zip")
        );
        assert_eq!(
            file_name_from_disposition("attachment; filename*=UTF-8''%E6%B5%8B%E8%AF%95.zip")
                .as_deref(),
            Some("测试.zip")
        );
        // 引号里的分号不能被当参数分隔符
        assert_eq!(
            file_name_from_disposition("attachment; filename=\"semi;colon.zip\"")
                .as_deref(),
            Some("semi;colon.zip")
        );
        // 路径分隔符必须被清掉，结果不能是隐藏文件/相对上级路径
        let name = file_name_from_disposition("attachment; filename=\"../../etc/passwd\"").unwrap();
        assert!(!name.contains('/'));
        assert!(!name.starts_with('.'));
    }

    #[test]
    fn parses_content_range_total() {
        assert_eq!(content_range_total(Some("bytes 0-4095/12345")), Some(12345));
        assert_eq!(content_range_total(Some("bytes 0-4095/*")), None);
        assert_eq!(content_range_total(Some("bytes */0")), Some(0));
    }

    #[test]
    fn detects_streams_from_sniff_and_url() {
        assert!(looks_like_stream("", "https://x/a.m3u8?t=1", b""));
        assert!(looks_like_stream("application/vnd.apple.mpegurl", "https://x/a", b""));
        assert!(looks_like_stream("text/plain", "https://x/a", b"\xef\xbb\xbf#EXTM3U\n"));
        assert!(looks_like_stream("application/xml", "https://x/a", b"<?xml version=\"1.0\"?><MPD>"));
        assert!(!looks_like_stream("application/zip", "https://x/a.zip", b"PK\x03\x04"));
    }

    #[test]
    fn origin_and_sensitive_header_rules() {
        let a = url::Url::parse("https://example.com/a").unwrap();
        let b = url::Url::parse("https://example.com:443/b").unwrap();
        let c = url::Url::parse("https://cdn.example.com/b").unwrap();
        assert!(same_origin(&a, &b));
        assert!(!same_origin(&a, &c));
        assert!(has_sensitive_headers(&["Cookie: a=b".into()]));
        assert!(!has_sensitive_headers(&["Referer: https://x".into()]));
    }
}
