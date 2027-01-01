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

/// 最近下载目录保留条数
pub const MAX_RECENT_SAVE_DIRS: usize = 10;

/// 存储相关：默认下载目录、最近下载目录、完成后是否清理临时文件。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageOptions {
    /// 默认保存目录，空字符串表示用 ~/Movies
    pub default_save_dir: String,
    /// 最近下载使用的目录（最新在前），新建任务时优先预填
    #[serde(default)]
    pub recent_save_dirs: Vec<String>,
    /// 任务成功完成后自动删除它的临时分片目录（job.json 记录保留）
    pub clean_tmp_on_done: bool,
}

impl StorageOptions {
    /// 记录一次下载使用的目录：去重后置顶，超出上限截断。
    pub fn record_recent_save_dir(&mut self, dir: &str) {
        let trimmed = dir.trim();
        let normalized = if trimmed == "/" {
            "/"
        } else {
            trimmed.trim_end_matches('/')
        };
        if normalized.is_empty() {
            return;
        }
        self.recent_save_dirs.retain(|d| d != normalized);
        self.recent_save_dirs.insert(0, normalized.to_string());
        self.recent_save_dirs.truncate(MAX_RECENT_SAVE_DIRS);
    }
}

impl Default for StorageOptions {
    fn default() -> Self {
        Self {
            default_save_dir: String::new(),
            recent_save_dirs: Vec::new(),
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

/// 混流时引入的外部媒体（对应一条 `--mux-import`）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct MuxImport {
    /// 绝对路径（需存在）
    pub path: String,
    /// 语言代码（可选）
    pub lang: String,
    /// 名称/描述（可选）
    pub name: String,
}

impl MuxImport {
    pub fn is_empty(&self) -> bool {
        self.path.trim().is_empty() && self.lang.trim().is_empty() && self.name.trim().is_empty()
    }
}

/// N_m3u8DL-RE 高级参数：全局作为新建任务默认值，任务级可覆盖。
/// 所有字段都带 serde 默认值，老版本 settings.json 缺字段时自动补齐。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct AdvancedOptions {
    // ---- 下载 ----
    /// --download-retry-count
    pub download_retry_count: u32,
    /// --http-request-timeout（秒）
    pub http_request_timeout: u32,
    /// --check-segments-count
    pub check_segments_count: bool,
    /// --append-url-params
    pub append_url_params: bool,
    /// --concurrent-download
    pub concurrent_download: bool,
    /// --save-pattern，需以 <SaveName> 开头（应用按该前缀识别产物）
    pub save_pattern: String,
    /// --custom-range，如 0-10 / 10- / -99 / 05:00-20:00
    pub custom_range: String,
    /// --no-date-info
    pub no_date_info: bool,
    /// --max-speed，如 15M / 100K
    pub max_speed: String,
    // ---- 字幕 ----
    /// --sub-format：SRT | VTT
    pub sub_format: String,
    /// --auto-subtitle-fix
    pub auto_subtitle_fix: bool,
    /// --sub-only
    pub sub_only: bool,
    // ---- 解密 ----
    /// --key，可多条：每行 KEY 或 KID:KEY
    pub keys: Vec<String>,
    /// --key-text-file
    pub key_text_file: String,
    /// --decryption-engine：空 = 内核默认；MP4DECRYPT | FFMPEG | SHAKA_PACKAGER
    pub decryption_engine: String,
    /// --decryption-binary-path
    pub decryption_binary_path: String,
    /// --mp4-real-time-decryption
    pub mp4_real_time_decryption: bool,
    // ---- 选流 ----
    /// 覆盖已选视频轨的 -sv 表达式（留空则用勾选结果）
    pub select_video: String,
    /// 覆盖已选音频轨的 -sa 表达式
    pub select_audio: String,
    /// 覆盖已选字幕轨的 -ss 表达式
    pub select_subtitle: String,
    /// --ad-keyword
    pub ad_keyword: String,
    // ---- 直播录制 ----
    /// --live-perform-as-vod
    pub live_perform_as_vod: bool,
    /// --live-real-time-merge
    pub live_real_time_merge: bool,
    /// --live-keep-segments
    pub live_keep_segments: bool,
    /// --live-pipe-mux
    pub live_pipe_mux: bool,
    /// --live-fix-vtt-by-audio
    pub live_fix_vtt_by_audio: bool,
    /// --live-record-limit，格式 HH:MM:SS，留空不限
    pub live_record_limit: String,
    /// --live-wait-time（秒），0 = 不传由内核自动决定
    pub live_wait_time: u32,
    /// --live-take-count
    pub live_take_count: u32,
    // ---- 混流扩展（-M / --mux-import） ----
    /// -M muxer=：空 = 内核默认（ffmpeg）；ffmpeg | mkvmerge
    pub muxer: String,
    /// -M bin_path=
    pub muxer_bin_path: String,
    /// -M skip_sub=true
    pub mux_skip_sub: bool,
    /// -M keep=true
    pub mux_keep: bool,
    /// --mux-import 列表
    pub mux_imports: Vec<MuxImport>,
}

impl Default for AdvancedOptions {
    fn default() -> Self {
        Self {
            download_retry_count: 3,
            http_request_timeout: 100,
            check_segments_count: true,
            append_url_params: false,
            concurrent_download: false,
            save_pattern: String::new(),
            custom_range: String::new(),
            no_date_info: false,
            max_speed: String::new(),
            sub_format: "SRT".to_string(),
            auto_subtitle_fix: true,
            sub_only: false,
            keys: Vec::new(),
            key_text_file: String::new(),
            decryption_engine: String::new(),
            decryption_binary_path: String::new(),
            mp4_real_time_decryption: false,
            select_video: String::new(),
            select_audio: String::new(),
            select_subtitle: String::new(),
            ad_keyword: String::new(),
            live_perform_as_vod: false,
            live_real_time_merge: false,
            live_keep_segments: true,
            live_pipe_mux: false,
            live_fix_vtt_by_audio: false,
            live_record_limit: String::new(),
            live_wait_time: 0,
            live_take_count: 16,
            muxer: String::new(),
            muxer_bin_path: String::new(),
            mux_skip_sub: false,
            mux_keep: false,
            mux_imports: Vec::new(),
        }
    }
}

impl AdvancedOptions {
    /// 裁剪空白并规范化枚举大小写。
    pub fn normalize(&mut self) {
        self.save_pattern = self.save_pattern.trim().to_string();
        self.custom_range = self.custom_range.trim().to_string();
        self.max_speed = self.max_speed.trim().to_string();
        self.sub_format = self.sub_format.trim().to_ascii_uppercase();
        if self.sub_format.is_empty() {
            self.sub_format = "SRT".to_string();
        }
        self.keys = self
            .keys
            .iter()
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty())
            .collect();
        self.key_text_file = self.key_text_file.trim().to_string();
        self.decryption_engine = self.decryption_engine.trim().to_ascii_uppercase();
        self.decryption_binary_path = self.decryption_binary_path.trim().to_string();
        self.select_video = self.select_video.trim().to_string();
        self.select_audio = self.select_audio.trim().to_string();
        self.select_subtitle = self.select_subtitle.trim().to_string();
        self.ad_keyword = self.ad_keyword.trim().to_string();
        self.live_record_limit = self.live_record_limit.trim().to_string();
        self.muxer = self.muxer.trim().to_ascii_lowercase();
        self.muxer_bin_path = self.muxer_bin_path.trim().to_string();
        self.mux_imports = self
            .mux_imports
            .iter()
            .filter(|i| !i.is_empty())
            .map(|i| MuxImport {
                path: i.path.trim().to_string(),
                lang: i.lang.trim().to_string(),
                name: i.name.trim().to_string(),
            })
            .collect();
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.download_retry_count > 50 {
            return Err("分片重试次数应在 0–50 之间".into());
        }
        if !(1..=3600).contains(&self.http_request_timeout) {
            return Err("HTTP 请求超时应在 1–3600 秒之间".into());
        }
        if !self.max_speed.is_empty() && !valid_speed(&self.max_speed) {
            return Err("限速格式无效，例如 15M、100K 或 1.5Mbps".into());
        }
        if !self.save_pattern.is_empty() {
            if self.save_pattern.chars().count() > 200 {
                return Err("命名模板过长（最多 200 字符）".into());
            }
            if has_control(&self.save_pattern) {
                return Err("命名模板不能包含换行或控制字符".into());
            }
            if self.save_pattern.contains('/') || self.save_pattern.contains('\\') {
                return Err("命名模板不能包含路径分隔符".into());
            }
            if !self.save_pattern.starts_with("<SaveName>") {
                return Err("命名模板需以 <SaveName> 开头，便于应用识别产物".into());
            }
        }
        if !self.custom_range.is_empty() && !valid_range(&self.custom_range) {
            return Err("分片范围格式无效，例如 0-10、10-、-99、05:00-20:00".into());
        }
        if !matches!(self.sub_format.as_str(), "SRT" | "VTT") {
            return Err("字幕格式只能是 SRT 或 VTT".into());
        }
        if !matches!(
            self.decryption_engine.as_str(),
            "" | "MP4DECRYPT" | "FFMPEG" | "SHAKA_PACKAGER"
        ) {
            return Err("解密引擎只能是 MP4DECRYPT / FFMPEG / SHAKA_PACKAGER 或留空".into());
        }
        for (path, label) in [
            (&self.key_text_file, "密钥文件路径"),
            (&self.decryption_binary_path, "解密程序路径"),
        ] {
            if path.chars().count() > 1024 || has_control(path) {
                return Err(format!("{label}无效"));
            }
        }
        for key in &self.keys {
            if key.chars().count() > 4096
                || !key
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | ':' | '_' | '-'))
            {
                return Err("解密密钥格式无效：每行应为 KEY 或 KID:KEY（十六进制 / base64）".into());
            }
        }
        for (expr, label) in [
            (&self.select_video, "视频选流表达式"),
            (&self.select_audio, "音频选流表达式"),
            (&self.select_subtitle, "字幕选流表达式"),
            (&self.ad_keyword, "广告分片关键字"),
        ] {
            if expr.chars().count() > 500 || has_control(expr) {
                return Err(format!("{label}无效（最多 500 字符且不能包含换行）"));
            }
        }
        if !self.live_record_limit.is_empty() && !valid_time_limit(&self.live_record_limit) {
            return Err("直播录制时长格式应为 HH:MM:SS，例如 00:30:00".into());
        }
        if self.live_wait_time > 3600 {
            return Err("直播刷新间隔应在 0–3600 秒之间".into());
        }
        if !(1..=999).contains(&self.live_take_count) {
            return Err("直播首次分片数量应在 1–999 之间".into());
        }
        if !matches!(self.muxer.as_str(), "" | "ffmpeg" | "mkvmerge") {
            return Err("混流器只能是 ffmpeg / mkvmerge 或留空".into());
        }
        if self.muxer_bin_path.chars().count() > 1024 || has_control(&self.muxer_bin_path) {
            return Err("混流器路径无效".into());
        }
        if self.muxer_bin_path.contains(':') {
            return Err("混流器路径不能包含冒号（-M 参数以冒号分隔）".into());
        }
        for (idx, imp) in self.mux_imports.iter().enumerate() {
            let n = idx + 1;
            if imp.path.is_empty() {
                return Err(format!("第 {n} 个外部媒体缺少文件路径"));
            }
            if imp.path.chars().count() > 1024 || has_control(&imp.path) || imp.path.contains(':') {
                return Err(format!("第 {n} 个外部媒体路径无效（不能包含换行或冒号）"));
            }
            if !std::path::Path::new(&imp.path).is_absolute() {
                return Err(format!("第 {n} 个外部媒体路径需为绝对路径"));
            }
            if !std::path::Path::new(&imp.path).is_file() {
                return Err(format!("外部媒体文件不存在：{}", imp.path));
            }
            if imp.lang.chars().count() > 64 || has_control(&imp.lang) || imp.lang.contains(':') {
                return Err(format!("第 {n} 个外部媒体语言代码无效"));
            }
            if imp.name.chars().count() > 200
                || has_control(&imp.name)
                || imp.name.contains('"')
                || imp.name.contains(':')
            {
                return Err(format!("第 {n} 个外部媒体名称无效（不能包含引号、冒号或换行）"));
            }
        }
        Ok(())
    }
}

