//! 原生菜单栏。菜单动作不经过 Tauri IPC，而是 `eval` 调用前端暴露的
//! `window.__nm3Menu(action)` 钩子（App.tsx 里定义），绕开 Tauri 2 对
//! remote origin IPC 的 ACL 限制。

use tauri::menu::{MenuBuilder, MenuItem, PredefinedMenuItem, SubmenuBuilder};
use tauri::{AppHandle, Manager, Runtime};

/// 菜单事件统一处理：应用菜单与托盘菜单共用。
pub fn handle<R: Runtime>(app: &AppHandle<R>, event: &tauri::menu::MenuEvent) {
    match event.id().as_ref() {
        // 真正退出：走 ExitRequested → 回收 daemon。
        "app-quit" => {
            app.exit(0);
            return;
        }
        "tray-show" => {
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.show();
                let _ = win.set_focus();
            }
            return;
        }
        _ => {}
    }
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    let action = match event.id().as_ref() {
        "new-task" => Some("new"),
        "open-settings" => Some("settings"),
        _ => None,
    };
    if let Some(action) = action {
        // 先唤回窗口再触发动作，否则用户看不到弹窗。
        let _ = win.show();
        let _ = win.set_focus();
        let js = format!(
            "window.__nm3Menu && window.__nm3Menu('{}')",
            action.replace('\\', "\\\\").replace('\'', "\\'")
        );
        if let Err(e) = win.eval(&js) {
            eprintln!("[shell] 菜单钩子注入失败: {e}");
        }
    }
}

/// 构建 macOS 应用菜单。
pub fn build<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<tauri::menu::Menu<R>> {
    let quit = MenuItem::with_id(app, "app-quit", "退出拾流", true, Some("CmdOrCtrl+Q"))?;
    let new_task = MenuItem::with_id(app, "new-task", "新建任务", true, Some("CmdOrCtrl+N"))?;
    let settings = MenuItem::with_id(app, "open-settings", "设置", true, Some("CmdOrCtrl+,"))?;
    let hide = PredefinedMenuItem::hide(app, None)?;
    let hide_others = PredefinedMenuItem::hide_others(app, None)?;
    let show_all = PredefinedMenuItem::show_all(app, None)?;

    let app_menu = SubmenuBuilder::new(app, "拾流")
        .about(None)
        .separator()
        .item(&hide)
        .item(&hide_others)
        .item(&show_all)
        .separator()
        .item(&quit)
        .build()?;

    let file_menu = SubmenuBuilder::new(app, "文件")
        .item(&new_task)
        .separator()
        .item(&settings)
        .build()?;

    // 关键：WKWebView 里 ⌘C/⌘V/⌘X 等快捷键依赖响应链上的标准编辑菜单项。
    // 自定义菜单若没有这个子菜单，输入框的复制粘贴全部失效。
    let edit_menu = SubmenuBuilder::new(app, "编辑")
        .undo()
        .redo()
        .separator()
        .cut()
        .copy()
        .paste()
        .select_all()
        .build()?;

    let window_menu = SubmenuBuilder::new(app, "窗口")
        .minimize()
        .bring_all_to_front()
        .separator()
        .close_window()
        .build()?;

    let menu = MenuBuilder::new(app)
        .item(&app_menu)
        .item(&file_menu)
        .item(&edit_menu)
        .item(&window_menu)
        .build()?;

    Ok(menu)
}

/// 托盘菜单（不含应用级预定义项）。
pub fn build_tray<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<tauri::menu::Menu<R>> {
    let show = MenuItem::with_id(app, "tray-show", "显示主窗口", true, None::<&str>)?;
    let new_task = MenuItem::with_id(app, "new-task", "新建任务", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "open-settings", "设置", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "app-quit", "退出", true, None::<&str>)?;
    MenuBuilder::new(app)
        .item(&show)
        .separator()
        .item(&new_task)
        .item(&settings)
        .separator()
        .item(&quit)
        .build()
}
