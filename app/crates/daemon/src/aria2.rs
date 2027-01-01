use crate::config::{random_hex, AppConfig};
use crate::settings::{normalize_aria2_speed, Settings};
use anyhow::{anyhow, Context, Result};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

#[derive(Clone)]
struct Endpoint {
    port: u16,
    secret: String,
}

struct Process {
    child: Child,
    endpoint: Endpoint,
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub struct Aria2Manager {
    cfg: Arc<AppConfig>,
    settings: Arc<StdMutex<Settings>>,
    process: tokio::sync::Mutex<Option<Process>>,
    binary_cache: StdMutex<Option<(PathBuf, Option<String>)>>,
}

#[derive(Debug, Clone)]
pub struct BinaryStatus {
    pub path: Option<PathBuf>,
    pub version: Option<String>,
    pub running: bool,
}

impl Aria2Manager {
    pub fn new(cfg: Arc<AppConfig>, settings: Arc<StdMutex<Settings>>) -> Self {
        Self {
            cfg,
            settings,
            process: tokio::sync::Mutex::new(None),
            binary_cache: StdMutex::new(None),
        }
    }

    /// 二进制位置与版本（按路径缓存，二进制被替换/新增后下次调用重新探测）。
    pub fn binary_status(&self) -> BinaryStatus {
        let path = resolve_binary(&self.cfg);
        let version = match &path {
            Some(path) => {
                let cached = self
                    .binary_cache
                    .lock()
                    .ok()
                    .and_then(|cache| match cache.as_ref() {
                        Some((cached_path, version)) if cached_path == path => Some(version.clone()),
                        _ => None,
                    })
                    .flatten();
                match cached {
                    Some(version) => Some(version),
                    None => {
                        let version = version_of(path);
                        if let Ok(mut cache) = self.binary_cache.lock() {
                            *cache = Some((path.clone(), version.clone()));
                        }
                        version
                    }
                }
            }
            None => None,
        };
        let running = match self.process.try_lock() {
            Ok(mut guard) => match guard.as_mut() {
                Some(process) => process.child.try_wait().ok().flatten().is_none(),
                None => false,
            },
            // 正在启动/重启时锁被占用，认为进程在忙（视为运行中）
            Err(_) => true,
        };
        BinaryStatus {
            path,
            version,
            running,
        }
    }

    /// 二进制被替换/安装后清掉版本缓存，下次 health/engines 查询重新探测。
    pub fn invalidate_binary_cache(&self) {
        if let Ok(mut cache) = self.binary_cache.lock() {
            *cache = None;
        }
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let endpoint = self.endpoint().await?;
        let result = call_endpoint(&endpoint, method, params.clone()).await;
        match result {
            Ok(value) => Ok(value),
            Err(error) => {
                // 进程可能在调用间隙崩溃并被重启：换到新 endpoint 重试一次；
                // 同一 endpoint 上的业务错误（方法返回 error）不重试。
                let again = self.endpoint().await?;
                if again.port == endpoint.port && again.secret == endpoint.secret {
                    Err(error)
                } else {
                    call_endpoint(&again, method, params).await
                }
            }
        }
    }

    pub async fn save_session(&self) -> Result<()> {
        {
            let guard = self.process.lock().await;
            if guard.is_none() {
                return Ok(());
            }
        }
        self.call("aria2.saveSession", json!([])).await.map(|_| ())
    }

