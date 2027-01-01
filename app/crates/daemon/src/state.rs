use crate::config::{resolve_kernel, AppConfig};
use crate::model::{EngineKind, EngineRequest, JobKind, JobView, LogLine, PlayTrack, SegmentDto, StreamDto};
use crate::settings::Settings;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::broadcast;

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub struct KernelStatus {
    pub path: Option<PathBuf>,
    pub version: Option<String>,
}

#[derive(Clone)]
pub struct ProbeRecord {
    pub id: String,
    pub url: String,
    pub save_name: String,
    pub tmp_dir: PathBuf,
    pub work_dir: PathBuf,
    pub headers: Vec<String>,
    pub streams: Vec<StreamDto>,
    /// 按 streamId 索引的分片明细，供按需查看
    pub segments: HashMap<String, Vec<SegmentDto>>,
    /// 解析阶段判定为直播流（同 ProbeResponse.isLive）
    pub is_live: bool,
}

#[derive(Clone)]
pub struct PlaySession {
    pub video: Option<StreamDto>,
    pub audio: Vec<StreamDto>,
    pub subtitle: Vec<StreamDto>,
    pub headers: Vec<String>,
    /// 播放会话共用的上游连接池（复用 TLS 连接，避免逐分片握手）
    pub agent: Arc<ureq::Agent>,
    pub created_at: u64,
}

/// 任务内「边下边播」会话：解析结果来自任务工作目录的 meta_selected.json，
/// 播放时已下载分片读本地、缺失分片回源（必要时 AES-128 解密）。
#[derive(Clone)]
pub struct JobPlaySession {
    pub job_id: String,
    pub tracks: Vec<PlayTrack>,
    /// 创建任务时选中的轨道 URL，用来把探针残留的 meta_selected 过滤成实际下载的轨道
    pub selected_urls: Vec<String>,
    pub headers: Vec<String>,
    pub agent: Arc<ureq::Agent>,
    pub work_dir: PathBuf,
    /// 上游拉取（live/字幕）或解密使用的请求头与出口
    pub live: bool,
    pub meta_mtime: Option<SystemTime>,
    pub created_at: u64,
}

pub struct JobRecord {
    pub id: String,
    pub kind: JobKind,
    pub engine: EngineKind,
    pub engine_id: Option<String>,
    pub request: Option<EngineRequest>,
    pub url: String,
    pub save_name: String,
    pub save_dir: PathBuf,
    pub tmp_dir: PathBuf,
    pub work_dir: PathBuf,
    pub state: String,
    pub created_at: u64,
    pub finished_at: Option<u64>,
    pub exit_code: Option<i32>,
    pub error: Option<String>,
    pub bytes: u64,
    pub total_bytes: u64,
    pub speed: f64,
    pub upload_speed: f64,
    pub eta: Option<u64>,
    pub percent: f64,
    pub peers: Option<u32>,
    pub seeders: Option<u32>,
    pub status_detail: Option<String>,
    pub outputs: Vec<String>,
    pub proxy: String,
    pub threads: u32,
    /// 直播录制任务（进度无固定总量，展示上不显示百分比/ETA）
    pub is_live: bool,
    /// 创建任务时勾选的轨道 URL，边下边播据此过滤/等待内核写出对应的 meta_selected
    pub selected_urls: Vec<String>,
    pub logs: Vec<LogLine>,
    /// 本次运行的完整 argv（不含程序路径），续传时原样重跑。
    pub argv: Vec<String>,
    /// 不匹配日志格式的原始行（.NET 异常栈等），失败时用来兜底报错。
    pub raw_tail: Vec<String>,
    pub canceled: bool,
    pub writer: Option<Box<dyn Write + Send>>,
    pub last_sample: Option<(Instant, u64)>,
}

