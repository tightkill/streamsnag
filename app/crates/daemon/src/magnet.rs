//! magnet 链接解析：只做本地校验与规范化，不依赖引擎，也不访问网络。

use crate::text::percent_decode;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MagnetInfo {
    /// 40 位大写十六进制 BTIH（Base32 形式会被解码后统一成这个形式）
    pub info_hash: String,
    pub display_name: Option<String>,
    pub trackers: Vec<String>,
}

/// 解析 `magnet:?xt=urn:btih:...`。
pub fn parse(uri: &str) -> Result<MagnetInfo, String> {
    let uri = uri.trim();
    let scheme = uri
        .get(..7)
        .filter(|head| head.eq_ignore_ascii_case("magnet:"))
        .ok_or_else(|| "磁力链接必须以 magnet: 开头".to_string())?;
    let _ = scheme;
    let query = uri[7..]
        .strip_prefix('?')
        .ok_or_else(|| "magnet 链接缺少查询参数".to_string())?;
    let mut info_hash: Option<String> = None;
    let mut display_name: Option<String> = None;
    let mut trackers: Vec<String> = Vec::new();
    let mut has_btmh = false;

    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (raw_key, raw_value) = pair.split_once('=').unwrap_or((pair, ""));
        let key = percent_decode(raw_key, true).to_ascii_lowercase();
        let value = percent_decode(raw_value, true);
        match key.as_str() {
            "xt" => {
                if let Some(rest) = strip_prefix_ignore_ascii_case(&value, "urn:btih:") {
                    let hash = rest.trim();
                    let canonical = canonical_btih(hash)?;
                    if info_hash.is_none() {
                        info_hash = Some(canonical);
                    }
                } else if strip_prefix_ignore_ascii_case(&value, "urn:btmh:").is_some() {
                    has_btmh = true;
                }
            }
            "dn" if !value.is_empty() => {
                if value.chars().any(|c| c == '\0' || c == '\n' || c == '\r') {
                    return Err("magnet 显示名称包含非法字符".into());
                }
                display_name.get_or_insert(value);
            }
            "tr" if !value.is_empty() => {
                if !trackers.contains(&value) {
                    trackers.push(value);
                }
            }
            _ => {}
        }
    }

    match info_hash {
        Some(info_hash) => Ok(MagnetInfo {
            info_hash,
            display_name,
            trackers,
        }),
        None if has_btmh => Err("暂不支持 BitTorrent v2 (btmh) 磁力链接，请使用 btih 形式".into()),
        None => Err("magnet 缺少 xt=urn:btih 信息".into()),
    }
}

fn strip_prefix_ignore_ascii_case<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    let head = value.get(..prefix.len())?;
    if head.eq_ignore_ascii_case(prefix) {
        Some(&value[prefix.len()..])
    } else {
        None
    }
}

/// 把 40 位十六进制或 32 位 Base32 的 BTIH 统一成 40 位大写十六进制。
pub fn canonical_btih(hash: &str) -> Result<String, String> {
    let hash = hash.trim();
    if hash.len() == 40 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
        return Ok(hash.to_ascii_uppercase());
    }
    if hash.len() == 32
        && hash
            .chars()
            .all(|c| "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".contains(c.to_ascii_uppercase()))
    {
        let bytes = base32_decode(hash.as_bytes())?;
        let mut hex = String::with_capacity(40);
        for b in bytes {
            hex.push_str(&format!("{b:02X}"));
        }
        return Ok(hex);
    }
    Err("magnet 中的 BTIH info hash 非法（应为 40 位十六进制或 32 位 Base32）".into())
}

fn base32_decode(input: &[u8]) -> Result<[u8; 20], String> {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut out = [0u8; 20];
    let mut buffer: u32 = 0;
    let mut bits = 0u32;
    let mut index = 0usize;
    for &byte in input {
        let upper = byte.to_ascii_uppercase();
        let value = ALPHABET
            .iter()
            .position(|&c| c == upper)
            .ok_or_else(|| "Base32 info hash 含非法字符".to_string())? as u32;
        buffer = (buffer << 5) | value;
        bits += 5;
        while bits >= 8 {
            bits -= 8;
            if index >= 20 {
                return Err("Base32 info hash 长度非法".into());
            }
            out[index] = ((buffer >> bits) & 0xff) as u8;
            index += 1;
        }
    }
    if index != 20 {
        return Err("Base32 info hash 长度非法".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_magnet() {
        let uri = "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=My+File&tr=udp%3A%2F%2Ftracker.example%3A1337";
        let parsed = parse(uri).unwrap();
        assert_eq!(parsed.info_hash, "0123456789ABCDEF0123456789ABCDEF01234567");
        assert_eq!(parsed.display_name.as_deref(), Some("My File"));
        assert_eq!(parsed.trackers, vec!["udp://tracker.example:1337".to_string()]);
    }

    #[test]
    fn converts_base32_btih_to_hex() {
        // "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" (32 chars base32) -> 20 bytes 0x00? 
        // 使用已知向量：MFRGGZDFMZTWQ2LKNNWG23TPOBYXE43U 解码为 "abcdefghijklmnopqrst"
        let parsed = parse("magnet:?xt=urn:btih:MFRGGZDFMZTWQ2LKNNWG23TPOBYXE43U").unwrap();
        assert_eq!(parsed.info_hash, "6162636465666768696A6B6C6D6E6F7071727374");
    }

    #[test]
    fn rejects_bad_or_missing_hash() {
        assert!(parse("magnet:?dn=x").is_err());
        assert!(parse("magnet:?xt=urn:btih:xyz").is_err());
        assert!(parse("http://example.com/x").is_err());
        assert!(parse("magnet:?xt=urn:btmh:1220abcd").unwrap_err().contains("btmh"));
        // 不应被前缀长度误判
        assert!(parse("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567").is_ok());
    }
}
