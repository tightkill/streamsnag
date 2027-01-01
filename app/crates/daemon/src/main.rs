mod api;
mod app_mode;
mod aria2;
mod aria2_runner;
mod auth;
mod config;
mod decrypt;
mod error;
mod hls;
mod kernel;
mod magnet;
mod model;
mod net;
mod proxy;
mod scheduler;
mod settings;
mod state;
mod store;
mod text;
mod torrent;
mod trackers;
mod transfer;
mod sysinfo;

use std::sync::Arc;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let args = config::Args::parse();
    // .app 双击启动：本进程只做启动器，真正的服务跑在子进程里。
    if !args.force_daemon && (args.app_mode || app_mode::is_bundled()) {
        return app_mode::run(&args).await;
    }
    let cfg = Arc::new(config::AppConfig::boot(&args)?);

    if args.print_token {
        println!("{}", cfg.token);
        return Ok(());
    }

    let st = state::AppState::new(cfg.clone());

    // 关键：在这里把 fd 软上限提上去。之后 spawn 的内核与 ffmpeg 会继承。
    {
        let target = st.settings.lock().map(|s| s.limits.nofile).unwrap_or(0);
        let before = sysinfo::fd_limit();
        match sysinfo::raise_nofile(target) {
            Ok(after) => tracing::info!(
                "文件句柄上限: soft {} -> {}（hard {}）",
                before.soft,
                after,
                if before.hard == u64::MAX { "unlimited".to_string() } else { before.hard.to_string() }
            ),
            Err(e) => tracing::warn!("提升文件句柄上限失败（继续使用 {}）: {e}", before.soft),
        }
    }
    if st.kernel_bin().is_none() {
        tracing::warn!("未找到 N_m3u8DL-RE 内核，请用 --kernel 指定或先安装");
    }
    match crate::kernel::args::ffmpeg_bin(&st.cfg.data_dir, st.kernel_bin().as_deref()) {
        Some(p) => {
            let info = sysinfo::ffmpeg_report(Some(&p));
            if info.needs_rosetta {
                tracing::warn!(
                    "ffmpeg 是 x86_64 版本（{}），在 Apple Silicon 上走 Rosetta，混流会明显变慢；建议装 arm64 原生版",
                    p.display()
                );
            } else {
                tracing::info!("ffmpeg: {} ({})", p.display(), info.arch.unwrap_or_default());
            }
        }
        None => tracing::warn!("未找到 ffmpeg，混流/合并会失败，请安装或放到 <data-dir>/bin/ffmpeg"),
    }

    let app = api::router(st.clone());
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", cfg.port)).await?;
    let addr = listener.local_addr()?;
    st.bind_port(addr.port());
    let url = format!("http://127.0.0.1:{}/?token={}", addr.port(), cfg.token);

    let info = config::RuntimeInfo {
        port: addr.port(),
        token: cfg.token.clone(),
        pid: std::process::id(),
        url: url.clone(),
        kernel: st.kernel_bin().map(|p| p.display().to_string()),
        kernel_version: st.kernel_version(),
    };
    cfg.write_runtime(&info)?;

    tracing::info!("守护进程已启动: {url}");
    tracing::info!(
        "内核: {}",
        st.kernel_version().unwrap_or_else(|| "未就绪".into())
    );
    // 启动时按设置把未完成的任务重新排队（默认关闭，避免开机就偷偷跑流量）
    {
        let auto = st.settings.lock().map(|s| s.jobs.auto_resume).unwrap_or(false);
        if auto {
            let pending: Vec<String> = st
                .jobs
                .lock()
                .map(|m| {
                    m.values()
                        .filter(|j| j.state == "interrupted")
                        .map(|j| j.id.clone())
                        .collect()
                })
                .unwrap_or_default();
            if !pending.is_empty() {
                tracing::info!("自动续传 {} 个未完成任务", pending.len());
                for id in pending {
                    st.enqueue(&id);
                }
                scheduler::pump(&st);
            }
        }
    }

    // 动态 Tracker 列表：启动后按需刷新，之后每 15 分钟检查一次是否到期。
    {
        let st_bg = st.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            loop {
                let settings = st_bg
                    .settings
                    .lock()
                    .map(|s| s.clone())
                    .unwrap_or_default();
                if st_bg.trackers.needs_refresh(&settings.p2p) {
                    if let Err(e) = st_bg.trackers.refresh(&settings, false).await {
                        tracing::warn!("自动刷新 Tracker 列表失败: {e:#}");
                    }
                }
                tokio::time::sleep(std::time::Duration::from_secs(15 * 60)).await;
            }
        });
    }

    if args.open {
        let _ = std::process::Command::new("open").arg(&url).spawn();
    }

    let result = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await;
    let _ = st.aria2.save_session().await;
    st.aria2.shutdown().await;
    result?;
    Ok(())
}

async fn shutdown_signal() {
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("注册 SIGTERM 处理器");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = terminate.recv() => {}
    }
}
