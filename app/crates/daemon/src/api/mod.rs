use crate::state::AppState;
use axum::http::{header, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{middleware, Router};
use rust_embed::Embed;

pub mod engines;
pub mod events;
pub mod ffmpeg;
pub mod fsbrowse;
pub mod health;
pub mod inspect;
pub mod jobplay;
pub mod jobs;
pub mod kernels;
pub mod onboarding;
pub mod play;
pub mod probe;
pub mod settings;
pub mod system;
pub mod trackers;

/// 前端构建产物在编译期嵌入二进制，分发时只有一个可执行文件。
#[derive(Embed)]
#[folder = "../../web/dist"]
struct Assets;

use std::sync::OnceLock;

/// 前端资源指纹：对嵌入的每个文件（路径 + 内容字节）做 FNV-1a 64 位哈希。
/// 外壳复用旧 daemon 前比对 /api/health 的 assetHash，不匹配说明被复用的
/// daemon 里嵌的还是旧前端，自动重启 daemon 加载新前端。
/// 算法必须与 shell 侧 build.rs 完全一致（同样无依赖的 FNV-1a）。
pub fn asset_hash() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| {
        const FNV_OFFSET: u64 = 0xcbf29ce484222325;
        const FNV_PRIME: u64 = 0x100000001b3;
        fn mix(mut hash: u64, bytes: &[u8]) -> u64 {
            for b in bytes {
                hash ^= *b as u64;
                hash = hash.wrapping_mul(FNV_PRIME);
            }
            hash
        }
        let mut hash = FNV_OFFSET;
        let mut files: Vec<String> = Assets::iter().map(|p| p.into_owned()).collect();
        files.sort();
        for path in files {
            if let Some(f) = Assets::get(&path) {
                hash = mix(hash, path.as_bytes());
                hash ^= 0xff; // 路径与内容的分隔字节
                hash = mix(hash, &f.data);
            }
        }
        format!("{hash:016x}")
    })
}

async fn static_file(uri: Uri) -> Response {
    let mut path = uri.path().trim_start_matches('/').to_string();
    if path.is_empty() {
        path = "index.html".to_string();
    }
    if let Some(file) = Assets::get(&path) {
        let mime = mime_guess::from_path(&path).first_or_octet_stream();
        return (
            [(header::CONTENT_TYPE, mime.as_ref())],
            file.data.into_owned(),
        )
            .into_response();
    }
    // SPA 回退：未知路径交给前端处理
    match Assets::get("index.html") {
        Some(file) => (
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            file.data.into_owned(),
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, "前端未构建").into_response(),
    }
}

pub fn router(state: AppState) -> Router {
    let api = Router::new()
        .route("/health", get(health::health))
        .route("/inspect", post(inspect::inspect))
        .route("/torrents/inspect", post(inspect::inspect_torrent))
        .route("/engines", get(engines::status))
        .route("/engines/aria2/brew", post(engines::install_aria2_brew))
        .route("/engines/aria2/import", post(engines::import_aria2))
        .route("/probe", post(probe::probe))
        .route("/probes/{id}/segments", get(probe::probe_segments))
        .route("/play", post(play::create))
        .route("/play/{id}/index.m3u8", get(play::index))
        .route("/play/{id}/media/{stream}", get(play::media))
        .route("/play/{id}/resource", get(play::resource))
        .route("/jobs", get(jobs::list).post(jobs::create))
        .route("/jobs/{id}", get(jobs::get_one).delete(jobs::delete))
        .route("/jobs/{id}/cancel", post(jobs::cancel))
        .route("/jobs/{id}/resume", post(jobs::resume))
        .route("/jobs/{id}/reveal", post(jobs::reveal))
        .route("/jobs/{id}/logs/clear", post(jobs::clear_logs))
        .route("/jobs/{id}/play", post(jobplay::create))
        .route("/jobs/{id}/play/index.m3u8", get(jobplay::index))
        .route("/jobs/{id}/play/media/{track}", get(jobplay::media))
        .route("/jobs/{id}/play/seg/{track}/{index}", get(jobplay::segment))
        .route("/jobs/{id}/play/resource", get(jobplay::resource))
        .route("/fs", get(fsbrowse::list))
        .route("/kernels", get(kernels::list))
        .route("/kernels/check", post(kernels::check))
        .route("/kernels/install", post(kernels::install))
        .route("/kernels/activate", post(kernels::activate))
        .route("/events", get(events::ws))
        .route("/trackers", get(trackers::status))
        .route("/trackers/refresh", post(trackers::refresh))
        .route("/settings", get(settings::get).put(settings::put))
        .route("/onboarding", get(onboarding::status).post(onboarding::action))
        .route(
            "/onboarding/prepare-dir",
            post(onboarding::prepare_dir),
        )
        .route("/proxy/resolve", get(settings::resolve))
        .route("/system", get(system::info))
        .route("/system/clean-tmp", post(system::clean_tmp))
        .route("/system/clean-logs", post(system::clean_logs))
        .route("/system/ffmpeg/install", post(ffmpeg::install))
        .route("/system/ffmpeg/sources", get(ffmpeg::sources))
        .route("/system/reveal", post(system::open_in_finder));

    Router::new()
        .nest("/api", api)
        .fallback(get(static_file))
        .layer(middleware::from_fn_with_state(state.clone(), crate::auth::guard))
        .with_state(state)
}
