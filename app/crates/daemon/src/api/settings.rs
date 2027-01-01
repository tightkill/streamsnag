use crate::error::{ApiError, ApiResult};
use crate::proxy;
use crate::settings::{self, Settings};
use crate::state::AppState;
use axum::extract::{Query, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

pub async fn get(State(st): State<AppState>) -> Json<Value> {
    let s = st.settings.lock().map(|s| s.clone()).unwrap_or_default();
    Json(json!({ "settings": s }))
}

pub async fn put(
    State(st): State<AppState>,
    Json(mut input): Json<Settings>,
) -> ApiResult<Json<Value>> {
    if !matches!(input.proxy.mode.as_str(), "system" | "direct" | "custom") {
        return Err(ApiError::BadRequest(
            "proxy.mode 只能是 system / direct / custom".into(),
        ));
    }
    if input.proxy.mode == "custom" {
        if input.proxy.url.trim().is_empty() {
            return Err(ApiError::BadRequest(
                "自定义代理模式必须填写地址，例如 http://127.0.0.1:7890".into(),
            ));
        }
        proxy::validate(&input.proxy.url).map_err(ApiError::BadRequest)?;
    }

    for (idx, rule) in input.rules.iter().enumerate() {
        let n = idx + 1;
        if rule.pattern.trim().is_empty() {
            return Err(ApiError::BadRequest(format!("第 {n} 条规则的域名不能为空")));
        }
        proxy::validate(&rule.proxy).map_err(|e| ApiError::BadRequest(format!("第 {n} 条规则：{e}")))?;
    }

    input.advanced.normalize();
    input
        .advanced
        .validate()
        .map_err(|e| ApiError::BadRequest(format!("高级参数：{e}")))?;

    let old_tracker_urls = st
        .settings
        .lock()
        .map(|s| s.p2p.normalized_tracker_urls())
        .unwrap_or_default();
    input.p2p.upload_limit = input.p2p.upload_limit.trim().to_string();
    input.p2p.download_limit = input.p2p.download_limit.trim().to_string();
    input.p2p.trackers = input.p2p.normalized_trackers();
    input.p2p.tracker_urls = input.p2p.normalized_tracker_urls();
    input
        .p2p
        .validate()
        .map_err(|e| ApiError::BadRequest(format!("P2P 设置：{e}")))?;

    // 最近下载目录由 daemon 在创建任务时维护；前端整包保存设置时沿用当前值，
    // 避免旧表单把刚落盘的历史覆盖掉。
    if let Ok(cur) = st.settings.lock() {
        input.storage.recent_save_dirs = cur.storage.recent_save_dirs.clone();
    }

    // 立即把新的 fd 上限应用到当前进程：之后新起的任务即可继承，
    // 不需要重启 daemon（正在跑的任务不受影响）。
    if let Err(e) = crate::sysinfo::raise_nofile(input.limits.nofile) {
        tracing::warn!("应用 fd 上限失败: {e}");
    }

    settings::save(&st.cfg.data_dir, &input)?;
    if let Ok(mut s) = st.settings.lock() {
        *s = input.clone();
    }
    // 把 P2P 限速/做种等全局选项热更新到运行中的 aria2 引擎
    st.aria2.apply_settings(&input).await;
    // 动态 Tracker 列表：订阅地址变化或已到刷新周期时后台更新，不阻塞保存
    let urls_changed = input.p2p.normalized_tracker_urls() != old_tracker_urls;
    if input.p2p.tracker_urls.is_empty() {
        if !old_tracker_urls.is_empty() {
            st.trackers.clear();
        }
    } else if urls_changed || st.trackers.needs_refresh(&input.p2p) {
        let st_bg = st.clone();
        let snapshot = input.clone();
        spawn_tracker_refresh(st_bg, snapshot, urls_changed);
    }
    // 并发上限可能被调大，立刻把排队任务提起来
    crate::scheduler::pump(&st);
    Ok(Json(json!({ "ok": true, "settings": input })))
}

#[derive(Debug, Deserialize)]
pub struct ResolveQuery {
    pub url: String,
}

/// 给界面用：某条链接最终会走哪个代理、命中了哪条规则。
pub async fn resolve(
    State(st): State<AppState>,
    Query(q): Query<ResolveQuery>,
) -> ApiResult<Json<Value>> {
    let s = st.settings.lock().map(|s| s.clone()).unwrap_or_default();
    let resolved = proxy::resolve(&q.url, &s);
    Ok(Json(json!({
        "url": q.url,
        "host": proxy::host_of(&q.url),
        "choice": resolved.choice,
        "label": resolved.choice.label(),
        "matchedRule": resolved.matched_rule,
    })))
}

fn spawn_tracker_refresh(st: AppState, settings: Settings, force: bool) {
    tokio::spawn(async move {
        if let Err(error) = st.trackers.refresh(&settings, force).await {
            tracing::warn!("后台刷新 Tracker 列表失败：{error:#}");
        }
    });
}
