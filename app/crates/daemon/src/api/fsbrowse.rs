use crate::error::{ApiError, ApiResult};
use crate::model::FsQuery;
use crate::state::AppState;
use axum::extract::{Query, State};
use axum::Json;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// 浏览器选不了目录，所以目录浏览由 daemon 提供，并限制在用户目录与挂载卷内。
pub async fn list(
    State(st): State<AppState>,
    Query(q): Query<FsQuery>,
) -> ApiResult<Json<Value>> {
    let home = st.cfg.home();
    let requested = q
        .path
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| home.display().to_string());

    let canon = PathBuf::from(&requested)
        .canonicalize()
        .map_err(|_| ApiError::BadRequest(format!("路径不存在: {requested}")))?;

    if !allowed(&canon, &home) {
        return Err(ApiError::BadRequest(
            "只允许浏览用户主目录与 /Volumes".into(),
        ));
    }

    let mut dirs: Vec<Value> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&canon) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            dirs.push(json!({ "name": name, "path": path.display().to_string() }));
        }
    }
    dirs.sort_by(|a, b| {
        a["name"]
            .as_str()
            .unwrap_or("")
            .to_lowercase()
            .cmp(&b["name"].as_str().unwrap_or("").to_lowercase())
    });

    Ok(Json(json!({
        "path": canon.display().to_string(),
        "parent": canon.parent().map(|p| p.display().to_string()),
        "home": home.display().to_string(),
        "dirs": dirs,
    })))
}

pub(crate) fn allowed(path: &Path, home: &Path) -> bool {
    path.starts_with(home) || path.starts_with("/Volumes") || path == Path::new("/")
}