impl JobRecord {
    pub fn to_view(&self) -> JobView {
        JobView {
            id: self.id.clone(),
            kind: self.kind,
            engine: self.engine,
            url: self.url.clone(),
            save_name: self.save_name.clone(),
            save_dir: self.save_dir.display().to_string(),
            work_dir: self.work_dir.display().to_string(),
            state: self.state.clone(),
            created_at: self.created_at,
            finished_at: self.finished_at,
            exit_code: self.exit_code,
            error: self.error.clone(),
            bytes: self.bytes,
            total_bytes: self.total_bytes,
            speed: self.speed,
            upload_speed: self.upload_speed,
            eta: self.eta,
            percent: self.percent,
            peers: self.peers,
            seeders: self.seeders,
            status_detail: self.status_detail.clone(),
            outputs: self.outputs.clone(),
            proxy: self.proxy.clone(),
            queue_position: None,
            threads: self.threads,
            can_resume: matches!(self.state.as_str(), "interrupted" | "failed" | "canceled")
                && match self.kind {
                    JobKind::Stream => !self.argv.is_empty(),
                    JobKind::Http | JobKind::Magnet => self.request.is_some(),
                },
            is_live: self.is_live,
            logs: self.logs.clone(),
        }
    }
}

impl JobRecord {
    /// 从磁盘恢复。非终态统一视为 interrupted —— 进程已经没了，不能假装还在跑。
    pub fn from_persisted(p: crate::store::PersistedJob) -> Self {
        let terminal = matches!(p.state.as_str(), "done" | "failed" | "canceled");
        // 流媒体任务的进度不落盘，恢复时从临时目录重算；HTTP/BT 的引擎会自己记账，
        // 直接沿用落盘的字节数，不去扫空的工作目录。
        let (recovered, total, percent) = if p.kind == JobKind::Stream && !terminal {
            let recovered = crate::kernel::progress::work_dir_bytes(std::path::Path::new(&p.work_dir))
                .max(p.bytes);
            let work = std::path::Path::new(&p.work_dir);
            let total = crate::kernel::meta::total_expected_bytes(work)
                .or_else(|| {
                    let seg_total = crate::kernel::meta::total_segments(work)?;
                    let seg_done = crate::kernel::progress::count_segments(work);
                    let seg_bytes = crate::kernel::progress::completed_bytes(work);
                    if seg_done == 0 || seg_bytes == 0 {
                        return None;
                    }
                    let estimate = (seg_bytes as f64 / seg_done as f64 * seg_total as f64) as u64;
                    Some(estimate.max(recovered))
                })
                .unwrap_or(p.total_bytes);
            let percent = if total > 0 {
                ((recovered as f64 / total as f64) * 100.0).clamp(0.0, 100.0)
            } else {
                p.percent
            };
            (recovered, total, percent)
        } else {
            (p.bytes, p.total_bytes, p.percent)
        };
        Self {
            id: p.id,
            kind: p.kind,
            engine: p.engine,
            engine_id: p.engine_id,
            request: p.request,
            url: p.url,
            save_name: p.save_name,
            save_dir: PathBuf::from(p.save_dir),
            tmp_dir: PathBuf::from(p.tmp_dir),
            work_dir: PathBuf::from(p.work_dir),
            state: if terminal { p.state } else { "interrupted".to_string() },
            created_at: p.created_at,
            finished_at: p.finished_at,
            exit_code: p.exit_code,
            error: p.error,
            bytes: recovered,
            total_bytes: total,
            speed: 0.0,
            upload_speed: 0.0,
            eta: None,
            percent,
            peers: None,
            seeders: None,
            status_detail: None,
            outputs: p.outputs,
            proxy: p.proxy,
            threads: p.threads,
            is_live: p.is_live,
            selected_urls: p.selected_urls,
            logs: p.logs,
            argv: p.argv,
            raw_tail: Vec::new(),
            canceled: false,
            writer: None,
            last_sample: None,
        }
    }
}

pub enum Execution {
    Kernel {
        program: PathBuf,
        argv: Vec<String>,
        save_dir: PathBuf,
        work_dir: PathBuf,
    },
    Aria2 {
        request: EngineRequest,
    },
}

