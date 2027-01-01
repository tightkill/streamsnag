use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use axum::extract::State;
use axum::Json;
use serde_json::{json, Value};

/// `GET /api/trackers`：动态 Tracker 列表缓存状态与统计。
pub async fn status(State(st): State<AppState>) -> Json<Value> {
    let p2p = st
        .settings
        .lock()
        .map(|s| s.p2p.clone())
        .unwrap_or_default();
    Json(st.trackers.status(&p2p))
}

/// `POST /api/trackers/refresh`：立即拉取所有订阅地址，返回来源结果与统计。
pub async fn refresh(State(st): State<AppState>) -> ApiResult<Json<Value>> {
    let settings = st.settings.lock().map(|s| s.clone()).unwrap_or_default();
    if settings.p2p.normalized_tracker_urls().is_empty() {
        return Err(ApiError::BadRequest(
            "尚未配置 Tracker 订阅地址，请先在设置中填写并保存".into(),
        ));
    }
    let status = st
        .trackers
        .refresh(&settings, true)
        .await
        .map_err(|e| ApiError::Upstream(format!("{e:#}")))?;
    let any_ok = status["sources"]
        .as_array()
        .map(|list| list.iter().any(|s| s["ok"].as_bool() == Some(true)))
        .unwrap_or(false);
    Ok(Json(json!({ "ok": any_ok, "status": status })))
}
