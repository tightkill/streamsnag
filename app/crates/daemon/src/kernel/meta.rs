use crate::model::{PlaySegment, PlayTrack, SegmentDto, StreamDto};
use anyhow::{Context, Result};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// 一条轨道对应的分片清单，来自 meta.json / meta_selected.json 或 HLS 播放列表。
#[derive(Debug, Clone, Default)]
pub struct MediaInfo {
    pub segments: Vec<SegmentDto>,
    pub total_duration: Option<f64>,
    pub is_live: Option<bool>,
}

/// 读取 meta.json / meta_selected.json 里带 Playlist 的轨道，按轨道 URL 索引。
///
/// 内核解析主清单时 meta.json 里每个变体的 SegmentsCount 都是 0，
/// 只有被选中的轨道才会把完整分片写进 meta_selected.json 的 Playlist。
pub fn parse_media_info(path: &Path) -> HashMap<String, MediaInfo> {
    let mut out = HashMap::new();
    let Ok(raw) = fs::read(path) else {
        return out;
    };
    let Ok(value) = serde_json::from_slice::<Value>(strip_bom(&raw)) else {
        return out;
    };
    let Some(arr) = value.as_array() else {
        return out;
    };
    for item in arr {
        let url = str_field(item, "Url").unwrap_or_default();
        if url.is_empty() {
            continue;
        }
        let Some(playlist) = item.get("Playlist") else {
            continue;
        };
        let mut segments = Vec::new();
        let mut next_index = 0u64;
        if let Some(parts) = playlist.get("MediaParts").and_then(|p| p.as_array()) {
            for part in parts {
                let Some(segs) = part.get("MediaSegments").and_then(|v| v.as_array()) else {
                    continue;
                };
                for seg in segs {
                    let index = seg
                        .get("Index")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(next_index);
                    next_index = index + 1;
                    let duration = seg.get("Duration").and_then(|v| v.as_f64());
                    let method = seg
                        .get("EncryptInfo")
                        .and_then(|e| e.get("Method"))
                        .and_then(|m| m.as_str())
                        .filter(|m| !m.is_empty() && !m.eq_ignore_ascii_case("NONE"))
                        .map(str::to_string);
                    let encrypted = method.is_some()
                        || seg
                            .get("IsEncrypted")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                    let bytes = seg
                        .get("ExpectLength")
                        .and_then(|v| v.as_u64())
                        .filter(|v| *v > 0);
                    let start = seg.get("StartRange").and_then(|v| v.as_u64());
                    let stop = seg.get("StopRange").and_then(|v| v.as_u64());
                    let byte_range = match (start, stop) {
                        (Some(a), Some(b)) if b > a => Some(format!("{}-{}", a, b - 1)),
                        _ => None,
                    };
                    segments.push(SegmentDto {
                        index,
                        duration,
                        bytes,
                        url: str_field(seg, "Url").unwrap_or_default(),
                        encrypted,
                        encryption: method,
                        byte_range,
                    });
                }
            }
        }
        if segments.is_empty() {
            continue;
        }
        let mut total_duration = playlist
            .get("TotalDuration")
            .and_then(|v| v.as_f64())
            .filter(|v| *v > 0.0);
        if total_duration.is_none() {
            let sum: f64 = segments.iter().filter_map(|s| s.duration).sum();
            if sum > 0.0 {
                total_duration = Some(sum);
            }
        }
        let is_live = playlist.get("IsLive").and_then(|v| v.as_bool());
        out.insert(
            url,
            MediaInfo {
                segments,
                total_duration,
                is_live,
            },
        );
    }
    out
}

/// 读取内核写出的 meta.json。
///
/// 两个必须处理的现实情况：
/// 1. 文件带 UTF-8 BOM；
/// 2. 顶层是数组，元素分两种形状（视频没有 MediaType，音频/字幕有）。
pub fn parse_meta(path: &Path) -> Result<Vec<StreamDto>> {
    let raw = fs::read(path).with_context(|| format!("读取失败: {}", path.display()))?;
    let body = strip_bom(&raw);
    let value: Value = serde_json::from_slice(body).context("meta.json 不是合法 JSON")?;
    let arr = value.as_array().context("meta.json 顶层应为数组")?;

    let mut out: Vec<StreamDto> = Vec::with_capacity(arr.len());
    for item in arr {
        let media_type = classify(item);
        let group_id = str_field(item, "GroupId");
        let bandwidth = num_field(item, "Bandwidth").map(|v| v as u64);
        let resolution = str_field(item, "Resolution").filter(|s| !s.is_empty());
        let codecs = str_field(item, "Codecs").filter(|s| !s.is_empty());
        let url = str_field(item, "Url").unwrap_or_default();

        let id = if let Some(g) = &group_id {
            g.clone()
        } else if let Some(bw) = bandwidth {
            format!("bw{bw}")
        } else {
            format!("u{:x}", fnv1a(url.as_bytes()))
        };

        out.push(StreamDto {
            selector: build_selector(&group_id, bandwidth, codecs.as_deref(), &media_type),
            id,
            media_type: media_type.to_string(),
            group_id,
            resolution,
            bandwidth,
            codecs,
            frame_rate: num_field(item, "FrameRate"),
            language: str_field(item, "Language").filter(|s| !s.is_empty()),
            name: str_field(item, "Name").filter(|s| !s.is_empty()),
            channels: str_field(item, "Channels").filter(|s| !s.is_empty()),
            role: str_field(item, "Role").filter(|s| !s.is_empty()),
            url,
            segments_count: num_field(item, "SegmentsCount").map(|v| v as u64),
            total_duration: None,
            is_live: None,
            encrypted: None,
        });
    }
    Ok(out)
}

