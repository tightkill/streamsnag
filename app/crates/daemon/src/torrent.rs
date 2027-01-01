//! .torrent 文件解析：本地解码 bencode，提取 info_hash / 文件名 / 文件清单。
//!
//! 只做读取与校验，不访问网络；交给 aria2 的仍是原始种子内容（base64）。

use crate::kernel::args;
use base64::Engine;
use sha1::{Digest, Sha1};
use std::fmt;

/// 解码后的种子文件上限（32 MiB）
const MAX_TORRENT_BYTES: usize = 32 * 1024 * 1024;
const MAX_PIECE_LENGTH: i64 = 128 * 1024 * 1024;
const MAX_FILES: usize = 20_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorrentFile {
    /// 相对保存目录的路径（单文件 = 文件名；多文件 = `<种子名>/<内部路径>`）
    pub path: String,
    pub size: u64,
}

#[derive(Debug, Clone)]
pub struct TorrentInfo {
    /// 40 位大写十六进制 SHA-1（info 字典原始字节）
    pub info_hash: String,
    pub name: String,
    pub total_size: u64,
    pub files: Vec<TorrentFile>,
    pub piece_length: u64,
}

#[derive(Debug)]
enum Value {
    Int(i64),
    Bytes(Vec<u8>),
    List(Vec<Value>),
    Dict(Vec<(Vec<u8>, Value)>),
}

impl Value {
    fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Dict(items) => items
                .iter()
                .find(|(k, _)| k.as_slice() == key.as_bytes())
                .map(|(_, v)| v),
            _ => None,
        }
    }

    fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(v) => Some(*v),
            _ => None,
        }
    }

    fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Value::Bytes(v) => Some(v),
            _ => None,
        }
    }

    fn as_list(&self) -> Option<&[Value]> {
        match self {
            Value::List(v) => Some(v),
            _ => None,
        }
    }
}

struct Parser<'a> {
    data: &'a [u8],
    pos: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            depth: 0,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.data.get(self.pos).copied()
    }

    fn parse_value(&mut self) -> Result<Value, String> {
        if self.depth > 32 {
            return Err("种子文件嵌套层级过深".into());
        }
        match self.peek().ok_or_else(|| "种子文件不完整".to_string())? {
            b'i' => self.parse_int(),
            b'l' => self.parse_list(),
            b'd' => self.parse_dict(),
            b'0'..=b'9' => Ok(Value::Bytes(self.parse_bytes()?)),
            other => Err(format!("种子文件包含非法字节 0x{other:02x}")),
        }
    }

    fn parse_int(&mut self) -> Result<Value, String> {
        self.pos += 1; // 'i'
        let start = self.pos;
        while let Some(b) = self.peek() {
            if b == b'e' {
                break;
            }
            if !(b.is_ascii_digit() || b == b'-') {
                return Err("种子文件整数格式非法".into());
            }
            self.pos += 1;
        }
        if self.peek() != Some(b'e') || self.pos == start {
            return Err("种子文件整数未闭合".into());
        }
        let text = std::str::from_utf8(&self.data[start..self.pos])
            .map_err(|_| "种子文件整数格式非法".to_string())?;
        let value = text
            .parse::<i64>()
            .map_err(|_| "种子文件整数格式非法".to_string())?;
        self.pos += 1; // 'e'
        Ok(Value::Int(value))
    }

    fn parse_bytes(&mut self) -> Result<Vec<u8>, String> {
        let start = self.pos;
        while let Some(b) = self.peek() {
            if !b.is_ascii_digit() {
                break;
            }
            self.pos += 1;
        }
        if self.peek() != Some(b':') || self.pos == start {
            return Err("种子文件字符串长度格式非法".into());
        }
        let len_text = std::str::from_utf8(&self.data[start..self.pos])
            .map_err(|_| "种子文件字符串长度非法".to_string())?;
        let len = len_text
            .parse::<usize>()
            .map_err(|_| "种子文件字符串长度过大".to_string())?;
        self.pos += 1; // ':'
        let end = self.pos.checked_add(len).ok_or("种子文件长度溢出")?;
        if end > self.data.len() {
            return Err("种子文件内容被截断".into());
        }
        let bytes = self.data[self.pos..end].to_vec();
        self.pos = end;
        Ok(bytes)
    }

    fn parse_list(&mut self) -> Result<Value, String> {
        self.pos += 1; // 'l'
        self.depth += 1;
        let mut items = Vec::new();
        loop {
            match self.peek() {
                Some(b'e') => {
                    self.pos += 1;
                    self.depth -= 1;
                    return Ok(Value::List(items));
                }
                Some(_) => items.push(self.parse_value()?),
                None => return Err("种子文件列表未闭合".into()),
            }
        }
    }

    fn parse_dict(&mut self) -> Result<Value, String> {
        self.pos += 1; // 'd'
        self.depth += 1;
        let mut items = Vec::new();
        loop {
            match self.peek() {
                Some(b'e') => {
                    self.pos += 1;
                    self.depth -= 1;
                    return Ok(Value::Dict(items));
                }
                Some(b'0'..=b'9') => {
                    let key = self.parse_bytes()?;
                    if self.peek() == Some(b'e') {
                        return Err("种子文件字典缺少值".into());
                    }
                    let value = self.parse_value()?;
                    items.push((key, value));
                }
                Some(_) => return Err("种子文件字典键非法".into()),
                None => return Err("种子文件字典未闭合".into()),
            }
        }
    }
}

