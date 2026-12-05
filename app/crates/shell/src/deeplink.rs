//! Deep link（P2.3）：`streamsnag://open?url=<m3u8 地址>`（旧名 `nm3u8dl://` 仍兼容）。
//!
//! scheme 在 tauri.conf.json 的 plugins.deep-link.desktop.schemes 里注册，
//! 打包时由 bundler 写进 Info.plist 的 CFBundleURLTypes。运行期：
//! - 应用已运行：tauri-plugin-deep-link 的 on_open_url 事件；
//! - 冷启动即带链接：`current()` 里有启动 URL，等主窗口加载完再消费；
//! - 应用未运行、由链接拉起后再次双击/再点链接：第二实例把 URL 放进命令行参数，
//!   由 single-instance 回调转发到本模块。
//!
//! 注意：ad-hoc 签名下 LaunchServices 不会自动认领 scheme，需要用
//! `open -a 拾流 "streamsnag://open?url=..."` 手动触发一次注册（见文档）。

use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_deep_link::DeepLinkExt;

/// 支持的 scheme：新品牌在前，nm3u8dl 是旧名兼容别名。
const SCHEMES: [&str; 2] = ["streamsnag", "nm3u8dl"];

/// 处理一条深链：唤回主窗口，并经 eval 让前端预填新建任务弹窗。
pub fn handle<R: Runtime>(app: &AppHandle<R>, raw: &str) {
    let Ok(url) = tauri::Url::parse(raw) else {
        eprintln!("[shell] 无法解析深链: {raw}");
        return;
    };
    if !SCHEMES.contains(&url.scheme()) {
        return;
    }
    let target = url
        .query_pairs()
        .find(|(k, _)| k == "url")
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default();

    let Some(win) = app.get_webview_window("main") else {
        eprintln!("[shell] 收到深链但主窗口尚未就绪: {raw}");
        return;
    };
    let _ = win.show();
    let _ = win.set_focus();
    if target.is_empty() {
        return;
    }
    let js = format!(
        "window.__nm3DeepLink && window.__nm3DeepLink('{}')",
        target.replace('\\', "\\\\").replace('\'', "\\'")
    );
    if let Err(e) = win.eval(&js) {
        eprintln!("[shell] 深链注入前端失败: {e}");
    }
}

/// 注册运行期事件（setup 阶段调用一次）。
pub fn init<R: Runtime>(app: &AppHandle<R>) {
    let app2 = app.clone();
    app.deep_link().on_open_url(move |event| {
        for url in &event.urls() {
            handle(&app2, url.as_str());
        }
    });
}

/// 冷启动时 LaunchServices 附带的 URL：等主窗口页面加载完再消费，只消费一次。
pub fn consume_startup<R: Runtime>(app: &AppHandle<R>) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Ok(Some(urls)) = app.deep_link().get_current() {
        for url in urls {
            handle(app, url.as_str());
        }
    }
}