/// 读取 meta_selected.json，按数组顺序解析出每条轨道及其完整分片信息。
///
/// 数组顺序与内核临时分片目录的数字前缀一一对应（视频 0、音频 1、字幕 2…），
/// 因此这里的 `index` 不能过滤或重排。
pub fn parse_play_tracks_file(path: &Path) -> Option<Vec<PlayTrack>> {
    let raw = fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&raw);
    let tracks = parse_play_tracks(&text);
    if tracks.is_empty() {
        None
    } else {
        Some(tracks)
    }
}

pub fn parse_play_tracks(text: &str) -> Vec<PlayTrack> {
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let Some(arr) = value.as_array() else {
        return Vec::new();
    };
    let mut out: Vec<PlayTrack> = Vec::new();
    let mut counters: HashMap<String, usize> = HashMap::new();
    for (idx, item) in arr.iter().enumerate() {
        let url = str_field(item, "Url").unwrap_or_default();
        if url.is_empty() {
            continue;
        }
        let kind = classify(item).to_string();
        let ordinal = *counters.entry(kind.clone()).or_insert(0);
        counters.insert(kind.clone(), ordinal + 1);
        let prefix = match kind.as_str() {
            "video" => "v",
            "audio" => "a",
            _ => "s",
        };
        let playlist = item.get("Playlist");
        let is_live = playlist
            .and_then(|p| p.get("IsLive"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let target_duration = playlist
            .and_then(|p| p.get("TargetDuration"))
            .and_then(|v| v.as_f64())
            .filter(|v| *v > 0.0);
        let init = playlist
            .and_then(|p| p.get("MediaInit"))
            .and_then(parse_play_segment);
        let mut segments = Vec::new();
        if let Some(parts) = playlist
            .and_then(|p| p.get("MediaParts"))
            .and_then(|v| v.as_array())
        {
            for part in parts {
                if let Some(segs) = part.get("MediaSegments").and_then(|v| v.as_array()) {
                    for seg in segs {
                        if let Some(ps) = parse_play_segment(seg) {
                            segments.push(ps);
                        }
                    }
                }
            }
        }
        out.push(PlayTrack {
            index: idx,
            id: format!("{prefix}{ordinal}"),
            kind,
            resolution: str_field(item, "Resolution").filter(|s| !s.is_empty()),
            bandwidth: num_field(item, "Bandwidth").map(|v| v as u64),
            codecs: str_field(item, "Codecs").filter(|s| !s.is_empty()),
            language: str_field(item, "Language").filter(|s| !s.is_empty()),
            name: str_field(item, "Name").filter(|s| !s.is_empty()),
            channels: str_field(item, "Channels").filter(|s| !s.is_empty()),
            url,
            is_live,
            target_duration,
            init,
            segments,
        });
    }
    out
}

fn parse_play_segment(item: &Value) -> Option<PlaySegment> {
    let url = item.get("Url").and_then(|v| v.as_str())?.to_string();
    if url.is_empty() {
        return None;
    }
    let index = item.get("Index").and_then(|v| v.as_i64()).unwrap_or(0);
    let duration = item.get("Duration").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let start_range = item.get("StartRange").and_then(|v| v.as_u64());
    let stop_range = item.get("StopRange").and_then(|v| v.as_u64());
    let enc = item.get("EncryptInfo");
    let method = enc
        .and_then(|e| e.get("Method"))
        .and_then(|v| v.as_str())
        .filter(|m| !m.is_empty() && !m.eq_ignore_ascii_case("NONE"))
        .map(str::to_string);
    let is_encrypted = item
        .get("IsEncrypted")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let encryption = method.or_else(|| is_encrypted.then(|| "UNKNOWN".to_string()));
    let key_b64 = enc
        .and_then(|e| e.get("Key"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);
    let iv_b64 = enc
        .and_then(|e| e.get("IV"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);
    Some(PlaySegment {
        index,
        duration,
        url,
        start_range,
        stop_range: stop_range.filter(|stop| start_range.map(|start| *stop >= start).unwrap_or(true)),
        encryption,
        key_b64,
        iv_b64,
    })
}

fn strip_bom(raw: &[u8]) -> &[u8] {
    if raw.starts_with(&[0xEF, 0xBB, 0xBF]) {
        &raw[3..]
    } else {
        raw
    }
}

fn classify(item: &Value) -> &'static str {
    match item.get("MediaType").and_then(|v| v.as_str()) {
        Some("AUDIO") => "audio",
        Some("SUBTITLES") | Some("SUBTITLE") => "subtitle",
        Some("VIDEO") => "video",
        _ => {
            if item.get("Resolution").and_then(|v| v.as_str()).is_some() {
                "video"
            } else if item.get("Channels").is_some() {
                "audio"
            } else {
                "video"
            }
        }
    }
}

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(|x| x.as_str()).map(|s| s.to_string())
}

fn num_field(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(|x| x.as_f64())
}

/// 生成直接可用的 `-sv/-sa/-ss` 表达式。
///
/// - 有 GroupId（DASH 视频、HLS 音频/字幕）：用 `id=^gid$` 精确命中；
/// - 无 GroupId（HLS 视频）：退回 `bwMin/bwMax` 卡住码率区间。
pub fn build_selector(
    group_id: &Option<String>,
    bandwidth: Option<u64>,
    codecs: Option<&str>,
    media_type: &str,
) -> String {
    if let Some(g) = group_id {
        return format!("id=\"^{}$\":for=all", escape_regex(g));
    }
    if let Some(bw) = bandwidth {
        // bwMin/bwMax 会被内核 ×1000 后做闭区间比较，所以上限必须向上取整，
        // 否则 8052613bps 会被 bwMax=8052（=8,052,000）排除掉。
        let lo = bw / 1000;
        let hi = bw.div_ceil(1000);
        let mut s = format!("bwMin={lo}:bwMax={hi}");
        if let Some(c) = codecs {
            if let Some(prefix) = c.split('.').next() {
                if !prefix.is_empty() {
                    s.push_str(&format!(":codecs={}", escape_regex(prefix)));
                }
            }
        }
        s.push_str(":for=all");
        return s;
    }
    if media_type == "video" {
        "for=best".to_string()
    } else {
        "for=all".to_string()
    }
}

pub fn escape_regex(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for ch in s.chars() {
        if ".^$*+?()[]{}|\\\"".contains(ch) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn fnv1a(data: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in data {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// 在 tmp 目录里找 meta.json：内核会放在 `<tmp-dir>/<save-name>/` 下。
pub fn find_meta_json(root: &Path) -> Option<PathBuf> {
    let direct = root.join("meta.json");
    if direct.exists() {
        return Some(direct);
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(rd) = fs::read_dir(root) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let m = p.join("meta.json");
                if m.exists() {
                    candidates.push(m);
                }
            }
        }
    }
    candidates.sort_by_key(|p| fs::metadata(p).and_then(|m| m.modified()).ok());
    candidates.pop()
}

/// 汇总分片总数。用于分片没有 Content-Length（ExpectLength=0）时估算进度分母。
pub fn total_segments(work_dir: &Path) -> Option<u64> {
    let path = work_dir.join("meta_selected.json");
    let raw = fs::read(&path).ok()?;
    let value: Value = serde_json::from_slice(strip_bom(&raw)).ok()?;
    let arr = value.as_array()?;
    let mut total = 0u64;
    for stream in arr {
        let Some(parts) = stream
            .get("Playlist")
            .and_then(|p| p.get("MediaParts"))
            .and_then(|v| v.as_array())
        else {
            continue;
        };
        for part in parts {
            if let Some(segs) = part.get("MediaSegments").and_then(|v| v.as_array()) {
                total += segs.len() as u64;
            }
        }
    }
    if total > 0 {
        Some(total)
    } else {
        None
    }
}

/// 从 meta_selected.json 汇总预期字节数，作为进度分母（不依赖内核输出格式）。
///
/// 只有**每一个**分片都带正数 ExpectLength 时才认为是权威值。
/// 部分分片带长度、部分不带时直接求和会得到一个偏小的总数，
/// 比「按已完成分片的平均体积估算」更不可信，所以这种情况返回 None。
pub fn total_expected_bytes(work_dir: &Path) -> Option<u64> {
    let path = work_dir.join("meta_selected.json");
    let raw = fs::read(&path).ok()?;
    let value: Value = serde_json::from_slice(strip_bom(&raw)).ok()?;
    let arr = value.as_array()?;
    let mut total = 0u64;
    let mut count = 0u64;
    let mut sized = 0u64;
    for stream in arr {
        let Some(parts) = stream
            .get("Playlist")
            .and_then(|p| p.get("MediaParts"))
            .and_then(|v| v.as_array())
        else {
            continue;
        };
        for part in parts {
            if let Some(segs) = part.get("MediaSegments").and_then(|v| v.as_array()) {
                for seg in segs {
                    count += 1;
                    if let Some(len) = seg.get("ExpectLength").and_then(|v| v.as_u64()) {
                        if len > 0 {
                            total += len;
                            sized += 1;
                        }
                    }
                }
            }
        }
    }
    if count > 0 && sized == count {
        Some(total)
    } else {
        None
    }
}
