//! 渠道 API key 的加密（AES-256-GCM）。
//!
//! 数据库里只存密文，密钥放在数据库外面：优先用环境变量 FERROUTE_SECRET_KEY，
//! 没有设置就用数据库旁边的 secret.key 文件（第一次启动时生成）。
//! 数据库文件单独泄露时 key 是安全的；密钥丢了，已经存的 key 就解不开了，要在管理页重新填。

use std::fmt;
use std::io::Write;
use std::path::Path;

use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};

use crate::error::{Result, StoreError};

/// 环境变量名。值是 64 位十六进制（32 字节）。
pub const SECRET_KEY_ENV: &str = "FERROUTE_SECRET_KEY";

/// 密文格式的版本号，写在密文开头，以后换算法时用来区分。
const VERSION: u8 = 1;
/// 附加认证数据：把密文绑定在"渠道 key"这个用途上。
const AAD: &[u8] = b"ferroute/channel-keys";
const TAG_LEN: usize = 16;

pub struct SecretKey(LessSafeKey);

/// 密钥是从哪里来的，启动时打印出来。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeySource {
    Env,
    File,
    /// 刚生成并写进了这个文件
    Generated,
}

impl SecretKey {
    pub fn from_bytes(bytes: &[u8; 32]) -> Self {
        Self(LessSafeKey::new(UnboundKey::new(&AES_256_GCM, bytes).expect("AES-256 的密钥正好 32 字节")))
    }

    pub fn from_hex(text: &str) -> Result<Self> {
        let mut bytes = [0u8; 32];
        hex::decode_to_slice(text.trim(), &mut bytes)
            .map_err(|_| StoreError::invalid("密钥必须是 64 位十六进制（可以用 openssl rand -hex 32 生成）"))?;
        Ok(Self::from_bytes(&bytes))
    }

    /// 随机生成一个新密钥，返回十六进制文本。
    pub fn generate_hex() -> String {
        hex::encode(rand::random::<[u8; 32]>())
    }

    /// 环境变量优先；没有就读 `file`；文件也没有就生成一个（权限 600）。
    pub fn load(env_value: Option<String>, file: &Path) -> Result<(Self, KeySource)> {
        if let Some(value) = env_value.filter(|v| !v.trim().is_empty()) {
            let key = Self::from_hex(&value)
                .map_err(|e| StoreError::invalid(format!("环境变量 {SECRET_KEY_ENV} 不对：{e}")))?;
            return Ok((key, KeySource::Env));
        }
        match std::fs::read_to_string(file) {
            Ok(text) => {
                let key = Self::from_hex(&text)
                    .map_err(|e| StoreError::invalid(format!("密钥文件 {} 不对：{e}", file.display())))?;
                Ok((key, KeySource::File))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let text = Self::generate_hex();
                write_private(file, &text)?;
                Ok((Self::from_hex(&text)?, KeySource::Generated))
            }
            Err(error) => Err(error.into()),
        }
    }

    /// 加密。每次用新的随机 nonce，同样的明文每次结果都不一样。
    pub fn seal(&self, plaintext: &[u8]) -> Vec<u8> {
        let nonce_bytes: [u8; NONCE_LEN] = rand::random();
        let mut buffer = plaintext.to_vec();
        self.0
            .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce_bytes), Aad::from(AAD), &mut buffer)
            .expect("内存里加密不会失败");
        let mut sealed = Vec::with_capacity(1 + NONCE_LEN + buffer.len());
        sealed.push(VERSION);
        sealed.extend_from_slice(&nonce_bytes);
        sealed.extend_from_slice(&buffer);
        sealed
    }

    /// 解密。密钥不对或者密文被改过都会失败。
    pub fn open(&self, sealed: &[u8]) -> Result<Vec<u8>> {
        let fail = || StoreError::Crypto("解密失败：密钥不对，或者数据被改过".to_owned());
        if sealed.len() < 1 + NONCE_LEN + TAG_LEN || sealed[0] != VERSION {
            return Err(fail());
        }
        let (nonce_bytes, ciphertext) = sealed[1..].split_at(NONCE_LEN);
        let nonce = Nonce::try_assume_unique_for_key(nonce_bytes).map_err(|_| fail())?;
        let mut buffer = ciphertext.to_vec();
        let plaintext = self.0.open_in_place(nonce, Aad::from(AAD), &mut buffer).map_err(|_| fail())?;
        Ok(plaintext.to_vec())
    }
}

impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretKey(<已隐藏>)")
    }
}

/// 新建一个只有当前用户能读写的文件。文件已经存在就报错，不会覆盖。
fn write_private(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(text.as_bytes())?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seals_and_opens() {
        let key = SecretKey::from_bytes(&[7; 32]);
        let a = key.seal(b"sk-secret");
        let b = key.seal(b"sk-secret");
        assert_ne!(a, b, "nonce 每次都不一样");
        assert_eq!(key.open(&a).unwrap(), b"sk-secret");

        let other = SecretKey::from_bytes(&[8; 32]);
        assert!(other.open(&a).is_err(), "密钥不对要解密失败");
        let mut tampered = a.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert!(key.open(&tampered).is_err(), "密文被改过要解密失败");
        assert!(key.open(b"short").is_err());
    }

    #[test]
    fn loads_from_env_then_file_then_generates() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("secret.key");

        let (generated, source) = SecretKey::load(None, &file).unwrap();
        assert_eq!(source, KeySource::Generated);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let sealed = generated.seal(b"x");

        let (from_file, source) = SecretKey::load(Some(" ".into()), &file).unwrap();
        assert_eq!(source, KeySource::File, "空的环境变量当作没设置");
        assert_eq!(from_file.open(&sealed).unwrap(), b"x", "第二次启动读到同一个密钥");

        let hex = SecretKey::generate_hex();
        let (_, source) = SecretKey::load(Some(hex), &file).unwrap();
        assert_eq!(source, KeySource::Env);
        assert!(SecretKey::load(Some("not-hex".into()), &file).is_err());
    }
}