impl fmt::Display for TorrentInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.name, self.info_hash)
    }
}

pub fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("种子内容为空".into());
    }
    // base64 约膨胀 4/3，先按字符串长度挡掉明显超限的输入
    if trimmed.len() > MAX_TORRENT_BYTES / 3 * 4 + 64 {
        return Err("种子文件过大（上限 32MB）".into());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(trimmed)
        .or_else(|_| {
            base64::engine::general_purpose::STANDARD_NO_PAD.decode(trimmed)
        })
        .map_err(|_| "种子文件不是合法的 base64".to_string())?;
    if bytes.len() > MAX_TORRENT_BYTES {
        return Err("种子文件过大（上限 32MB）".into());
    }
    Ok(bytes)
}

pub fn parse_base64(input: &str) -> Result<TorrentInfo, String> {
    let bytes = decode_base64(input)?;
    parse(&bytes)
}

pub fn parse(bytes: &[u8]) -> Result<TorrentInfo, String> {
    if bytes.len() < 2 || bytes.first() != Some(&b'd') {
        return Err("不是合法的 .torrent 文件（顶层不是字典）".into());
    }
    let mut parser = Parser::new(bytes);
    parser.pos = 1;
    let mut info_raw: Option<&[u8]> = None;
    let mut info_value: Option<Value> = None;
    loop {
        match parser.peek() {
            Some(b'e') => {
                parser.pos += 1;
                break;
            }
            Some(b'0'..=b'9') => {
                let key = parser.parse_bytes()?;
                let start = parser.pos;
                let value = parser.parse_value()?;
                let end = parser.pos;
                if key == b"info" {
                    if info_raw.is_some() {
                        return Err("种子文件包含重复的 info 字典".into());
                    }
                    info_raw = Some(&bytes[start..end]);
                    info_value = Some(value);
                }
            }
            Some(_) => return Err("种子文件顶层字典格式非法".into()),
            None => return Err("种子文件未闭合".into()),
        }
    }
    let raw = info_raw.ok_or_else(|| "种子文件缺少 info 字典".to_string())?;
    let info = info_value.ok_or_else(|| "种子文件缺少 info 字典".to_string())?;
    if info.get("pieces").and_then(Value::as_bytes).is_none() {
        return Err("种子文件缺少 pieces 字段".into());
    }

    let name_bytes = info
        .get("name")
        .and_then(Value::as_bytes)
        .ok_or_else(|| "种子文件缺少 name 字段".to_string())?;
    let name = decode_utf8_name(name_bytes, "种子名称")?;
    let trimmed_name = name.trim();
    if trimmed_name.is_empty()
        || trimmed_name == "."
        || trimmed_name == ".."
        || trimmed_name.contains('/')
        || trimmed_name.contains('\\')
    {
        return Err("种子名称非法".into());
    }
    let safe_root = args::sanitize_name(trimmed_name);

    let piece_length = info
        .get("piece length")
        .and_then(Value::as_int)
        .ok_or_else(|| "种子文件缺少 piece length 字段".to_string())?;
    if piece_length <= 0 || piece_length > MAX_PIECE_LENGTH {
        return Err("种子文件 piece length 非法".into());
    }

    let pieces = info
        .get("pieces")
        .and_then(Value::as_bytes)
        .ok_or_else(|| "种子文件缺少 pieces 字段".to_string())?;
    if pieces.len() % 20 != 0 {
        return Err("种子文件 pieces 长度非法".into());
    }

    let mut files = Vec::new();
    let total_size: u64;
    if let Some(length) = info.get("length").and_then(Value::as_int) {
        if length < 0 {
            return Err("种子文件 length 非法".into());
        }
        let length = length as u64;
        files.push(TorrentFile {
            path: safe_root.clone(),
            size: length,
        });
        total_size = length;
    } else if let Some(list) = info.get("files").and_then(Value::as_list) {
        if list.is_empty() {
            return Err("种子文件 files 列表为空".into());
        }
        if list.len() > MAX_FILES {
            return Err(format!("种子文件包含的文件过多（上限 {MAX_FILES}）"));
        }
        let mut total: u64 = 0;
        for item in list {
            let length = item
                .get("length")
                .and_then(Value::as_int)
                .filter(|v| *v >= 0)
                .ok_or_else(|| "种子文件条目缺少合法 length".to_string())? as u64;
            let parts = item
                .get("path")
                .and_then(Value::as_list)
                .ok_or_else(|| "种子文件条目缺少 path".to_string())?;
            if parts.is_empty() {
                return Err("种子文件条目 path 为空".into());
            }
            let mut rel_parts = Vec::with_capacity(parts.len());
            for part in parts {
                let raw = part
                    .as_bytes()
                    .ok_or_else(|| "种子文件 path 片段类型非法".to_string())?;
                let piece = decode_utf8_name(raw, "文件路径")?;
                let cleaned = piece.trim();
                if cleaned.is_empty()
                    || cleaned == "."
                    || cleaned == ".."
                    || cleaned.contains('/')
                    || cleaned.contains('\\')
                    || cleaned.contains('\0')
                {
                    return Err("种子文件包含非法路径片段".into());
                }
                rel_parts.push(cleaned.to_string());
            }
            let rel = rel_parts.join("/");
            total = total
                .checked_add(length)
                .ok_or_else(|| "种子文件总大小溢出".to_string())?;
            files.push(TorrentFile {
                path: format!("{safe_root}/{rel}"),
                size: length,
            });
        }
        total_size = total;
    } else {
        return Err("种子文件缺少 length 或 files 字段".into());
    }

    // 校验 piece 数与总大小匹配（空文件允许 pieces 为空）
    let expected_pieces = if total_size == 0 {
        0
    } else {
        (total_size + piece_length as u64 - 1) / piece_length as u64
    };
    if (pieces.len() / 20) as u64 != expected_pieces {
        return Err(format!(
            "种子文件 pieces 数量与文件大小不匹配（期望 {expected_pieces} 块）"
        ));
    }

    let digest = Sha1::digest(raw);
    let mut info_hash = String::with_capacity(40);
    for byte in digest {
        info_hash.push_str(&format!("{byte:02X}"));
    }

    Ok(TorrentInfo {
        info_hash,
        name: safe_root,
        total_size,
        files,
        piece_length: piece_length as u64,
    })
}

