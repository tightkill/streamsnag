use crate::kernel::runner;
use crate::state::{now_ms, AppState};
use serde_json::json;
use std::sync::atomic::Ordering;

/// 队列泵：在并发上限内尽可能多地启动排队任务。
///
/// 调用点：新建任务、继续任务、任务结束时、并发设置改变、启动时自动续传。
/// 幂等，可以随便多调。
pub fn pump(state: &AppState) {
    loop {
        let limit = state
            .settings
            .lock()
            .map(|s| s.jobs.max_concurrent.max(1))
            .unwrap_or(1);
        if state.active_count() >= limit {
            break;
        }

        let next = state.queue.lock().ok().and_then(|mut q| q.pop_front());
        let Some(id) = next else {
            break;
        };

        let Some((program, argv, save_dir, work_dir)) = state.take_run_spec(&id) else {
            // 任务被删了或没有命令行记录：跳过，继续看下一个
            state.update_job(&id, |job| {
                if job.state == "queued" {
                    job.state = "interrupted".to_string();
                    job.error = Some("缺少命令行记录，无法启动".to_string());
                }
            });
            state.persist_job(&id);
            continue;
        };

        state.active.fetch_add(1, Ordering::SeqCst);
        state.update_job(&id, |job| {
            job.state = "downloading".to_string();
            job.error = None;
        });
        state.persist_job(&id);
        state.emit(json!({ "type": "job.state", "jobId": id, "state": "downloading" }));

        let st = state.clone();
        let jid = id.clone();
        tokio::spawn(async move {
            let spec = runner::RunSpec {
                program,
                args: argv,
                cwd: save_dir,
                work_dir,
            };
            runner::run(st, jid, spec).await;
        });
    }

    // 队列空了或者到上限了，广播一次队列长度，方便界面刷新排队位置
    state.emit(json!({
        "type": "queue",
        "queued": state.queue_len(),
        "active": state.active_count(),
        "at": now_ms(),
    }));
}
