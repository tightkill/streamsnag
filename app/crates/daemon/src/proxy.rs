use crate::settings::{ProxySettings, Settings};
use serde::Serialize;

/// 一次调用最终采用的代理策略。
///
/// 内核只支持"整进程一个代理"，没有按域名分流的能力，
/// 所以分流必须在 GUI 侧做：每个任务启动前解析出唯一一个 choice。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Choice {
    /// 跟随系统代理（内核默认行为）
    System,
    /// 不走代理
    Direct,
    /// 指定代理
    Custom { url: String },
}

impl Choice {
    pub fn label(&self) -> String {
        match self {
            Choice::System => "跟随系统代理".to_string(),
            Choice::Direct => "直连（不走代理）".to_string(),
            Choice::Custom { url } => url.clone(),
        }
    }

}

pub struct Resolved {
    pub choice: Choice,
    /// 命中的规则域名，用于在界面上说明"为什么走这个代理"
    pub matched_rule: Option<String>,
}

/// 解析顺序：规则（按书写顺序，先命中先用）→ 全局设置。
pub fn resolve(url: &str, settings: &Settings) -> Resolved {
    let host = host_of(url);
    if let Some(host) = &host {
        for rule in &settings.rules {
            if rule.pattern.trim().is_empty() {
                continue;
            }
            if matches(&rule.pattern, host) {
                return Resolved {
                    choice: from_keyword(&rule.proxy),
                    matched_rule: Some(rule.pattern.clone()),
                };
            }
        }
    }
    Resolved {
        choice: global_choice(&settings.proxy),
        matched_rule: None,
    }
}

fn global_choice(p: &ProxySettings) -> Choice {
    match p.mode.as_str() {
        "direct" => Choice::Direct,
        // custom 但没填地址时不能悄悄直连，退回系统代理更符合预期
        "custom" if !p.url.trim().is_empty() => Choice::Custom {
            url: p.url.trim().to_string(),
        },
        _ => Choice::System,
    }
}

/// 把请求里的一次性覆盖套到已解析的策略上。
///
/// 解析和下载共用这段逻辑：`rule`（或不传）跟着规则/全局，
/// `system`/`direct` 强制切换，其余按具体代理地址处理。
pub fn apply_override(base: &Resolved, value: Option<&str>) -> Result<Choice, String> {
    match value.map(str::trim) {
        None | Some("") | Some("rule") => Ok(base.choice.clone()),
        Some("system") => Ok(Choice::System),
        Some("direct") | Some("none") => Ok(Choice::Direct),
        Some(other) => {
            validate(other)?;
            Ok(Choice::Custom {
                url: other.to_string(),
            })
        }
    }
}

fn from_keyword(value: &str) -> Choice {
    let v = value.trim();
    if v.is_empty() || v.eq_ignore_ascii_case("system") {
        Choice::System
    } else if v.eq_ignore_ascii_case("direct") || v.eq_ignore_ascii_case("none") {
        Choice::Direct
    } else {
        Choice::Custom {
            url: v.to_string(),
        }
    }
}

pub fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://").map(|(_, r)| r)?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = if host_port.starts_with('[') {
        // IPv6 字面量
        host_port.split(']').next().map(|h| format!("{h}]"))?
    } else {
        host_port.split(':').next()?.to_string()
    };
    if host.is_empty() {
        None
    } else {
        Some(host.to_lowercase())
    }
}

/// 域名匹配：
/// - `youtube.com` → 命中 `youtube.com` 与 `*.youtube.com`
/// - `*.googlevideo.com` → 只命中子域
/// - 大小写不敏感
pub fn matches(pattern: &str, host: &str) -> bool {
    let p = pattern.trim().trim_end_matches('/').to_lowercase();
    if p.is_empty() {
        return false;
    }
    if let Some(suffix) = p.strip_prefix("*.") {
        return host.ends_with(&format!(".{suffix}"));
    }
    if let Some(suffix) = p.strip_prefix('.') {
        return host == suffix || host.ends_with(&format!(".{suffix}"));
    }
    host == p || host.ends_with(&format!(".{p}"))
}

