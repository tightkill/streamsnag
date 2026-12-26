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
