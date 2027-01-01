//! 动态 Tracker 列表：从用户配置的 URL 拉取纯文本 Tracker 地址，缓存到数据目录，
//! 并与手动 Tracker 列表合并后注入新创建的 BT / 磁力任务（aria2 `bt-tracker`）。

use crate::config::AppConfig;
use crate::settings::{validate_tracker_url, P2POptions, Settings};
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 单个订阅文件的最大读取字节数
const MAX_BODY_BYTES: u64 = 2 * 1024 * 1024;
/// 远程订阅合并后保留的 Tracker 上限
pub const MAX_REMOTE_TRACKERS: usize = 300;
/// 合并（手动 + 远程）后的总上限
pub const MAX_TOTAL_TRACKERS: usize = 400;
/// 全部来源失败后的重试冷却时间
const FAILURE_RETRY_MS: u64 = 10 * 60 * 1000;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct SourceStatus {
    pub url: String,
    pub ok: bool,
    pub count: usize,
    pub error: Option<String>,
    pub fetched_at: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TrackerCacheData {
    /// 最近一次至少一个来源成功的更新时间
    pub updated_at: Option<u64>,
    /// 最近一次尝试拉取的时间（无论成功失败）
    pub last_attempt_at: Option<u64>,
    /// 缓存对应的订阅地址集合（用于判断配置是否变化）
    pub source_urls: Vec<String>,
    /// 合并去重后的远程 Tracker 列表
    pub trackers: Vec<String>,
    /// 各来源最近一次拉取结果
    pub sources: Vec<SourceStatus>,
}

struct FetchedSource {
    status: SourceStatus,
    trackers: Vec<String>,
}

pub struct TrackerManager {
    cfg: Arc<AppConfig>,
    cache: Mutex<TrackerCacheData>,
    refresh_lock: tokio::sync::Mutex<()>,
}

impl TrackerManager {
    pub fn new(cfg: Arc<AppConfig>) -> Self {
        let cache = load_cache(&cfg.data_dir).unwrap_or_default();
        Self {
            cfg,
            cache: Mutex::new(cache),
            refresh_lock: tokio::sync::Mutex::new(()),
        }
    }

    fn cache_path(&self) -> PathBuf {
        self.cfg.data_dir.join("trackers.json")
    }

    fn snapshot(&self) -> TrackerCacheData {
        self.cache
            .lock()
            .map(|c| c.clone())
            .unwrap_or_default()
    }

    /// 清空远程缓存（用户删除全部订阅地址时调用）。
    pub fn clear(&self) {
        let mut cache = match self.cache.lock() {
            Ok(c) => c,
            Err(e) => e.into_inner(),
        };
        if cache.source_urls.is_empty() && cache.trackers.is_empty() && cache.sources.is_empty() {
            return;
        }
        *cache = TrackerCacheData::default();
        if let Err(e) = save_cache(&self.cache_path(), &cache) {
            tracing::warn!("清空 Tracker 缓存失败: {e}");
        }
    }

    /// 面向界面的状态与统计。
    pub fn status(&self, p2p: &P2POptions) -> Value {
        let urls = p2p.normalized_tracker_urls();
        let cache = self.snapshot();
        let matches = !urls.is_empty() && cache.source_urls == urls;
        let sources: Vec<SourceStatus> = if matches {
            cache.sources.clone()
        } else {
            Vec::new()
        };
        let remote_count = if matches { cache.trackers.len() } else { 0 };
        json!({
            "urls": urls,
            "intervalHours": p2p.tracker_update_interval_hours,
            "manualCount": p2p.normalized_trackers().len(),
            "remoteCount": remote_count,
            "sample": if matches { cache.trackers.iter().take(8).cloned().collect::<Vec<_>>() } else { Vec::new() },
            "updatedAt": if matches { cache.updated_at } else { None },
            "lastAttemptAt": cache.last_attempt_at,
            "sources": sources,
            "stale": needs_refresh_inner(p2p, &cache),
        })
    }

    /// 手动 Tracker + 已缓存远程 Tracker（仅当缓存对应当前订阅地址时），去重合并。
    pub fn merged(&self, manual: &[String], p2p: &P2POptions) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let push = |out: &mut Vec<String>, value: &str| {
            let value = value.trim();
            if value.is_empty() {
                return;
            }
            if !out.iter().any(|e| e.eq_ignore_ascii_case(value)) {
                out.push(value.to_string());
            }
        };
        for tracker in manual {
            push(&mut out, tracker);
            if out.len() >= MAX_TOTAL_TRACKERS {
                return out;
            }
        }
        let urls = p2p.normalized_tracker_urls();
        if urls.is_empty() {
            return out;
        }
        let cache = self.snapshot();
        if cache.source_urls == urls {
            for tracker in &cache.trackers {
                push(&mut out, tracker);
                if out.len() >= MAX_TOTAL_TRACKERS {
                    break;
                }
            }
        }
        out
    }

    /// 是否应该自动刷新远程列表。
    pub fn needs_refresh(&self, p2p: &P2POptions) -> bool {
        let cache = self.snapshot();
        needs_refresh_inner(p2p, &cache)
    }

    /// 拉取所有订阅地址。`force = false` 时若不需要刷新会直接返回当前状态。
    pub async fn refresh(&self, settings: &Settings, force: bool) -> Result<Value> {
        let _guard = self.refresh_lock.lock().await;
        let urls = settings.p2p.normalized_tracker_urls();
        if urls.is_empty() {
            self.clear();
            return Ok(self.status(&settings.p2p));
        }
        if !force && !self.needs_refresh(&settings.p2p) {
            return Ok(self.status(&settings.p2p));
        }

        let settings_for_fetch = settings.clone();
        let urls_for_fetch = urls.clone();
        let fetched = tokio::task::spawn_blocking(move || {
            fetch_all(&urls_for_fetch, &settings_for_fetch)
        })
        .await
        .map_err(|e| anyhow!("Tracker 列表刷新任务失败：{e}"))?;

        let now = now_ms();
        let any_ok = fetched.iter().any(|f| f.status.ok);
        let combined = merge_fetched(&fetched);

        {
            let mut cache = match self.cache.lock() {
                Ok(c) => c,
                Err(e) => e.into_inner(),
            };
            let same_urls = cache.source_urls == urls;
            let trackers = if any_ok {
                combined
            } else if same_urls {
                cache.trackers.clone()
            } else {
                Vec::new()
            };
            let updated_at = if any_ok {
                Some(now)
            } else if same_urls {
                cache.updated_at
            } else {
                None
            };
            *cache = TrackerCacheData {
                updated_at,
                last_attempt_at: Some(now),
                source_urls: urls,
                trackers,
                sources: fetched.into_iter().map(|f| f.status).collect(),
            };
            if let Err(e) = save_cache(&self.cache_path(), &cache) {
                tracing::warn!("保存 Tracker 缓存失败：{e}");
            }
        }
        Ok(self.status(&settings.p2p))
    }
}

