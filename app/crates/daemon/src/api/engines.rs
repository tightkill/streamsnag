//! 引擎状态与安装引导：统一检查 N_m3u8DL-RE / ffmpeg / aria2，
//! 并为 aria2 提供「Homebrew 一键安装」与「导入本地 aria2c」两条引导路径。

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use axum::extract::State;
use axum::Json;
use base64::Engine as _;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn brew_binary() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("HOMEBREW_BREW_FILE") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    for candidate in [
        "/opt/homebrew/bin/brew",
        "/usr/local/bin/brew",
        "/home/linuxbrew/.linuxbrew/bin/brew",
    ] {
        let path = PathBuf::from(candidate);
        if path.is_file() {
            return Some(path);
        }
    }
    let path_var = std::env::var("PATH").ok()?;
    path_var
        .split(':')
        .map(|dir| Path::new(dir).join("brew"))
        .find(|path| path.is_file())
}

fn kernel_status(st: &AppState) -> Value {
    let path = st.kernel_bin();
    json!({
        "ready": path.is_some() && st.kernel_version().is_some(),
        "path": path.map(|p| p.display().to_string()),
        "version": st.kernel_version(),
    })
}

fn ffmpeg_status(st: &AppState) -> Value {
    let path = crate::kernel::args::ffmpeg_bin(&st.cfg.data_dir, st.kernel_bin().as_deref());
    let report = crate::sysinfo::ffmpeg_report(path.as_deref());
    json!({
        "ready": path.is_some(),
        "path": report.path,
        "arch": report.arch,
        "version": report.version,
        "needsRosetta": report.needs_rosetta,
        "native": report.arch.as_deref() == Some(crate::sysinfo::host_arch()),
    })
}

/// `GET /api/engines`：给「引擎与引导」页面用的统一状态。
pub async fn status(State(st): State<AppState>) -> Json<Value> {
    let aria2 = st.aria2.binary_status();
    let brew = brew_binary();
    Json(json!({
        "kernel": kernel_status(&st),
        "ffmpeg": ffmpeg_status(&st),
        "aria2": {
            "ready": aria2.path.is_some(),
            "path": aria2.path.map(|p| p.display().to_string()),
            "version": aria2.version,
            "running": aria2.running,
            "managedPath": st.cfg.data_dir.join("bin/aria2c").display().to_string(),
        },
        "brew": {
            "available": brew.is_some(),
            "path": brew.map(|p| p.display().to_string()),
        },
        "dataDir": st.cfg.data_dir.display().to_string(),
        "hostArch": crate::sysinfo::host_arch(),
    }))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportAria2Req {
    #[serde(default)]
    pub file_name: Option<String>,
    pub content_base64: String,
}

/// 校验一个候选 aria2c 是否可执行且确实是 aria2。
fn probe_aria2(binary: &Path) -> Result<String, String> {
    let output = Command::new(binary)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("无法执行所选文件：{e}"))?;
    let text = String::from_utf8_lossy(&output.stdout);
    let first = text.lines().next().unwrap_or("");
    if !output.status.success() || !first.to_ascii_lowercase().contains("aria2 version") {
        return Err("所选文件不是可用的 aria2c（--version 未输出 aria2 version）".into());
    }
    Ok(first
        .split_whitespace()
        .last()
        .unwrap_or("unknown")
        .to_string())
}

/// `POST /api/engines/aria2/import`：把用户选择的 aria2c 二进制复制到数据目录 `bin/aria2c`。
pub async fn import_aria2(
    State(st): State<AppState>,
    Json(req): Json<ImportAria2Req>,
) -> ApiResult<Json<Value>> {
    let trimmed = req.content_base64.trim();
    if trimmed.is_empty() {
        return Err(ApiError::BadRequest("没有收到二进制内容".into()));
    }
    // 上限 96MB（base64 前）
    if trimmed.len() > 96 * 1024 * 1024 / 3 * 4 {
        return Err(ApiError::BadRequest("文件过大（上限 96MB）".into()));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(trimmed)
        .map_err(|_| ApiError::BadRequest("文件内容不是合法 base64".into()))?;
    let bin_dir = st.cfg.data_dir.join("bin");
    let file_name = req.file_name;
    tokio::task::spawn_blocking(move || -> Result<Value, String> {
        std::fs::create_dir_all(&bin_dir).map_err(|e| format!("创建 bin 目录失败：{e}"))?;
        let tmp = bin_dir.join(format!(".aria2c-import-{}", uuid::Uuid::new_v4()));
        std::fs::write(&tmp, &bytes).map_err(|e| format!("写入临时文件失败：{e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755));
        }
        let version = match probe_aria2(&tmp) {
            Ok(version) => version,
            Err(error) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(error);
            }
        };
        let dest = bin_dir.join("aria2c");
        // 替换旧文件：先备份再 rename，失败时恢复
        let backup = bin_dir.join(".aria2c.old");
        let _ = std::fs::remove_file(&backup);
        let had_old = dest.exists();
        if had_old {
            std::fs::rename(&dest, &backup).map_err(|e| format!("备份旧 aria2c 失败：{e}"))?;
        }
        if let Err(e) = std::fs::rename(&tmp, &dest) {
            if had_old {
                let _ = std::fs::rename(&backup, &dest);
            }
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("安装 aria2c 失败：{e}"));
        }
        let _ = std::fs::remove_file(&backup);
        Ok(json!({
            "ok": true,
            "path": dest.display().to_string(),
            "version": version,
            "fileName": file_name,
        }))
    })
    .await
    .map_err(|e| ApiError::Internal(format!("导入任务失败: {e}")))?
    .map_err(ApiError::BadRequest)
    .map(|value| {
        st.aria2.invalidate_binary_cache();
        Json(value)
    })
}