fn valid_time_limit(s: &str) -> bool {
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 3 {
        return false;
    }
    let digits = |p: &str, max_len: usize| {
        !p.is_empty() && p.len() <= max_len && p.chars().all(|c| c.is_ascii_digit())
    };
    if !digits(parts[0], 4) || parts[1].len() != 2 || parts[2].len() != 2 {
        return false;
    }
    if !digits(parts[1], 2) || !digits(parts[2], 2) {
        return false;
    }
    let minute: u32 = parts[1].parse().unwrap_or(99);
    let second: u32 = parts[2].parse().unwrap_or(99);
    minute < 60 && second < 60
}

fn has_control(s: &str) -> bool {
    s.chars().any(|c| c == '\0' || c == '\r' || c == '\n')
}

fn valid_speed(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    let num = if let Some(v) = lower.strip_suffix("mbps") {
        v
    } else if let Some(v) = lower.strip_suffix("kbps") {
        v
    } else if let Some(v) = lower.strip_suffix('m') {
        v
    } else if let Some(v) = lower.strip_suffix('k') {
        v
    } else if let Some(v) = lower.strip_suffix('b') {
        v
    } else {
        lower.as_str()
    };
    let num = num.trim();
    !num.is_empty()
        && num.chars().all(|c| c.is_ascii_digit() || c == '.')
        && num.parse::<f64>().map(|v| v > 0.0).unwrap_or(false)
}

