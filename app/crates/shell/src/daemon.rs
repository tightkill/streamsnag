//! daemon 子进程的生命周期管理。
//!
//! Tauri 壳只负责三件事：拉起 sidecar 里的 daemon、等它写出 runtime.json 后把主窗口
//! 导航到那个带 token 的 HTTP 地址、退出时把子进程一起带走。前端与 HTTP 契约都不改。

use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Manager, Url};
use tauri_plugin_shell::process::{CommandChild, CommandEvent};
use tauri_plugin_shell::ShellExt;

const APP_ID: &str = "com.streamsnag.desktop";
/// 旧品牌数据目录：首次用新版本启动时整体搬移（与 daemon 侧 config.rs 同逻辑）。
const LEGACY_APP_ID: &str = "com.nm3u8dl.desktop";

#[derive(Debug, Deserialize)]
struct RuntimeInfo {
    port: u16,
    token: Option<String>,
    pid: Option<u32>,
    url: Option<String>,
}

/// 子进程句柄放在 Tauri 托管状态里，退出事件时取出来 kill。
#[derive(Default)]
pub struct DaemonState {
    pub child: Mutex<Option<CommandChild>>,
}

fn effective_data_dir() -> Result<PathBuf, String> {
    if let Ok(dir) = std::env::var("NM3U8DL_DATA_DIR") {
        if !dir.trim().is_empty() {
            return Ok(PathBuf::from(dir));
        }
    }
    let home = std::env::var("HOME").map_err(|_| "缺少 HOME 环境变量".to_string())?;
    let app_support = PathBuf::from(home).join("Library/Application Support");
    let new_dir = app_support.join(APP_ID);
    if new_dir.exists() || !app_support.join(LEGACY_APP_ID).exists() {
        return Ok(new_dir);
    }
    // 旧目录存在且新目录不存在：整体搬移（旧 daemon 若在跑，其下载会被中断，
    // 稍后会被 hash 比对逻辑重启到新目录上，任务可续传）。
    match std::fs::rename(app_support.join(LEGACY_APP_ID), &new_dir) {
        Ok(()) => {
            eprintln!(
                "[shell] 数据目录已迁移: {} -> {}",
                app_support.join(LEGACY_APP_ID).display(),
                new_dir.display()
            );
            Ok(new_dir)
        }
        Err(e) => {
            eprintln!("[shell] 数据目录迁移失败，沿用旧目录: {e}");
            Ok(app_support.join(LEGACY_APP_ID))
        }
    }
}

fn read_runtime(path: &Path) -> Option<RuntimeInfo> {
    std::fs::read(path)
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
}

