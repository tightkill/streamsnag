//! 任务终态的原生通知。
//!
//! 通过轮询 daemon 的 `/api/jobs`（localhost，2 秒间隔，带 X-Token）跟踪任务状态，
//! 进入终态时发 macOS 原生通知。不依赖前端事件流，也不改 daemon——
//! WebView 加载的是 remote origin，前端无法直接调 Tauri IPC，所以通知只能在壳侧独立观测。

use std::collections::HashMap;
use std::time::Duration;

use serde_json::Value;
use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;

use crate::daemon;

/// 活跃（占用队列名额）的任务状态，计入托盘 tooltip 的「下载中」数量。
fn is_active(state: &str) -> bool {
    matches!(
        state,
        "downloading" | "preparing" | "merging" | "muxing" | "canceling"
    )
}

const DEFAULT_TOOLTIP: &str = "拾流 StreamSnag";

/// 终态里值得通知的三种；canceled 是用户自己取消的，不打扰。
fn notify_state(state: &str) -> Option<&'static str> {
    match state {
        "done" => Some("下载完成"),
        "failed" => Some("下载失败"),
        "interrupted" => Some("任务中断"),
        _ => None,
    }
}

fn is_terminal(state: &str) -> bool {
    matches!(state, "done" | "failed" | "canceled" | "interrupted")
}

pub fn spawn_watcher(app: AppHandle) {
    std::thread::spawn(move || {
        let mut prev: HashMap<String, String> = HashMap::new();
        let mut names: HashMap<String, String> = HashMap::new();
        let mut primed = false;
        let mut last_tip = String::new();
        let mut last_title = String::from("__init__");
        loop {
            std::thread::sleep(Duration::from_secs(2));
            let Some((port, token)) = daemon::runtime_conn() else {
                continue;
            };
            let url = format!("http://127.0.0.1:{port}/api/jobs");
            let resp = match ureq::get(&url)
                .set("X-Token", &token)
                .timeout(Duration::from_secs(2))
                .call()
            {
                Ok(r) => r,
                Err(_) => continue,
            };
            let body = match resp.into_string() {
                Ok(b) => b,
                Err(_) => continue,
            };
            let parsed: Value = match serde_json::from_str(&body) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let mut cur: HashMap<String, String> = HashMap::new();
            let mut active = 0usize;
            if let Some(list) = parsed.get("jobs").and_then(Value::as_array) {
                for j in list {
                    let Some(id) = j.get("id").and_then(Value::as_str) else {
                        continue;
                    };
                    let state = j.get("state").and_then(Value::as_str).unwrap_or_default();
                    if is_active(state) {
                        active += 1;
                    }
                    cur.insert(id.to_string(), state.to_string());
                    if let Some(n) = j.get("saveName").and_then(Value::as_str) {
                        names.insert(id.to_string(), n.to_string());
                    }
                }
            }
            // P2.2：托盘 tooltip 显示下载中的任务数量（复用本线程，不另开轮询）。
            // macOS 另把 ↓N 写在菜单栏图标旁，不悬停也能看到活跃任务数。
            let tip = if active > 0 {
                format!("拾流 · {active} 个任务下载中")
            } else {
                DEFAULT_TOOLTIP.to_string()
            };
            let title = if active > 0 {
                format!("↓{active}")
            } else {
                String::new()
            };
            if tip != last_tip || title != last_title {
                match app.tray_by_id("main-tray") {
                    Some(tray) => {
                        let tip_res = tray.set_tooltip(Some(tip.as_str()));
                        let title_res = tray.set_title(Some(title.as_str()));
                        match (tip_res, title_res) {
                            (Ok(_), Ok(_)) => {
                                eprintln!("[shell] 托盘状态已更新: tooltip={tip:?} title={title:?}");
                                last_tip = tip;
                                last_title = title;
                            }
                            (te, tt) => {
                                if let Err(e) = te {
                                    eprintln!("[shell] 托盘 tooltip 更新失败: {e}");
                                }
                                if let Err(e) = tt {
                                    eprintln!("[shell] 托盘标题更新失败: {e}");
                                }
                            }
                        }
                    }
                    None => {
                        eprintln!("[shell] 找不到托盘 main-tray，tooltip 不更新（本轮 active={active}）")
                    }
                }
            }
            if !primed {
                prev = cur;
                primed = true;
                continue;
            }
            for (id, state) in &cur {
                let was = prev.get(id);
                let transitioned = match was {
                    // 上次非终态、这次终态：正常完成路径。
                    Some(was_state) => !is_terminal(was_state),
                    // 上次没见过的任务直接处于终态（下载耗时短于轮询间隔）：也通知。
                    None => true,
                };
                if transitioned {
                    if let Some(title) = notify_state(state) {
                        let name = names.get(id).cloned().unwrap_or_else(|| id.clone());
                        if let Err(e) = app
                            .notification()
                            .builder()
                            .title(title)
                            .body(&name)
                            .show()
                        {
                            eprintln!("[shell] 通知发送失败: {e}");
                        }
                    }
                }
            }
            prev = cur;
        }
    });
}