fn valid_range(s: &str) -> bool {
    let mut parts = s.split('-');
    let Some(left) = parts.next() else {
        return false;
    };
    let Some(right) = parts.next() else {
        return false;
    };
    if parts.next().is_some() {
        return false;
    }
    let left = left.trim();
    let right = right.trim();
    if left.is_empty() && right.is_empty() {
        return false;
    }
    let point_ok = |p: &str| {
        if p.is_empty() {
            return true;
        }
        if p.chars().all(|c| c.is_ascii_digit()) {
            return true;
        }
        p.contains(':')
            && p.split(':')
                .all(|seg| !seg.is_empty() && seg.chars().all(|c| c.is_ascii_digit()))
    };
    point_ok(left) && point_ok(right)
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

/// P2P（BT/磁力）引擎设置，应用到内置 aria2 进程。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct P2POptions {
    /// 启用 DHT（无 Tracker 时靠 DHT 找 peer）
    pub enable_dht: bool,
    /// 启用 Peer Exchange
    pub enable_pex: bool,
    /// 启用局域网发现（LPD）
    pub enable_lpd: bool,
    /// 单个 BT 任务最大 peer 数
    pub max_peers: u32,
    /// BT 监听端口；0 表示使用 aria2 默认端口段
    pub listen_port: u32,
    /// 下载完成后做种时长（分钟）；0 表示完成即停止
    pub seed_time: u32,
    /// 全局上传限速（如 100K / 1M），空串不限
    pub upload_limit: String,
    /// 全局下载限速（aria2 引擎全部任务），空串不限
    pub download_limit: String,
    /// 自定义 Tracker 列表：应用到之后新建的磁力 / .torrent 任务（aria2 bt-tracker）
    pub trackers: Vec<String>,
    /// 动态 Tracker 列表订阅地址（http/https 文本列表，最多 10 个）
    pub tracker_urls: Vec<String>,
    /// 动态 Tracker 列表自动刷新间隔（小时）；0 表示仅保存配置变更或手动更新时刷新
    pub tracker_update_interval_hours: u32,
}

