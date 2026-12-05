use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::sysinfo;
use axum::extract::State;
use axum::Json;
use serde_json::{json, Value};

/// 临时目录位置、占用、当前 fd 上限 —— 排查"磁盘满了 / 句柄不够"时先看这里。
pub async fn info(State(st): State<AppState>) -> Json<Value> {
    let jobs_dir = st.cfg.jobs_dir();
    let probes_dir = st.cfg.probes_dir();

    let mut jobs_detail: Vec<Value> = Vec::new();
    let mut jobs_bytes = 0u64;
    if let Ok(entries) = std::fs::read_dir(&jobs_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() || !path.join("job.json").exists() {
                // 没有 job.json 说明记录已被移除，只剩空壳目录，别当任务统计
                continue;
            }
            let tmp = path.join("tmp");
            let size = sysinfo::dir_bytes(&tmp);
            jobs_bytes += size;
            let id = entry.file_name().to_string_lossy().to_string();
            let state = st
                .jobs
                .lock()
                .ok()
                .and_then(|m| m.get(&id).map(|j| j.state.clone()))
                .unwrap_or_else(|| "unknown".to_string());
            jobs_detail.push(json!({
                "jobId": id,
                "state": state,
                "tmpDir": tmp.display().to_string(),
                "bytes": size,
            }));
        }
    }
    jobs_detail.sort_by_key(|v| std::cmp::Reverse(v["bytes"].as_u64().unwrap_or(0)));

    let kernel = st.kernel_bin();
    let ffmpeg = crate::kernel::args::ffmpeg_bin(&st.cfg.data_dir, kernel.as_deref());
    Json(json!({
        "ffmpeg": sysinfo::ffmpeg_report(ffmpeg.as_deref()),
        "ffmpegCandidates": sysinfo::ffmpeg_candidates(&st.cfg.data_dir, kernel.as_deref()),
        "hostArch": sysinfo::host_arch(),
        "dataDir": st.cfg.data_dir.display().to_string(),
        "jobsDir": jobs_dir.display().to_string(),
        "probesDir": probes_dir.display().to_string(),
        "fdLimit": sysinfo::fd_limit(),
        "usage": {
            "jobsBytes": jobs_bytes,
            "probesBytes": sysinfo::dir_bytes(&probes_dir),
        },
        "jobs": jobs_detail,
    }))
}

/// 清理临时文件：**除正在运行的任务外全清**。
///
/// - 所有任务的 `jobs/<id>/tmp`（包括可续传的 interrupted/failed/canceled，以及记录已丢失的孤儿目录）；
/// - 全部解析缓存 `probes/*`。
///
/// 跳过两类正在写入的目录：
/// 1. 正在跑的任务（preparing/downloading/merging/muxing/canceling）的 `tmp`；
/// 2. 正在解析的 probe，以及**被运行中任务当作 workDir 的 probe 子树**
///    （历史版本里任务 workDir 直接位于 `probes/<id>/download/` 下，删 probe 会让任务在 100% 时消失）。
///
/// 跳过数量在 `skippedActive` / `skippedProbes` 里返回，界面照实说明。
pub async fn clean_tmp(State(st): State<AppState>) -> ApiResult<Json<Value>> {
    use std::collections::HashMap;

    const ACTIVE: [&str; 5] = ["preparing", "downloading", "merging", "muxing", "canceling"];

    let jobs_dir = st.cfg.jobs_dir();
    let mut removed = 0u32;
    let mut skipped = 0u32;
    let mut skipped_probes = 0u32;
    let mut freed = 0u64;

    // probe 清理必须知道谁正在用它：解析中的 id + 运行中任务的 workDir/tmpDir。
    let probing: std::collections::HashSet<String> = st
        .probing
        .lock()
        .map(|s| s.iter().cloned().collect())
        .unwrap_or_default();
    let active_paths = st.active_work_paths();

    let states: HashMap<String, String> = st
        .jobs
        .lock()
        .map(|m| {
            m.iter()
                .map(|(k, v)| (k.clone(), v.state.clone()))
                .collect()
        })
        .unwrap_or_default();

    if let Ok(entries) = std::fs::read_dir(&jobs_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let id = entry.file_name().to_string_lossy().to_string();
            let running = states
                .get(&id)
                .map(|s| ACTIVE.contains(&s.as_str()))
                .unwrap_or(false);
            if running {
                skipped += 1;
                continue;
            }
            freed += sysinfo::remove_dir(&path.join("tmp"));
            removed += 1;
        }
    }

    let probes_dir = st.cfg.probes_dir();
    let mut probes_removed = 0u32;
    if let Ok(entries) = std::fs::read_dir(&probes_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let id = entry.file_name().to_string_lossy().to_string();
            if probe_in_use(&path, &id, &probing, &active_paths) {
                skipped_probes += 1;
                continue;
            }
            freed += sysinfo::remove_dir(&path);
            probes_removed += 1;
        }
    }

    if freed > 0 || skipped > 0 || skipped_probes > 0 {
        tracing::info!(
            "清理临时文件：{removed} 个任务、{probes_removed} 份解析缓存，释放 {freed} 字节（跳过 {skipped} 个运行中任务、{skipped_probes} 份在用解析缓存）"
        );
    }
    Ok(Json(json!({
        "ok": true,
        "removedJobs": removed,
        "probesRemoved": probes_removed,
        "skippedActive": skipped,
        "skippedProbes": skipped_probes,
        "freedBytes": freed,
    })))
}