/// 只允许内核 WebProxy 能解析的协议，避免把错误留到任务真正跑起来才暴露。
pub fn validate(value: &str) -> Result<(), String> {
    let v = value.trim();
    if v.is_empty() {
        return Ok(());
    }
    if v.eq_ignore_ascii_case("system") || v.eq_ignore_ascii_case("direct") || v.eq_ignore_ascii_case("none") {
        return Ok(());
    }
    let Some((scheme, rest)) = v.split_once("://") else {
        return Err(format!("代理地址缺少协议：{v}"));
    };
    if !matches!(scheme.to_lowercase().as_str(), "http" | "https" | "socks4" | "socks4a" | "socks5") {
        return Err(format!("不支持的代理协议 {scheme}（可用 http/https/socks5）"));
    }
    if rest.trim().is_empty() {
        return Err("代理地址缺少主机与端口".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{ProxyRule, ProxySettings};

    fn with_rules(rules: Vec<(&str, &str)>) -> Settings {
        Settings {
            proxy: ProxySettings::default(),
            limits: Default::default(),
            merge: Default::default(),
            jobs: Default::default(),
            storage: Default::default(),
            ffmpeg: Default::default(),
            onboarding: Default::default(),
            updater: Default::default(),
            advanced: Default::default(),
            p2p: Default::default(),
            rules: rules
                .into_iter()
                .map(|(p, x)| ProxyRule {
                    pattern: p.to_string(),
                    proxy: x.to_string(),
                })
                .collect(),
        }
    }

    #[test]
    fn host_extraction() {
        assert_eq!(host_of("https://a.b.com:8443/x?y=1").as_deref(), Some("a.b.com"));
        assert_eq!(host_of("http://user:pw@h.com/p").as_deref(), Some("h.com"));
        assert_eq!(host_of("http://[::1]:8080/x").as_deref(), Some("[::1]"));
    }

    #[test]
    fn suffix_matching() {
        assert!(matches("youtube.com", "youtube.com"));
        assert!(matches("youtube.com", "www.youtube.com"));
        assert!(!matches("youtube.com", "notyoutube.com"));
        assert!(matches("*.googlevideo.com", "r1.googlevideo.com"));
        assert!(!matches("*.googlevideo.com", "googlevideo.com"));
    }

    #[test]
    fn rule_beats_global() {
        let s = with_rules(vec![("youtube.com", "socks5://127.0.0.1:1080"), ("bilibili.com", "direct")]);
        let r = resolve("https://www.youtube.com/watch?v=1", &s);
        assert_eq!(r.choice, Choice::Custom { url: "socks5://127.0.0.1:1080".into() });
        assert_eq!(r.matched_rule.as_deref(), Some("youtube.com"));

        let r2 = resolve("https://api.bilibili.com/x", &s);
        assert_eq!(r2.choice, Choice::Direct);

        let r3 = resolve("https://example.com/a.m3u8", &s);
        assert_eq!(r3.choice, Choice::System);
        assert!(r3.matched_rule.is_none());
    }

    #[test]
    fn one_off_override() {
        let s = with_rules(vec![("javclan.com", "http://127.0.0.1:9998")]);
        let base = resolve("https://javclan.com/a.m3u8", &s);
        assert_eq!(apply_override(&base, None).unwrap(), base.choice);
        assert_eq!(apply_override(&base, Some(" rule ")).unwrap(), base.choice);
        assert_eq!(apply_override(&base, Some("direct")).unwrap(), Choice::Direct);
        assert_eq!(apply_override(&base, Some("none")).unwrap(), Choice::Direct);
        assert_eq!(apply_override(&base, Some("system")).unwrap(), Choice::System);
        assert_eq!(
            apply_override(&base, Some("socks5://127.0.0.1:1080")).unwrap(),
            Choice::Custom {
                url: "socks5://127.0.0.1:1080".into()
            }
        );
        assert!(apply_override(&base, Some("ftp://1.2.3.4:21")).is_err());
    }

    #[test]
    fn validate_schemes() {
        assert!(validate("http://127.0.0.1:7890").is_ok());
        assert!(validate("socks5://127.0.0.1:1080").is_ok());
        assert!(validate("direct").is_ok());
        assert!(validate("127.0.0.1:7890").is_err());
        assert!(validate("ftp://1.2.3.4:21").is_err());
    }
}
