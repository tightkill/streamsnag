use crate::error::{ApiError, ApiResult};
use crate::kernel::{self, manager};
use crate::state::AppState;
use axum::extract::State;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

pub async fn list(State(st): State<AppState>) -> Json<Value> {
    let kernels_dir = st.cfg.kernels_dir();
    Json(json!({
        "rid": kernel::target_rid(),
        "current": manager::current_version(&kernels_dir),
        "active": {
            "path": st.kernel_bin().map(|p| p.display().to_string()),
            "version": st.kernel_version(),
        },
        "installed": manager::list_installed(&kernels_dir),
        "kernelsDir": kernels_dir.display().to_string(),
        "repo": "https://github.com/nilaoda/N_m3u8DL-RE",
    }))
}

fn settings_snapshot(st: &AppState) -> crate::settings::Settings {
    st.settings.lock().map(|s| s.clone()).unwrap_or_default()
}

pub async fn check(State(st): State<AppState>) -> ApiResult<Json<Value>> {
    let settings = settings_snapshot(&st);
    let release = tokio::task::spawn_blocking(move || manager::check_latest(&settings))
        .await
        .map_err(|e| ApiError::Internal(format!("检查更新线程失败: {e}")))?
        .map_err(|e| ApiError::Upstream(format!("检查更新失败: {e:#}")))?;

    let current = st.kernel_version();
    let update_available = match (&release, &current) {
        (Some(rel), Some(cur)) => {
            let tag = rel.tag.trim_start_matches('v');
            let short = tag.split('-').next().unwrap_or(tag);
            !cur.starts_with(short)
        }
        (Some(_), None) => true,
        _ => false,
    };

    let label = crate::proxy::resolve(
        &format!("https://api.github.com/repos/{}/releases", manager::REPO),
        &settings_snapshot(&st),
    )
    .choice
    .label();

    Ok(Json(json!({
        "release": release,
        "current": current,
        "updateAvailable": update_available,
        "proxy": label,
    })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallReq {
    #[serde(default)]
    pub release: Option<manager::ReleaseInfo>,
    #[serde(default)]
    pub version: Option<String>,
}

pub async fn install(
    State(st): State<AppState>,
    Json(req): Json<InstallReq>,
) -> ApiResult<Json<Value>> {
    let rel = match req.release {
        Some(r) => r,
        None => {
            let settings = settings_snapshot(&st);
            tokio::task::spawn_blocking(move || manager::check_latest(&settings))
            .await
            .map_err(|e| ApiError::Internal(format!("线程失败: {e}")))?
            .map_err(|e| ApiError::Upstream(format!("检查更新失败: {e:#}")))?
            .ok_or_else(|| ApiError::Upstream("没有找到匹配本机架构的 release 资产".into()))?
        }
    };

    st.emit(json!({ "type": "kernel.install", "stage": "downloading", "asset": rel.asset_name }));
    crate::transfer::stage(&st, "kernel", "downloading", "正在下载内核…");

    let kernels_dir = st.cfg.kernels_dir();
    let settings = settings_snapshot(&st);
    let st_dl = st.clone();
    let result = tokio::task::spawn_blocking(move || {
        // 下载用 ureq 自己读流，进度直接从读到的字节数推出去
        manager::install(&kernels_dir, &rel, &settings, &|stage, done, total| {
            let percent = if total > 0 {
                ((done as f64 / total as f64) * 100.0).clamp(0.0, 100.0)
            } else {
                0.0
            };
            match stage {
                "downloading" => st_dl.emit(json!({
                    "type": "transfer", "scope": "kernel", "stage": "downloading",
                    "bytes": done, "totalBytes": total, "percent": percent,
                })),
                other => crate::transfer::stage(&st_dl, "kernel", other, match other {
                    "verifying" => "正在校验签名…",
                    "extracting" => "正在解压…",
                    _ => "正在安装…",
                }),
            }
        })
    })
    .await
    .map_err(|e| ApiError::Internal(format!("线程失败: {e}")))?;

    match result {
        Ok(version) => {
            st.set_kernel(Some(st.cfg.kernels_dir().join("current/N_m3u8DL-RE")));
            crate::transfer::finish(&st, "kernel", true, &format!("内核 {version} 已启用"));
            st.emit(json!({ "type": "kernel.install", "stage": "done", "version": version }));
            Ok(Json(json!({ "ok": true, "version": version })))
        }
        Err(e) => {
            crate::transfer::finish(&st, "kernel", false, &format!("安装失败: {e:#}"));
            st.emit(json!({ "type": "kernel.install", "stage": "failed", "message": format!("{e:#}") }));
            Err(ApiError::Upstream(format!("安装失败: {e:#}")))
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct ActivateReq {
    pub version: String,
}

pub async fn activate(
    State(st): State<AppState>,
    Json(req): Json<ActivateReq>,
) -> ApiResult<Json<Value>> {
    let kernels_dir = st.cfg.kernels_dir();
    manager::activate(&kernels_dir, &req.version)
        .map_err(|e| ApiError::BadRequest(format!("切换失败: {e:#}")))?;
    let path = kernels_dir.join("current/N_m3u8DL-RE");
    st.set_kernel(Some(path));
    Ok(Json(json!({ "ok": true, "version": st.kernel_version() })))
}