impl Default for P2POptions {
    fn default() -> Self {
        Self {
            enable_dht: true,
            enable_pex: true,
            enable_lpd: false,
            max_peers: 55,
            listen_port: 0,
            seed_time: 0,
            upload_limit: String::new(),
            download_limit: String::new(),
            trackers: Vec::new(),
            tracker_urls: Vec::new(),
            tracker_update_interval_hours: 24,
        }
    }
}

impl P2POptions {
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=500).contains(&self.max_peers) {
            return Err("P2P 最大 peer 数应在 1–500 之间".into());
        }
        if self.listen_port != 0 && !(1024..=65535).contains(&self.listen_port) {
            return Err("P2P 监听端口应为 0（自动）或 1024–65535".into());
        }
        if self.seed_time > 10080 {
            return Err("做种时长应不超过 10080 分钟（7 天）".into());
        }
        for (value, label) in [(&self.upload_limit, "上传限速"), (&self.download_limit, "下载限速")] {
            if !aria2_speed_valid(value) {
                return Err(format!("{label}格式无效，应为整数并可带 K/M 后缀，例如 500K、5M"));
            }
        }
        let trackers = self.normalized_trackers();
        if trackers.len() > 100 {
            return Err("自定义 Tracker 最多 100 条".into());
        }
        for tracker in &trackers {
            validate_tracker_url(tracker)?;
        }
        let urls = self.normalized_tracker_urls();
        if urls.len() > 10 {
            return Err("Tracker 订阅地址最多 10 个".into());
        }
        for url in &urls {
            validate_tracker_subscription_url(url)?;
        }
        if self.tracker_update_interval_hours > 168 {
            return Err("Tracker 自动更新间隔应在 0–168 小时之间（0 表示仅手动更新）".into());
        }
        Ok(())
    }

    /// 去空白、去空行、去重后的 Tracker 列表。
    pub fn normalized_trackers(&self) -> Vec<String> {
        dedup_trimmed(&self.trackers, usize::MAX)
    }

    /// 去空白、去空行、去重后的 Tracker 订阅地址列表。
    pub fn normalized_tracker_urls(&self) -> Vec<String> {
        dedup_trimmed(&self.tracker_urls, usize::MAX)
    }
}

