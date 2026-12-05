use crate::kernel;
use crate::state::AppState;
use axum::extract::State;
use axum::Json;
use serde_json::{json, Value};

/// 不需要鉴权：外壳/启动器用它探测服务是否就绪。
pub async fn health(State(st): State<AppState>) -> Json<Value> {
    let ffmpeg = crate::kernel::args::ffmpeg_bin(&st.cfg.data_dir, st.kernel_bin().as_deref());
    Json(json!({
        "ffmpeg": crate::sysinfo::ffmpeg_report(ffmpeg.as_deref()),
        "ok": true,
        "version": env!("CARGO_PKG_VERSION"),
        "assetHash": crate::api::asset_hash(),
        "uptimeSecs": st.started.elapsed().as_secs(),
        "rid": kernel::target_rid(),
        "fdLimit": crate::sysinfo::fd_limit(),
        "kernel": {
            "path": st.kernel_bin().map(|p| p.display().to_string()),
            "version": st.kernel_version(),
        },
    }))
}
