use crate::model::{SegmentDto, StreamDto};
use crate::state::{now_ms, AppState, ProbeRecord};
use crate::kernel::{args, meta};
use crate::proxy;
use axum::extract::{Path, Query, State};
use axum::Json;
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use uuid::Uuid;

use crate::error::{ApiError, ApiResult};

pub async fn probe(State(st): State<AppState>, Json(req): Json<crate::model::ProbeReq>) -> ApiResult<Json<serde_json::Value>> {
    let url = req.url.trim().to_string();
    // 拖拽本地播放列表（localContent 有值）：忽略 url，内容落盘后按本地文件交给内核，
    // 没有网络出口一说，强制直连。
    let local_content = req
        .local_content
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let is_local = local_content.is_some();
    if !is_local && !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(ApiError::BadRequest("URL 必须以 http:// 或 https:// 开头".into()));
    }

    let program = st
        .kernel_bin()
        .ok_or_else(|| ApiError::BadRequest("未找到内核二进制，请用 --kernel 指定".into()))?;

    let probe_id = Uuid::new_v4().to_string();
    let save_name = match (&local_content, req.local_name.as_deref()) {
        // 本地文件：文件名主干作为 saveName
        (Some(_), Some(name)) => {
            let stem = std::path::Path::new(name)
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| name.to_string());
            let cleaned = args::sanitize_name(&stem);
            if cleaned.is_empty() {
                "本地播放列表".to_string()
            } else {
                cleaned
            }
        }
        (Some(_), None) => "本地播放列表".to_string(),
        (None, _) => req
            .save_name
            .clone()
            .map(|s| args::sanitize_name(&s))
            .unwrap_or_else(|| args::name_from_url(&url)),
    };

    let tmp_dir = st.cfg.probes_dir().join(&probe_id);
    std::fs::create_dir_all(&tmp_dir)?;
    // 从这一刻起目录就在被内核写入；clean_tmp 必须跳过它。
    // 用 guard 而不是散落的 remove：解析失败的四条提前返回路径也要清标记。
    st.mark_probing(&probe_id);
    let _guard = ProbingGuard {
        state: st.clone(),
        id: probe_id.clone(),
    };

    // 本地内容落盘：文件名固定 local-input.<ext>，之后任务创建会在
    // copy_dir_contents 时把它一并搬进任务工作目录（probe 目录可能被 clean_tmp 清掉）。
    let kernel_url = match &local_content {
        Some(content) => {
            let ext = req
                .local_name
                .as_deref()
                .and_then(|n| {
                    std::path::Path::new(n)
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|e| format!(".{}", e.to_ascii_lowercase()))
                })
                .filter(|e| matches!(e.as_str(), ".m3u8" | ".m3u" | ".mpd"))
                .unwrap_or_else(|| ".m3u8".to_string());
            let path = tmp_dir.join(format!("local-input{}", ext));
            std::fs::write(&path, content)?;
            path.display().to_string()
        }
        None => url.clone(),
    };

    let settings = st
        .settings
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default();
    let resolved = proxy::resolve(&url, &settings);
    let choice = if is_local {
        crate::proxy::Choice::Direct
    } else {
        proxy::apply_override(&resolved, req.proxy.as_deref()).map_err(ApiError::BadRequest)?
    };
    let proxy_label = choice.label();

    let ffmpeg = args::ffmpeg_bin(&st.cfg.data_dir, program.parent());
    let argv = args::probe_args(
        &kernel_url,
        &tmp_dir,
        &save_name,
        &req.headers,
        ffmpeg.as_deref(),
        &choice,
    );

    let (code, output) = run_probe(program, argv, tmp_dir.clone()).await?;

    let Some(meta_path) = meta::find_meta_json(&tmp_dir) else {
        let mut reason = error_summary(&output);
        // 把最常见的两类状态码翻译成"接下来该做什么"，否则用户只看到一句 403
        if reason.contains("403") {
            reason.push_str(
                "\n提示：站点可能要求 Referer/Cookie，或拒绝非浏览器 UA。\
                 补上对应请求头后重试，或直接用浏览器 UA 再试一次。",
            );
        } else if reason.contains("401") {
            reason.push_str("\n提示：需要鉴权，多半要带 Cookie 或 Authorization 请求头。");
        } else if reason.contains("404") {
            reason.push_str("\n提示：链接可能已失效，或需要 Referer 才能取到清单。");
        }
        // 走了代理解析失败时，最常见的原因其实是"站点不认代理出口 IP"，
        // 这种情况换请求头都没用，必须让这个域名直连。
        if !matches!(choice, crate::proxy::Choice::Direct) {
            reason.push_str(&format!(
                "\n提示：本次解析走的是「{}」。若该站点按出口 IP 拦截，\
                 把解析表单的「解析出口」切成「强制直连」再试；\
                 只有这条链接始终需要直连时，再在「代理设置 → 域名规则」里加一条 `direct`。",
                proxy_label
            ));
        }
        return Err(ApiError::Upstream(format!(
            "内核没有产出 meta.json（退出码 {code}）：\n{reason}"
        )));
    };
    let work_dir = meta_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| tmp_dir.clone());

    let mut streams: Vec<StreamDto> = meta::parse_meta(&meta_path)
        .map_err(|e| ApiError::Upstream(format!("解析 meta.json 失败: {e}")))?;
    if streams.is_empty() {
        return Err(ApiError::Upstream("没有解析到任何轨道".into()));
    }

    // 补齐分片信息：meta.json 里主清单的变体 SegmentsCount 通常为 0，
    // 完整 Playlist 在 meta_selected.json（仅选中轨道）里；其余 HLS 变体轻量抓取一次播放列表。
    let mut media = meta::parse_media_info(&meta_path);
    let selected_meta = work_dir.join("meta_selected.json");
    if selected_meta.exists() {
        media.extend(meta::parse_media_info(&selected_meta));
    }
    if !is_local {
        let missing: Vec<(usize, String)> = streams
            .iter()
            .enumerate()
            .filter(|(_, s)| s.segments_count.unwrap_or(0) == 0)
            .filter(|(_, s)| {
                s.url.starts_with("http://") || s.url.starts_with("https://")
            })
            .take(24)
            .map(|(i, s)| (i, s.url.clone()))
            .collect();
        let mut handles = Vec::new();
        for (idx, stream_url) in missing {
            let headers = req.headers.clone();
            let fetch_proxy = choice.clone();
            let handle = tokio::task::spawn_blocking(move || {
                crate::hls::fetch_media_playlist(&stream_url, &headers, &fetch_proxy)
            });
            handles.push((idx, handle));
        }
        for (idx, handle) in handles {
            if let Ok(Ok(Ok(info))) = tokio::time::timeout(Duration::from_secs(20), handle).await {
                media.entry(streams[idx].url.clone()).or_insert(info);
            }
        }
    }
    let mut segments_map: HashMap<String, Vec<SegmentDto>> = HashMap::new();
    for s in streams.iter_mut() {
        if let Some(info) = media.get(&s.url) {
            s.segments_count = Some(info.segments.len() as u64);
            s.total_duration = info.total_duration;
            s.is_live = info.is_live;
            s.encrypted = Some(info.segments.iter().any(|x| x.encrypted));
            segments_map.insert(s.id.clone(), info.segments.clone());
        }
    }

    let is_live = output.contains("LIVE")
        || output.contains("直播")
        || streams.iter().any(|s| s.is_live == Some(true));

    let record = ProbeRecord {
        id: probe_id.clone(),
        url: kernel_url.clone(),
        save_name: save_name.clone(),
        tmp_dir: tmp_dir.clone(),
        work_dir: work_dir.clone(),
        headers: req.headers.clone(),
        streams: streams.clone(),
        segments: segments_map,
        is_live,
    };
    if let Ok(mut probes) = st.probes.lock() {
        probes.insert(probe_id.clone(), record);
    }

    Ok(Json(json!({
        "probeId": probe_id,
        "url": kernel_url,
        "saveName": save_name,
        "workDir": work_dir.display().to_string(),
        "isLive": is_live,
        "totalStreams": streams.len(),
        "streams": streams,
        "kernel": { "version": st.kernel_version() },
        "proxy": proxy_label,
        "proxyRule": resolved.matched_rule,
        "proxyOverride": req.proxy.filter(|v| !v.trim().is_empty()),
        "parsedAt": now_ms(),
    })))
}

