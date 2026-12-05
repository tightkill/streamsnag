//! 下载进度上报。
//!
//! 内核与 ffmpeg 的更新都是"阻塞式下载"，没有结构化进度输出，所以统一用**文件大小轮询**
//! （和任务下载同一套思路）：每 300ms 量一次目标文件，算出百分比与瞬时速度推给前端。
//! 好处是跨实现稳定 —— 换成 curl / ureq / 将来别的下载器都不用改这里。

use crate::state::AppState;
use serde_json::json;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct Poller {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Poller {
    /// 开始轮询 `path` 的字节数并推 `transfer` 事件；`total == 0` 时百分比按 0 处理。
    pub fn start(st: AppState, scope: &'static str, path: PathBuf, total: u64) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let handle = std::thread::spawn(move || {
            let mut last_bytes = 0u64;
            let mut last_t = Instant::now();
            while !flag.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(300));
                let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                let now = Instant::now();
                let dt = now.duration_since(last_t).as_secs_f64().max(0.001);
                let speed = (bytes.saturating_sub(last_bytes)) as f64 / dt;
                last_bytes = bytes;
                last_t = now;
                let percent = if total > 0 {
                    ((bytes as f64 / total as f64) * 100.0).clamp(0.0, 100.0)
                } else {
                    0.0
                };
                st.emit(json!({
                    "type": "transfer",
                    "scope": scope,
                    "stage": "downloading",
                    "bytes": bytes,
                    "totalBytes": total,
                    "percent": percent,
                    "speed": speed,
                }));
            }
        });
        Self {
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for Poller {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// 推一条阶段事件（下载 → 校验 → 解压 → 完成），前端据此显示文案。
pub fn stage(st: &AppState, scope: &str, stage: &str, message: &str) {
    st.emit(json!({
        "type": "transfer",
        "scope": scope,
        "stage": stage,
        "message": message,
    }));
}

/// 收尾：把进度推到 100% 并标记结束，避免前端残留"下载中"。
pub fn finish(st: &AppState, scope: &str, ok: bool, message: &str) {
    st.emit(json!({
        "type": "transfer",
        "scope": scope,
        "stage": if ok { "done" } else { "failed" },
        "percent": if ok { 100.0 } else { 0.0 },
        "message": message,
    }));
}
