//! 回源分片的 AES-128-CBC 解密（HLS 标准加密）。
//!
//! 本地临时分片由内核下载时已经解密，只有「本地还没有、临时回源」的分片
//! 需要在这里解密，保证播放列表里始终是不带 KEY 的明文分片。

use aes::Aes128;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use cbc::cipher::block_padding::{NoPadding, Pkcs7};
use cbc::cipher::{BlockDecryptMut, KeyIvInit};
use cbc::Decryptor;

fn decode_b64(s: &str) -> Result<Vec<u8>, String> {
    let trimmed = s.trim();
    STANDARD
        .decode(trimmed)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(trimmed))
        .map_err(|e| format!("base64 解码失败: {e}"))
}

fn decode_16(s: &str, label: &str) -> Result<[u8; 16], String> {
    let bytes = decode_b64(s)?;
    if bytes.len() != 16 {
        return Err(format!("{label} 长度应为 16 字节，实际 {} 字节", bytes.len()));
    }
    let mut out = [0u8; 16];
    out.copy_from_slice(&bytes);
    Ok(out)
}

/// 用 meta 里的 Key/IV 解密一个 AES-128-CBC 分片。
///
/// IV 缺失时按 HLS 规范退回「媒体序列号 = 分片 Index 的 128 位大端表示」。
pub fn decrypt_aes128_cbc(
    data: &[u8],
    key_b64: &str,
    iv_b64: Option<&str>,
    seq: i64,
) -> Result<Vec<u8>, String> {
    if data.is_empty() {
        return Ok(Vec::new());
    }
    if data.len() % 16 != 0 {
        return Err(format!("密文长度 {} 不是 16 的倍数", data.len()));
    }
    let key = decode_16(key_b64, "AES-128 密钥")?;
    let iv = match iv_b64 {
        Some(v) => decode_16(v, "AES-128 IV")?,
        None => (seq.max(0) as u128).to_be_bytes(),
    };

    let dec = Decryptor::<Aes128>::new_from_slices(&key, &iv)
        .map_err(|e| format!("初始化解密器失败: {e}"))?;
    match dec.decrypt_padded_vec_mut::<Pkcs7>(data) {
        Ok(out) => Ok(out),
        Err(_) => {
            // 少数站点不按 PKCS7 填充，退回不去填充再试一次
            let dec = Decryptor::<Aes128>::new_from_slices(&key, &iv)
                .map_err(|e| format!("初始化解密器失败: {e}"))?;
            dec.decrypt_padded_vec_mut::<NoPadding>(data)
                .map_err(|e| format!("解密失败: {e}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cbc::cipher::block_padding::Pkcs7;
    use cbc::cipher::BlockEncryptMut;
    use cbc::Encryptor;

    fn encrypt(plain: &[u8], key: &[u8; 16], iv: &[u8; 16]) -> Vec<u8> {
        let enc = Encryptor::<Aes128>::new_from_slices(key, iv).unwrap();
        enc.encrypt_padded_vec_mut::<Pkcs7>(plain)
    }

    #[test]
    fn decrypts_pkcs7_roundtrip() {
        let key = [7u8; 16];
        let iv = [9u8; 16];
        let plain = b"hello hls segment payload";
        let cipher = encrypt(plain, &key, &iv);
        let got = decrypt_aes128_cbc(
            &cipher,
            &STANDARD.encode(key),
            Some(&STANDARD.encode(iv)),
            0,
        )
        .unwrap();
        assert_eq!(got, plain);
    }

    #[test]
    fn uses_sequence_iv_when_iv_missing() {
        let key = [3u8; 16];
        let seq = 5u64;
        let iv = (seq as u128).to_be_bytes();
        let plain = b"0123456789abcdef";
        let cipher = encrypt(plain, &key, &iv);
        let got = decrypt_aes128_cbc(&cipher, &STANDARD.encode(key), None, seq as i64).unwrap();
        assert_eq!(got, plain);
    }

    #[test]
    fn rejects_bad_key_or_length() {
        assert!(decrypt_aes128_cbc(&[0u8; 16], "AAAA", None, 0).is_err());
        assert!(decrypt_aes128_cbc(&[0u8; 15], &STANDARD.encode([0u8; 16]), None, 0).is_err());
    }
}
