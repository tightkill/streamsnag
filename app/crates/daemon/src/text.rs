//! URL 百分号解码的小工具。查询串与路径的 `+` 语义不同，分开提供。

/// 解码 percent-encoding；`plus_as_space` 为 true 时按 `application/x-www-form-urlencoded`
/// 规则把 `+` 当空格（查询串 / magnet dn），路径与文件名为 false。
pub fn percent_decode(input: &str, plus_as_space: bool) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let Ok(value) = u8::from_str_radix(&input[index + 1..index + 3], 16) {
                out.push(value);
                index += 3;
                continue;
            }
        }
        let byte = bytes[index];
        out.push(if plus_as_space && byte == b'+' { b' ' } else { byte });
        index += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// 把文本里 URL 形式的 `scheme://user:pass@host` 凭据替换成 `scheme://***@host`，
/// 用于日志、错误信息与界面展示，避免代理密码或 URL 用户凭据落盘。
pub fn redact_secrets(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if i + 2 < chars.len() && chars[i] == ':' && chars[i + 1] == '/' && chars[i + 2] == '/' {
            out.push_str("://");
            i += 3;
            let start = i;
            while i < chars.len()
                && !chars[i].is_whitespace()
                && !matches!(chars[i], '/' | '?' | '#' | '"' | '\'' | ')' | ']' | '，' | '。')
            {
                i += 1;
            }
            let authority: String = chars[start..i].iter().collect();
            if let Some(at) = authority.rfind('@') {
                out.push_str("***@");
                out.push_str(&authority[at + 1..]);
            } else {
                out.push_str(&authority);
            }
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_query_and_path_rules() {
        assert_eq!(percent_decode("a+b%20c", true), "a b c");
        assert_eq!(percent_decode("a+b%20c", false), "a+b c");
        assert_eq!(percent_decode("bad%zz", false), "bad%zz");
        assert_eq!(percent_decode("100%", false), "100%");
    }

    #[test]
    fn redacts_url_credentials() {
        let redacted = redact_secrets("proxy http://user:pass@proxy.example:8080/path ok");
        assert!(redacted.contains("http://***@proxy.example:8080/path"));
        assert!(!redacted.contains("pass"));
        assert_eq!(redact_secrets("https://example.com/a"), "https://example.com/a");
    }
}