    /// 设置变更后同步到运行中的 aria2（能热更新的选项直接 changeGlobalOption）。
    pub async fn apply_settings(&self, settings: &Settings) {
        {
            let guard = self.process.lock().await;
            if guard.is_none() {
                return;
            }
        }
        let mut options = Map::new();
        if let Some(limit) = normalize_aria2_speed(&settings.p2p.upload_limit).ok().flatten() {
            options.insert("max-overall-upload-limit".into(), json!(limit));
        } else {
            options.insert("max-overall-upload-limit".into(), json!("0"));
        }
        if let Some(limit) = normalize_aria2_speed(&settings.p2p.download_limit).ok().flatten() {
            options.insert("max-overall-download-limit".into(), json!(limit));
        } else {
            options.insert("max-overall-download-limit".into(), json!("0"));
        }
        options.insert("seed-time".into(), json!(settings.p2p.seed_time.to_string()));
        options.insert(
            "enable-dht".into(),
            json!(settings.p2p.enable_dht.to_string()),
        );
        options.insert(
            "enable-peer-exchange".into(),
            json!(settings.p2p.enable_pex.to_string()),
        );
        options.insert(
            "bt-enable-lpd".into(),
            json!(settings.p2p.enable_lpd.to_string()),
        );
        options.insert(
            "bt-max-peers".into(),
            json!(settings.p2p.max_peers.to_string()),
        );
        if let Err(error) = self
            .call("aria2.changeGlobalOption", json!([Value::Object(options)]))
            .await
        {
            tracing::warn!("同步 aria2 全局选项失败（部分选项需重启引擎生效）: {error:#}");
        }
    }

