use crate::model::StreamDto;
use crate::proxy::Choice;
use std::path::{Path, PathBuf};

/// 所有调用都必须带上的"防挂死 + 防污染"参数。
///
/// - `--tmp-dir` 必传：否则内核会在 CWD 建目录；
/// - `--no-log` 必传：日志由 daemon 自己收集；
/// - `--disable-update-check` 必传：否则内核自己去请求 GitHub；
/// - `--ui-language zh-CN`：固定输出语言，便于解析。
fn tail_args(
    tmp_dir: &Path,
    headers: &[String],
    ffmpeg: Option<&Path>,
    proxy: &Choice,
) -> Vec<String> {
    let mut v = vec![
        "--tmp-dir".to_string(),
        tmp_dir.display().to_string(),
        "--no-log".to_string(),
        "--ui-language".to_string(),
        "zh-CN".to_string(),
        "--disable-update-check".to_string(),
    ];
    for h in headers {
        if h.trim().is_empty() {
            continue;
        }
        v.push("-H".to_string());
        v.push(h.clone());
    }
    if let Some(ff) = ffmpeg {
        v.push("--ffmpeg-binary-path".to_string());
        v.push(ff.display().to_string());
    }
    // 内核只认"整进程一个代理"：分流已在 GUI 侧算完，这里只负责落成参数。
    match proxy {
        Choice::System => {}
        Choice::Direct => {
            v.push("--use-system-proxy".to_string());
            v.push("false".to_string());
        }
        Choice::Custom { url } => {
            v.push("--custom-proxy".to_string());
            v.push(url.clone());
        }
    }
    v
}

/// 阶段一：只解析。`--auto-select` 是不触发交互式选择界面的关键
/// （实测不给它任何选择参数时内核会进入键盘 TUI 并阻塞）。
pub fn probe_args(
    url: &str,
    tmp_dir: &Path,
    save_name: &str,
    headers: &[String],
    ffmpeg: Option<&Path>,
    proxy: &Choice,
) -> Vec<String> {
    let mut v = vec![
        url.to_string(),
        "--skip-download".to_string(),
        "--auto-select".to_string(),
        "--save-name".to_string(),
        save_name.to_string(),
        "--save-dir".to_string(),
        tmp_dir.display().to_string(),
    ];
    v.extend(tail_args(tmp_dir, headers, ffmpeg, proxy));
    v
}

pub struct DownloadSpec<'a> {
    pub url: &'a str,
    pub tmp_dir: &'a Path,
    pub save_name: &'a str,
    pub save_dir: &'a Path,
    pub headers: &'a [String],
    pub ffmpeg: Option<&'a Path>,
    pub proxy: &'a Choice,
    pub video: &'a [StreamDto],
    pub audio: &'a [StreamDto],
    pub subtitle: &'a [StreamDto],
    pub threads: Option<u32>,
    pub max_speed: Option<&'a str>,
    pub mux_format: String,
    pub del_after_done: bool,
    /// ffmpeg 用 concat 清单逐段读（避开一次性打开全部分片）
    pub use_demuxer: bool,
    /// 纯字节拼接，完全不调 ffmpeg
    pub binary_merge: bool,
}

pub fn download_args(spec: &DownloadSpec<'_>) -> Vec<String> {
    let mut v = vec![
        spec.url.to_string(),
        "--save-name".to_string(),
        spec.save_name.to_string(),
        "--save-dir".to_string(),
        spec.save_dir.display().to_string(),
    ];

    apply_selection(&mut v, "-sv", "-dv", spec.video, "video");
    apply_selection(&mut v, "-sa", "-da", spec.audio, "audio");
    apply_selection(&mut v, "-ss", "-ds", spec.subtitle, "subtitle");

    if let Some(t) = spec.threads {
        v.push("--thread-count".to_string());
        v.push(t.to_string());
    }
    if let Some(s) = spec.max_speed {
        if !s.trim().is_empty() {
            v.push("--max-speed".to_string());
            v.push(s.to_string());
        }
    }
    if spec.use_demuxer {
        v.push("--use-ffmpeg-concat-demuxer".to_string());
    }
    if spec.binary_merge {
        v.push("--binary-merge".to_string());
    }
    if spec.mux_format != "none" {
        v.push("-M".to_string());
        v.push(format!("format={}", spec.mux_format));
    }
    v.push("--del-after-done".to_string());
    v.push(if spec.del_after_done { "true" } else { "false" }.to_string());

    v.extend(tail_args(
        spec.tmp_dir,
        spec.headers,
        spec.ffmpeg,
        spec.proxy,
    ));
    v
}

fn apply_selection(
    args: &mut Vec<String>,
    select_flag: &str,
    drop_flag: &str,
    streams: &[StreamDto],
    media: &str,
) {
    match build_selection(streams, media) {
        Some(sel) => {
            args.push(select_flag.to_string());
            args.push(sel);
        }
        None => {
            // 一个都不选时必须显式 drop，否则内核会按默认轨道下载。
            args.push(drop_flag.to_string());
            args.push("all".to_string());
        }
    }
}

