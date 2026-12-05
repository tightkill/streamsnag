//! .app 启动器模式：与主进程共用同一个二进制。
//!
//! Finder 双击 .app 时进入这里；它负责拉起真正的 daemon 子进程、等待
//! `runtime.json` 就绪后打开浏览器，并在收到 SIGTERM/SIGINT（退出 app）时
//! 把子进程一起带走。这样 .app 里只放一个二进制，没有额外的运行时依赖。

use crate::config::Args;
use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Debug, Deserialize)]
struct RuntimeInfo {
    port: u16,
    token: Option<String>,
    pid: Option<u32>,
    url: Option<String>,
}

/// 从 .app bundle 里启动时自动进入启动器模式，无需 launcher 脚本或环境变量。
pub fn is_bundled() -> bool {
    std::env::current_exe()
        .map(|p| p.to_string_lossy().contains("/Contents/MacOS/"))
        .unwrap_or(false)
}

fn process_alive(pid: u32) -> bool {
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

fn read_runtime(path: &Path) -> Option<RuntimeInfo> {
    let raw = std::fs::read(path).ok()?;
    serde_json::from_slice(&raw).ok()
}

fn open_browser(url: &str) {
    if let Err(e) = Command::new("open").arg(url).spawn() {
        tracing::warn!("自动打开浏览器失败: {e}；请手动访问 {url}");
    }
}

fn pass_through(out: &mut Vec<String>, flag: &str, value: Option<String>) {
    if let Some(value) = value {
        out.push(flag.to_string());
        out.push(value);
    }
}

pub async fn run(args: &Args) -> Result<()> {
    let data_dir = args.effective_data_dir()?;
    std::fs::create_dir_all(&data_dir)?;
    let runtime_path = data_dir.join("runtime.json");

    // 已经有一个 daemon 在跑（可能是手动启动的）：直接开浏览器，不重复拉进程。
    if let Some(info) = read_runtime(&runtime_path) {
        if let Some(pid) = info.pid {
            if pid != std::process::id() && process_alive(pid) {
                if let Some(url) = info.url.clone() {
                    tracing::info!("复用已运行的 daemon（pid={pid}）");
                    open_browser(&url);
                    return Ok(());
                }
            }
        }
    }
    // 旧 runtime.json 里的 pid 已经不在了，删掉避免误读。
    let _ = std::fs::remove_file(&runtime_path);

    let exe = std::env::current_exe().context("无法确定当前可执行文件")?;
    let mut child_args: Vec<String> = vec!["--daemon".to_string(), "--no-open".to_string()];
    if args.port > 0 {
        pass_through(&mut child_args, "--port", Some(args.port.to_string()));
    }
    let data_arg = args
        .data_dir
        .as_ref()
        .map(|p| p.display().to_string())
        .or_else(|| std::env::var("NM3U8DL_DATA_DIR").ok().filter(|s| !s.trim().is_empty()));
    pass_through(&mut child_args, "--data-dir", data_arg);
    pass_through(
        &mut child_args,
        "--kernel",
        args.kernel.as_ref().map(|p| p.display().to_string()),
    );

    let mut child = tokio::process::Command::new(&exe)
        .args(&child_args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("启动 daemon 子进程失败")?;
    let pid = child.id().unwrap_or_default();
    tracing::info!("已从 .app 启动 daemon 子进程 pid={pid}");

    // 等子进程写出自己的 runtime.json（含 token 的完整 URL）。
    let mut url: Option<String> = None;
    for _ in 0..200 {
        if let Some(info) = read_runtime(&runtime_path) {
            if info.pid == Some(pid) && info.port > 0 {
                url = info.url.clone().or_else(|| {
                    info.token.as_ref().map(|token| {
                        format!("http://127.0.0.1:{}/?token={}", info.port, token)
                    })
                });
                if url.is_some() {
                    break;
                }
            }
        }
        if child.try_wait()?.is_some() {
            bail!("daemon 子进程提前退出，请查看数据目录中的 runtime.json");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let Some(url) = url else {
        terminate(&mut child).await;
        bail!("等待 daemon 就绪超时（20 秒）");
    };
    open_browser(&url);

    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut interrupt =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
    tokio::select! {
        status = child.wait() => {
            tracing::info!("daemon 子进程退出: {:?}", status?);
            Ok(())
        }
        _ = term.recv() => {
            tracing::info!("收到 SIGTERM，正在终止 daemon 子进程");
            terminate(&mut child).await;
            Ok(())
        }
        _ = interrupt.recv() => {
            tracing::info!("收到 SIGINT，正在终止 daemon 子进程");
            terminate(&mut child).await;
            Ok(())
        }
    }
}

async fn terminate(child: &mut tokio::process::Child) {
    let Some(pid) = child.id() else { return };
    unsafe {
        libc::kill(pid as i32, libc::SIGTERM);
    }
    match tokio::time::timeout(Duration::from_secs(3), child.wait()).await {
        Ok(_) => {}
        Err(_) => {
            unsafe {
                libc::kill(pid as i32, libc::SIGKILL);
            }
            let _ = child.wait().await;
        }
    }
}