#[derive(Clone)]
pub struct AppState {
    pub cfg: Arc<AppConfig>,
    pub events: broadcast::Sender<String>,
    pub jobs: Arc<Mutex<HashMap<String, JobRecord>>>,
    pub probes: Arc<Mutex<HashMap<String, ProbeRecord>>>,
    /// 在线播放会话：按 playId 保存选中轨道、请求头与代理出口
    pub plays: Arc<Mutex<HashMap<String, PlaySession>>>,
    /// 任务内边下边播会话：按 jobId 保存轨道时间轴、请求头与上游连接池
    pub job_plays: Arc<Mutex<HashMap<String, Arc<JobPlaySession>>>>,
    /// 正在执行中的解析 id：clean_tmp 必须跳过这些 probe 目录，
    /// 否则会把内核正在写的 meta.json / raw.m3u8 删掉。
    pub probing: Arc<Mutex<HashSet<String>>>,
    pub kernel: Arc<Mutex<KernelStatus>>,
    pub aria2: Arc<crate::aria2::Aria2Manager>,
    /// 动态 Tracker 列表缓存与刷新
    pub trackers: Arc<crate::trackers::TrackerManager>,
    /// 代理设置：每次任务启动前读取，支持热更新
    pub settings: Arc<Mutex<Settings>>,
    /// 等待启动的任务 id（FIFO）
    pub queue: Arc<Mutex<VecDeque<String>>>,
    /// 正在跑的任务数（受 settings.jobs.max_concurrent 限制）
    pub active: Arc<AtomicUsize>,
    pub started: Instant,
    /// 实际监听端口（--port 0 时由系统分配，bind 之后回填）。
    pub port: Arc<AtomicU16>,
}

impl AppState {
    pub fn new(cfg: Arc<AppConfig>) -> Self {
        let (events, _) = broadcast::channel(2048);
        let path = resolve_kernel(&cfg);
        let version = path.as_deref().and_then(crate::kernel::version_of);
        let port = cfg.port;
        let settings_loaded = crate::settings::load(&cfg.data_dir);

        // 启动时把磁盘上的任务读回来；非终态的标成 interrupted，等待用户点「继续」。
        let mut restored: HashMap<String, JobRecord> = HashMap::new();
        for persisted in crate::store::load_all(&cfg.jobs_dir()) {
            restored.insert(persisted.id.clone(), JobRecord::from_persisted(persisted));
        }
        if !restored.is_empty() {
            tracing::info!("已恢复 {} 条历史任务", restored.len());
        }
        let settings = Arc::new(Mutex::new(settings_loaded));

        Self {
            cfg: cfg.clone(),
            events,
            jobs: Arc::new(Mutex::new(restored)),
            probes: Arc::new(Mutex::new(HashMap::new())),
            plays: Arc::new(Mutex::new(HashMap::new())),
            job_plays: Arc::new(Mutex::new(HashMap::new())),
            probing: Arc::new(Mutex::new(HashSet::new())),
            kernel: Arc::new(Mutex::new(KernelStatus { path, version })),
            aria2: Arc::new(crate::aria2::Aria2Manager::new(cfg.clone(), settings.clone())),
            trackers: Arc::new(crate::trackers::TrackerManager::new(cfg.clone())),
            settings,
            queue: Arc::new(Mutex::new(VecDeque::new())),
            active: Arc::new(AtomicUsize::new(0)),
            started: Instant::now(),
            port: Arc::new(AtomicU16::new(port)),
        }
    }

    pub fn bind_port(&self, port: u16) {
        self.port.store(port, Ordering::Relaxed);
    }

    pub fn port(&self) -> u16 {
        self.port.load(Ordering::Relaxed)
    }

    /// 把任务快照写到 jobs/<id>/job.json（原子写）。只在状态变化和收尾时调用，
    /// 不跟着 700ms 的进度事件走，避免把磁盘写爆。
    pub fn persist_job(&self, id: &str) {
        let snapshot = match self.jobs.lock() {
            Ok(jobs) => jobs.get(id).map(crate::store::PersistedJob::from),
            Err(_) => None,
        };
        if let Some(snapshot) = snapshot {
            if let Err(e) = crate::store::write(&self.cfg.jobs_dir(), &snapshot) {
                tracing::warn!("任务 {id} 落盘失败: {e}");
            }
        }
    }