fn decode_utf8_name(bytes: &[u8], label: &str) -> Result<String, String> {
    let text = String::from_utf8(bytes.to_vec()).map_err(|_| format!("{label}不是合法 UTF-8"))?;
    if text.is_empty() || text.chars().any(|c| c == '\0' || c == '\n' || c == '\r') {
        return Err(format!("{label}包含非法字符"));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bencode(v: &TestValue) -> Vec<u8> {
        match v {
            TestValue::Int(i) => format!("i{i}e").into_bytes(),
            TestValue::Bytes(b) => {
                let mut out = format!("{}:", b.len()).into_bytes();
                out.extend_from_slice(b);
                out
            }
            TestValue::List(items) => {
                let mut out = b"l".to_vec();
                for item in items {
                    out.extend(bencode(item));
                }
                out.push(b'e');
                out
            }
            TestValue::Dict(items) => {
                let mut out = b"d".to_vec();
                for (k, v) in items {
                    out.extend(bencode(&TestValue::Bytes(k.as_bytes().to_vec())));
                    out.extend(bencode(v));
                }
                out.push(b'e');
                out
            }
        }
    }

    enum TestValue {
        Int(i64),
        Bytes(Vec<u8>),
        List(Vec<TestValue>),
        Dict(Vec<(String, TestValue)>),
    }

    fn sha1_hex(data: &[u8]) -> String {
        let digest = Sha1::digest(data);
        digest.iter().map(|b| format!("{b:02X}")).collect()
    }

    #[test]
    fn parses_single_file_torrent() {
        let data = b"hello torrent payload";
        let piece_len = 16i64;
        let pieces: Vec<u8> = data
            .chunks(piece_len as usize)
            .flat_map(|chunk| Sha1::digest(chunk).to_vec())
            .collect();
        let info = TestValue::Dict(vec![
            ("length".into(), TestValue::Int(data.len() as i64)),
            ("name".into(), TestValue::Bytes(b"demo.bin".to_vec())),
            ("piece length".into(), TestValue::Int(piece_len)),
            ("pieces".into(), TestValue::Bytes(pieces)),
        ]);
        let info_bytes = bencode(&info);
        let torrent = TestValue::Dict(vec![
            ("announce".into(), TestValue::Bytes(b"http://tracker/announce".to_vec())),
            ("info".into(), info),
        ]);
        let parsed = parse(&bencode(&torrent)).unwrap();
        assert_eq!(parsed.info_hash, sha1_hex(&info_bytes));
        assert_eq!(parsed.name, "demo.bin");
        assert_eq!(parsed.total_size, data.len() as u64);
        assert_eq!(parsed.files, vec![TorrentFile { path: "demo.bin".into(), size: data.len() as u64 }]);
        assert_eq!(parsed.piece_length, 16);
    }

    #[test]
    fn parses_multi_file_and_hashes_raw_info_bytes() {
        // 故意让 info 字典键顺序不是字典序（bencode 规范要求排序，但 info_hash 定义为原始 info 字节的 SHA1）
        let content_a = b"aaaa";
        let content_b = b"bbbbbbbb";
        let concat = [content_a.as_slice(), content_b.as_slice()].concat();
        let piece_len = 32i64;
        let pieces = Sha1::digest(&concat).to_vec();
        let info = TestValue::Dict(vec![
            ("name".into(), TestValue::Bytes(b"pack".to_vec())),
            ("piece length".into(), TestValue::Int(piece_len)),
            ("pieces".into(), TestValue::Bytes(pieces)),
            (
                "files".into(),
                TestValue::List(vec![
                    TestValue::Dict(vec![
                        ("length".into(), TestValue::Int(content_a.len() as i64)),
                        (
                            "path".into(),
                            TestValue::List(vec![TestValue::Bytes(b"a.txt".to_vec())]),
                        ),
                    ]),
                    TestValue::Dict(vec![
                        ("length".into(), TestValue::Int(content_b.len() as i64)),
                        (
                            "path".into(),
                            TestValue::List(vec![
                                TestValue::Bytes(b"sub".to_vec()),
                                TestValue::Bytes(b"b.txt".to_vec()),
                            ]),
                        ),
                    ]),
                ]),
            ),
        ]);
        let info_bytes = bencode(&info);
        let torrent = TestValue::Dict(vec![
            ("info".into(), info),
            ("announce".into(), TestValue::Bytes(b"http://tracker/announce".to_vec())),
        ]);
        let parsed = parse(&bencode(&torrent)).unwrap();
        assert_eq!(parsed.info_hash, sha1_hex(&info_bytes));
        assert_eq!(parsed.name, "pack");
        assert_eq!(parsed.total_size, 12);
        assert_eq!(
            parsed.files,
            vec![
                TorrentFile { path: "pack/a.txt".into(), size: 4 },
                TorrentFile { path: "pack/sub/b.txt".into(), size: 8 },
            ]
        );
    }

    #[test]
    fn rejects_invalid_torrents() {
        assert!(parse(b"not bencode").is_err());
        assert!(parse(b"d4:infoe").is_err());
        // 缺少 pieces
        let no_pieces = TestValue::Dict(vec![
            ("info".into(), TestValue::Dict(vec![
                ("name".into(), TestValue::Bytes(b"x".to_vec())),
                ("piece length".into(), TestValue::Int(16384)),
                ("length".into(), TestValue::Int(1)),
            ])),
        ]);
        assert!(parse(&bencode(&no_pieces)).is_err());
        // 路径穿越
        let traversal = TestValue::Dict(vec![
            ("info".into(), TestValue::Dict(vec![
                ("name".into(), TestValue::Bytes(b"x".to_vec())),
                ("piece length".into(), TestValue::Int(16384)),
                ("pieces".into(), TestValue::Bytes(vec![0u8; 20])),
                ("files".into(), TestValue::List(vec![TestValue::Dict(vec![
                    ("length".into(), TestValue::Int(1)),
                    ("path".into(), TestValue::List(vec![TestValue::Bytes(b"..".to_vec())])),
                ])])),
            ])),
        ]);
        assert!(parse(&bencode(&traversal)).is_err());
    }

    #[test]
    fn base64_roundtrip_and_rejects_bad_input() {
        let raw = b"d4:infode";
        let encoded = base64::engine::general_purpose::STANDARD.encode(raw);
        assert_eq!(decode_base64(&encoded).unwrap(), raw);
        assert!(decode_base64("!!!").is_err());
        assert!(parse_base64("").is_err());
    }
}
