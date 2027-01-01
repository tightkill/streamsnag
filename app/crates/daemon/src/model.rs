use crate::settings::AdvancedOptions;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum JobKind {
    #[default]
    Stream,
    Http,
    Magnet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EngineKind {
    Nm3u8dl,
    Aria2,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum EngineRequest {
    Http {
        /// 实际下载地址（若识别阶段解析过重定向，则为最终地址）
        url: String,
        headers: Vec<String>,
        connections: u32,
        proxy_url: Option<String>,
        max_speed: Option<String>,
        #[serde(default)]
        overwrite: bool,
    },
    Magnet {
        uri: String,
        info_hash: String,
        proxy_url: Option<String>,
        max_speed: Option<String>,
    },
    /// 本地 .torrent 导入：保存完整种子内容（base64），恢复时可直接 addTorrent。
    Torrent {
        torrent_b64: String,
        info_hash: String,
        name: String,
        proxy_url: Option<String>,
        max_speed: Option<String>,
    },
}

/// 一条可下载的轨道，字段来自内核写出的 meta.json。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamDto {
    /// 稳定标识：优先用内核 GroupId，HLS 视频没有 GroupId 时用 `bw{带宽}`。
    pub id: String,
    /// video | audio | subtitle
    pub media_type: String,
    pub group_id: Option<String>,
    pub resolution: Option<String>,
    pub bandwidth: Option<u64>,
    pub codecs: Option<String>,
    pub frame_rate: Option<f64>,
    pub language: Option<String>,
    pub name: Option<String>,
    pub channels: Option<String>,
    pub role: Option<String>,
    pub url: String,
    pub segments_count: Option<u64>,
    /// 所有分片时长之和（秒）
    #[serde(default)]
    pub total_duration: Option<f64>,
    /// 是否直播流（无 ENDLIST）
    #[serde(default)]
    pub is_live: Option<bool>,
    /// 是否包含加密分片
    #[serde(default)]
    pub encrypted: Option<bool>,
    /// 回传给内核的 `-sv/-sa/-ss` 表达式（不含前导参数名）。
    pub selector: String,
}

/// 内核 meta_selected.json 里的原始分片信息（含回源解密所需的 Key/IV）。
/// 不直接序列化给前端，只供任务内「边下边播」使用。
#[derive(Debug, Clone)]
pub struct PlaySegment {
    /// 内核分片序号：普通分片 >= 0，fMP4 init 段为 -1
    pub index: i64,
    pub duration: f64,
    pub url: String,
    /// 字节区间（fMP4 / BYTERANGE 分片），StopRange 为闭区间
    pub start_range: Option<u64>,
    pub stop_range: Option<u64>,
    /// 非 NONE 的加密方式，例如 AES_128
    pub encryption: Option<String>,
    pub key_b64: Option<String>,
    pub iv_b64: Option<String>,
}

/// 一条已选轨道的完整播放信息（来自任务工作目录的 meta_selected.json）。
#[derive(Debug, Clone)]
pub struct PlayTrack {
    /// 在 meta_selected.json 数组里的原始位置，同时也是内核临时分片目录的前缀序号
    pub index: usize,
    /// 播放列表里的稳定标识：v0/a0/a1/s0…
    pub id: String,
    /// video | audio | subtitle
    pub kind: String,
    pub resolution: Option<String>,
    pub bandwidth: Option<u64>,
    pub codecs: Option<String>,
    pub language: Option<String>,
    pub name: Option<String>,
    pub channels: Option<String>,
    pub url: String,
    pub is_live: bool,
    pub target_duration: Option<f64>,
    pub init: Option<PlaySegment>,
    pub segments: Vec<PlaySegment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SegmentDto {
    pub index: u64,
    pub duration: Option<f64>,
    /// 预期字节数（仅 meta 文件里带 ExpectLength 或 BYTERANGE 时有值）
    pub bytes: Option<u64>,
    pub url: String,
    pub encrypted: bool,
    /// 加密方式，例如 AES-128；未加密为 None
    pub encryption: Option<String>,
    pub byte_range: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeResponse {
    pub probe_id: String,
    pub url: String,
    pub save_name: String,
    pub work_dir: String,
    pub is_live: bool,
    pub total_streams: usize,
    pub streams: Vec<StreamDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogLine {
    pub at: u64,
    pub level: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobView {
    pub id: String,
    pub kind: JobKind,
    pub engine: EngineKind,
    pub url: String,
    pub save_name: String,
    pub save_dir: String,
    pub work_dir: String,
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
    /// 本次任务实际使用的代理，例如「跟随系统代理」「直连」「http://127.0.0.1:7890」
    pub proxy: String,
    /// 排队位置（1 起，仅 queued 状态有值）
    pub queue_position: Option<usize>,
    /// 本任务使用的下载线程数
    pub threads: u32,
    /// 是否允许「继续下载」：中断/失败/已取消，且留有完整命令行。
    pub can_resume: bool,
    /// 是否为直播流录制任务
    pub is_live: bool,
    pub logs: Vec<LogLine>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeReq {
    pub url: String,
    #[serde(default)]
    pub headers: Vec<String>,
    #[serde(default)]
    pub save_name: Option<String>,
    /// 一次性代理覆盖：rule / system / direct / 代理地址；只作用于本次解析
    #[serde(default)]
    pub proxy: Option<String>,
    /// 拖拽本地播放列表：文件文本内容（与 url 二选一；有值时忽略 url）。
    /// daemon 落盘成 local-input.m3u8/.mpd 后按本地文件路径交给内核解析。
    #[serde(default)]
    pub local_content: Option<String>,
    /// 本地文件名（决定扩展名与默认 saveName）
    #[serde(default)]
    pub local_name: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateJobReq {
    #[serde(default)]
    pub kind: JobKind,
    pub url: String,
    #[serde(default)]
    pub probe_id: Option<String>,
    pub save_dir: String,
    #[serde(default)]
    pub save_name: Option<String>,
    #[serde(default)]
    pub headers: Vec<String>,
    /// 识别阶段解析出的最终下载地址（HTTP 重定向后的地址）
    #[serde(default)]
    pub final_url: Option<String>,
    /// 目标文件已存在时是否覆盖（默认自动改名）
    #[serde(default)]
    pub overwrite: bool,
    /// 本地 .torrent 文件内容（base64）；与 kind=magnet 搭配使用
    #[serde(default)]
    pub torrent_base64: Option<String>,
    /// 本地 .torrent 原始文件名（仅用于展示/诊断）
    #[serde(default)]
    pub torrent_name: Option<String>,
    #[serde(default)]
    pub video: Vec<String>,
    #[serde(default)]
    pub audio: Vec<String>,
    #[serde(default)]
    pub subtitle: Vec<String>,
    #[serde(default)]
    pub threads: Option<u32>,
    #[serde(default)]
    pub max_speed: Option<String>,
    #[serde(default)]
    pub mux_to_mp4: Option<bool>,
    /// mp4 | mkv | none；缺省取 settings.merge.muxFormat
    #[serde(default)]
    pub mux_format: Option<String>,
    #[serde(default)]
    pub del_after_done: Option<bool>,
    /// 任务级代理覆盖：缺省/rule 跟随规则，system 强制系统代理，direct 强制直连，其余视为代理地址
    #[serde(default)]
    pub proxy: Option<String>,
    /// 任务级高级参数覆盖；缺省使用 settings.advanced
    #[serde(default)]
    pub advanced: Option<AdvancedOptions>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayReq {
    pub probe_id: String,
    #[serde(default)]
    pub video: Vec<String>,
    #[serde(default)]
    pub audio: Vec<String>,
    #[serde(default)]
    pub subtitle: Vec<String>,
    /// 与创建任务相同的代理覆盖语义
    #[serde(default)]
    pub proxy: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsQuery {
    #[serde(default)]
    pub path: Option<String>,
}
