//! 凭据加密。
//!
//! 密码和刷新令牌用一把 32 字节的主密钥加密后存进数据库。
//! 主密钥本身放在系统钥匙串里；没有钥匙串的环境可以退回到本地密钥文件。

use std::path::PathBuf;

use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, Generate, Key, KeyInit, Payload},
};
use hmac::{Hmac, Mac};
use sha2::Sha256;

use crate::error::{Error, Result};

const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 24;

/// 主密钥的存放位置。
pub trait KeyStore: Send + Sync {
    /// 读取主密钥；还没有生成过时返回 `None`。
    fn load(&self) -> Result<Option<Vec<u8>>>;
    fn save(&self, key: &[u8]) -> Result<()>;
}

/// 系统钥匙串：macOS 钥匙串、Windows 凭据管理器、Linux Secret Service。
pub struct KeychainKeyStore {
    service: String,
    user: String,
}

impl KeychainKeyStore {
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
            user: "master-key".into(),
        }
    }

    fn entry(&self) -> Result<keyring::Entry> {
        keyring::Entry::new(&self.service, &self.user).map_err(|e| Error::Keyring(e.to_string()))
    }
}

impl KeyStore for KeychainKeyStore {
    fn load(&self) -> Result<Option<Vec<u8>>> {
        match self.entry()?.get_secret() {
            Ok(key) => Ok(Some(key)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(Error::Keyring(e.to_string())),
        }
    }

    fn save(&self, key: &[u8]) -> Result<()> {
        self.entry()?
            .set_secret(key)
            .map_err(|e| Error::Keyring(e.to_string()))
    }
}

/// 本地密钥文件。安全性弱于钥匙串：任何能读到这个文件的程序都能解密凭据。
/// 用于开发构建，以及没有密钥服务的 Linux 环境。
pub struct FileKeyStore {
    path: PathBuf,
}

impl FileKeyStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }
}