    /// 优雅关闭 aria2：先保存 session，再让进程自己退出并保存 DHT 数据。
    pub async fn shutdown(&self) {
        let process = {
            let mut guard = self.process.lock().await;
            guard.take()
        };
        let Some(mut process) = process else {
            return;
        };
        let endpoint = process.endpoint.clone();
        let _ = tokio::task::spawn_blocking(move || rpc(&endpoint, "aria2.saveSession", json!([]))).await;
        let endpoint = process.endpoint.clone();
        let _ = tokio::task::spawn_blocking(move || rpc(&endpoint, "aria2.shutdown", json!([]))).await;
        let result = tokio::task::spawn_blocking(move || {
            for _ in 0..40 {
                if let Ok(Some(_)) = process.child.try_wait() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = process.child.kill();
            let _ = process.child.wait();
        })
        .await;
        let _ = result;
    }

    async fn endpoint(&self) -> Result<Endpoint> {
        let mut guard = self.process.lock().await;
        if let Some(process) = guard.as_mut() {
            if process.child.try_wait().ok().flatten().is_none() {
                return Ok(process.endpoint.clone());
            }
            guard.take();
        }

        let cfg = self.cfg.clone();
        let settings = self
            .settings
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default();
        let process = tokio::task::spawn_blocking(move || start_process(&cfg, &settings))
            .await
            .map_err(|e| anyhow!("启动 aria2 的任务失败: {e}"))??;
        let endpoint = process.endpoint.clone();
        *guard = Some(process);
        Ok(endpoint)
    }
}

async fn call_endpoint(endpoint: &Endpoint, method: &str, params: Value) -> Result<Value> {
    let endpoint = endpoint.clone();
    let method = method.to_string();
    tokio::task::spawn_blocking(move || rpc(&endpoint, &method, params))
        .await
        .map_err(|e| anyhow!("aria2 RPC 任务失败: {e}"))?
}

/// 组装 aria2 配置文件。单独抽出来便于单测/排查。
pub fn build_conf(settings: &Settings, port: u16, secret: &str, dir: &Path, session: &Path) -> String {
    let p2p = &settings.p2p;
    let mut lines = vec![
        "enable-rpc=true".to_string(),
        "rpc-listen-all=false".to_string(),
        "rpc-allow-origin-all=false".to_string(),
        format!("rpc-listen-port={port}"),
        format!("rpc-secret={secret}"),
        "continue=true".to_string(),
        "check-certificate=true".to_string(),
        "file-allocation=none".to_string(),
        "max-concurrent-downloads=32".to_string(),
        "follow-torrent=true".to_string(),
        // 进程重启时从 session 恢复的下载先保持暂停，由应用调度器逐个 unpause，
        // 避免绕过并发上限、或把用户明确暂停的任务悄悄跑起来。
        "pause=true".to_string(),
        format!("save-session={}", session.display()),
        "save-session-interval=2".to_string(),
        format!("input-file={}", session.display()),
        format!("dht-file-path={}", dir.join("dht.dat").display()),
        format!("dht-file-path6={}", dir.join("dht6.dat").display()),
        format!("log={}", dir.join("aria2.log").display()),
        "log-level=warn".to_string(),
        "summary-interval=0".to_string(),
        format!("enable-dht={}", p2p.enable_dht),
        format!("enable-peer-exchange={}", p2p.enable_pex),
        format!("bt-enable-lpd={}", p2p.enable_lpd),
        format!("bt-max-peers={}", p2p.max_peers),
        format!("seed-time={}", p2p.seed_time),
    ];
    if p2p.listen_port > 0 {
        lines.push(format!("listen-port={}", p2p.listen_port));
    }
    if let Ok(Some(limit)) = normalize_aria2_speed(&p2p.upload_limit) {
        lines.push(format!("max-overall-upload-limit={limit}"));
    }
    if let Ok(Some(limit)) = normalize_aria2_speed(&p2p.download_limit) {
        lines.push(format!("max-overall-download-limit={limit}"));
    }
    let mut conf = lines.join("\n");
    conf.push('\n');
    conf
}

fn start_process(cfg: &AppConfig, settings: &Settings) -> Result<Process> {
    let program = resolve_binary(cfg).ok_or_else(|| {
        anyhow!(
            "未找到 aria2c，请将应用内置 aria2c、放入数据目录 bin/、设置 NM3_ARIA2、安装 Homebrew aria2 或加入 PATH"
        )
    })?;
    let dir = cfg.data_dir.join("aria2");
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // session.txt / aria2.log 由 aria2 自己写入，权限不可控；目录 0700 兜底保护
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    let session = dir.join("session.txt");
    if !session.exists() {
        std::fs::write(&session, "")?;
    }
    set_private(&session);
    let port = free_port()?;
    let secret = random_hex(32);
    let config_path = dir.join("aria2.conf");
    let config = build_conf(settings, port, &secret, &dir, &session);
    std::fs::write(&config_path, config)?;
    set_private(&config_path);

    let mut child = Command::new(&program)
        .arg("--conf-path")
        .arg(&config_path)
        // daemon 被强杀（SIGKILL）时 aria2 自己退出，避免孤儿进程继续写文件；
        // 已落盘的 session（每 2 秒）+ .aria2 控制文件负责下次恢复。
        .arg(format!("--stop-with-process={}", std::process::id()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("启动 aria2 失败: {}", program.display()))?;
    let endpoint = Endpoint { port, secret };
    for _ in 0..100 {
        if let Some(status) = child.try_wait()? {
            return Err(anyhow!(
                "aria2 启动后提前退出: {status}；请检查 {}",
                dir.join("aria2.log").display()
            ));
        }
        if rpc(&endpoint, "aria2.getVersion", json!([])).is_ok() {
            return Ok(Process { child, endpoint });
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    Err(anyhow!("等待 aria2 RPC 就绪超时"))
}

fn set_private(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(path) {
            let mut permissions = meta.permissions();
            permissions.set_mode(0o600);
            let _ = std::fs::set_permissions(path, permissions);
        }
    }
}

fn free_port() -> Result<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    Ok(listener.local_addr()?.port())
}

/// aria2c 定位顺序：环境变量 → 应用托管目录 → 应用内置（与 daemon 同目录）→
/// PATH → Homebrew/常见系统路径（GUI 从 Finder 启动时拿不到 shell 的 PATH）。
pub fn resolve_binary(cfg: &AppConfig) -> Option<PathBuf> {
    if let Ok(path) = std::env::var("NM3_ARIA2") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    let managed = cfg.data_dir.join("bin/aria2c");
    if managed.is_file() {
        return Some(managed);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            let bundled = parent.join("aria2c");
            if bundled.is_file() {
                return Some(bundled);
            }
        }
    }
    if let Some(found) = find_in_path("aria2c") {
        return Some(found);
    }
    [
        "/opt/homebrew/bin/aria2c",
        "/usr/local/bin/aria2c",
        "/usr/bin/aria2c",
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|path| path.is_file())
}

/// brew 安装完成后不一定进入当前进程 PATH 缓存，直接查 PATH 与常见 Homebrew 路径。
pub fn resolve_binary_from_paths_only() -> Option<PathBuf> {
    if let Some(found) = find_in_path("aria2c") {
        return Some(found);
    }
    [
        "/opt/homebrew/bin/aria2c",
        "/usr/local/bin/aria2c",
        "/usr/bin/aria2c",
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|path| path.is_file())
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var("PATH").ok()?;
    path.split(':')
        .map(|dir| Path::new(dir).join(name))
        .find(|path| path.is_file())
}

pub fn version_of(path: &Path) -> Option<String> {
    let output = Command::new(path).arg("--version").output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let first = text.lines().next()?;
    // "aria2 version 1.37.0"
    first.split_whitespace().last().map(str::to_string)
}

fn rpc(endpoint: &Endpoint, method: &str, params: Value) -> Result<Value> {
    let mut all_params = Vec::new();
    all_params.push(json!(format!("token:{}", endpoint.secret)));
    if let Value::Array(values) = params {
        all_params.extend(values);
    } else {
        return Err(anyhow!("aria2 RPC 参数必须是数组"));
    }
    let payload = json!({
        "jsonrpc": "2.0",
        "id": "streamsnag",
        "method": method,
        "params": all_params,
    });
    let response = ureq::post(&format!("http://127.0.0.1:{}/jsonrpc", endpoint.port))
        .timeout(Duration::from_secs(10))
        .send_json(payload)
        .map_err(|e| anyhow!("aria2 RPC {method} 请求失败: {e}"))?;
    let body: Value = response.into_json()?;
    if let Some(error) = body.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("未知错误");
        return Err(anyhow!("aria2 {method}: {message}"));
    }
    body.get("result")
        .cloned()
        .ok_or_else(|| anyhow!("aria2 {method} 缺少 result"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::P2POptions;

    #[test]
    fn path_lookup_does_not_find_nonexistent_tool() {
        assert!(find_in_path("streamsnag-tool-that-does-not-exist").is_none());
    }

    #[test]
    fn conf_contains_p2p_and_safety_options() {
        let mut settings = Settings::default();
        settings.p2p = P2POptions {
            enable_dht: false,
            enable_pex: true,
            enable_lpd: true,
            max_peers: 88,
            listen_port: 51413,
            seed_time: 30,
            upload_limit: "200K".into(),
            download_limit: "5M".into(),
            trackers: Vec::new(),
            tracker_urls: Vec::new(),
            tracker_update_interval_hours: 24,
        };
        let conf = build_conf(
            &settings,
            12345,
            "secret",
            Path::new("/tmp/a b/aria2"),
            Path::new("/tmp/a b/aria2/session.txt"),
        );
        assert!(conf.contains("rpc-listen-port=12345"));
        assert!(conf.contains("rpc-secret=secret"));
        assert!(conf.contains("pause=true"));
        assert!(conf.contains("enable-dht=false"));
        assert!(conf.contains("bt-max-peers=88"));
        assert!(conf.contains("listen-port=51413"));
        assert!(conf.contains("seed-time=30"));
        assert!(conf.contains("max-overall-upload-limit=200K"));
        assert!(conf.contains("max-overall-download-limit=5M"));
        // 路径带空格也必须原样写入
        assert!(conf.contains("save-session=/tmp/a b/aria2/session.txt"));
    }

    #[test]
    fn speed_validation() {
        assert!(crate::settings::aria2_speed_valid("500K"));
        assert!(crate::settings::aria2_speed_valid("5m"));
        assert!(crate::settings::aria2_speed_valid("1024"));
        assert!(crate::settings::aria2_speed_valid(""));
        assert!(!crate::settings::aria2_speed_valid("5MB"));
        assert!(!crate::settings::aria2_speed_valid("1.5M"));
        assert!(!crate::settings::aria2_speed_valid("fast"));
        assert!(!crate::settings::aria2_speed_valid("0"));
    }
}
