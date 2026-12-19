use crate::model::StreamDto;
use crate::proxy::Choice;
use crate::settings::AdvancedOptions;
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
    /// Phase 1 高级参数（含 maxSpeed、字幕、解密、选流表达式）
    pub advanced: &'a AdvancedOptions,
    pub mux_format: String,
    pub del_after_done: bool,
    /// ffmpeg 用 concat 清单逐段读（避开一次性打开全部分片）
    pub use_demuxer: bool,
    /// 纯字节拼接，完全不调 ffmpeg
    pub binary_merge: bool,
}

pub fn download_args(spec: &DownloadSpec<'_>) -> Vec<String> {
    let adv = spec.advanced;
    let mut v = vec![
        spec.url.to_string(),
        "--save-name".to_string(),
        spec.save_name.to_string(),
        "--save-dir".to_string(),
        spec.save_dir.display().to_string(),
    ];

    apply_selection(&mut v, "-sv", "-dv", spec.video, "video", &adv.select_video);
    apply_selection(&mut v, "-sa", "-da", spec.audio, "audio", &adv.select_audio);
    apply_selection(
        &mut v,
        "-ss",
        "-ds",
        spec.subtitle,
        "subtitle",
        &adv.select_subtitle,
    );

    if let Some(t) = spec.threads {
        v.push("--thread-count".to_string());
        v.push(t.to_string());
    }

    // ---- Phase 1 高级参数 ----
    v.push("--download-retry-count".to_string());
    v.push(adv.download_retry_count.to_string());
    v.push("--http-request-timeout".to_string());
    v.push(adv.http_request_timeout.to_string());
    v.push("--check-segments-count".to_string());
    v.push(adv.check_segments_count.to_string());
    v.push("--append-url-params".to_string());
    v.push(adv.append_url_params.to_string());
    v.push("--concurrent-download".to_string());
    v.push(adv.concurrent_download.to_string());
    v.push("--no-date-info".to_string());
    v.push(adv.no_date_info.to_string());
    v.push("--sub-format".to_string());
    v.push(adv.sub_format.clone());
    v.push("--auto-subtitle-fix".to_string());
    v.push(adv.auto_subtitle_fix.to_string());
    v.push("--sub-only".to_string());
    v.push(adv.sub_only.to_string());
    v.push("--mp4-real-time-decryption".to_string());
    v.push(adv.mp4_real_time_decryption.to_string());
    // 直播录制控制
    v.push("--live-perform-as-vod".to_string());
    v.push(adv.live_perform_as_vod.to_string());
    v.push("--live-real-time-merge".to_string());
    v.push(adv.live_real_time_merge.to_string());
    v.push("--live-keep-segments".to_string());
    v.push(adv.live_keep_segments.to_string());
    v.push("--live-pipe-mux".to_string());
    v.push(adv.live_pipe_mux.to_string());
    v.push("--live-fix-vtt-by-audio".to_string());
    v.push(adv.live_fix_vtt_by_audio.to_string());
    v.push("--live-take-count".to_string());
    v.push(adv.live_take_count.to_string());
    if !adv.live_record_limit.trim().is_empty() {
        v.push("--live-record-limit".to_string());
        v.push(adv.live_record_limit.trim().to_string());
    }
    if adv.live_wait_time > 0 {
        v.push("--live-wait-time".to_string());
        v.push(adv.live_wait_time.to_string());
    }
    for key in &adv.keys {
        v.push("--key".to_string());
        v.push(key.clone());
    }
    for (flag, value) in [
        ("--max-speed", &adv.max_speed),
        ("--save-pattern", &adv.save_pattern),
        ("--custom-range", &adv.custom_range),
        ("--key-text-file", &adv.key_text_file),
        ("--decryption-engine", &adv.decryption_engine),
        ("--decryption-binary-path", &adv.decryption_binary_path),
        ("--ad-keyword", &adv.ad_keyword),
    ] {
        if !value.trim().is_empty() {
            v.push(flag.to_string());
            v.push(value.trim().to_string());
        }
    }
    // --mux-import：外部媒体引入（混流时使用）
    for imp in &adv.mux_imports {
        let path = imp.path.trim();
        if path.is_empty() {
            continue;
        }
        let mut opts = format!("path={path}");
        if !imp.lang.trim().is_empty() {
            opts.push_str(&format!(":lang={}", imp.lang.trim()));
        }
        if !imp.name.trim().is_empty() {
            opts.push_str(&format!(":name=\"{}\"", imp.name.trim()));
        }
        v.push("--mux-import".to_string());
        v.push(opts);
    }

    if spec.use_demuxer {
        v.push("--use-ffmpeg-concat-demuxer".to_string());
    }
    if spec.binary_merge {
        v.push("--binary-merge".to_string());
    }
    if spec.mux_format != "none" {
        let mut mux_parts = vec![format!("format={}", spec.mux_format)];
        let muxer = adv.muxer.trim();
        if !muxer.is_empty() {
            mux_parts.push(format!("muxer={muxer}"));
        }
        let bin_path = adv.muxer_bin_path.trim();
        if !bin_path.is_empty() {
            mux_parts.push(format!("bin_path={bin_path}"));
        }
        if adv.mux_skip_sub {
            mux_parts.push("skip_sub=true".to_string());
        }
        if adv.mux_keep {
            mux_parts.push("keep=true".to_string());
        }
        v.push("-M".to_string());
        v.push(mux_parts.join(":"));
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
    custom_expr: &str,
) {
    let custom = custom_expr.trim();
    if !custom.is_empty() {
        args.push(select_flag.to_string());
        args.push(custom.to_string());
        return;
    }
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

#[cfg(test)]
mod advanced_args_tests {
    use super::*;
    use crate::model::StreamDto;

    fn dummy_stream(id: &str, media: &str) -> StreamDto {
        StreamDto {
            id: id.into(),
            media_type: media.into(),
            group_id: None,
            resolution: Some("1920x1080".into()),
            bandwidth: Some(5_000_000),
            codecs: Some("avc1.640028".into()),
            frame_rate: None,
            language: None,
            name: None,
            channels: None,
            role: None,
            url: "https://example.test/v.m3u8".into(),
            segments_count: None,
            total_duration: None,
            is_live: None,
            encrypted: None,
            selector: "bwMin=5000:bwMax=5001:for=all".into(),
        }
    }

    fn has_pair(argv: &[String], flag: &str, value: &str) -> bool {
        argv.windows(2).any(|w| w[0] == flag && w[1] == value)
    }

    #[test]
    fn maps_phase1_advanced_flags() {
        let adv = AdvancedOptions {
            download_retry_count: 5,
            http_request_timeout: 30,
            check_segments_count: false,
            append_url_params: true,
            concurrent_download: true,
            save_pattern: "<SaveName>_<Resolution>".into(),
            custom_range: "0-10".into(),
            no_date_info: true,
            max_speed: "15M".into(),
            sub_format: "VTT".into(),
            auto_subtitle_fix: false,
            sub_only: true,
            keys: vec!["kid1:key1".into(), "key2".into()],
            key_text_file: "/tmp/keys.txt".into(),
            decryption_engine: "FFMPEG".into(),
            decryption_binary_path: "/tmp/ffmpeg".into(),
            mp4_real_time_decryption: true,
            select_video: "best".into(),
            select_audio: "".into(),
            select_subtitle: "all".into(),
            ad_keyword: "ad".into(),
            live_perform_as_vod: true,
            live_real_time_merge: false,
            live_keep_segments: true,
            live_pipe_mux: false,
            live_fix_vtt_by_audio: true,
            live_record_limit: "00:10:00".into(),
            live_wait_time: 5,
            live_take_count: 8,
            muxer: "mkvmerge".into(),
            muxer_bin_path: "/opt/mkvmerge".into(),
            mux_skip_sub: true,
            mux_keep: true,
            mux_imports: vec![crate::settings::MuxImport {
                path: "/tmp/a.srt".into(),
                lang: "chi".into(),
                name: "中文 (简体)".into(),
            }],
        };
        let video = vec![dummy_stream("bw5000000", "video")];
        let tmp = PathBuf::from("/tmp/job/tmp");
        let save = PathBuf::from("/tmp/out");
        let spec = DownloadSpec {
            url: "https://example.test/master.m3u8",
            tmp_dir: &tmp,
            save_name: "demo",
            save_dir: &save,
            headers: &[],
            ffmpeg: None,
            proxy: &Choice::Direct,
            video: &video,
            audio: &[],
            subtitle: &[],
            threads: Some(8),
            advanced: &adv,
            mux_format: "mp4".into(),
            del_after_done: true,
            use_demuxer: false,
            binary_merge: false,
        };
        let argv = download_args(&spec);
        assert!(has_pair(&argv, "--download-retry-count", "5"));
        assert!(has_pair(&argv, "--http-request-timeout", "30"));
        assert!(has_pair(&argv, "--check-segments-count", "false"));
        assert!(has_pair(&argv, "--append-url-params", "true"));
        assert!(has_pair(&argv, "--concurrent-download", "true"));
        assert!(has_pair(&argv, "--no-date-info", "true"));
        assert!(has_pair(&argv, "--save-pattern", "<SaveName>_<Resolution>"));
        assert!(has_pair(&argv, "--custom-range", "0-10"));
        assert!(has_pair(&argv, "--max-speed", "15M"));
        assert!(has_pair(&argv, "--sub-format", "VTT"));
        assert!(has_pair(&argv, "--auto-subtitle-fix", "false"));
        assert!(has_pair(&argv, "--sub-only", "true"));
        assert!(has_pair(&argv, "--mp4-real-time-decryption", "true"));
        assert!(has_pair(&argv, "--key-text-file", "/tmp/keys.txt"));
        assert!(has_pair(&argv, "--decryption-engine", "FFMPEG"));
        assert!(has_pair(&argv, "--decryption-binary-path", "/tmp/ffmpeg"));
        assert!(has_pair(&argv, "--ad-keyword", "ad"));
        assert_eq!(argv.iter().filter(|a| *a == "--key").count(), 2);
        assert!(argv.contains(&"kid1:key1".to_string()));
        assert!(argv.contains(&"key2".to_string()));
        // 直播录制
        assert!(has_pair(&argv, "--live-perform-as-vod", "true"));
        assert!(has_pair(&argv, "--live-real-time-merge", "false"));
        assert!(has_pair(&argv, "--live-keep-segments", "true"));
        assert!(has_pair(&argv, "--live-pipe-mux", "false"));
        assert!(has_pair(&argv, "--live-fix-vtt-by-audio", "true"));
        assert!(has_pair(&argv, "--live-record-limit", "00:10:00"));
        assert!(has_pair(&argv, "--live-wait-time", "5"));
        assert!(has_pair(&argv, "--live-take-count", "8"));
        // 混流扩展与外部媒体
        assert!(has_pair(
            &argv,
            "-M",
            "format=mp4:muxer=mkvmerge:bin_path=/opt/mkvmerge:skip_sub=true:keep=true"
        ));
        assert!(has_pair(
            &argv,
            "--mux-import",
            "path=/tmp/a.srt:lang=chi:name=\"中文 (简体)\""
        ));
        // 自定义选流表达式覆盖勾选结果
        assert!(has_pair(&argv, "-sv", "best"));
        assert!(has_pair(&argv, "-ss", "all"));
        // 音频没有勾选也没有自定义表达式：仍然显式 drop
        assert!(has_pair(&argv, "-da", "all"));
    }

    #[test]
    fn empty_advanced_strings_are_omitted() {
        let adv = AdvancedOptions::default();
        let tmp = PathBuf::from("/tmp/job/tmp");
        let save = PathBuf::from("/tmp/out");
        let spec = DownloadSpec {
            url: "https://example.test/master.m3u8",
            tmp_dir: &tmp,
            save_name: "demo",
            save_dir: &save,
            headers: &[],
            ffmpeg: None,
            proxy: &Choice::Direct,
            video: &[],
            audio: &[],
            subtitle: &[],
            threads: None,
            advanced: &adv,
            mux_format: "none".into(),
            del_after_done: true,
            use_demuxer: false,
            binary_merge: false,
        };
        let argv = download_args(&spec);
        for flag in [
            "--save-pattern",
            "--custom-range",
            "--max-speed",
            "--key-text-file",
            "--decryption-engine",
            "--decryption-binary-path",
            "--ad-keyword",
            "--key",
            "--live-record-limit",
            "--live-wait-time",
            "--mux-import",
        ] {
            assert!(!argv.iter().any(|a| a == flag), "{flag} 不应出现");
        }
        assert!(has_pair(&argv, "--download-retry-count", "3"));
        assert!(has_pair(&argv, "--http-request-timeout", "100"));
        assert!(has_pair(&argv, "--sub-format", "SRT"));
        assert!(has_pair(&argv, "--live-take-count", "16"));
        assert!(has_pair(&argv, "--live-keep-segments", "true"));
        assert!(!argv.iter().any(|a| a == "-M"));
    }
}