fn needs_refresh_inner(p2p: &P2POptions, cache: &TrackerCacheData) -> bool {
    let urls = p2p.normalized_tracker_urls();
    if urls.is_empty() {
        return false;
    }
    if cache.source_urls != urls {
        return true;
    }
    if p2p.tracker_update_interval_hours == 0 {
        return false;
    }
    let now = now_ms();
    let interval_ms = p2p.tracker_update_interval_hours as u64 * 3_600_000;
    match cache.updated_at {
        Some(t) => now.saturating_sub(t) >= interval_ms,
        None => now.saturating_sub(cache.last_attempt_at.unwrap_or(0)) >= FAILURE_RETRY_MS,
    }
}

fn fetch_all(urls: &[String], settings: &Settings) -> Vec<FetchedSource> {
    urls.iter()
        .map(|url| match fetch_one(url, settings) {
            Ok(trackers) => FetchedSource {
                status: SourceStatus {
                    url: url.clone(),
                    ok: true,
                    count: trackers.len(),
                    error: None,
                    fetched_at: Some(now_ms()),
                },
                trackers,
            },
            Err(error) => FetchedSource {
                status: SourceStatus {
                    url: url.clone(),
                    ok: false,
                    count: 0,
                    error: Some(crate::text::redact_secrets(&format!("{error:#}"))),
                    fetched_at: Some(now_ms()),
                },
                trackers: Vec::new(),
            },
        })
        .collect()
}

fn fetch_one(url: &str, settings: &Settings) -> Result<Vec<String>> {
    // loopback 地址不走系统 / 自定义代理，避免本机订阅被代理拖慢或拒绝
    let is_loopback = url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
        .map(|h| matches!(h.as_str(), "127.0.0.1" | "localhost" | "::1" | "[::1]"))
        .unwrap_or(false);
    let choice = if is_loopback {
        crate::proxy::Choice::Direct
    } else {
        crate::proxy::resolve(url, settings).choice
    };
    let agent = crate::net::agent_for_choice_timeout(
        url,
        &choice,
        Duration::from_secs(20),
    );
    let response = agent.get(url).call().map_err(|e| match e {
        ureq::Error::Status(code, _) => anyhow!("HTTP {code}"),
        other => anyhow!("{other}"),
    })?;
    let mut buf = Vec::new();
    response
        .into_reader()
        .take(MAX_BODY_BYTES)
        .read_to_end(&mut buf)
        .context("读取响应失败")?;
    if buf.len() as u64 >= MAX_BODY_BYTES {
        return Err(anyhow!("响应超过 2MB 上限"));
    }
    let text = String::from_utf8_lossy(&buf);
    let trackers = parse_tracker_list(&text);
    if trackers.is_empty() {
        return Err(anyhow!("响应中没有合法的 Tracker 地址"));
    }
    Ok(trackers)
}