/// 把 UI 的勾选组合成一条选择表达式。
///
/// 实测结论（v0.6.0）：
/// - `-ss none` 会被静默忽略，排除轨道必须用 `-ds all`；
/// - HLS 视频没有 GroupId，只能靠 `bwMin/bwMax` 卡码率；
/// - 音频/字幕都有 GroupId，可以 `id="^(a1|a2)$"` 一次选多个。
pub fn build_selection(streams: &[StreamDto], media: &str) -> Option<String> {
    if streams.is_empty() {
        return None;
    }
    if let Some(single) = streams.first() {
        if streams.len() == 1 && media != "video" {
            return Some(single.selector.clone());
        }
        if streams.len() == 1 && single.group_id.is_some() {
            return Some(single.selector.clone());
        }
    }

    let ids: Vec<&str> = streams.iter().filter_map(|s| s.group_id.as_deref()).collect();
    if ids.len() == streams.len() && !ids.is_empty() {
        let union = ids
            .iter()
            .map(|s| crate::kernel::meta::escape_regex(s))
            .collect::<Vec<_>>()
            .join("|");
        return Some(format!("id=\"^({})$\":for=all", union));
    }

    let kbps: Vec<u64> = streams
        .iter()
        .filter_map(|s| s.bandwidth.map(|b| b / 1000))
        .collect();
    if kbps.len() == streams.len() && !kbps.is_empty() {
        let min = kbps.iter().min().copied().unwrap_or(0);
        let max = kbps.iter().max().copied().unwrap_or(0) + 1;
        let codecs = streams.iter().filter_map(|s| s.codecs.as_deref()).collect::<Vec<_>>();
        let prefix = codecs
            .first()
            .and_then(|c| c.split('.').next())
            .filter(|p| !p.is_empty() && codecs.iter().all(|c| c.starts_with(p)));
        let mut sel = format!("bwMin={min}:bwMax={max}");
        if let Some(p) = prefix {
            sel.push_str(&format!(":codecs={}", p));
        }
        sel.push_str(":for=all");
        return Some(sel);
    }

    Some("for=all".to_string())
}

/// 产物文件名净化，尽量与内核的 GetSafeFileName 保持一致。
pub fn sanitize_name(input: &str) -> String {
    let mut out: String = input
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '\0' | '\n' | '\r' => '_',
            c => c,
        })
        .collect();
    out = out.trim().trim_matches('.').to_string();
    if out.is_empty() {
        out = "download".to_string();
    }
    if out.chars().count() > 80 {
        out = out.chars().take(80).collect();
    }
    out
}

/// 从 URL 猜一个文件名（去掉扩展名和查询串）。
pub fn name_from_url(url: &str) -> String {
    let no_query = url.split('?').next().unwrap_or(url);
    let last = no_query.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let stem = last.split('.').next().unwrap_or("");
    let candidate = if stem.is_empty() || stem == "index" || stem == "master" || stem == "manifest" {
        "download"
    } else {
        stem
    };
    sanitize_name(candidate)
}

/// ffmpeg 查找顺序：应用托管目录 → 内核同目录（官方包里常自带）→ Homebrew → 系统。
///
/// 顺序很重要：内核自带的那个可能是 x86_64（Rosetta），优先用我们托管的 arm64 版本。
pub fn ffmpeg_candidate_paths(data_dir: &Path, _kernel: Option<&Path>) -> Vec<PathBuf> {
    // 顺序：应用托管目录 → Homebrew → /usr/local → 系统。
    //
    // 刻意**不再**使用「内核同目录的 ffmpeg」：
    // 1) 官方内核包里带的是 x86_64 构建，在 Apple Silicon 上要走 Rosetta；
    // 2) 那是内核发行包的附属文件，不是我们的依赖 —— 打包分发时更不能假定它存在。
    // 应用自己安装的版本（dataDir/bin）排第一，由设置页的「安装 ffmpeg」维护。
    vec![
        data_dir.join("bin/ffmpeg"),
        PathBuf::from("/opt/homebrew/bin/ffmpeg"),
        PathBuf::from("/usr/local/bin/ffmpeg"),
        PathBuf::from("/usr/bin/ffmpeg"),
    ]
}

pub fn ffmpeg_bin(data_dir: &Path, kernel: Option<&Path>) -> Option<PathBuf> {
    let existing: Vec<PathBuf> = ffmpeg_candidate_paths(data_dir, kernel)
        .into_iter()
        .filter(|p| p.is_file())
        .collect();
    let first = existing.first()?.clone();

    // 架构优先：有原生版本就绝不用 Rosetta 版本 —— 混流是 CPU 密集操作，
    // 翻译层会让多任务并发时的耗时成倍增加。
    let host = crate::sysinfo::host_arch();
    Some(
        existing
            .iter()
            .find(|p| crate::sysinfo::binary_arch(p).as_deref() == Some(host))
            .cloned()
            .unwrap_or(first),
    )
}
