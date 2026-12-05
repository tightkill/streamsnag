use std::fs;
use std::path::Path;

/// 统计临时目录里已落盘的字节数，作为进度分子。
///
/// 这一步不依赖内核的任何输出格式，是进度条最稳的兜底来源：
/// 只要分片在写，字节数就在涨。
pub fn work_dir_bytes(dir: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            total += work_dir_bytes(&path);
            continue;
        }
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if name.starts_with("meta") && name.ends_with(".json") {
            continue;
        }
        if name == "raw.m3u8" || name.ends_with(".log") {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            total += meta.len();
        }
    }
    total
}

/// 判断一个文件是不是「已完成」的分片。
///
/// 内核写分片时先用 `<n>.ts.tmp` / `<n>.m4s.tmp`，写满才改名为 `<n>.ts` / `<n>.m4s`。
/// 把 `.tmp` 算进已下载片数会让平均体积严重偏小（第一帧只有几十 KB），
/// 进而把进度分母估算成一个远小于真实值的固定数。
fn is_completed_segment(name: &str) -> bool {
    let starts_digit = name.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false);
    starts_digit && name.contains('.') && !name.ends_with(".tmp")
}

/// 统计已完成的分片数。
pub fn count_segments(dir: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            total += count_segments(&path);
            continue;
        }
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if is_completed_segment(name) {
            total += 1;
        }
    }
    total
}

/// 已完成分片的字节数。用来配合 `count_segments` 估算平均单片体积。
pub fn completed_bytes(dir: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            total += completed_bytes(&path);
            continue;
        }
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if is_completed_segment(name) {
            if let Ok(meta) = entry.metadata() {
                total += meta.len();
            }
        }
    }
    total
}

/// 去掉 ANSI 转义序列（颜色 + 光标控制），保留纯文本。
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                // CSI: 参数直到终止字节 @..~
                for c2 in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&c2) {
                        break;
                    }
                }
            }
            Some(']') => {
                // OSC: 直到 BEL 或 ST
                while let Some(c2) = chars.next() {
                    if c2 == '\u{7}' {
                        break;
                    }
                    if c2 == '\u{1b}' {
                        chars.next();
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

pub fn human_bytes(bytes: f64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes;
    let mut idx = 0;
    while value >= 1024.0 && idx < UNITS.len() - 1 {
        value /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{value:.0}{}", UNITS[idx])
    } else {
        format!("{value:.2}{}", UNITS[idx])
    }
}
