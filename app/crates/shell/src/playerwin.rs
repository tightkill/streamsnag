//! 独立播放窗口：由主窗口经 `nm3u8dl-shell://localhost/player?…` 请求打开/更新。
//!
//! 窗口加载 daemon 根地址 `/?token=…&play=1&url=…`，前端据此直接渲染播放器页面；
//! 这样可复用根路径种下的鉴权 cookie，也允许播放期间独立移动/缩放/最小化主窗口。

use std::borrow::Cow;

use tauri::http::Response;
use tauri::{AppHandle, Manager, Url};

use crate::daemon;

pub const WINDOW_LABEL: &str = "player";

/// 是否打开播放窗口的私有 scheme 请求（兼容 `…/player` 与 `://player` 两种写法）。
pub fn is_open_request(url: &Url) -> bool {
    url.path().contains("/player") || url.host_str() == Some("player")
}

struct OpenReq {
    url: String,
    title: String,
    tracks: String,
    source: String,
}

fn parse_req(url: &Url) -> OpenReq {
    let mut req = OpenReq {
        url: String::new(),
        title: String::new(),
        tracks: String::new(),
        source: "online".to_string(),
    };
    for (k, v) in url.query_pairs() {
        match k.as_ref() {
            "url" => req.url = v.into_owned(),
            "title" => req.title = v.into_owned(),
            "tracks" => req.tracks = v.into_owned(),
            "source" => req.source = v.into_owned(),
            _ => {}
        }
    }
    req
}

fn ok_response(body: &'static [u8]) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(200)
        .header("Access-Control-Allow-Origin", "*")
        .header("Content-Type", "text/plain")
        .body(Cow::Borrowed(body))
        .expect("静态响应构建不会失败")
}

fn err_response(msg: String) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(500)
        .header("Access-Control-Allow-Origin", "*")
        .header("Content-Type", "text/plain; charset=utf-8")
        .body(Cow::Owned(msg.into_bytes()))
        .expect("静态响应构建不会失败")
}

/// 主通道（自定义 scheme protocol handler）入口。
pub fn handle_protocol(app: &AppHandle, url: &Url) -> Response<Cow<'static, [u8]>> {
    match open_from_url(app, url) {
        Ok(()) => ok_response(b"ok"),
        Err(e) => {
            eprintln!("[shell] 打开播放窗口失败: {e}");
            err_response(e)
        }
    }
}

/// 解析请求并创建/导航独立播放窗口。
pub fn open_from_url(app: &AppHandle, url: &Url) -> Result<(), String> {
    let req = parse_req(url);
    // 只接受 daemon 内的相对路径，避免把窗口导航到任意地址。
    if !req.url.starts_with('/') || req.url.starts_with("//") {
        return Err("播放地址非法".into());
    }
    let (port, token) = daemon::runtime_conn().ok_or_else(|| "daemon 尚未就绪".to_string())?;
    let mut target =
        Url::parse(&format!("http://127.0.0.1:{port}/")).map_err(|e| format!("URL 解析失败: {e}"))?;
    {
        let mut q = target.query_pairs_mut();
        q.append_pair("token", &token)
            .append_pair("play", "1")
            .append_pair("url", &req.url);
        if !req.title.trim().is_empty() {
            q.append_pair("title", req.title.trim());
        }
        if !req.tracks.is_empty() {
            q.append_pair("tracks", &req.tracks);
        }
        q.append_pair("source", if req.source == "job" { "job" } else { "online" });
    }
    let mode_label = if req.source == "job" {
        "边下边播"
    } else {
        "在线播放"
    };
    let window_title = if req.title.trim().is_empty() {
        format!("拾流 · {mode_label}")
    } else {
        format!("拾流 · {mode_label} · {}", req.title.trim())
    };
    let app2 = app.clone();
    app.run_on_main_thread(move || {
        if let Err(e) = open_window(&app2, target, &window_title) {
            eprintln!("[shell] 创建/更新播放窗口失败: {e}");
        }
    })
    .map_err(|e| format!("调度主线程失败: {e}"))?;
    Ok(())
}

fn open_window(app: &AppHandle, target: Url, title: &str) -> Result<(), String> {
    if let Some(win) = app.get_webview_window(WINDOW_LABEL) {
        win.set_title(title).map_err(|e| e.to_string())?;
        win.navigate(target).map_err(|e| e.to_string())?;
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
        return Ok(());
    }
    let win = tauri::webview::WebviewWindowBuilder::new(
        app,
        WINDOW_LABEL,
        tauri::WebviewUrl::External(target),
    )
    .title(title)
    .inner_size(960.0, 620.0)
    .min_inner_size(480.0, 300.0)
    .resizable(true)
    .center()
    .visible(false)
    .disable_drag_drop_handler()
    .initialization_script("window.__nm3Shell = true;")
    .build()
    .map_err(|e| e.to_string())?;
    win.show().map_err(|e| e.to_string())?;
    win.set_focus().map_err(|e| e.to_string())?;
    Ok(())
}