/// `POST /api/engines/aria2/brew`：检测到 Homebrew 时执行 `brew install aria2`。
pub async fn install_aria2_brew(State(st): State<AppState>) -> ApiResult<Json<Value>> {
    // 已经可用就直接返回，避免多余地跑 brew
    let existing = st.aria2.binary_status();
    if let Some(path) = existing.path {
        return Ok(Json(json!({
            "ok": true,
            "alreadyInstalled": true,
            "path": path.display().to_string(),
            "version": existing.version,
        })));
    }
    let brew = brew_binary().ok_or_else(|| {
        ApiError::BadRequest(
            "未检测到 Homebrew：请先安装 Homebrew（https://brew.sh），或在下方导入 aria2c 二进制".into(),
        )
    })?;
    let log_dir = st.cfg.data_dir.join("tmp-install");
    std::fs::create_dir_all(&log_dir)?;
    let log_path = log_dir.join("brew-aria2.log");
    let log_path_clone = log_path.clone();
    let result = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let log = std::fs::File::create(&log_path_clone).map_err(|e| format!("创建日志失败：{e}"))?;
        let log_err = log.try_clone().map_err(|e| format!("创建日志失败：{e}"))?;
        let path_env = format!(
            "{}:{}",
            brew.parent().map(|p| p.display().to_string()).unwrap_or_default(),
            std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin:/usr/sbin:/sbin".to_string())
        );
        let mut child = Command::new(&brew)
            .arg("install")
            .arg("aria2")
            .env("PATH", path_env)
            .env("HOMEBREW_NO_AUTO_UPDATE", "1")
            .env("HOMEBREW_NO_INSTALL_CLEANUP", "1")
            .env("HOMEBREW_NO_ENV_HINTS", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::from(log))
            .stderr(Stdio::from(log_err))
            .spawn()
            .map_err(|e| format!("启动 brew 失败：{e}"))?;
        let started = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    let tail = read_tail(&log_path_clone, 2000);
                    if !status.success() {
                        return Err(format!(
                            "brew install aria2 失败（退出码 {status:?}）：{tail}"
                        ));
                    }
                    break;
                }
                Ok(None) => {
                    if started.elapsed() > Duration::from_secs(600) {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err("brew install aria2 超时（10 分钟）".into());
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
                Err(e) => return Err(format!("等待 brew 失败：{e}")),
            }
        }
        let path = crate::aria2::resolve_binary_from_paths_only()
            .ok_or_else(|| "brew 执行完成，但仍找不到 aria2c（可尝试重新检测或重启应用）".to_string())?;
        let version = crate::aria2::version_of(&path);
        Ok(json!({
            "ok": true,
            "alreadyInstalled": false,
            "path": path.display().to_string(),
            "version": version,
            "logTail": read_tail(&log_path_clone, 400),
        }))
    })
    .await
    .map_err(|e| ApiError::Internal(format!("安装线程失败: {e}")))?
    .map_err(ApiError::Upstream)?;
    st.aria2.invalidate_binary_cache();
    Ok(Json(result))
}

fn read_tail(path: &Path, max_chars: usize) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        text
    } else {
        chars[chars.len() - max_chars..].iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_rejects_non_aria2_file() {
        let path = std::env::temp_dir().join(format!("not-aria2-{}", std::process::id()));
        std::fs::write(&path, b"#!/bin/sh\necho hello\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let result = probe_aria2(&path);
        let _ = std::fs::remove_file(&path);
        assert!(result.is_err());
    }
}
