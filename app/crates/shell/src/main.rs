mod daemon;
mod deeplink;
mod menu;
mod notify;
mod pickdir;
mod playerwin;
mod tray;

use daemon::DaemonState;
use tauri::{Manager, RunEvent, WindowEvent};

fn main() {
    // 调试钩子：NM3U8DL_SHELL_NO_SINGLE=1 跳过单实例锁（允许带一个测试实例
    // 与正式实例并存）；NM3U8DL_SHELL_SELFTEST=pick 页面加载完后自动发出一次
    // 选目录信号（验证 fetch → protocol → 原生面板全链路，不依赖手点 UI）；
    // NM3U8DL_SHELL_SELFTEST=update 则驱动前端自动走「检查→下载→安装→重启」
    // 更新全链路（配合 NM3_UPDATE_ENDPOINT 指向本地静态服务器做端到端联调）。
    let no_single = std::env::var("NM3U8DL_SHELL_NO_SINGLE").as_deref() == Ok("1");
    let selftest_pick = std::env::var("NM3U8DL_SHELL_SELFTEST").as_deref() == Ok("pick");
    let selftest_update = std::env::var("NM3U8DL_SHELL_SELFTEST").as_deref() == Ok("update");

    let mut builder = tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_deep_link::init())
        // 应用内自动更新：检测/下载/安装逻辑全在前端 JS API，壳只负责注册插件。
        // 安装完成后由前端调 relaunch（plugin-process），壳的 RunEvent::Exit
        // 会正常回收 daemon，重启后任务记录完整、interrupted 任务可续传。
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init());
    if !no_single {
        builder = builder
            .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
                // 第二次双击 .app：只把已有窗口唤到前台，不再启动 daemon。
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.show();
                    let _ = win.set_focus();
                }
                // 冷启动深链（streamsnag:// 或旧名 nm3u8dl://）会把链接放在第二实例的
                // 命令行参数里，转发给主实例。
                for arg in &args {
                    if arg.starts_with("streamsnag://") || arg.starts_with("nm3u8dl://") {
                        deeplink::handle(app, arg);
                    }
                }
            }));
    }
    builder
        .plugin(tauri_plugin_notification::init())
        // P2.1 主通道：前端 fetch('nm3u8dl-shell://…pick…') 触发原生目录面板。
        // location.href + on_navigation 是 fetch 不可用时的备用通道。
        .register_uri_scheme_protocol(
            pickdir::SCHEME,
            |ctx, request| pickdir::handle_protocol(&ctx, &request),
        )
        .menu(|app| menu::build(app))
        .on_menu_event(|app, event| menu::handle(app, &event))
        .on_window_event(|window, event| {
            // 点红色关闭按钮 = 隐藏（下载继续），真正退出走菜单/托盘的「退出」。
            // 独立播放窗口例外：关闭就是关闭，不影响主窗口与下载。
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == playerwin::WINDOW_LABEL {
                    return;
                }
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .setup(move |app| {
            app.manage(DaemonState::default());
            let handle = app.handle().clone();
            deeplink::init(&handle);
            tray::build(&handle)?;
            notify::spawn_watcher(handle.clone());
            // 在后台线程里启动 daemon 并等待就绪，避免阻塞 Tauri 的事件循环。
            std::thread::spawn(move || {
                match daemon::start(&handle) {
                    Ok(url) => {
                        eprintln!("[shell] daemon 就绪，加载 {url}");
                        let handle2 = handle.clone();
                        // 窗口必须由 Rust 创建（而不是配置里写死），因为 on_navigation /
                        // on_page_load 这些钩子只能在 builder 上挂。创建窗口本身也要在主线程。
                        let _ = handle.run_on_main_thread(move || {
                            let Ok(parsed) = tauri::Url::parse(&url) else {
                                eprintln!("[shell] URL 解析失败: {url}");
                                return;
                            };
                            let nav_handle = handle2.clone();
                            let load_handle = handle2.clone();
                            let builder = tauri::webview::WebviewWindowBuilder::new(
                                &handle2,
                                "main",
                                tauri::WebviewUrl::External(parsed),
                            )
                            .title("拾流")
                            .inner_size(1200.0, 820.0)
                            .min_inner_size(960.0, 640.0)
                            .center()
                            .resizable(true)
                            .visible(false)
                            // 关掉 Tauri 自带的拖拽接管，让 HTML5 drop 事件到达页面，
                            // 前端才能接收拖进来的 .m3u8/.mpd 文件。
                            .disable_drag_drop_handler()
                            // P2.1：拦截前端发出的 nm3u8dl-shell://pick 信号 → 弹原生目录面板。
                            .on_navigation(move |u| pickdir::intercept(&nav_handle, u))
                            // 自测标记要在页面脚本运行前就位（on_page_load 的 eval 晚于
                            // React 首挂载，effect 会错过它），所以走 initialization_script。
                            .initialization_script(if selftest_update {
                                "window.__nm3Selftest = 'update';".to_string()
                            } else {
                                String::new()
                            })
                            // 页面加载完注入 shell 标记 + 消费冷启动深链。
                            .on_page_load(move |webview, payload| {
                                if matches!(
                                    payload.event(),
                                    tauri::webview::PageLoadEvent::Finished
                                ) {
                                    eprintln!(
                                        "[shell] 页面加载完成，注入 __nm3Shell 标记: {}",
                                        payload.url()
                                    );
                                    let _ = webview.eval("window.__nm3Shell = true");
                                    if selftest_pick {
                                        let _ = webview.eval(
                                            "fetch('nm3u8dl-shell://localhost/pick?initial=' + encodeURIComponent('/tmp')).catch(function(e){ window.location.href = 'nm3u8dl-shell://pick?initial=' + encodeURIComponent('/tmp'); })",
                                        );
                                    }
                                    deeplink::consume_startup(&load_handle);
                                }
                            });
                            match builder.build() {
                                Ok(win) => {
                                    if let Ok(marker) = std::env::var("NM3U8DL_SHELL_NAV_MARKER")
                                    {
                                        let _ = std::fs::write(&marker, &url);
                                    }
                                    let _ = win.show();
                                    let _ = win.set_focus();
                                }
                                Err(e) => {
                                    eprintln!("[shell] 创建主窗口失败: {e}");
                                    handle2.exit(1);
                                }
                            }
                        });
                    }
                    Err(e) => {
                        eprintln!("[shell] daemon 启动失败: {e}");
                        let _ = handle.exit(1);
                    }
                }
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("构建 Tauri 应用失败")
        .run(|app, event| match event {
            // 任何退出路径（菜单退出 / Cmd+Q / Dock 右键退出）都先回收 daemon。
            RunEvent::ExitRequested { .. } => daemon::stop(app),
            // Dock 图标点击（窗口可能被隐藏了）：唤回主窗口。
            RunEvent::Reopen { .. } => {
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.show();
                    let _ = win.set_focus();
                }
            }
            _ => {}
        });
}