fn dedup_trimmed(list: &[String], limit: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in list {
        let value = raw.trim();
        if value.is_empty() {
            continue;
        }
        if !out.iter().any(|existing| existing.eq_ignore_ascii_case(value)) {
            out.push(value.to_string());
            if out.len() >= limit {
                break;
            }
        }
    }
    out
}

/// 校验单个 Tracker 地址：udp/http/https/ws/wss，带主机名，长度受限。
pub fn validate_tracker_url(tracker: &str) -> Result<(), String> {
    if tracker.len() > 600 {
        return Err(format!(
            "Tracker 地址过长：{}…",
            &tracker[..48.min(tracker.len())]
        ));
    }
    let parsed = url::Url::parse(tracker).map_err(|_| format!("Tracker 地址无效：{tracker}"))?;
    if !matches!(parsed.scheme(), "udp" | "http" | "https" | "ws" | "wss") {
        return Err(format!(
            "Tracker 仅支持 udp://、http(s):// 或 ws(s):// 地址：{tracker}"
        ));
    }
    if parsed.host_str().map(str::is_empty).unwrap_or(true) {
        return Err(format!("Tracker 缺少主机名：{tracker}"));
    }
    Ok(())
}

/// 校验 Tracker 列表订阅地址：仅 http/https，带主机名。
pub fn validate_tracker_subscription_url(url: &str) -> Result<(), String> {
    if url.len() > 600 {
        return Err(format!("Tracker 订阅地址过长：{}…", &url[..48.min(url.len())]));
    }
    let parsed =
        url::Url::parse(url).map_err(|_| format!("Tracker 订阅地址无效：{url}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!(
            "Tracker 订阅地址只支持 http:// 或 https://：{url}"
        ));
    }
    if parsed.host_str().map(str::is_empty).unwrap_or(true) {
        return Err(format!("Tracker 订阅地址缺少主机名：{url}"));
    }
    Ok(())
}

