use crate::state::AppState;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

/// 本地端口的守卫，分两类处理：
///
/// - **静态资源**（前端 JS/CSS/HTML）：不校验 token。否则首屏加载时
///   `/assets/index.js` 会被 401，页面白屏。它们只是壳，没有数据。
/// - **`/api/*`**：三道闸缺一不可
///   1. `Host` 必须是回环地址 —— 防 DNS rebinding（外部域名解析到 127.0.0.1 后
///      浏览器仍会带上攻击者域名作为 Host）；
///   2. 必须带正确 token（header / cookie / 首次 URL 查询参数）；
///   3. 首次从查询参数带入 token 时种下 HttpOnly cookie，之后前端不用再管。
pub async fn guard(State(st): State<AppState>, req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let query_token = req
        .uri()
        .query()
        .and_then(|q| parse_query(q, "token"))
        .map(|v| v.to_string());
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    // 静态资源直通；只在根路径带合法 token 时顺手种 cookie
    let is_api = path.starts_with("/api") && path != "/api/health";
    if !is_api {
        let mut resp = next.run(req).await;
        let should_set_cookie = path == "/"
            && host_allowed(&host, st.port())
            && query_token.as_deref() == Some(st.cfg.token.as_str());
        if should_set_cookie {
            if let Ok(value) = cookie_header(&st.cfg.token).parse() {
                resp.headers_mut().append(header::SET_COOKIE, value);
            }
        }
        return resp;
    }

    if !host_allowed(&host, st.port()) {
        return reject(StatusCode::FORBIDDEN, "host_not_allowed", "Host 头不在允许范围");
    }

    let header_token = req
        .headers()
        .get("x-token")
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let cookie_token = cookie_value(req.headers(), "nm3u8dl_token");

    let token = header_token.or(cookie_token.clone()).or(query_token.clone());
    let authorized = token.as_deref() == Some(st.cfg.token.as_str());
    if !authorized {
        return reject(StatusCode::UNAUTHORIZED, "unauthorized", "缺少或错误的 token");
    }

    let from_query = cookie_token.is_none() && query_token.is_some();
    let mut resp = next.run(req).await;
    if from_query {
        if let Ok(value) = cookie_header(&st.cfg.token).parse() {
            resp.headers_mut().append(header::SET_COOKIE, value);
        }
    }
    resp
}

fn cookie_header(token: &str) -> String {
    format!("nm3u8dl_token={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age=2592000")
}

fn reject(status: StatusCode, code: &str, message: &str) -> Response {
    (
        status,
        Json(json!({ "error": { "code": code, "message": message } })),
    )
        .into_response()
}

fn host_allowed(host: &str, port: u16) -> bool {
    let expected_port = port.to_string();
    match host.rsplit_once(':') {
        Some((name, p)) if p == expected_port => {
            matches!(name, "127.0.0.1" | "localhost" | "[::1]" | "::1")
        }
        _ => false,
    }
}

fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    for part in raw.split(';') {
        let part = part.trim();
        if let Some(rest) = part.strip_prefix(&format!("{name}=")) {
            return Some(rest.to_string());
        }
    }
    None
}

fn parse_query<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if k == key {
            return Some(v);
        }
    }
    None
}