fn process_alive(pid: u32) -> bool {
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

fn url_from(info: &RuntimeInfo) -> Option<String> {
    info.url.clone().or_else(|| {
        info.token.as_ref().map(|token| {
            format!("http://127.0.0.1:{}/?token={}", info.port, token)
        })
    })
}

/// 读取 runtime.json 里的 (port, token)，供通知轮询等后台组件访问 daemon。
pub fn runtime_conn() -> Option<(u16, String)> {
    let dir = effective_data_dir().ok()?;
    let info = read_runtime(&dir.join("runtime.json"))?;
    let token = info.token?;
    if token.is_empty() || info.port == 0 {
        return None;
    }
    Some((info.port, token))
}

/// 编译期算出的前端资源指纹（build.rs 对 web/dist 求 FNV-1a）。
/// 注意：build.rs 通过 `cargo:rustc-env` 注入的是编译期变量，
/// 必须用 `option_env!` 读取；用运行时 `std::env::var` 在 Finder 启动的 .app 里恒为空，
/// 会导致永远复用旧 daemon、看不到新前端。
fn expected_asset_hash() -> Option<String> {
    if let Ok(h) = std::env::var("NM3_ASSET_HASH") {
        if !h.is_empty() {
            return Some(h);
        }
    }
    option_env!("NM3_ASSET_HASH")
        .filter(|h| !h.is_empty())
        .map(str::to_string)
}

/// 查询运行中 daemon 的 /api/health 拿 assetHash（health 无需鉴权）。
fn running_asset_hash(port: u16) -> Option<String> {
    let body = ureq::get(&format!("http://127.0.0.1:{port}/api/health"))
        .timeout(Duration::from_secs(2))
        .call()
        .ok()?
        .into_string()
        .ok()?;
    serde_json::from_str::<serde_json::Value>(&body)
        .ok()?
        .get("assetHash")?
        .as_str()
        .map(str::to_string)
}

/// 杀掉一个 daemon 进程：SIGTERM，3 秒不退再 SIGKILL。
fn kill_pid(pid: i32) {
    unsafe {
        libc::kill(pid, libc::SIGTERM);
    }
    for _ in 0..60 {
        if !process_alive(pid as u32) {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    eprintln!("[shell] daemon pid={pid} 未在 3 秒内退出，发送 SIGKILL");
    unsafe {
        libc::kill(pid, libc::SIGKILL);
    }
}

/// 启动（或复用）daemon，返回给 WebView 加载的 URL。
///
/// 注意 sidecar 位于 `Contents/MacOS/` 下，daemon 的 `is_bundled()` 会自动进入
/// 启动器模式；必须显式传 `--daemon` 抵消，否则会递归拉起新的子进程。
pub fn start(app: &AppHandle) -> Result<String, String> {
    let data_dir = effective_data_dir()?;
    std::fs::create_dir_all(&data_dir).map_err(|e| format!("创建数据目录失败: {e}"))?;
    let runtime_path = data_dir.join("runtime.json");

    // 已有一个 daemon 在跑（可能是 CLI 手动启动的）：复用它，不重复拉进程。
    // 但先比对前端资源指纹——旧 daemon 里嵌的还是旧前端，不重启的话用户永远
    // 看不到 UI 更新。不匹配则重启 daemon；运行中任务会转成可续传的中断状态。
    if let Some(info) = read_runtime(&runtime_path) {
        if let Some(pid) = info.pid {
            if process_alive(pid) {
                if let Some(url) = url_from(&info) {
                    let expected = expected_asset_hash();
                    let stale = match (&expected, info.port != 0) {
                        (Some(exp), true) => running_asset_hash(info.port)
                            .map(|got| got != *exp)
                            .unwrap_or(true),
                        _ => false,
                    };
                    if !stale {
                        eprintln!("[shell] 复用已运行的 daemon（pid={pid}）");
                        return Ok(url);
                    }
                    eprintln!(
                        "[shell] 已运行 daemon（pid={pid}）内嵌前端过旧，重启以加载新前端；运行中任务将转为可续传的中断状态"
                    );
                    kill_pid(pid as i32);
                }
            }
        }
    }
    let _ = std::fs::remove_file(&runtime_path);

    let (mut rx, child) = app
        .shell()
        .sidecar("nm3u8dl-daemon")
        .map_err(|e| format!("找不到 daemon sidecar: {e}"))?
        .args(["--daemon", "--no-open"])
        .spawn()
        .map_err(|e| format!("启动 daemon 子进程失败: {e}"))?;

    // shell 插件总是用管道接管 stdout/stderr；不消费会在日志多时把管道写满，
    // 导致 daemon 卡住。转接到壳自己的 stderr，方便从终端/控制台排查。
    std::thread::spawn(move || {
        while let Some(event) = rx.blocking_recv() {
            match event {
                CommandEvent::Stdout(line) | CommandEvent::Stderr(line) => {
                    if let Ok(s) = String::from_utf8(line) {
                        eprint!("[daemon] {s}");
                    }
                }
                CommandEvent::Error(e) => eprintln!("[daemon] 输出错误: {e}"),
                CommandEvent::Terminated(p) => {
                    eprintln!("[daemon] 子进程退出: code={:?} signal={:?}", p.code, p.signal);
                    break;
                }
                _ => {}
            }
        }
    });

    let pid = child.pid();
    if let Some(state) = app.try_state::<DaemonState>() {
        *state.child.lock().unwrap() = Some(child);
    } else {
        return Err("DaemonState 未初始化".into());
    }
    eprintln!("[shell] 已从 Tauri 壳启动 daemon 子进程 pid={pid}");

    // 轮询 daemon 写出的 runtime.json。pid 必须匹配才算这次启动就绪。
    for _ in 0..200 {
        if let Some(info) = read_runtime(&runtime_path) {
            if info.pid == Some(pid) && info.port > 0 {
                if let Some(url) = url_from(&info) {
                    return Ok(url);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    stop(app);
    Err("等待 daemon 就绪超时（20 秒）".into())
}

/// 退出时回收 daemon 子进程：先 SIGTERM，3 秒不退再 SIGKILL。
pub fn stop(app: &AppHandle) {
    let Some(state) = app.try_state::<DaemonState>() else {
        return;
    };
    let child = state.child.lock().unwrap().take();
    let Some(child) = child else {
        return;
    };
    let pid = child.pid();
    unsafe {
        libc::kill(pid as i32, libc::SIGTERM);
    }
    for _ in 0..60 {
        if !process_alive(pid) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if process_alive(pid) {
        eprintln!("[shell] daemon pid={pid} 未在 3 秒内退出，发送 SIGKILL");
        unsafe {
            libc::kill(pid as i32, libc::SIGKILL);
        }
    }
    // 交给 shell 插件回收，避免僵尸进程；它内部 wait 时进程若已退出会立即返回。
    let _ = child.kill();
}

/// 判断私有 scheme 信号是否为「重启 daemon」（设置页「重启服务」入口）。
/// 兼容两种写法：
/// - fetch 主通道：`nm3u8dl-shell://localhost/restart`（path 含 /restart）
/// - location.href 备用通道：`nm3u8dl-shell://restart`（host 即 restart）
pub fn is_restart_url(url: &Url) -> bool {
    url.host_str() == Some("restart") || url.path().contains("restart")
}

/// 重启 daemon：杀掉旧进程 → 重新拉起 sidecar → 把主窗口导航到新地址。
///
/// 端口每次启动随机分配，导航是必须的——页面 JS 上下文还挂在旧端口上，
/// 不导航的话旧页面里的请求会全部失败。运行中任务会被中断成可续传状态。
pub fn restart(app: &AppHandle) {
    let handle = app.clone();
    std::thread::spawn(move || {
        eprintln!("[shell] 收到重启信号，正在重启 daemon…");
        stop(&handle);
        match start(&handle) {
            Ok(url) => {
                eprintln!("[shell] daemon 已重启，导航到 {url}");
                let h2 = handle.clone();
                let _ = handle.run_on_main_thread(move || {
                    if let Some(win) = h2.get_webview_window("main") {
                        match Url::parse(&url) {
                            Ok(u) => {
                                if let Err(e) = win.navigate(u) {
                                    eprintln!("[shell] 重启后导航失败: {e}");
                                }
                            }
                            Err(e) => eprintln!("[shell] 重启后 URL 解析失败: {url} ({e})"),
                        }
                    }
                });
            }
            Err(e) => eprintln!("[shell] 重启 daemon 失败: {e}"),
        }
    });
}