/// probe 目录是否在用：正在解析，或某个运行中任务的工作目录就在它下面。
fn probe_in_use(
    probe: &std::path::Path,
    id: &str,
    probing: &std::collections::HashSet<String>,
    active: &[std::path::PathBuf],
) -> bool {
    probing.contains(id) || active.iter().any(|p| p.starts_with(probe))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn probe_with_active_job_workdir_is_skipped() {
        let probe = PathBuf::from("/data/probes/p1");
        let active = vec![PathBuf::from("/data/probes/p1/download/00.m4s.tmp")];
        let probing = std::collections::HashSet::new();
        assert!(probe_in_use(&probe, "p1", &probing, &active));
        assert!(!probe_in_use(
            &PathBuf::from("/data/probes/p2"),
            "p2",
            &probing,
            &active
        ));
    }

    #[test]
    fn probe_being_parsed_is_skipped() {
        let probing = ["p2".to_string()].into_iter().collect();
        assert!(probe_in_use(
            &PathBuf::from("/data/probes/p2"),
            "p2",
            &probing,
            &[]
        ));
    }
}

/// 在 Finder 里打开某个任务/产物目录。
#[derive(Debug, serde::Deserialize)]
pub struct OpenReq {
    pub path: String,
}

pub async fn open_in_finder(Json(req): Json<OpenReq>) -> ApiResult<Json<Value>> {
    let path = std::path::PathBuf::from(&req.path);
    if !path.exists() {
        return Err(ApiError::NotFound(format!("路径不存在: {}", req.path)));
    }
    let status = std::process::Command::new("open")
        .arg("-R")
        .arg(&path)
        .status()
        .map_err(|e| ApiError::Internal(format!("调用 open 失败: {e}")))?;
    if !status.success() {
        return Err(ApiError::Internal("Finder 打开失败".into()));
    }
    Ok(Json(json!({ "ok": true })))
}

/// 清空所有任务的日志（内存 + 各 job.json）。
///
/// 和 `clean-tmp` 是两件事：那个删磁盘上的临时分片，这个只清日志文本。
/// 任务记录、产物、临时分片都不受影响，所以清理后仍能继续/续传。
pub async fn clean_logs(State(st): State<AppState>) -> ApiResult<Json<Value>> {
    let ids: Vec<String> = st
        .jobs
        .lock()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();

    let mut lines = 0u64;
    let mut affected = 0u32;
    for id in &ids {
        let had = {
            let mut jobs = match st.jobs.lock() {
                Ok(j) => j,
                Err(_) => break,
            };
            match jobs.get_mut(id) {
                Some(job) if !job.logs.is_empty() => {
                    lines += job.logs.len() as u64;
                    job.logs.clear();
                    true
                }
                _ => false,
            }
        };
        if had {
            affected += 1;
            st.persist_job(id);
        }
    }

    if affected > 0 {
        st.emit(json!({ "type": "logs.cleared" }));
    }
    Ok(Json(json!({
        "ok": true,
        "jobs": affected,
        "linesCleared": lines,
    })))
}
