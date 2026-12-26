//! 原生目录选择（P2.1）。
//!
//! 前端 → 壳的信号有两条通道（都不走 Tauri IPC）：
//! 1. 主通道：`register_uri_scheme_protocol("nm3u8dl-shell")`，前端
//!    `fetch('nm3u8dl-shell://localhost/pick?initial=…')`。Tauri 自身 IPC 在
//!    WKWebView 上就走自定义 scheme handler，可靠性有保证。
//! 2. 备用通道：前端 `location.href = 'nm3u8dl-shell://pick?initial=…'`，
//!    由 on_navigation 拦下（返回 false 取消导航）。fetch 失败时才用。
//!
//! 两条通道汇入 open_picker：tauri-plugin-dialog 弹原生目录面板，结果经 eval
//! 回传给前端的 `window.__nm3DirPicked(path|null)`。浏览器与薄启动器壳没有
//! `__nm3Shell` 标记，DirPicker 自动回退 HTTP 目录浏览，行为不变。

use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};

use tauri::{AppHandle, Manager, Url};
use tauri::http::Response;
use tauri_plugin_dialog::DialogExt;

use crate::daemon;

/// 与前端约定的私有 scheme，只在本壳出现，不会真正加载页面。
pub const SCHEME: &str = "nm3u8dl-shell";

static PICKING: AtomicBool = AtomicBool::new(false);

/// 主通道：自定义 scheme protocol handler。立即返回 200（面板是异步弹出的）。
pub fn handle_protocol(
    ctx: &tauri::UriSchemeContext<'_, tauri::Wry>,
    request: &tauri::http::Request<Vec<u8>>,
) -> Response<Cow<'static, [u8]>> {
    let url_str = request.uri().to_string();
    eprintln!("[shell] pickdir protocol 收到请求: {url_str}");
    // 重启信号与选目录共用这条 scheme 通道，先分流。
    if let Ok(u) = Url::parse(&url_str) {
        if daemon::is_restart_url(&u) {
            eprintln!("[shell] scheme 通道收到重启信号");
            daemon::restart(ctx.app_handle());
            return Response::builder()
                .status(200)
                .header("Access-Control-Allow-Origin", "*")
                .header("Content-Type", "text/plain")
                .body(Cow::Borrowed(b"restarting".as_slice()))
                .expect("静态响应构建不会失败");
        }
        if crate::playerwin::is_open_request(&u) {
            return crate::playerwin::handle_protocol(ctx.app_handle(), &u);
        }
    }
    let initial = parse_initial(&url_str);
    open_picker(ctx.app_handle(), &initial);
    Response::builder()
        .status(200)
        .header("Access-Control-Allow-Origin", "*")
        .header("Content-Type", "text/plain")
        .body(Cow::Borrowed(b"ok".as_slice()))
        .expect("静态响应构建不会失败")
}

/// 备用通道：on_navigation 钩子入口。返回 true 放行导航，false 取消。
pub fn intercept(app: &AppHandle, url: &Url) -> bool {
    eprintln!("[shell] on_navigation: {}", url.as_str());
    if url.scheme() != SCHEME {
        return true;
    }
    if daemon::is_restart_url(url) {
        daemon::restart(app);
        // 取消这次导航，页面停留在原处（重启完成后由壳导航到新地址）。
        return false;
    }
    if crate::playerwin::is_open_request(url) {
        if let Err(e) = crate::playerwin::open_from_url(app, url) {
            eprintln!("[shell] 导航通道打开播放窗口失败: {e}");
        }
        return false;
    }
    let initial = url
        .query_pairs()
        .find(|(k, _)| k == "initial")
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default();
    open_picker(app, &initial);
    // 取消这次导航，页面停留在原处。
    false
}

/// 从 URL 字符串里取 initial 参数（兼容带 host 与不带 host 两种写法）。
fn parse_initial(url_str: &str) -> String {
    Url::parse(url_str)
        .map(|u| {
            u.query_pairs()
                .find(|(k, _)| k == "initial")
                .map(|(_, v)| v.into_owned())
                .unwrap_or_default()
        })
        .unwrap_or_default()
}

/// 弹原生目录面板（幂等：面板已打开时忽略重复信号）。
fn open_picker(app: &AppHandle, initial: &str) {
    // 已有面板打开时忽略重复信号，避免叠出两层模态。
    if PICKING.swap(true, Ordering::SeqCst) {
        eprintln!("[shell] 目录选择面板已打开，忽略重复请求");
        return;
    }

    let mut dialog = app.dialog().file().set_title("选择保存目录");
    if !initial.is_empty() {
        dialog = dialog.set_directory(initial);
    } else if let Ok(home) = std::env::var("HOME") {
        dialog = dialog.set_directory(home);
    }

    eprintln!("[shell] 弹出原生目录面板 initial={initial:?}");
    let app2 = app.clone();
    dialog.pick_folder(move |file| {
        PICKING.store(false, Ordering::SeqCst);
        let picked = file.and_then(|f| f.into_path().ok());
        eprintln!("[shell] 目录选择结果: {picked:?}");
        let js = match &picked {
            Some(path) => format!(
                "window.__nm3DirPicked && window.__nm3DirPicked('{}')",
                js_escape(&path.to_string_lossy())
            ),
            // 用户点了取消：回传 null，前端关闭选择弹窗即可。
            None => "window.__nm3DirPicked && window.__nm3DirPicked(null)".to_string(),
        };
        if let Some(win) = app2.get_webview_window("main") {
            if let Err(e) = win.eval(&js) {
                eprintln!("[shell] 目录选择结果回传失败: {e}");
            }
        } else {
            PICKING.store(false, Ordering::SeqCst);
        }
    });
}

/// eval 注入字符串的安全转义（防路径里的单引号/反斜杠破坏 JS）。
fn js_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'")
}
