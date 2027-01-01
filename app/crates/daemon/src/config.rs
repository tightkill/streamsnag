use anyhow::{Context, Result};
use serde::Serialize;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const APP_ID: &str = "com.streamsnag.desktop";
/// 旧品牌（N_m3u8DL Desktop）的数据目录：首次用新版本启动时整体搬移。
const LEGACY_APP_ID: &str = "com.nm3u8dl.desktop";

/// 数据目录迁移（品牌更名 com.nm3u8dl.desktop → com.streamsnag.desktop）：
/// 新目录不存在且旧目录存在时，把旧目录整体 rename 成新目录，内核/ffmpeg/任务/设置全保留。
/// 返回实际使用的数据目录。搬移失败（极少见）则沿用旧目录并打日志。
/// 注意：与 shell 侧 daemon.rs 的同名逻辑保持一致。
pub fn migrate_app_dir(app_support: &Path) -> PathBuf {
    let new_dir = app_support.join(APP_ID);
    if new_dir.exists() {
        return new_dir;
    }
    let legacy = app_support.join(LEGACY_APP_ID);
    if !legacy.exists() {
        return new_dir;
    }
    match fs::rename(&legacy, &new_dir) {
        Ok(()) => {
            eprintln!(
                "[migrate] 数据目录已迁移: {} -> {}",
                legacy.display(),
                new_dir.display()
            );
            new_dir
        }
        Err(e) => {
            eprintln!(
                "[migrate] 数据目录迁移失败（沿用旧目录）: {e}；旧: {}，新: {}",
                legacy.display(),
                new_dir.display()
            );
            legacy
        }
    }
}

#[derive(Debug, Default)]
pub struct Args {
    pub port: u16,
    pub open: bool,
    pub kernel: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub print_token: bool,
    /// .app 启动器模式：拉起真正的 daemon 子进程并照看它的生命周期
    pub app_mode: bool,
    /// 强制进入服务模式（子进程用，抵消 .app 路径的自动判定）
    pub force_daemon: bool,
}

impl Args {
    pub fn parse() -> Self {
        let mut a = Args {
            port: 0,
            open: true,
            ..Default::default()
        };
        let mut it = std::env::args().skip(1);
        while let Some(k) = it.next() {
            match k.as_str() {
                "--port" => a.port = it.next().and_then(|v| v.parse().ok()).unwrap_or(0),
                "--no-open" => a.open = false,
                "--kernel" => a.kernel = it.next().map(PathBuf::from),
                "--data-dir" => a.data_dir = it.next().map(PathBuf::from),
                "--app-mode" => a.app_mode = true,
                "--daemon" => a.force_daemon = true,
                "--print-token" => a.print_token = true,
                "--help" | "-h" => {
                    print_help();
                    std::process::exit(0);
                }
                other => {
                    eprintln!("未知参数: {other}");
                    print_help();
                    std::process::exit(2);
                }
            }
        }
        a
    }
}

pub fn print_help() {
    println!(
        "拾流 (StreamSnag) —— N_m3u8DL-RE 本地守护进程\n\n\
         用法: nm3u8dl-daemon [选项]\n\n\
         --port <N>        监听端口，0 表示随机（默认）\n\
         --no-open         启动后不自动打开浏览器\n\
         --kernel <PATH>   指定内核二进制绝对路径\n\
         --data-dir <DIR>  覆盖数据目录\n\
         --app-mode        .app 启动器模式（拉起并照看 daemon 子进程）\n\
         --daemon          强制作为服务运行（.app 内部子进程使用）\n\
         --print-token     只打印当前 token 后退出"
    );
}

#[derive(Debug, Serialize)]
pub struct RuntimeInfo {
    pub port: u16,
    pub token: String,
    pub pid: u32,
    pub url: String,
    pub kernel: Option<String>,
    pub kernel_version: Option<String>,
}

#[derive(Debug)]
pub struct AppConfig {
    pub data_dir: PathBuf,
    pub token: String,
    pub port: u16,
    pub kernel_override: Option<PathBuf>,
}

impl Args {
    /// 数据目录：命令行 > 环境变量（打包回归用）> Application Support。
    pub fn effective_data_dir(&self) -> Result<PathBuf> {
        if let Some(dir) = &self.data_dir {
            return Ok(dir.clone());
        }
        if let Ok(dir) = std::env::var("NM3U8DL_DATA_DIR") {
            if !dir.trim().is_empty() {
                return Ok(PathBuf::from(dir));
            }
        }
        let home = std::env::var("HOME").context("缺少 HOME 环境变量")?;
        Ok(migrate_app_dir(&PathBuf::from(&home).join("Library/Application Support")))
    }
}

