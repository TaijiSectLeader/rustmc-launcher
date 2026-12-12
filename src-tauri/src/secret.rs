//! 本机敏感信息加密：API Key 等不再以明文写入 `launcher.json`。
//!
//! 采用 AES-256-GCM，密钥由“应用固定串 + 操作系统 + 机器标识 + 当前用户”
//! 派生。配置被复制到另一台机器或另一个用户目录时无法解密，需要重新输入。
//! 这不是硬件级密钥库，但能避免配置文件、备份和同步盘里直接出现明文密钥。

use aes_gcm::aead::Aead;
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::Engine as _;
use rand::RngExt as _;
use sha2::{Digest, Sha256};
use std::fs;

const PREFIX: &str = "enc:v1:";

fn machine_key() -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"MC Weather Launcher / local secret / v1");
    hasher.update(std::env::consts::OS.as_bytes());
    hasher.update(std::env::consts::ARCH.as_bytes());

    // Linux / 部分 Unix 的稳定机器标识。不要用 hostname：更换网络后可能变化，
    // 会让已保存的 Key 突然无法解密。
    for path in ["/etc/machine-id", "/var/lib/dbus/machine-id"] {
        if let Ok(value) = fs::read_to_string(path) {
            hasher.update(path.as_bytes());
            hasher.update(value.trim().as_bytes());
        }
    }
    // Windows / macOS 及通用用户环境。换用户或换机器后密钥随之变化。
    for key in ["COMPUTERNAME", "USERNAME", "USER", "USERPROFILE", "HOME"] {
        if let Ok(value) = std::env::var(key) {
            hasher.update(key.as_bytes());
            hasher.update(value.as_bytes());
        }
    }
    hasher.finalize().into()
}

/// 加密一段文本，返回带版本前缀的字符串。
pub fn encrypt(plain: &str) -> Result<String, String> {
    let key = machine_key();
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| format!("初始化加密器失败：{e}"))?;
    let mut nonce_bytes = [0u8; 12];
    rand::rng().fill(&mut nonce_bytes);
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(&nonce_bytes), plain.as_bytes())
        .map_err(|e| format!("加密失败：{e}"))?;
    Ok(format!(
        "{PREFIX}{}:{}",
        hex::encode(nonce_bytes),
        base64::engine::general_purpose::STANDARD.encode(ciphertext)
    ))
}

/// 解密 `encrypt` 生成的内容。旧版明文或损坏数据会返回错误，由调用方决定回退。
pub fn decrypt(token: &str) -> Result<String, String> {
    let rest = token
        .strip_prefix(PREFIX)
        .ok_or_else(|| "不是本启动器加密的数据".to_string())?;
    let (nonce_hex, cipher_b64) = rest
        .split_once(':')
        .ok_or_else(|| "加密数据格式不完整".to_string())?;
    let nonce_bytes = hex::decode(nonce_hex).map_err(|e| format!("随机数解析失败：{e}"))?;
    if nonce_bytes.len() != 12 {
        return Err("加密随机数长度不正确".into());
    }
    let ciphertext = base64::engine::general_purpose::STANDARD
        .decode(cipher_b64)
        .map_err(|e| format!("密文解析失败：{e}"))?;
    let key = machine_key();
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| format!("初始化解密器失败：{e}"))?;
    let plain = cipher
        .decrypt(Nonce::from_slice(&nonce_bytes), ciphertext.as_ref())
        .map_err(|_| "解密失败：配置可能来自其他机器或其他用户".to_string())?;
    String::from_utf8(plain).map_err(|e| format!("解密结果不是文本：{e}"))
}

/// 判断字符串是否为本模块生成的密文。
pub fn is_encrypted(value: &str) -> bool {
    value.starts_with(PREFIX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_keeps_plaintext_secret() {
        let token = encrypt("sk-test-1234567890").unwrap();
        assert!(is_encrypted(&token));
        assert!(!token.contains("sk-test-1234567890"));
        assert_eq!(decrypt(&token).unwrap(), "sk-test-1234567890");
    }

    #[test]
    fn tampered_ciphertext_is_rejected() {
        let token = encrypt("secret").unwrap();
        let mut bad = token.clone();
        bad.push('A');
        assert!(decrypt(&bad).is_err());
    }

    #[test]
    fn plaintext_is_not_treated_as_ciphertext() {
        assert!(!is_encrypted("sk-plain"));
        assert!(decrypt("sk-plain").is_err());
    }
}
