//! 网页账号的密码：Argon2id 哈希，用 argon2 库的默认参数（OWASP 推荐的 19MB、2 轮）。
//!
//! 一次哈希要用约 19MB 内存和几十毫秒 CPU：调用方要限制并发，并放到阻塞线程里执行。

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};

pub const MIN_LEN: usize = 8;
pub const MAX_LEN: usize = 128;

pub fn hash(password: &str) -> String {
    let hash: PasswordHash = Argon2::default().hash_password(password.as_bytes()).expect("默认参数下哈希不会失败");
    hash.to_string()
}

/// 哈希格式不对也当作密码错误。
pub fn verify(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|parsed| Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok())
}

/// 新密码的长度要求。
pub fn check(password: &str) -> Result<(), String> {
    let len = password.chars().count();
    if len < MIN_LEN {
        return Err(format!("密码至少要 {MIN_LEN} 位"));
    }
    if len > MAX_LEN {
        return Err(format!("密码最多 {MAX_LEN} 位"));
    }
    Ok(())
}

/// 随机生成的初始密码：16 位字母和数字，去掉了 0/O、1/l/I 这些容易看错的字符。
pub fn generate() -> String {
    const ALPHABET: &[u8] = b"abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    (0..16).map(|_| char::from(ALPHABET[rand::random_range(0..ALPHABET.len())])).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_and_verifies() {
        let hash = hash("correct horse");
        assert!(hash.starts_with("$argon2id$"), "{hash}");
        assert!(verify("correct horse", &hash));
        assert!(!verify("wrong horse", &hash));
        assert!(!verify("correct horse", "not a hash"));
        assert_ne!(super::hash("correct horse"), hash, "每次的盐不一样");
    }

    #[test]
    fn checks_length_and_generates_passwords() {
        assert!(check("1234567").is_err());
        assert!(check("12345678").is_ok());
        assert!(check(&"x".repeat(MAX_LEN + 1)).is_err());
        let password = generate();
        assert_eq!(password.len(), 16);
        assert!(check(&password).is_ok());
        assert_ne!(generate(), password);
    }
}
