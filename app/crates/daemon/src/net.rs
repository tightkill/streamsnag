//! 下载器出口统一在这里决定。
//!
//! 内核与 ffmpeg 的下载都走「代理规则表」：同一条 URL 该走哪个出口，和任务下载用的是同一套
//! 逻辑（`proxy::resolve`），所以「某些域名走代理」这个设置对更新操作同样生效。

use crate::proxy::{self, Choice};
use crate::settings::Settings;
use std::process::Command;

pub struct Endpoint {
    pub agent: ureq::Agent,
    /// 人能看懂的出口描述，用于日志与接口返回
    pub label: String,
    pub matched_rule: Option<String>,
}

/// 只取"该走哪个代理"，给需要自己起子进程下载的场景（curl）用。
/// 返回 (代理串, 说明)；代理串为 None 表示直连。
pub fn proxy_url_for(url: &str, settings: &Settings) -> (Option<String>, String) {
    let resolved = proxy::resolve(url, settings);
    proxy_url_for_choice(url, &resolved.choice)
}

pub fn proxy_url_for_choice(url: &str, choice: &Choice) -> (Option<String>, String) {
    let scheme = if url.starts_with("http://") { "http" } else { "https" };
    match choice {
        Choice::Direct => (None, "直连".to_string()),
        Choice::Custom { url } => (Some(url.clone()), url.clone()),
        Choice::System => match system_proxy(scheme) {
            Some(p) => (Some(p.clone()), format!("系统代理 {p}")),
            None => (None, "直连（系统未配置代理）".to_string()),
        },
    }
}

/// 按已解析好的 Choice 构造带代理的 agent（用于解析阶段补充抓取播放列表等）。
pub fn agent_for_choice(url: &str, choice: &Choice) -> ureq::Agent {
    agent_for_choice_timeout(url, choice, std::time::Duration::from_secs(15))
}

/// 同上，但可指定整体超时（在线播放拉取分片等耗时操作需要更长超时）。
pub fn agent_for_choice_timeout(
    url: &str,
    choice: &Choice,
    timeout: std::time::Duration,
) -> ureq::Agent {
    agent_for_choice_redirects(url, choice, timeout, 5)
}

/// 按出口构造 agent，并允许指定自动重定向次数（识别阶段用 0，自己逐跳处理）。
pub fn agent_for_choice_redirects(
    url: &str,
    choice: &Choice,
    timeout: std::time::Duration,
    redirects: u32,
) -> ureq::Agent {
    let scheme = if url.starts_with("http://") { "http" } else { "https" };
    let proxy_url = match choice {
        Choice::Direct => None,
        Choice::Custom { url } => Some(url.clone()),
        Choice::System => system_proxy(scheme),
    };
    let mut builder = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(8))
        .timeout(timeout)
        .redirects(redirects)
        .user_agent(concat!("nm3u8dl-daemon/", env!("CARGO_PKG_VERSION")));
    if let Some(p) = proxy_url {
        if let Ok(proxy) = ureq::Proxy::new(&p) {
            builder = builder.proxy(proxy);
        }
    }
    builder.build()
}

/// 按设置解析 URL 的出口，并构造带代理的 agent。
pub fn endpoint_for(url: &str, settings: &Settings) -> Endpoint {
    let resolved = proxy::resolve(url, settings);
    let (proxy_url, label) = proxy_url_for(url, settings);

    let mut builder = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(20))
        .user_agent(concat!("nm3u8dl-daemon/", env!("CARGO_PKG_VERSION")));

    if let Some(p) = &proxy_url {
        match ureq::Proxy::new(p) {
            Ok(proxy) => builder = builder.proxy(proxy),
            Err(e) => {
                // 代理串非法就当直连，但要把原因带出去，别静默降级
                return Endpoint {
                    agent: builder.build(),
                    label: format!("直连（代理地址无效: {e}）"),
                    matched_rule: resolved.matched_rule,
                };
            }
        }
    }

    Endpoint {
        agent: builder.build(),
        label,
        matched_rule: resolved.matched_rule,
    }
}

/// 读 macOS 系统代理（`scutil --proxy`）。返回形如 `http://127.0.0.1:1087` 的代理串。
///
/// 顺序：HTTPS 目标优先 HTTPS 代理 → 再退 HTTP 代理 → 最后 SOCKS。
/// 只在系统确实启用了对应代理时才返回，否则视为直连。
fn system_proxy(scheme: &str) -> Option<String> {
    let out = Command::new("/usr/sbin/scutil").arg("--proxy").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let get = |key: &str| -> Option<String> {
        text.lines()
            .find(|l| l.trim_start().starts_with(&format!("{key} :")))
            .and_then(|l| l.split(':').nth(1))
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let enabled = |key: &str| get(key).as_deref() == Some("1");

    let build = |host: &str, port: &str, proto: &str| -> Option<String> {
        if host.is_empty() || port.is_empty() {
            return None;
        }
        Some(format!("{proto}://{host}:{port}"))
    };

    // SOCKS 优先性最低，但很多人的全局代理就是 SOCKS
    if scheme == "https" && enabled("HTTPSEnable") {
        if let (Some(h), Some(p)) = (get("HTTPSProxy"), get("HTTPSPort")) {
            if let Some(v) = build(&h, &p, "http") {
                return Some(v);
            }
        }
    }
    if enabled("HTTPEnable") {
        if let (Some(h), Some(p)) = (get("HTTPProxy"), get("HTTPPort")) {
            if let Some(v) = build(&h, &p, "http") {
                return Some(v);
            }
        }
    }
    if enabled("SOCKSEnable") {
        if let (Some(h), Some(p)) = (get("SOCKSProxy"), get("SOCKSPort")) {
            if let Some(v) = build(&h, &p, "socks5") {
                return Some(v);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{ProxyRule, ProxySettings};

    fn settings(mode: &str, url: &str, rules: Vec<(&str, &str)>) -> Settings {
        Settings {
            proxy: ProxySettings {
                mode: mode.to_string(),
                url: url.to_string(),
            },
            rules: rules
                .into_iter()
                .map(|(m, p)| ProxyRule {
                    pattern: m.to_string(),
                    proxy: p.to_string(),
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn rule_decides_endpoint_for_updates() {
        // 更新走 GitHub / PyPI，规则命中时应该拿到对应代理
        let s = settings("system", "", vec![("github.com", "http://127.0.0.1:7890")]);
        let ep = endpoint_for("https://api.github.com/repos/x", &s);
        assert_eq!(ep.label, "http://127.0.0.1:7890");
        assert_eq!(ep.matched_rule.as_deref(), Some("github.com"));
    }

    #[test]
    fn direct_ignores_rule_proxy_address() {
        // 规则写 direct 时应直连，而不是去连那个字符串
        let s = settings("custom", "http://127.0.0.1:7890", vec![("pypi.org", "direct")]);
        let ep = endpoint_for("https://pypi.org/pypi/imageio-ffmpeg/json", &s);
        assert_eq!(ep.label, "直连");
    }

    #[test]
    fn invalid_proxy_falls_back_with_reason() {
        let s = settings("custom", "ftp://1.2.3.4:21", vec![]);
        let ep = endpoint_for("https://api.github.com/x", &s);
        assert!(ep.label.contains("代理地址无效"), "label = {}", ep.label);
    }
}