impl AppConfig {
    pub fn boot(args: &Args) -> Result<Self> {
        let data_dir = args.effective_data_dir()?;
        fs::create_dir_all(&data_dir)?;
        // 数据目录里有任务 Cookie、代理凭据、aria2 RPC secret 等敏感信息，
        // 目录本身设为 0700，避免同机其他用户读取子文件。
        set_private_dir(&data_dir);
        for sub in ["kernels", "jobs", "probes"] {
            let dir = data_dir.join(sub);
            fs::create_dir_all(&dir)?;
            set_private_dir(&dir);
        }
        let token = load_or_create_token(&data_dir.join("token"))?;
        Ok(Self {
            data_dir,
            token,
            port: args.port,
            kernel_override: args.kernel.clone(),
        })
    }

    pub fn kernels_dir(&self) -> PathBuf {
        self.data_dir.join("kernels")
    }
    pub fn jobs_dir(&self) -> PathBuf {
        self.data_dir.join("jobs")
    }
    pub fn probes_dir(&self) -> PathBuf {
        self.data_dir.join("probes")
    }
    pub fn home(&self) -> PathBuf {
        PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/".into()))
    }
    pub fn default_save_dir(&self) -> PathBuf {
        self.home().join("Movies")
    }
    pub fn write_runtime(&self, info: &RuntimeInfo) -> Result<()> {
        let path = self.data_dir.join("runtime.json");
        fs::write(path, serde_json::to_vec_pretty(info)?)?;
        Ok(())
    }
}

fn set_private_dir(path: &Path) {
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
}

/// token 落盘（0600），保证同一用户再次启动时浏览器 cookie 仍然有效。
fn load_or_create_token(path: &Path) -> Result<String> {
    if let Ok(s) = fs::read_to_string(path) {
        let s = s.trim().to_string();
        if s.len() >= 32 {
            return Ok(s);
        }
    }
    let token = random_hex(32);
    fs::write(path, &token)?;
    let mut perm = fs::metadata(path)?.permissions();
    perm.set_mode(0o600);
    fs::set_permissions(path, perm)?;
    Ok(token)
}

pub fn random_hex(n: usize) -> String {
    use std::io::Read;
    let mut buf = vec![0u8; n];
    if let Ok(mut f) = fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut buf);
    }
    let mut out = String::with_capacity(n * 2);
    for b in buf {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// 内核定位顺序：显式参数 → 环境变量 → kernels/current → kernels 下最新版本 → PATH
pub fn resolve_kernel(cfg: &AppConfig) -> Option<PathBuf> {
    if let Some(p) = &cfg.kernel_override {
        if p.exists() {
            return Some(p.clone());
        }
    }
    if let Ok(p) = std::env::var("NM3U8DL_KERNEL") {
        let p = PathBuf::from(p);
        if p.exists() {
            return Some(p);
        }
    }
    let current = cfg.kernels_dir().join("current/N_m3u8DL-RE");
    if current.exists() {
        return Some(current);
    }
    let mut versions: Vec<PathBuf> = fs::read_dir(cfg.kernels_dir())
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.is_dir() && p.join("N_m3u8DL-RE").exists())
                .collect()
        })
        .unwrap_or_default();
    versions.sort();
    if let Some(last) = versions.pop() {
        return Some(last.join("N_m3u8DL-RE"));
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in path_var.split(':') {
            let p = Path::new(dir).join("N_m3u8DL-RE");
            if p.exists() {
                return Some(p);
            }
        }
    }
    None
}

#[cfg(test)]
mod brand_migration_tests {
    use super::*;

    #[test]
    fn legacy_dir_is_moved_to_new_brand_dir() {
        let base = std::env::temp_dir().join(format!("nm3-mig-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let app_support = base.join("Library/Application Support");
        let legacy = app_support.join(LEGACY_APP_ID);
        fs::create_dir_all(legacy.join("kernels")).unwrap();
        fs::write(legacy.join("token"), "x".repeat(40)).unwrap();

        let dir = migrate_app_dir(&app_support);
        assert_eq!(dir, app_support.join(APP_ID));
        assert!(dir.join("token").exists(), "token 应随目录搬移");
        assert!(!legacy.exists(), "旧目录应不复存在");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn fresh_install_and_existing_new_dir_are_noop() {
        let base = std::env::temp_dir().join(format!("nm3-mig-test2-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let app_support = base.join("Library/Application Support");
        // 全新安装：旧目录不存在，返回新目录（不创建）
        assert_eq!(migrate_app_dir(&app_support), app_support.join(APP_ID));
        // 新目录已存在：不动
        fs::create_dir_all(app_support.join(APP_ID)).unwrap();
        fs::write(app_support.join(APP_ID).join("marker"), "1").unwrap();
        assert_eq!(migrate_app_dir(&app_support), app_support.join(APP_ID));
        let _ = fs::remove_dir_all(&base);
    }
}
