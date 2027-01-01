use crate::model::{EngineKind, EngineRequest, JobKind, LogLine};
use crate::state::JobRecord;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// 落盘的任务快照。当前版本要求 kind/engine/request 字段齐全；
/// 旧版本（仅流媒体）的 job.json 不再兼容，加载时会被跳过。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedJob {
    pub id: String,
    pub kind: JobKind,
    pub engine: EngineKind,
    pub engine_id: Option<String>,
    pub request: Option<EngineRequest>,
    pub url: String,
    pub save_name: String,
    pub save_dir: String,
    pub tmp_dir: String,
    pub work_dir: String,
    pub state: String,
    pub created_at: u64,
    #[serde(default)]
    pub finished_at: Option<u64>,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub total_bytes: u64,
    #[serde(default)]
    pub percent: f64,
    #[serde(default)]
    pub outputs: Vec<String>,
    #[serde(default)]
    pub proxy: String,
    #[serde(default = "default_threads")]
    pub threads: u32,
    /// 直播录制任务（老 job.json 缺字段时按点播处理）
    #[serde(default)]
    pub is_live: bool,
    /// 创建任务时勾选的轨道 URL（老 job.json 缺字段时为空，按 meta_selected 全量播放）
    #[serde(default)]
    pub selected_urls: Vec<String>,
    /// 完整 argv（不含程序路径）。续传靠它原样重跑，所以必须持久化。
    #[serde(default)]
    pub argv: Vec<String>,
    #[serde(default)]
    pub logs: Vec<LogLine>,
}

impl From<&JobRecord> for PersistedJob {
    fn from(job: &JobRecord) -> Self {
        Self {
            id: job.id.clone(),
            kind: job.kind,
            engine: job.engine,
            engine_id: job.engine_id.clone(),
            request: job.request.clone(),
            url: job.url.clone(),
            save_name: job.save_name.clone(),
            save_dir: job.save_dir.display().to_string(),
            tmp_dir: job.tmp_dir.display().to_string(),
            work_dir: job.work_dir.display().to_string(),
            state: job.state.clone(),
            created_at: job.created_at,
            finished_at: job.finished_at,
            exit_code: job.exit_code,
            error: job.error.clone(),
            bytes: job.bytes,
            total_bytes: job.total_bytes,
            percent: job.percent,
            outputs: job.outputs.clone(),
            proxy: job.proxy.clone(),
            threads: job.threads,
            is_live: job.is_live,
            selected_urls: job.selected_urls.clone(),
            argv: job.argv.clone(),
            logs: job.logs.iter().rev().take(200).rev().cloned().collect(),
        }
    }
}

fn default_threads() -> u32 {
    8
}

pub fn job_file(jobs_dir: &Path, id: &str) -> PathBuf {
    jobs_dir.join(id).join("job.json")
}

/// 原子写：先写 .tmp 再 rename，避免断电/崩溃留下半个 JSON。
pub fn write(jobs_dir: &Path, job: &PersistedJob) -> Result<()> {
    let dir = jobs_dir.join(&job.id);
    std::fs::create_dir_all(&dir)?;
    let tmp = dir.join("job.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(job)?)?;
    std::fs::rename(&tmp, dir.join("job.json"))?;
    let path = dir.join("job.json");
    let mut permissions = std::fs::metadata(&path)?.permissions();
    use std::os::unix::fs::PermissionsExt;
    permissions.set_mode(0o600);
    std::fs::set_permissions(path, permissions)?;
    Ok(())
}

pub fn remove(jobs_dir: &Path, id: &str) -> Result<()> {
    let path = job_file(jobs_dir, id);
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

pub fn load_all(jobs_dir: &Path) -> Vec<PersistedJob> {
    let Ok(entries) = std::fs::read_dir(jobs_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path().join("job.json");
        if !path.is_file() {
            continue;
        }
        let Ok(raw) = std::fs::read(&path) else {
            continue;
        };
        match serde_json::from_slice::<PersistedJob>(&raw) {
            Ok(job) => out.push(job),
            Err(e) => tracing::warn!("跳过损坏的任务记录 {}: {e}", path.display()),
        }
    }
    out.sort_by_key(|j| j.created_at);
    out
}
