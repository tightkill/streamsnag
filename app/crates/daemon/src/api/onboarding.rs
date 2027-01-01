use crate::error::{ApiError, ApiResult};
use crate::settings::{self, Settings};
use crate::state::{now_ms, AppState};
use axum::extract::State;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn snapshot(st: &AppState) -> Settings {
    st.settings.lock().map(|s| s.clone()).unwrap_or_default()
}

fn effective_save_dir(st: &AppState, settings: &Settings) -> PathBuf {
    let configured = settings.storage.default_save_dir.trim();
    if configured.is_empty() {
        st.cfg.home().join("Movies")
    } else {
        PathBuf::from(configured)
    }
}

/// 目录是否可写：真写一个临时文件再删，比看权限位可靠（macOS 的 TCC 权限不体现在 mode 上）。
fn dir_status(path: &Path) -> Value {
    let exists = path.is_dir();
    let probe = path.join(format!(".nm3u8dl-write-test-{}", std::process::id()));
    let writable = exists
        && std::fs::write(&probe, b"").is_ok()
        && std::fs::remove_file(&probe).is_ok();
    json!({
        "path": path.display().to_string(),
        "exists": exists,
        "writable": writable,
        "ready": exists && writable,
    })
}

fn persist(st: &AppState, settings: &Settings) -> ApiResult<()> {
    settings::save(&st.cfg.data_dir, settings)?;
    if let Ok(mut current) = st.settings.lock() {
        *current = settings.clone();
    }
    Ok(())
}

/// 首启引导状态：内核 / ffmpeg / 保存目录三者是否就绪，以及引导是否已 dismissed。
pub async fn status(State(st): State<AppState>) -> Json<Value> {
    let settings = snapshot(&st);
    let kernel = st.kernel_bin();
    let ffmpeg = crate::kernel::args::ffmpeg_bin(&st.cfg.data_dir, kernel.as_deref());
    let ffmpeg_report = crate::sysinfo::ffmpeg_report(ffmpeg.as_deref());
    let native = ffmpeg_report.arch.as_deref() == Some(crate::sysinfo::host_arch());
    let save_dir = dir_status(&effective_save_dir(&st, &settings));
    let onboarding = &settings.onboarding;

    let kernel_ready = kernel.is_some() && st.kernel_version().is_some();
    // 有 x86_64 版也能跑（Rosetta），但引导里仍标记为「建议换原生版」。
    let ffmpeg_ready = ffmpeg.is_some();
    let aria2 = st.aria2.binary_status();
    let aria2_ready = aria2.path.is_some();
    let save_dir_ready = save_dir["ready"].as_bool().unwrap_or(false);
    // 每种下载类型依赖不同引擎：没有流媒体内核时，aria2 仍可完成 HTTP/BT 下载。
    let ready = save_dir_ready && (kernel_ready || aria2_ready);

    Json(json!({
        "completed": onboarding.completed,
        "skippedAt": onboarding.skipped_at,
        "completedAt": onboarding.completed_at,
        "dismissed": onboarding.dismissed(),
        "ready": ready,
        "steps": {
            "kernel": {
                "ready": kernel_ready,
                "path": kernel.map(|p| p.display().to_string()),
                "version": st.kernel_version(),
            },
            "ffmpeg": {
                "ready": ffmpeg_ready,
                "path": ffmpeg_report.path,
                "arch": ffmpeg_report.arch,
                "version": ffmpeg_report.version,
                "needsRosetta": ffmpeg_report.needs_rosetta,
                "native": native,
            },
            "aria2": {
                "ready": aria2_ready,
                "path": aria2.path.map(|p| p.display().to_string()),
                "version": aria2.version,
                "running": aria2.running,
            },
            "saveDir": save_dir,
        },
    }))
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PrepareDirReq {
    /// 缺省用当前生效目录（未配置时为 ~/Movies）
    pub path: Option<String>,
}

/// 创建并设为默认保存目录（只允许主目录与 /Volumes，与 /api/fs 一致）。
pub async fn prepare_dir(
    State(st): State<AppState>,
    Json(req): Json<PrepareDirReq>,
) -> ApiResult<Json<Value>> {
    let mut settings = snapshot(&st);
    let target = match req.path.map(|p| p.trim().to_string()).filter(|p| !p.is_empty()) {
        Some(p) => PathBuf::from(p),
        None => effective_save_dir(&st, &settings),
    };
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| ApiError::BadRequest("路径没有父目录".into()))?;
    let canon_parent = parent.canonicalize().map_err(|_| {
        ApiError::BadRequest(format!("父目录不存在: {}", parent.display()))
    })?;
    let home = st.cfg.home();
    if !crate::api::fsbrowse::allowed(&canon_parent, &home) {
        return Err(ApiError::BadRequest(
            "只允许在主目录与 /Volumes 下创建保存目录".into(),
        ));
    }
    if target.exists() && !target.is_dir() {
        return Err(ApiError::BadRequest("这个路径不是目录".into()));
    }
    std::fs::create_dir_all(&target)?;
    let status = dir_status(&target);
    if !status["ready"].as_bool().unwrap_or(false) {
        return Err(ApiError::BadRequest(format!(
            "目录不可写: {}",
            target.display()
        )));
    }

    settings.storage.default_save_dir = target.display().to_string();
    persist(&st, &settings)?;
    Ok(Json(json!({ "ok": true, "saveDir": status })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionReq {
    /// complete | skip | reset
    pub action: String,
}

/// 引导状态变更：完成 / 跳过 / 重新运行。
pub async fn action(
    State(st): State<AppState>,
    Json(req): Json<ActionReq>,
) -> ApiResult<Json<Value>> {
    let mut settings = snapshot(&st);
    let at = now_ms();
    match req.action.as_str() {
        "complete" => {
            settings.onboarding.completed = true;
            settings.onboarding.completed_at = Some(at);
            settings.onboarding.skipped_at = None;
        }
        "skip" => {
            settings.onboarding.completed = false;
            settings.onboarding.completed_at = None;
            settings.onboarding.skipped_at = Some(at);
        }
        "reset" => settings.onboarding = Default::default(),
        other => {
            return Err(ApiError::BadRequest(format!(
                "未知操作 {other}，只支持 complete / skip / reset"
            )))
        }
    }
    persist(&st, &settings)?;
    Ok(Json(json!({
        "ok": true,
        "completed": settings.onboarding.completed,
        "skippedAt": settings.onboarding.skipped_at,
        "completedAt": settings.onboarding.completed_at,
        "dismissed": settings.onboarding.dismissed(),
    })))
}