/// aria2 限速格式：空串或「整数 + 可选 K/M」。
pub fn aria2_speed_valid(s: &str) -> bool {
    let s = s.trim();
    if s.is_empty() {
        return true;
    }
    let bytes = s.as_bytes();
    let (digits, multiplier) = match bytes.last() {
        Some(b'K') | Some(b'k') => (&s[..s.len() - 1], Some(1024u64)),
        Some(b'M') | Some(b'm') => (&s[..s.len() - 1], Some(1024 * 1024)),
        _ => (s, None),
    };
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let value = digits.parse::<u64>().unwrap_or(0);
    let total = value.saturating_mul(multiplier.unwrap_or(1));
    total > 0
}

/// 归一化 aria2 限速串：去空白，空串视为不限速。
pub fn normalize_aria2_speed(s: &str) -> Result<Option<String>, String> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(None);
    }
    if !aria2_speed_valid(s) {
        return Err(format!("限速格式无效：{s}（应为整数并可带 K/M 后缀，例如 500K、5M）"));
    }
    Ok(Some(s.to_string()))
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
    pub advanced: AdvancedOptions,
    pub p2p: P2POptions,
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
            advanced: AdvancedOptions::default(),
            p2p: P2POptions::default(),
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
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path(dir)).context("写入 settings.json 失败")?;
    Ok(())
}

#[cfg(test)]
mod advanced_tests {
    use super::*;

    #[test]
    fn defaults_are_valid_and_normalized() {
        let mut a = AdvancedOptions::default();
        assert!(a.validate().is_ok());
        a.sub_format = " vtt ".into();
        a.keys = vec![" 0123:abcd ".into(), "  ".into()];
        a.normalize();
        assert_eq!(a.sub_format, "VTT");
        assert_eq!(a.keys, vec!["0123:abcd".to_string()]);
        assert!(a.validate().is_ok());
    }