fn merge_fetched(fetched: &[FetchedSource]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for source in fetched {
        if !source.status.ok {
            continue;
        }
        for tracker in &source.trackers {
            if out.len() >= MAX_REMOTE_TRACKERS {
                return out;
            }
            if !out.iter().any(|e| e.eq_ignore_ascii_case(tracker)) {
                out.push(tracker.clone());
            }
        }
    }
    out
}

/// 解析订阅文本：按空白 / 逗号 / 分号切分，仅保留合法 Tracker 地址并去重。
pub fn parse_tracker_list(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for token in text.split(|c: char| c.is_whitespace() || c == ',' || c == ';') {
        let value = token.trim_matches(|c| {
            matches!(c, '"' | '\'' | '<' | '>' | '[' | ']' | '(' | ')' | '`')
        });
        if value.is_empty() || validate_tracker_url(value).is_err() {
            continue;
        }
        if out.iter().any(|existing| existing.eq_ignore_ascii_case(value)) {
            continue;
        }
        out.push(value.to_string());
        if out.len() >= MAX_REMOTE_TRACKERS {
            break;
        }
    }
    out
}

fn load_cache(data_dir: &std::path::Path) -> Option<TrackerCacheData> {
    let raw = std::fs::read(data_dir.join("trackers.json")).ok()?;
    serde_json::from_slice(&raw).ok()
}

fn save_cache(path: &std::path::Path, data: &TrackerCacheData) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(data)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tracker_lists_from_text() {
        let text = r#"
            # comment line with words
            udp://tracker.one.example:1337/announce
            http://tracker.two.example/announce, udp://tracker.one.example:1337/announce
            "https://tracker.three.example/announce"
            ws://tracker.four.example/announce
            ftp://not-allowed.example/announce
            not-a-url
        "#;
        let list = parse_tracker_list(text);
        assert_eq!(
            list,
            vec![
                "udp://tracker.one.example:1337/announce".to_string(),
                "http://tracker.two.example/announce".to_string(),
                "https://tracker.three.example/announce".to_string(),
                "ws://tracker.four.example/announce".to_string(),
            ]
        );
    }

    #[test]
    fn caps_remote_trackers() {
        let text: String = (0..400)
            .map(|i| format!("udp://tracker{i}.example:1337/announce\n"))
            .collect();
        assert_eq!(parse_tracker_list(&text).len(), MAX_REMOTE_TRACKERS);
    }

    #[test]
    fn merged_prefers_manual_and_dedups() {
        let dir = std::env::temp_dir().join(format!("nm3-trackers-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = Arc::new(AppConfig {
            data_dir: dir.clone(),
            token: String::new(),
            port: 0,
            kernel_override: None,
        });
        let manager = TrackerManager::new(cfg);
        {
            let mut cache = manager.cache.lock().unwrap();
            *cache = TrackerCacheData {
                updated_at: Some(now_ms()),
                last_attempt_at: Some(now_ms()),
                source_urls: vec!["https://example.com/list.txt".into()],
                trackers: vec![
                    "udp://manual.example:1337/announce".into(),
                    "udp://remote.example:1337/announce".into(),
                ],
                sources: Vec::new(),
            };
        }
        let p2p = P2POptions {
            tracker_urls: vec!["https://example.com/list.txt".into()],
            ..Default::default()
        };
        let merged = manager.merged(&["udp://manual.example:1337/announce".into()], &p2p);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0], "udp://manual.example:1337/announce");
        assert_eq!(merged[1], "udp://remote.example:1337/announce");
        // 订阅地址变化后不再使用旧缓存
        let changed = P2POptions {
            tracker_urls: vec!["https://example.com/other.txt".into()],
            ..Default::default()
        };
        let merged = manager.merged(&["udp://manual.example:1337/announce".into()], &changed);
        assert_eq!(merged.len(), 1);
        assert!(manager.needs_refresh(&changed));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