    pub fn enqueue(&self, id: &str) {
        if let Ok(mut q) = self.queue.lock() {
            if !q.iter().any(|x| x == id) {
                q.push_back(id.to_string());
            }
        }
    }

    pub fn dequeue(&self, id: &str) -> bool {
        if let Ok(mut q) = self.queue.lock() {
            if let Some(pos) = q.iter().position(|x| x == id) {
                q.remove(pos);
                return true;
            }
        }
        false
    }

    pub fn queue_len(&self) -> usize {
        self.queue.lock().map(|q| q.len()).unwrap_or(0)
    }

    pub fn active_count(&self) -> usize {
        self.active.load(Ordering::SeqCst)
    }

    /// 正在运行的任务占用的工作目录。clean_tmp 据此跳过 probe 缓存——
    /// 历史上任务 workDir 直接位于 probes/<id>/download/ 下，删 probe 就是删任务分片。
    pub fn active_work_paths(&self) -> Vec<PathBuf> {
        const ACTIVE: [&str; 5] = ["preparing", "downloading", "merging", "muxing", "canceling"];
        self.jobs
            .lock()
            .map(|jobs| {
                jobs.values()
                    .filter(|j| ACTIVE.contains(&j.state.as_str()))
                    .flat_map(|j| [j.work_dir.clone(), j.tmp_dir.clone()])
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn mark_probing(&self, id: &str) {
        if let Ok(mut set) = self.probing.lock() {
            set.insert(id.to_string());
        }
    }

    pub fn unmark_probing(&self, id: &str) {
        if let Ok(mut set) = self.probing.lock() {
            set.remove(id);
        }
    }

    /// 取出任务启动所需的执行描述。
    pub fn take_execution(&self, id: &str) -> Option<Execution> {
        let jobs = self.jobs.lock().ok()?;
        let job = jobs.get(id)?;
        match job.kind {
            JobKind::Stream => {
                if job.argv.is_empty() {
                    return None;
                }
                Some(Execution::Kernel {
                    program: self.kernel_bin()?,
                    argv: job.argv.clone(),
                    save_dir: job.save_dir.clone(),
                    work_dir: job.work_dir.clone(),
                })
            }
            JobKind::Http | JobKind::Magnet => Some(Execution::Aria2 {
                request: job.request.clone()?,
            }),
        }
    }

    pub fn kernel_bin(&self) -> Option<PathBuf> {
        self.kernel.lock().ok().and_then(|k| k.path.clone())
    }

    pub fn set_kernel(&self, path: Option<PathBuf>) {
        let version = path.as_deref().and_then(crate::kernel::version_of);
        if let Ok(mut k) = self.kernel.lock() {
            k.path = path;
            k.version = version;
        }
    }

    pub fn kernel_version(&self) -> Option<String> {
        self.kernel.lock().ok().and_then(|k| k.version.clone())
    }

    /// 广播一个事件（已序列化的 JSON 字符串，避免每订阅者重复序列化）。
    pub fn emit(&self, value: serde_json::Value) {
        let _ = self.events.send(value.to_string());
    }

    pub fn update_job<F: FnOnce(&mut JobRecord)>(&self, id: &str, f: F) {
        if let Ok(mut jobs) = self.jobs.lock() {
            if let Some(job) = jobs.get_mut(id) {
                f(job);
            }
        }
    }

    pub fn push_log(&self, id: &str, level: &str, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        let text = crate::text::redact_secrets(text);
        self.update_job(id, |job| {
            job.logs.push(LogLine {
                at: now_ms(),
                level: level.to_string(),
                text: text.clone(),
            });
            let overflow = job.logs.len().saturating_sub(800);
            if overflow > 0 {
                job.logs.drain(0..overflow);
            }
        });
        self.emit(serde_json::json!({
            "type": "job.log",
            "jobId": id,
            "level": level,
            "text": text,
        }));
    }

    pub fn job_view(&self, id: &str) -> Option<JobView> {
        self.jobs.lock().ok()?.get(id).map(|j| j.to_view())
    }
}