#[derive(serde::Deserialize, Default)]
pub struct SegQuery {
    #[serde(default)]
    pub stream: Option<String>,
}

/// 按需读取某条轨道的分片明细（解析结果存在内存里，重启/过期后需重新解析）。
pub async fn probe_segments(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<SegQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let stream_id = q
        .stream
        .clone()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| ApiError::BadRequest("缺少 stream 参数".into()))?;
    let probes = st.probes.lock().map_err(|_| ApiError::Internal("锁中毒".into()))?;
    let record = probes
        .get(&id)
        .ok_or_else(|| ApiError::NotFound("解析结果已过期，请重新解析".into()))?;
    let segments = record.segments.get(&stream_id).cloned().unwrap_or_default();
    Ok(Json(json!({
        "probeId": id,
        "streamId": stream_id,
        "segments": segments,
    })))
}

struct ProbingGuard {
    state: AppState,
    id: String,
}

impl Drop for ProbingGuard {
    fn drop(&mut self) {
        self.state.unmark_probing(&self.id);
    }
}

async fn run_probe(program: PathBuf, argv: Vec<String>, cwd: PathBuf) -> ApiResult<(i32, String)> {
    let mut cmd = tokio::process::Command::new(&program);
    cmd.args(&argv)
        .current_dir(&cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let out = tokio::time::timeout(Duration::from_secs(90), cmd.output())
        .await
        .map_err(|_| {
            ApiError::Upstream("解析超时（90s）：可能是链接需要登录、被防盗链拦了，或网络不可达".into())
        })?
        .map_err(|e| ApiError::Upstream(format!("无法执行内核: {e}")))?;

    let mut text = String::from_utf8_lossy(&out.stdout).to_string();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    Ok((out.status.code().unwrap_or(-1), text))
}

fn tail_of(text: &str, n: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    let start = chars.len().saturating_sub(n);
    chars[start..].iter().collect::<String>()
}

/// 从内核输出里挑出人能看懂的原因。
///
/// 直接取尾部只会拿到 .NET 堆栈，用户看到的是一堆 `MoveNext()`。
/// 优先级：内核自己的 WARN/ERROR → 异常首行 → 尾部兜底。
pub fn error_summary(text: &str) -> String {
    let normalized = text.replace('\r', "\n");
    let lines: Vec<&str> = normalized
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();

    let interesting = |l: &&str| {
        let lower = l.to_lowercase();
        l.contains(" ERROR : ")
            || (l.contains(" WARN : ")
                && ["refused", "403", "404", "timeout", "超时", "proxy", "代理", "dns", "ssl", "证书"]
                    .iter()
                    .any(|k| lower.contains(k)))
    };

    let mut picked: Vec<String> = Vec::new();
    for line in lines.iter().copied().filter(interesting) {
        let seg = first_segment(line);
        if !picked.iter().any(|p| p == &seg) {
            picked.push(seg);
        }
        if picked.len() >= 2 {
            break;
        }
    }

    if picked.is_empty() {
        if let Some(idx) = lines.iter().position(|l| l.contains("Unhandled exception")) {
            picked.push(first_segment(lines[idx]));
        }
    }
    if picked.is_empty() {
        if let Some(idx) = lines.iter().position(|l| l.contains("Exception:")) {
            picked.push(first_segment(lines[idx]));
        }
    }
    if picked.is_empty() {
        return tail_of(text, 400);
    }
    picked.join("\n")
}

/// 内核在重定向输出时会把多条日志挤进同一行（\r 被吞），
/// 按日志级别标记切出第一段，避免把一长串时间戳糊在报错里。
fn first_segment(line: &str) -> String {
    const MARKS: [&str; 4] = [" INFO : ", " WARN : ", " ERROR : ", " DEBUG : "];
    let mut cut = line.len();
    // 找到第一条日志的级别标记，再找它之后的下一个标记，从那里切断
    if let Some(first) = MARKS.iter().filter_map(|m| line.find(m)).min() {
        let from = first + 1;
        if let Some(next) = MARKS
            .iter()
            .filter_map(|m| line[from..].find(m).map(|p| from + p))
            .min()
        {
            cut = next.min(cut);
        }
    }
    strip_trailing_ts(line[..cut].trim()).chars().take(180).collect()
}

/// 丢掉结尾残留的 `HH:MM:SS.mmm`（下一行日志的时间戳被切进来时会出现）
fn strip_trailing_ts(s: &str) -> &str {
    let b = s.as_bytes();
    if b.len() >= 12 {
        let t = &b[b.len() - 12..];
        let ok = t[0].is_ascii_digit()
            && t[1].is_ascii_digit()
            && t[2] == b':'
            && t[3].is_ascii_digit()
            && t[4].is_ascii_digit()
            && t[5] == b':'
            && t[6].is_ascii_digit()
            && t[7].is_ascii_digit()
            && t[8] == b'.'
            && t[9].is_ascii_digit()
            && t[10].is_ascii_digit()
            && t[11].is_ascii_digit();
        if ok {
            return s[..s.len() - 12].trim_end();
        }
    }
    s
}