impl KeyStore for FileKeyStore {
    fn load(&self) -> Result<Option<Vec<u8>>> {
        match std::fs::read(&self.path) {
            Ok(key) => Ok(Some(key)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn save(&self, key: &[u8]) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        use std::io::Write;
        options.open(&self.path)?.write_all(key)?;
        Ok(())
    }
}

/// 小写十六进制。
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 把十六进制文本还原成字节，大小写都接受；不是合法的十六进制时返回 `None`。
pub(crate) fn unhex(text: &str) -> Option<Vec<u8>> {
    // 逐个字符检查：标准库的十六进制解析会接受前面带加号的写法
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

/// 加密后的一段数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sealed {
    pub nonce: Vec<u8>,
    pub ciphertext: Vec<u8>,
}

impl Sealed {
    /// 写成能放进文本列的样子："随机数.密文"两段十六进制。
    pub(crate) fn to_text(&self) -> String {
        format!("{}.{}", hex(&self.nonce), hex(&self.ciphertext))
    }

    pub(crate) fn from_text(text: &str) -> Option<Self> {
        let (nonce, ciphertext) = text.split_once('.')?;
        Some(Self { nonce: unhex(nonce)?, ciphertext: unhex(ciphertext)? })
    }
}

/// 持有主密钥的加解密器。
pub struct Cipher {
    cipher: XChaCha20Poly1305,
    /// 从主密钥派生的摘要子密钥，见 `digest`。主密钥本身不保留
    digest_key: [u8; KEY_LEN],
}

/// 派生摘要子密钥时用的标签。改了它，库里已有的摘要就全对不上了。
const DIGEST_LABEL: &[u8] = b"freemail:digest:1";

fn keyed(key: &[u8]) -> Hmac<Sha256> {
    Hmac::<Sha256>::new_from_slice(key).expect("HMAC 接受任意长度的密钥")
}

impl Cipher {
    /// 从密钥存储读取主密钥；还没有保存过（钥匙串里没有这一条、密钥文件不在）时返回 `None`。
    pub fn load(store: &dyn KeyStore) -> Result<Option<Self>> {
        store.load()?.map(|key| Self::from_key(&key)).transpose()
    }

    /// 生成一把新的主密钥并保存。正式启动只在确认库里没有加密数据时才调它（见 `Core::open`）：
    /// 库里已有数据时换一把新密钥，旧数据就再也解不开了。
    pub fn create(store: &dyn KeyStore) -> Result<Self> {
        let key = Key::<XChaCha20Poly1305>::generate().to_vec();
        store.save(&key)?;
        Self::from_key(&key)
    }

    /// 读不到就生成一把新的。只供测试用：不看库里有没有数据，正式启动走 `Core::open`。
    #[doc(hidden)]
    pub fn load_or_create(store: &dyn KeyStore) -> Result<Self> {
        match Self::load(store)? {
            Some(cipher) => Ok(cipher),
            None => Self::create(store),
        }
    }

    pub fn from_key(key: &[u8]) -> Result<Self> {
        if key.len() != KEY_LEN {
            return Err(Error::Keyring(format!(
                "主密钥长度应为 {KEY_LEN} 字节，实际为 {} 字节",
                key.len()
            )));
        }
        let cipher = XChaCha20Poly1305::new_from_slice(key).map_err(|_| Error::Crypto)?;
        let mut mac = keyed(key);
        mac.update(DIGEST_LABEL);
        let digest_key = mac.finalize().into_bytes().into();
        Ok(Self { cipher, digest_key })
    }

    /// 带密钥的摘要（HMAC-SHA256），小写十六进制。用来给要落库的明文算去重用的指纹：
    /// 拿到数据库、拿不到本机主密钥的人，没法用枚举把指纹反推回原文（比如验证码）。
    /// `context` 区分用途，各段之间以 `\0` 分隔。
    pub(crate) fn digest(&self, context: &[u8], parts: &[&[u8]]) -> String {
        let mut mac = keyed(&self.digest_key);
        mac.update(context);
        for part in parts {
            mac.update(&[0]);
            mac.update(part);
        }
        hex(&mac.finalize().into_bytes())
    }

    /// 加密。`context` 会参与校验但不被加密，用来把密文绑定到它所属的记录，
    /// 防止把一条记录的密文挪到另一条记录上。
    pub fn seal(&self, context: &[u8], plaintext: &[u8]) -> Result<Sealed> {
        let nonce = XNonce::generate();
        let ciphertext = self
            .cipher
            .encrypt(
                &nonce,
                Payload {
                    msg: plaintext,
                    aad: context,
                },
            )
            .map_err(|_| Error::Crypto)?;
        Ok(Sealed {
            nonce: nonce.to_vec(),
            ciphertext,
        })
    }

    pub fn open(&self, context: &[u8], sealed: &Sealed) -> Result<Vec<u8>> {
        if sealed.nonce.len() != NONCE_LEN {
            return Err(Error::Crypto);
        }
        let nonce = XNonce::try_from(sealed.nonce.as_slice()).map_err(|_| Error::Crypto)?;
        self.cipher
            .decrypt(
                &nonce,
                Payload {
                    msg: &sealed.ciphertext,
                    aad: context,
                },
            )
            .map_err(|_| Error::Crypto)
    }
}

/// 只存在于内存中的密钥存储，供测试使用。
#[derive(Default)]
pub struct MemoryKeyStore {
    key: std::sync::Mutex<Option<Vec<u8>>>,
}

impl KeyStore for MemoryKeyStore {
    fn load(&self) -> Result<Option<Vec<u8>>> {
        Ok(self.key.lock().unwrap().clone())
    }

    fn save(&self, key: &[u8]) -> Result<()> {
        *self.key.lock().unwrap() = Some(key.to_vec());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 加密后能原样解密() {
        let store = MemoryKeyStore::default();
        let cipher = Cipher::load_or_create(&store).unwrap();
        let sealed = cipher.seal(b"1|password", "p@ss 密码".as_bytes()).unwrap();
        assert_ne!(sealed.ciphertext, "p@ss 密码".as_bytes());
        let opened = cipher.open(b"1|password", &sealed).unwrap();
        assert_eq!(opened, "p@ss 密码".as_bytes());
    }

    #[test]
    fn 第二次启动沿用同一把主密钥() {
        let store = MemoryKeyStore::default();
        let sealed = Cipher::load_or_create(&store)
            .unwrap()
            .seal(b"ctx", b"secret")
            .unwrap();
        let again = Cipher::load_or_create(&store).unwrap();
        assert_eq!(again.open(b"ctx", &sealed).unwrap(), b"secret");
    }

    #[test]
    fn 读取不生成密钥而新建会保存() {
        let store = MemoryKeyStore::default();
        assert!(Cipher::load(&store).unwrap().is_none(), "没有保存过时读不到");
        assert_eq!(store.load().unwrap(), None, "读取不会顺手生成一把");
        let sealed = Cipher::create(&store).unwrap().seal(b"ctx", b"secret").unwrap();
        assert!(store.load().unwrap().is_some(), "新建的密钥已保存");
        let loaded = Cipher::load(&store).unwrap().expect("读得到刚保存的");
        assert_eq!(loaded.open(b"ctx", &sealed).unwrap(), b"secret");
        store.save(&[0u8; 16]).unwrap();
        assert!(matches!(Cipher::load(&store), Err(Error::Keyring(_))), "长度不对照旧报钥匙串类错误");
    }

    #[test]
    fn 摘要随主密钥和用途变且各段边界有区分() {
        let one = Cipher::from_key(&[1; KEY_LEN]).unwrap();
        let same = Cipher::from_key(&[1; KEY_LEN]).unwrap();
        let other = Cipher::from_key(&[2; KEY_LEN]).unwrap();
        let digest = one.digest(b"ctx", &[b"ab", b"c"]);
        assert_eq!(digest.len(), 64);
        assert_eq!(digest, same.digest(b"ctx", &[b"ab", b"c"]), "同一把主密钥算出来一样");
        assert_ne!(digest, other.digest(b"ctx", &[b"ab", b"c"]), "换了主密钥就不一样");
        assert_ne!(digest, one.digest(b"ctx2", &[b"ab", b"c"]));
        assert_ne!(digest, one.digest(b"ctx", &[b"a", b"bc"]));
    }

    #[test]
    fn 上下文不符或密文被改动时解密失败() {
        let cipher = Cipher::load_or_create(&MemoryKeyStore::default()).unwrap();
        let sealed = cipher.seal(b"1|password", b"secret").unwrap();

        assert!(matches!(
            cipher.open(b"2|password", &sealed),
            Err(Error::Crypto)
        ));

        let mut tampered = sealed.clone();
        tampered.ciphertext[0] ^= 1;
        assert!(matches!(
            cipher.open(b"1|password", &tampered),
            Err(Error::Crypto)
        ));
    }

    #[test]
    fn 换了主密钥就解不开() {
        let sealed = Cipher::load_or_create(&MemoryKeyStore::default())
            .unwrap()
            .seal(b"ctx", b"secret")
            .unwrap();
        let other = Cipher::load_or_create(&MemoryKeyStore::default()).unwrap();
        assert!(matches!(other.open(b"ctx", &sealed), Err(Error::Crypto)));
    }

    #[test]
    fn 每次加密使用不同的随机数() {
        let cipher = Cipher::load_or_create(&MemoryKeyStore::default()).unwrap();
        let a = cipher.seal(b"ctx", b"same").unwrap();
        let b = cipher.seal(b"ctx", b"same").unwrap();
        assert_ne!(a.nonce, b.nonce);
        assert_ne!(a.ciphertext, b.ciphertext);
    }

    #[test]
    fn 密钥文件可以写入再读出() {
        let dir = std::env::temp_dir().join(format!("freemail-key-test-{}", std::process::id()));
        let store = FileKeyStore::new(dir.join("nested").join("master.key"));
        assert_eq!(store.load().unwrap(), None);
        store.save(&[7u8; 32]).unwrap();
        assert_eq!(store.load().unwrap(), Some(vec![7u8; 32]));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn 十六进制只认十六进制字符() {
        assert_eq!(unhex(&hex(&[0, 15, 16, 255])).unwrap(), [0, 15, 16, 255]);
        assert_eq!(unhex("0F").unwrap(), [15], "大小写都认");
        assert_eq!(unhex("").unwrap(), Vec::<u8>::new());
        // 带符号的写法、奇数位、别的字符都不是
        for bad in ["+f", "-1", "abc", "zz", "0x", "é9", " 0f"] {
            assert_eq!(unhex(bad), None, "{bad}");
        }
    }

    #[test]
    fn 拒绝长度不对的主密钥() {
        assert!(matches!(
            Cipher::from_key(&[0u8; 16]),
            Err(Error::Keyring(_))
        ));
    }
}