    #[test]
    fn rejects_invalid_fields() {
        let mut a = AdvancedOptions::default();
        a.save_pattern = "<Resolution>_<SaveName>".into();
        assert!(a.validate().is_err(), "模板需以 <SaveName> 开头");
        a.save_pattern = "<SaveName>/../x".into();
        assert!(a.validate().is_err(), "模板不能带路径");

        let mut a = AdvancedOptions::default();
        a.custom_range = "0-10-20".into();
        assert!(a.validate().is_err());
        a.custom_range = "05:00-20:00".into();
        assert!(a.validate().is_ok());
        a.custom_range = "-99".into();
        assert!(a.validate().is_ok());

        let mut a = AdvancedOptions::default();
        a.max_speed = "15M".into();
        assert!(a.validate().is_ok());
        a.max_speed = "fast".into();
        assert!(a.validate().is_err());

        let mut a = AdvancedOptions::default();
        a.decryption_engine = "BOGUS".into();
        assert!(a.validate().is_err());
        a.decryption_engine = "FFMPEG".into();
        assert!(a.validate().is_ok());

        let mut a = AdvancedOptions::default();
        a.keys = vec!["not a key".into()];
        assert!(a.validate().is_err());

        // Phase 2：直播与混流扩展
        let mut a = AdvancedOptions::default();
        a.live_record_limit = "10:00".into();
        assert!(a.validate().is_err());
        a.live_record_limit = "00:10:00".into();
        assert!(a.validate().is_ok());
        a.live_take_count = 0;
        assert!(a.validate().is_err());
        a.live_take_count = 16;
        a.live_wait_time = 4000;
        assert!(a.validate().is_err());

        let mut a = AdvancedOptions::default();
        a.muxer = "mkvmerge".into();
        assert!(a.validate().is_ok());
        a.muxer = "bogus".into();
        assert!(a.validate().is_err());
        a.muxer = "".into();
        a.muxer_bin_path = "/opt/bin:x".into();
        assert!(a.validate().is_err());
        a.muxer_bin_path = String::new();

        let file = std::env::temp_dir().join("nm3-mux-import-test.srt");
        std::fs::write(&file, "1\n00:00:00,000 --> 00:00:01,000\nhi\n").unwrap();
        a.mux_imports = vec![MuxImport {
            path: file.display().to_string(),
            lang: "chi".into(),
            name: "中文".into(),
        }];
        assert!(a.validate().is_ok());
        a.mux_imports[0].path = "relative.srt".into();
        assert!(a.validate().is_err());
        a.mux_imports[0].path = "/tmp/definitely-missing-nm3.srt".into();
        assert!(a.validate().is_err());
        a.mux_imports[0].path = file.display().to_string();
        a.mux_imports[0].name = "bad\"name".into();
        assert!(a.validate().is_err());
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn old_settings_json_gets_advanced_default() {
        let raw = r#"{"proxy":{"mode":"system","url":""},"rules":[]}"#;
        let s: Settings = serde_json::from_str(raw).unwrap();
        assert_eq!(s.advanced, AdvancedOptions::default());
        assert!(s.storage.recent_save_dirs.is_empty());
    }

    #[test]
    fn recent_save_dirs_dedup_and_cap() {
        let mut storage = StorageOptions::default();
        storage.record_recent_save_dir("/Users/tk/Downloads");
        storage.record_recent_save_dir("/Users/tk/Movies/");
        storage.record_recent_save_dir("/Users/tk/Downloads");
        assert_eq!(
            storage.recent_save_dirs,
            vec!["/Users/tk/Downloads".to_string(), "/Users/tk/Movies".to_string()]
        );
        storage.record_recent_save_dir("   ");
        assert_eq!(storage.recent_save_dirs.len(), 2);

        for i in 0..MAX_RECENT_SAVE_DIRS + 3 {
            storage.record_recent_save_dir(&format!("/tmp/dir-{i}"));
        }
        assert_eq!(storage.recent_save_dirs.len(), MAX_RECENT_SAVE_DIRS);
        assert_eq!(
            storage.recent_save_dirs[0],
            format!("/tmp/dir-{}", MAX_RECENT_SAVE_DIRS + 2)
        );
    }

    #[test]
    fn validates_custom_trackers() {
        let mut p2p = P2POptions::default();
        assert!(p2p.validate().is_ok());
        p2p.trackers = vec![
            " udp://tracker.example:1337/announce ".into(),
            "".into(),
            "https://tracker.example/announce".into(),
            "udp://TRACKER.example:1337/announce".into(),
        ];
        assert!(p2p.validate().is_ok());
        assert_eq!(p2p.normalized_trackers().len(), 2);
        p2p.trackers = vec!["ftp://tracker.example/announce".into()];
        assert!(p2p.validate().unwrap_err().contains("仅支持"));
        p2p.trackers = vec!["not a url".into()];
        assert!(p2p.validate().unwrap_err().contains("无效"));
        p2p.trackers = (0..101)
            .map(|i| format!("udp://tracker{i}.example:1337/announce"))
            .collect();
        assert!(p2p.validate().unwrap_err().contains("最多 100"));

        // 动态订阅地址与刷新间隔
        let mut p2p = P2POptions::default();
        assert_eq!(p2p.tracker_update_interval_hours, 24);
        p2p.tracker_urls = vec![
            " https://example.com/trackers.txt ".into(),
            "".into(),
            "https://EXAMPLE.com/trackers.txt".into(),
        ];
        assert!(p2p.validate().is_ok());
        assert_eq!(p2p.normalized_tracker_urls(), vec!["https://example.com/trackers.txt"]);
        p2p.tracker_urls = vec!["ftp://example.com/trackers.txt".into()];
        assert!(p2p.validate().unwrap_err().contains("只支持 http"));
        p2p.tracker_urls = vec!["not a url".into()];
        assert!(p2p.validate().unwrap_err().contains("无效"));
        p2p.tracker_urls = (0..11)
            .map(|i| format!("https://example.com/list{i}.txt"))
            .collect();
        assert!(p2p.validate().unwrap_err().contains("最多 10"));
        p2p.tracker_urls.clear();
        p2p.tracker_update_interval_hours = 169;
        assert!(p2p.validate().unwrap_err().contains("0–168"));
    }

}
