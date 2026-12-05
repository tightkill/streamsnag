use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// 全局代理设置：只在没有规则命中时生效。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxySettings {
    /// system | direct | custom
    pub mode: String,
    /// mode=custom 时使用，例：http://127.0.0.1:7890 或 socks5://127.0.0.1:1080
    pub url: String,
}

impl Default for ProxySettings {
    fn default() -> Self {
        Self {
            // 跟内核默认一致：跟随 macOS 系统代理
            mode: "system".to_string(),
            url: String::new(),
        }
    }
}

/// 域名规则：命中就用它，优先级高于全局设置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyRule {
    /// 域名匹配：`youtube.com` 命中自身及子域；`*.googlevideo.com` 只命中子域
    #[serde(rename = "match")]
    pub pattern: String,
    /// 代理地址，或关键字 `direct` / `system`
    pub proxy: String,
}

/// 进程级资源限制。会被子进程（内核、ffmpeg）继承。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    /// 目标软上限，0 表示不干预
    pub nofile: u64,
}

impl Default for Limits {
    fn default() -> Self {
        // 分片多的流在合并阶段会开不少句柄，8192 是个安全的默认值
        Self { nofile: 8192 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeOptions {
    /// ffmpeg 用 concat 清单（demuxer）而不是本机虚拟输入。
    /// 默认 false：v0.6.0 起内核默认走 LOCAL_HTTP，本身不会一次性打开全部分片。
    pub use_demuxer: bool,
    /// 纯二进制拼接，完全不调 ffmpeg（TS 无加密时可用）
    pub binary_merge: bool,
    /// 混流目标格式：mp4 | mkv | none（none = 不混流，直接留合并后的原始文件）
    pub mux_format: String,
}

impl Default for MergeOptions {
    fn default() -> Self {
        Self {
            use_demuxer: false,
            binary_merge: false,
            mux_format: "mp4".to_string(),
        }
    }
}

/// 下载调度：并发上限、线程数、启动时是否自动续传。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobOptions {
    /// 同时下载的任务数上限（超出排队）
    pub max_concurrent: usize,
    /// 每个任务的下载线程数（内核 --thread-count）
    pub threads: u32,
    /// daemon 启动时自动把未完成的任务重新排队
    pub auto_resume: bool,
}

impl Default for JobOptions {
    fn default() -> Self {
        Self {
            max_concurrent: 2,
            threads: 8,
            auto_resume: false,
        }
    }
}

/// 存储相关：默认下载目录、完成后是否清理临时文件。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageOptions {
    /// 默认保存目录，空字符串表示用 ~/Movies
    pub default_save_dir: String,
    /// 任务成功完成后自动删除它的临时分片目录（job.json 记录保留）
    pub clean_tmp_on_done: bool,
}

impl Default for StorageOptions {
    fn default() -> Self {
        Self {
            default_save_dir: String::new(),
            clean_tmp_on_done: true,
        }
    }
}

/// ffmpeg 安装源。`source` 取内置 id（auto/official/tsinghua/...）或 `custom`。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FfmpegOptions {
    pub source: String,
    /// `source == custom` 时使用：完整 wheel 地址，或镜像 base 地址
    pub custom_url: String,
}

impl Default for FfmpegOptions {
    fn default() -> Self {
        Self {
            source: "auto".to_string(),
            custom_url: String::new(),
        }
    }
}

/// 首次使用引导的完成状态。
/// `skippedAt` 表示用户跳过：跳过也不再自动弹出，直到手动「重新运行引导」。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct OnboardingState {
    pub completed: bool,
    pub skipped_at: Option<u64>,
    pub completed_at: Option<u64>,
}

impl OnboardingState {
    pub fn dismissed(&self) -> bool {
        self.completed || self.skipped_at.is_some()
    }
}

/// 应用自动更新偏好。daemon 只是替壳持久化这个开关：
/// 检测/下载/安装全部由 Tauri 壳的 updater 插件完成。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UpdaterOptions {
    /// 启动时静默检查新版本（默认开）
    pub auto_check: bool,
}

impl Default for UpdaterOptions {
    fn default() -> Self {
        Self { auto_check: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub proxy: ProxySettings,
    pub rules: Vec<ProxyRule>,
    pub limits: Limits,
    pub merge: MergeOptions,
    pub jobs: JobOptions,
    pub storage: StorageOptions,
    pub ffmpeg: FfmpegOptions,
    pub onboarding: OnboardingState,
    pub updater: UpdaterOptions,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            proxy: ProxySettings::default(),
            rules: Vec::new(),
            limits: Limits::default(),
            merge: MergeOptions::default(),
            jobs: JobOptions::default(),
            storage: StorageOptions::default(),
            ffmpeg: FfmpegOptions::default(),
            onboarding: OnboardingState::default(),
            updater: UpdaterOptions::default(),
        }
    }
}

pub fn path(dir: &Path) -> std::path::PathBuf {
    dir.join("settings.json")
}

pub fn load(dir: &Path) -> Settings {
    let file = path(dir);
    let Ok(raw) = std::fs::read(&file) else {
        return Settings::default();
    };
    serde_json::from_slice(&raw).unwrap_or_else(|e| {
        tracing::warn!("settings.json 损坏，使用默认设置: {e}");
        Settings::default()
    })
}

pub fn save(dir: &Path, settings: &Settings) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join("settings.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(settings)?)?;
    std::fs::rename(&tmp, path(dir)).context("写入 settings.json 失败")?;
    Ok(())
}
