//! 整库加密备份的文件格式：从备份密码派生密钥、加密文件头、把数据库快照分块加密。这里不碰数据库，
//! 快照、换钥和替换数据库在 `store/backup.rs`，把它们串起来的是 `service/backup.rs`。
//!
//! 文件布局（整数一律大端）：
//! - 前导 136 字节：魔数 `FMBACKUP`、格式版本、派生算法和参数、盐、密码校验值、加密算法、分块大小、
//!   正文随机数前缀、头随机数、头密文长度，最后是前 104 字节的 SHA-256（只用来发现意外损坏）。
//!   明文部分只有算法参数、盐和校验值，账号数、创建时间这些都在加密的头里。
//! - 头密文：概要（JSON）用文件密钥加密，关联数据是整个前导。
//! - 正文：数据库快照按块加密（STREAM 构造）。块号和末块标志写进随机数，关联数据是前导加头密文的
//!   SHA-256，所以截断、调换、拿别的文件头拼接都会被认出来。
//!
//! 密钥层级：根密钥 = Argon2id(密码, 盐, 参数)；文件密钥、列密钥、密码校验值都由根密钥加不同标签
//! 算 HMAC-SHA256 得到。列密钥只用来给快照里的加密列换钥，本机主密钥不进备份文件。

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicBool, Ordering};

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::secrets::Cipher;

/// 备份文件的扩展名（不带点）。
pub const FILE_EXTENSION: &str = "freemail-backup";
/// 备份密码最少这么多个字符（按字符计，一个汉字算一个）。
pub const PASSWORD_MIN_CHARS: usize = 10;
/// 备份密码最多这么多字节，挡住粘进来的超长文本。
const PASSWORD_MAX_BYTES: usize = 1024;

const MAGIC: &[u8; 8] = b"FMBACKUP";
/// 当前的文件格式版本。
pub const FORMAT_VERSION: u16 = 1;
/// 派生算法编号：1 是 Argon2id（版本 0x13）。
const KDF_ARGON2ID: u8 = 1;
/// 加密算法编号：1 是 XChaCha20-Poly1305。
const AEAD_XCHACHA20POLY1305: u8 = 1;

const PREAMBLE_LEN: usize = 136;
/// 前导里参与 SHA-256 校验的部分：第 0 到 103 字节。
const CHECKED_LEN: usize = 104;
/// 头密文最长这么多字节。
const HEADER_MAX: usize = 64 * 1024;
const SALT_LEN: usize = 16;
const CHECK_LEN: usize = 16;
const PREFIX_LEN: usize = 19;
const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;
const KEY_LEN: usize = 32;
/// 分块大小的 2 为底对数：默认 20（1 MiB），读取时只接受 16 到 24。
const CHUNK_LOG2_DEFAULT: u8 = 20;
const CHUNK_LOG2: RangeInclusive<u8> = 16..=24;

/// 读取时派生参数的上限：超出就当作文件损坏，防止恶意文件把内存和时间耗尽。
const KDF_MEMORY_MAX_KIB: u32 = 1024 * 1024;
const KDF_ITERATIONS_MAX: u32 = 16;
const KDF_LANES_MAX: u32 = 16;

const FILE_LABEL: &[u8] = b"freemail:backup:file:1";
const COLUMNS_LABEL: &[u8] = b"freemail:backup:columns:1";
const CHECK_LABEL: &[u8] = b"freemail:backup:check:1";

/// 外壳用它把密码包起来，用完即清零。
pub use zeroize::Zeroizing;

/// 保存对话框里默认的文件名，带本机今天的日期：`FreeMail-备份-2026-12-11.freemail-backup`。
pub fn default_file_name() -> String {
    file_name_on(chrono::Local::now().date_naive())
}

fn file_name_on(date: chrono::NaiveDate) -> String {
    format!("FreeMail-备份-{}.{FILE_EXTENSION}", date.format("%Y-%m-%d"))
}

/// 检查备份密码：至少 10 个字符、不能全是空白、不超过 1024 字节。
/// 不做 Unicode 规范化，也不去掉首尾空格：密码按输入的原样字节参与派生。
pub fn check_password(password: &str) -> Result<()> {
    if password.len() > PASSWORD_MAX_BYTES {
        return Err(Error::Invalid(format!("备份密码太长，最多 {PASSWORD_MAX_BYTES} 字节")));
    }
    if password.chars().count() < PASSWORD_MIN_CHARS {
        return Err(Error::Invalid(format!("备份密码至少 {PASSWORD_MIN_CHARS} 个字符")));
    }
    if password.trim().is_empty() {
        return Err(Error::Invalid("备份密码不能全是空白".into()));
    }
    Ok(())
}

/// Argon2id 的参数，写在每份备份的前导里。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KdfParams {
    pub memory_kib: u32,
    pub iterations: u32,
    pub lanes: u32,
}

impl KdfParams {
    /// 生成备份时用的参数：64 MiB、3 轮、并行度 4。
    pub const DEFAULT: Self = Self { memory_kib: 64 * 1024, iterations: 3, lanes: 4 };
    /// 测试用的最小参数，派生一次不到一毫秒。
    #[cfg(test)]
    pub(crate) const FAST: Self = Self { memory_kib: 8, iterations: 1, lanes: 1 };

    /// 读取别人给的文件时的上限检查。
    fn check(&self) -> Result<()> {
        let ok = (1..=KDF_LANES_MAX).contains(&self.lanes)
            && (1..=KDF_ITERATIONS_MAX).contains(&self.iterations)
            && self.memory_kib <= KDF_MEMORY_MAX_KIB
            && self.memory_kib >= 8 * self.lanes;
        if ok { Ok(()) } else { Err(Error::BackupCorrupt) }
    }
}

impl Default for KdfParams {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// 备份的概要，加密后放在文件头里。计数字段缺省为 0，方便以后加字段。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupSummary {
    pub format: u16,
    /// 生成这份备份的程序版本
    pub app_version: String,
    /// 快照的数据库结构版本（升级脚本个数）
    pub db_version: u32,
    /// 生成时间（Unix 毫秒）
    pub created_at: i64,
    /// 是否包含已缓存的邮件
    pub includes_mail: bool,
    #[serde(default)]
    pub accounts: u64,
    #[serde(default)]
    pub groups: u64,
    #[serde(default)]
    pub servers: u64,
    #[serde(default)]
    pub proxies: u64,
    #[serde(default)]
    pub aliases: u64,
    #[serde(default)]
    pub forward_rules: u64,
    #[serde(default)]
    pub mails: u64,
    /// 正文（数据库快照）的字节数
    pub payload_len: u64,
}

/// 生成备份前给界面看的估算。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupEstimate {
    pub accounts: u32,
    pub mails: u64,
    /// 整个数据库实际占用的字节数（不算空闲页）
    pub total_bytes: u64,
    /// 其中邮件缓存（邮件、收件地址索引、待写回、文件夹状态、投递记录）占的字节数
    pub mail_bytes: u64,
    /// 上次生成备份的时间；恢复过的库里是所恢复那份备份的生成时间
    pub last_backup_at: Option<i64>,
}

/// 进度的阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BackupPhase {
    /// 拍数据库快照
    Snapshot,
    /// 换钥：把加密内容换成另一把密钥
    Prepare,
    /// 压实快照
    Compact,
    /// 加密写入备份文件
    Write,
    /// 校验备份文件（不落盘）
    Verify,
    /// 恢复前等正在进行的这一轮收取结束。外壳发出，没有进度可报（总数为 0）
    Drain,
    /// 解密备份文件
    Decrypt,
    /// 升级旧版本的数据库结构
    Upgrade,
    /// 完整性检查
    Check,
    /// 替换当前数据库
    Replace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupProgress {
    pub phase: BackupPhase,
    pub done: u64,
    pub total: u64,
}

/// 长任务的取消开关和进度回调。
pub struct BackupControl<'a> {
    pub cancel: &'a AtomicBool,
    pub progress: &'a mut dyn FnMut(BackupProgress),
}

impl BackupControl<'_> {
    /// 已经取消时返回 `Cancelled`。
    pub fn check(&self) -> Result<()> {
        if self.cancel.load(Ordering::Relaxed) { Err(Error::Cancelled) } else { Ok(()) }
    }

    pub fn report(&mut self, phase: BackupPhase, done: u64, total: u64) {
        (self.progress)(BackupProgress { phase, done, total });
    }
}

/// 一份备份用到的几把密钥。故意不实现 `Debug`。
pub(crate) struct BackupKeys {
    file: Zeroizing<[u8; KEY_LEN]>,
    check: [u8; CHECK_LEN],
    /// 快照里加密列用的密钥，替代本机主密钥
    pub(crate) columns: Cipher,
    salt: [u8; SALT_LEN],
    kdf: KdfParams,
}

fn keyed(key: &[u8]) -> Hmac<Sha256> {
    Hmac::<Sha256>::new_from_slice(key).expect("HMAC 接受任意长度的密钥")
}

fn label_key(root: &[u8; KEY_LEN], label: &[u8]) -> Zeroizing<[u8; KEY_LEN]> {
    let mut mac = keyed(root);
    mac.update(label);
    Zeroizing::new(mac.finalize().into_bytes().into())
}

fn random(buffer: &mut [u8]) -> Result<()> {
    getrandom::fill(buffer).map_err(|_| Error::Invalid("系统无法提供随机数".into()))
}

/// 根密钥：Argon2id(密码的原样字节, 盐, 参数)。报错不带任何参数值。
fn derive_root(password: &str, salt: &[u8], kdf: KdfParams) -> Result<Zeroizing<[u8; KEY_LEN]>> {
    let failed = || Error::Invalid("备份密钥派生失败".into());
    let params = Params::new(kdf.memory_kib, kdf.iterations, kdf.lanes, Some(KEY_LEN)).map_err(|_| failed())?;
    let mut root = Zeroizing::new([0u8; KEY_LEN]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, &mut root[..])
        .map_err(|_| failed())?;
    Ok(root)
}

impl BackupKeys {
    /// 生成新备份用：新盐，按给定参数派生。
    pub(crate) fn generate(password: &str, kdf: KdfParams) -> Result<Self> {
        let mut salt = [0u8; SALT_LEN];
        random(&mut salt)?;
        let root = derive_root(password, &salt, kdf)?;
        Self::from_root(&root, salt, kdf)
    }

    /// 打开备份用：按文件里的盐和参数派生，并用常数时间比对密码校验值。
    fn unlock(password: &str, salt: [u8; SALT_LEN], kdf: KdfParams, check: &[u8; CHECK_LEN]) -> Result<Self> {
        let root = derive_root(password, &salt, kdf)?;
        let mut mac = keyed(&root[..]);
        mac.update(CHECK_LABEL);
        mac.verify_truncated_left(check).map_err(|_| Error::BackupPassword)?;
        Self::from_root(&root, salt, kdf)
    }

    fn from_root(root: &[u8; KEY_LEN], salt: [u8; SALT_LEN], kdf: KdfParams) -> Result<Self> {
        let file = label_key(root, FILE_LABEL);
        let columns = Cipher::from_key(&label_key(root, COLUMNS_LABEL)[..])?;
        let mut check = [0u8; CHECK_LEN];
        check.copy_from_slice(&label_key(root, CHECK_LABEL)[..CHECK_LEN]);
        Ok(Self { file, check, columns, salt, kdf })
    }

    fn aead(&self) -> Result<XChaCha20Poly1305> {
        XChaCha20Poly1305::new_from_slice(&self.file[..]).map_err(|_| Error::Crypto)
    }
}

/// 前导里的各项（不含魔数、版本号和末尾的校验和）。
struct Preamble {
    kdf: KdfParams,
    salt: [u8; SALT_LEN],
    check: [u8; CHECK_LEN],
    chunk_log2: u8,
    prefix: [u8; PREFIX_LEN],
    header_nonce: [u8; NONCE_LEN],
    header_len: u32,
}

impl Preamble {
    fn encode(&self) -> [u8; PREAMBLE_LEN] {
        let mut out = [0u8; PREAMBLE_LEN];
        out[0..8].copy_from_slice(MAGIC);
        out[8..10].copy_from_slice(&FORMAT_VERSION.to_be_bytes());
        out[10] = KDF_ARGON2ID;
        out[11..15].copy_from_slice(&self.kdf.memory_kib.to_be_bytes());
        out[15..19].copy_from_slice(&self.kdf.iterations.to_be_bytes());
        out[19..23].copy_from_slice(&self.kdf.lanes.to_be_bytes());
        out[23..39].copy_from_slice(&self.salt);
        out[39..55].copy_from_slice(&self.check);
        out[55] = AEAD_XCHACHA20POLY1305;
        out[56] = self.chunk_log2;
        out[57..76].copy_from_slice(&self.prefix);
        out[76..100].copy_from_slice(&self.header_nonce);
        out[100..104].copy_from_slice(&self.header_len.to_be_bytes());
        let sum: [u8; 32] = Sha256::digest(&out[..CHECKED_LEN]).into();
        out[104..136].copy_from_slice(&sum);
        out
    }

    /// 魔数已经核对过。依次看格式版本、校验和、算法编号和各项范围；全部在跑密钥派生之前。
    fn decode(bytes: &[u8; PREAMBLE_LEN]) -> Result<Self> {
        let version = u16::from_be_bytes([bytes[8], bytes[9]]);
        if version > FORMAT_VERSION {
            return Err(Error::Invalid("这份备份的文件格式比当前程序新，请先升级 FreeMail".into()));
        }
        let sum: [u8; 32] = Sha256::digest(&bytes[..CHECKED_LEN]).into();
        if version == 0 || sum[..] != bytes[104..136] {
            return Err(Error::BackupCorrupt);
        }
        let u32_at = |at: usize| u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
        let kdf = KdfParams { memory_kib: u32_at(11), iterations: u32_at(15), lanes: u32_at(19) };
        let header_len = u32_at(100);
        let chunk_log2 = bytes[56];
        if bytes[10] != KDF_ARGON2ID
            || bytes[55] != AEAD_XCHACHA20POLY1305
            || !CHUNK_LOG2.contains(&chunk_log2)
            || !(TAG_LEN as u32..=HEADER_MAX as u32).contains(&header_len)
        {
            return Err(Error::BackupCorrupt);
        }
        kdf.check()?;
        let mut preamble = Self {
            kdf,
            salt: [0; SALT_LEN],
            check: [0; CHECK_LEN],
            chunk_log2,
            prefix: [0; PREFIX_LEN],
            header_nonce: [0; NONCE_LEN],
            header_len,
        };
        preamble.salt.copy_from_slice(&bytes[23..39]);
        preamble.check.copy_from_slice(&bytes[39..55]);
        preamble.prefix.copy_from_slice(&bytes[57..76]);
        preamble.header_nonce.copy_from_slice(&bytes[76..100]);
        Ok(preamble)
    }
}

/// 正文怎么分块：块数和每块的明文长度。正文为空时也有一个空的末块。
struct ChunkPlan {
    count: u32,
    chunk: usize,
    payload_len: u64,
}

impl ChunkPlan {
    fn new(payload_len: u64, chunk: usize) -> Option<Self> {
        let count = payload_len.div_ceil(chunk as u64).max(1);
        Some(Self { count: u32::try_from(count).ok()?, chunk, payload_len })
    }

    /// 第 `index` 块的明文长度。
    fn len(&self, index: u32) -> usize {
        if index + 1 < self.count {
            self.chunk
        } else {
            (self.payload_len - u64::from(self.count - 1) * self.chunk as u64) as usize
        }
    }

    /// 整个正文部分（含每块的认证标签）的字节数。
    fn sealed_len(&self) -> Option<u64> {
        self.payload_len.checked_add(u64::from(self.count).checked_mul(TAG_LEN as u64)?)
    }
}

/// 第 `index` 块的随机数：前缀 ‖ 块号 ‖ 末块标志。
fn chunk_nonce(prefix: &[u8; PREFIX_LEN], index: u32, last: bool) -> Result<XNonce> {
    let mut nonce = [0u8; NONCE_LEN];
    nonce[..PREFIX_LEN].copy_from_slice(prefix);
    nonce[PREFIX_LEN..PREFIX_LEN + 4].copy_from_slice(&index.to_be_bytes());
    nonce[NONCE_LEN - 1] = u8::from(last);
    XNonce::try_from(&nonce[..]).map_err(|_| Error::Crypto)
}

fn seal(aead: &XChaCha20Poly1305, nonce: &XNonce, aad: &[u8], plain: &[u8]) -> Result<Vec<u8>> {
    aead.encrypt(nonce, Payload { msg: plain, aad }).map_err(|_| Error::Crypto)
}

fn open(aead: &XChaCha20Poly1305, nonce: &XNonce, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>> {
    aead.decrypt(nonce, Payload { msg: sealed, aad }).map_err(|_| Error::BackupCorrupt)
}

fn body_aad(preamble: &[u8], header: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(preamble);
    hasher.update(header);
    hasher.finalize().into()
}

/// 尽量读满 `buffer`，返回实际读到的字节数（读到文件末尾时可能不满）。
fn read_up_to<R: Read + ?Sized>(reader: &mut R, buffer: &mut [u8]) -> Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match reader.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(filled)
}

/// 写一份备份：前导、头密文、分块加密的正文。返回写了多少字节。
/// `payload` 必须正好是 `summary.payload_len` 字节；每块之间看一次取消。
pub(crate) fn write_backup(
    out: &mut dyn Write,
    keys: &BackupKeys,
    summary: &BackupSummary,
    payload: &mut dyn Read,
    ctl: &mut BackupControl,
) -> Result<u64> {
    write_backup_chunked(out, keys, summary, payload, CHUNK_LOG2_DEFAULT, ctl)
}

fn write_backup_chunked(
    out: &mut dyn Write,
    keys: &BackupKeys,
    summary: &BackupSummary,
    payload: &mut dyn Read,
    chunk_log2: u8,
    ctl: &mut BackupControl,
) -> Result<u64> {
    let header = Zeroizing::new(serde_json::to_vec(summary).map_err(|_| Error::Invalid("备份概要无法写入".into()))?);
    let header_len = header.len() + TAG_LEN;
    if header_len > HEADER_MAX {
        return Err(Error::Invalid("备份概要太长".into()));
    }
    let chunk = 1usize << chunk_log2;
    let plan = ChunkPlan::new(summary.payload_len, chunk).ok_or_else(|| Error::Invalid("数据库太大，无法备份".into()))?;
    let mut prefix = [0u8; PREFIX_LEN];
    random(&mut prefix)?;
    let mut header_nonce = [0u8; NONCE_LEN];
    random(&mut header_nonce)?;
    let preamble = Preamble {
        kdf: keys.kdf,
        salt: keys.salt,
        check: keys.check,
        chunk_log2,
        prefix,
        header_nonce,
        header_len: header_len as u32,
    }
    .encode();
    let aead = keys.aead()?;
    let header_nonce = XNonce::try_from(&header_nonce[..]).map_err(|_| Error::Crypto)?;
    let header_sealed = seal(&aead, &header_nonce, &preamble, &header)?;
    let aad = body_aad(&preamble, &header_sealed);
    out.write_all(&preamble)?;
    out.write_all(&header_sealed)?;
    let mut written = (PREAMBLE_LEN + header_sealed.len()) as u64;

    let mut buffer = Zeroizing::new(vec![0u8; chunk]);
    let mut done = 0u64;
    ctl.report(BackupPhase::Write, 0, summary.payload_len);
    for index in 0..plan.count {
        ctl.check()?;
        let len = plan.len(index);
        payload.read_exact(&mut buffer[..len])?;
        let sealed = seal(&aead, &chunk_nonce(&prefix, index, index + 1 == plan.count)?, &aad, &buffer[..len])?;
        out.write_all(&sealed)?;
        written += sealed.len() as u64;
        done += len as u64;
        ctl.report(BackupPhase::Write, done, summary.payload_len);
    }
    // 正文必须正好这么长：多出来说明快照在写的过程中变了
    if read_up_to(payload, &mut [0u8; 1])? != 0 {
        return Err(Error::Invalid("数据库快照在写入备份时发生了变化，请重试".into()));
    }
    out.flush()?;
    Ok(written)
}

/// 打开并核对过文件头的备份。解正文要用的东西都在这里，密钥不对外暴露。
pub(crate) struct OpenedBackup {
    pub summary: BackupSummary,
    pub(crate) keys: BackupKeys,
    body_aad: [u8; 32],
    prefix: [u8; PREFIX_LEN],
    chunk: usize,
    body_offset: u64,
}

fn not_backup() -> Error {
    Error::Invalid("所选文件不是 FreeMail 备份".into())
}

/// 打开备份：核对魔数、版本、前导校验和与参数范围，派生密钥并核对密码，解开文件头，
/// 再核对文件总长和数据库版本。读正文另由 `read_payload` 做。
pub(crate) fn open_backup<R: Read + Seek>(file: &mut R, password: &str) -> Result<OpenedBackup> {
    let total = file.seek(SeekFrom::End(0))?;
    file.seek(SeekFrom::Start(0))?;
    let mut preamble = [0u8; PREAMBLE_LEN];
    let got = read_up_to(file, &mut preamble)?;
    if got < MAGIC.len() || &preamble[..MAGIC.len()] != MAGIC {
        return Err(not_backup());
    }
    if got < PREAMBLE_LEN {
        return Err(Error::BackupCorrupt);
    }
    let parsed = Preamble::decode(&preamble)?;
    let keys = BackupKeys::unlock(password, parsed.salt, parsed.kdf, &parsed.check)?;

    let header_len = parsed.header_len as usize;
    let mut header_sealed = vec![0u8; header_len];
    if read_up_to(file, &mut header_sealed)? < header_len {
        return Err(Error::BackupCorrupt);
    }
    let header_nonce = XNonce::try_from(&parsed.header_nonce[..]).map_err(|_| Error::Crypto)?;
    let header = Zeroizing::new(open(&keys.aead()?, &header_nonce, &preamble, &header_sealed)?);
    let summary: BackupSummary = serde_json::from_slice(&header).map_err(|_| Error::BackupCorrupt)?;
    if summary.format != FORMAT_VERSION {
        return Err(Error::BackupCorrupt);
    }

    let chunk = 1usize << parsed.chunk_log2;
    let body_offset = (PREAMBLE_LEN + header_len) as u64;
    let expected = ChunkPlan::new(summary.payload_len, chunk)
        .and_then(|plan| plan.sealed_len())
        .and_then(|body| body.checked_add(body_offset));
    if expected != Some(total) {
        return Err(Error::BackupCorrupt);
    }
    let supported = crate::store::schema_version();
    if summary.db_version as usize > supported {
        return Err(Error::Invalid(format!(
            "这份备份来自更新版本的 FreeMail（数据库第 {} 版），当前程序只支持到第 {supported} 版，请先升级程序再恢复",
            summary.db_version
        )));
    }
    Ok(OpenedBackup {
        summary,
        body_aad: body_aad(&preamble, &header_sealed),
        keys,
        prefix: parsed.prefix,
        chunk,
        body_offset,
    })
}

/// 逐块解开正文写进 `sink`：校验时传 `io::sink()`，恢复时传暂存文件。
/// 任何一块认证不过（被改动、调换、块号或末块标志不对）、文件被截断或多出字节，都报文件损坏。
pub(crate) fn read_payload<R: Read + Seek>(
    file: &mut R,
    opened: &OpenedBackup,
    sink: &mut dyn Write,
    phase: BackupPhase,
    ctl: &mut BackupControl,
) -> Result<()> {
    let plan = ChunkPlan::new(opened.summary.payload_len, opened.chunk).ok_or(Error::BackupCorrupt)?;
    let aead = opened.keys.aead()?;
    file.seek(SeekFrom::Start(opened.body_offset))?;
    let mut buffer = Zeroizing::new(vec![0u8; opened.chunk + TAG_LEN]);
    let total = opened.summary.payload_len;
    let mut done = 0u64;
    ctl.report(phase, 0, total);
    for index in 0..plan.count {
        ctl.check()?;
        let len = plan.len(index) + TAG_LEN;
        if read_up_to(file, &mut buffer[..len])? < len {
            return Err(Error::BackupCorrupt);
        }
        let nonce = chunk_nonce(&opened.prefix, index, index + 1 == plan.count)?;
        let plain = Zeroizing::new(open(&aead, &nonce, &opened.body_aad, &buffer[..len])?);
        sink.write_all(&plain)?;
        done += plain.len() as u64;
        ctl.report(phase, done, total);
    }
    if read_up_to(file, &mut [0u8; 1])? != 0 {
        return Err(Error::BackupCorrupt);
    }
    sink.flush()?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Cursor;

    pub(crate) const PASSWORD: &str = "correct horse battery 9";

    /// 不取消、不看进度的控制器。
    pub(crate) fn quiet<R>(run: impl FnOnce(&mut BackupControl) -> R) -> R {
        let cancel = AtomicBool::new(false);
        let mut ignore = |_: BackupProgress| {};
        run(&mut BackupControl { cancel: &cancel, progress: &mut ignore })
    }

    pub(crate) fn summary(payload_len: u64) -> BackupSummary {
        BackupSummary {
            format: FORMAT_VERSION,
            app_version: "0.0.0-test".into(),
            db_version: crate::store::schema_version() as u32,
            created_at: 1_765_400_000_000,
            includes_mail: true,
            accounts: 3,
            groups: 1,
            servers: 2,
            proxies: 0,
            aliases: 4,
            forward_rules: 1,
            mails: 9,
            payload_len,
        }
    }

    /// 用快速参数写一份备份，分块按 64 KiB。
    fn make(payload: &[u8], meta: &BackupSummary) -> Vec<u8> {
        let keys = BackupKeys::generate(PASSWORD, KdfParams::FAST).unwrap();
        let mut out = Vec::new();
        quiet(|ctl| write_backup_chunked(&mut out, &keys, meta, &mut Cursor::new(payload), 16, ctl)).unwrap();
        out
    }

    /// 打开并读出全部正文。
    fn read_all(file: &[u8], password: &str) -> Result<(BackupSummary, Vec<u8>)> {
        let mut cursor = Cursor::new(file.to_vec());
        let opened = open_backup(&mut cursor, password)?;
        let mut body = Vec::new();
        quiet(|ctl| read_payload(&mut cursor, &opened, &mut body, BackupPhase::Verify, ctl))?;
        Ok((opened.summary, body))
    }

    fn pattern(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 31 % 251) as u8).collect()
    }

    /// 改了前导的某些字节后把校验和重新算对，模拟有意的改动。
    fn reseal_preamble(file: &mut [u8]) {
        let sum: [u8; 32] = Sha256::digest(&file[..CHECKED_LEN]).into();
        file[104..136].copy_from_slice(&sum);
    }

    fn header_len(file: &[u8]) -> usize {
        u32::from_be_bytes(file[100..104].try_into().unwrap()) as usize
    }

    #[test]
    fn 文件格式往返后概要和正文逐字节一致() {
        let chunk = 1 << 16;
        for len in [0, chunk, 3 * chunk + 1234] {
            let payload = pattern(len);
            let meta = summary(len as u64);
            let file = make(&payload, &meta);
            let blocks = (len as u64).div_ceil(chunk as u64).max(1) as usize;
            assert_eq!(file.len(), PREAMBLE_LEN + header_len(&file) + len + blocks * TAG_LEN, "长度 {len}");
            let (read, body) = read_all(&file, PASSWORD).unwrap();
            assert_eq!(read, meta);
            assert_eq!(body, payload, "长度 {len}");
        }
    }

    #[test]
    fn 密码错误报密码不正确() {
        let file = make(b"payload", &summary(7));
        assert!(matches!(read_all(&file, "correct horse battery 8"), Err(Error::BackupPassword)));
        assert!(matches!(read_all(&file, ""), Err(Error::BackupPassword)));
    }

    #[test]
    fn 前导被改动报文件损坏且不跑密钥派生() {
        let file = make(b"payload", &summary(7));
        // 只改字节、不把校验和改对：在派生之前就被前导校验挡住。派生参数改成上限内最大值，
        // 要是真去派生会要 1 GiB 内存、十几轮，测试会明显变慢
        let mut huge = file.clone();
        huge[11..15].copy_from_slice(&KDF_MEMORY_MAX_KIB.to_be_bytes());
        huge[15..19].copy_from_slice(&KDF_ITERATIONS_MAX.to_be_bytes());
        let started = std::time::Instant::now();
        assert!(matches!(read_all(&huge, PASSWORD), Err(Error::BackupCorrupt)));
        assert!(started.elapsed() < std::time::Duration::from_millis(500), "不应跑密钥派生");
        for (at, what) in [(25, "盐"), (40, "校验值"), (10, "派生算法"), (55, "加密算法"), (60, "随机数前缀"), (101, "头长度")] {
            let mut bad = file.clone();
            bad[at] ^= 0x40;
            assert!(matches!(read_all(&bad, PASSWORD), Err(Error::BackupCorrupt)), "{what}");
        }
        // 把校验和一并改对：算法编号不认识照样在派生前拒绝；改了盐或校验值只能报成密码不正确（已知局限）
        let mut algorithm = file.clone();
        algorithm[10] = 2;
        reseal_preamble(&mut algorithm);
        assert!(matches!(read_all(&algorithm, PASSWORD), Err(Error::BackupCorrupt)));
        for at in [25, 40] {
            let mut salted = file.clone();
            salted[at] ^= 1;
            reseal_preamble(&mut salted);
            assert!(matches!(read_all(&salted, PASSWORD), Err(Error::BackupPassword)));
        }
        // 正文随机数前缀改了又改对校验和：前导是头密文的关联数据，头就解不开了
        let mut prefix = file.clone();
        prefix[60] ^= 1;
        reseal_preamble(&mut prefix);
        assert!(matches!(read_all(&prefix, PASSWORD), Err(Error::BackupCorrupt)));
    }

    #[test]
    fn 头密文被改动报文件损坏() {
        let file = make(b"payload", &summary(7));
        let mut bad = file.clone();
        bad[PREAMBLE_LEN + 3] ^= 1;
        assert!(matches!(read_all(&bad, PASSWORD), Err(Error::BackupCorrupt)));
        // 换成另一份备份的头：密钥不同，同样解不开
        let other = make(b"payload", &summary(7));
        let mut spliced = file[..PREAMBLE_LEN].to_vec();
        spliced.extend_from_slice(&other[PREAMBLE_LEN..]);
        assert!(matches!(read_all(&spliced, PASSWORD), Err(Error::BackupCorrupt)));
    }

    #[test]
    fn 正文被改动或两块对调报文件损坏() {
        let chunk = 1 << 16;
        let payload = pattern(3 * chunk);
        let file = make(&payload, &summary(payload.len() as u64));
        let body = PREAMBLE_LEN + header_len(&file);
        let sealed = chunk + TAG_LEN;

        let mut flipped = file.clone();
        flipped[body + sealed + 10] ^= 1;
        assert!(matches!(read_all(&flipped, PASSWORD), Err(Error::BackupCorrupt)));

        let mut swapped = file.clone();
        let (first, rest) = swapped[body..].split_at_mut(sealed);
        first.swap_with_slice(&mut rest[..sealed]);
        assert!(matches!(read_all(&swapped, PASSWORD), Err(Error::BackupCorrupt)));

        // 改动只在正文里时，文件头照样能打开：损坏是读正文时发现的
        assert!(open_backup(&mut Cursor::new(flipped), PASSWORD).is_ok());
    }

    #[test]
    fn 截断和末尾多出字节都报文件损坏() {
        let chunk = 1 << 16;
        let payload = pattern(2 * chunk + 100);
        let file = make(&payload, &summary(payload.len() as u64));
        let last = 100 + TAG_LEN;
        let cases: [(&str, Vec<u8>); 4] = [
            ("去掉末块", file[..file.len() - last].to_vec()),
            ("截掉半块", file[..file.len() - last - chunk / 2].to_vec()),
            ("追加一个字节", [file.as_slice(), &[0]].concat()),
            ("只剩前导", file[..PREAMBLE_LEN + 4].to_vec()),
        ];
        for (what, bad) in cases {
            assert!(matches!(read_all(&bad, PASSWORD), Err(Error::BackupCorrupt)), "{what}");
        }
        // 文件头里写的长度对得上，正文却在读的时候变短（比如读的过程中被截断）：读正文时同样报损坏
        let opened = open_backup(&mut Cursor::new(file.clone()), PASSWORD).unwrap();
        let mut short = Cursor::new(file[..file.len() - 1].to_vec());
        let read = quiet(|ctl| read_payload(&mut short, &opened, &mut io::sink(), BackupPhase::Verify, ctl));
        assert!(matches!(read, Err(Error::BackupCorrupt)));
    }

    #[test]
    fn 不是备份文件时说明不是备份() {
        for bad in [Vec::new(), b"FMBACK".to_vec(), b"SQLite format 3\0 and more bytes than eight".to_vec()] {
            match read_all(&bad, PASSWORD) {
                Err(Error::Invalid(message)) => assert!(message.contains("不是 FreeMail 备份"), "{message}"),
                other => panic!("{:?}", other.map(|_| ())),
            }
        }
        // 魔数对、长度不够前导：算损坏
        assert!(matches!(read_all(b"FMBACKUP\0\x01", PASSWORD), Err(Error::BackupCorrupt)));
    }

    #[test]
    fn 格式版本更新时提示升级程序() {
        let mut file = make(b"payload", &summary(7));
        file[8..10].copy_from_slice(&2u16.to_be_bytes());
        match read_all(&file, PASSWORD) {
            Err(Error::Invalid(message)) => assert!(message.contains("升级"), "{message}"),
            other => panic!("{:?}", other.map(|_| ())),
        }
        // 版本 0 不存在
        file[8..10].copy_from_slice(&0u16.to_be_bytes());
        reseal_preamble(&mut file);
        assert!(matches!(read_all(&file, PASSWORD), Err(Error::BackupCorrupt)));
    }

    #[test]
    fn 数据库版本更新时提示升级程序() {
        let mut meta = summary(7);
        meta.db_version = crate::store::schema_version() as u32 + 1;
        match read_all(&make(b"payload", &meta), PASSWORD) {
            Err(Error::Invalid(message)) => assert!(message.contains("请先升级程序再恢复"), "{message}"),
            other => panic!("{:?}", other.map(|_| ())),
        }
    }

    #[test]
    fn 派生参数超出上限时拒绝() {
        let ok = KdfParams::DEFAULT;
        assert!(ok.check().is_ok() && KdfParams::FAST.check().is_ok());
        for bad in [
            KdfParams { memory_kib: KDF_MEMORY_MAX_KIB + 1, ..ok },
            KdfParams { iterations: KDF_ITERATIONS_MAX + 1, ..ok },
            KdfParams { iterations: 0, ..ok },
            KdfParams { lanes: KDF_LANES_MAX + 1, ..ok },
            KdfParams { lanes: 0, ..ok },
            KdfParams { memory_kib: 31, lanes: 4, iterations: 1 },
        ] {
            assert!(matches!(bad.check(), Err(Error::BackupCorrupt)), "{bad:?}");
        }
        // 写进文件、校验和也改对：照样在派生之前拒绝
        let mut file = make(b"payload", &summary(7));
        file[11..15].copy_from_slice(&(KDF_MEMORY_MAX_KIB + 1).to_be_bytes());
        reseal_preamble(&mut file);
        assert!(matches!(read_all(&file, PASSWORD), Err(Error::BackupCorrupt)));
        // 分块大小越界
        let mut file = make(b"payload", &summary(7));
        file[56] = 25;
        reseal_preamble(&mut file);
        assert!(matches!(read_all(&file, PASSWORD), Err(Error::BackupCorrupt)));
    }

    #[test]
    fn 密码规则按字符计且有上限() {
        assert!(check_password(&"密".repeat(9)).is_err(), "9 个汉字不够");
        assert!(check_password(&"密".repeat(10)).is_ok(), "10 个汉字够了，虽然有 30 字节");
        assert!(check_password("123456789").is_err());
        assert!(check_password("1234567890").is_ok());
        assert!(check_password(" leading-and-trailing ").is_ok(), "首尾空格不去掉、也不拒绝");
        assert!(check_password(&"a".repeat(1024)).is_ok());
        assert!(check_password(&"a".repeat(1025)).is_err());
        assert!(check_password(&"密".repeat(342)).is_err(), "按字节算上限");
        let ideographic = "\u{3000}".repeat(12);
        for blank in ["          ", "\t\t\t\t\t\n\n\n\n\n", ideographic.as_str()] {
            match check_password(blank) {
                Err(Error::Invalid(message)) => assert!(message.contains("空白"), "{message}"),
                other => panic!("{other:?}"),
            }
        }
        match check_password("") {
            Err(Error::Invalid(message)) => assert!(message.contains("至少 10 个字符"), "{message}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn 三把子密钥互不相同且换盐后都变() {
        let salt = [7u8; SALT_LEN];
        let root = derive_root(PASSWORD, &salt, KdfParams::FAST).unwrap();
        let file = label_key(&root, FILE_LABEL);
        let columns = label_key(&root, COLUMNS_LABEL);
        let check = label_key(&root, CHECK_LABEL);
        assert!(*file != *columns && *file != *check && *columns != *check);
        assert!(*file != *root && *columns != *root);
        let other = derive_root(PASSWORD, &[8u8; SALT_LEN], KdfParams::FAST).unwrap();
        assert!(*label_key(&other, FILE_LABEL) != *file);
        assert!(*label_key(&other, COLUMNS_LABEL) != *columns);
        assert!(*label_key(&other, CHECK_LABEL) != *check);
        // 同样的密码、盐和参数派生出同一把（恢复要靠它）
        assert!(*derive_root(PASSWORD, &salt, KdfParams::FAST).unwrap() == *root);
        // 不同的派生参数也不同
        let slower = KdfParams { iterations: 2, ..KdfParams::FAST };
        assert!(*derive_root(PASSWORD, &salt, slower).unwrap() != *root);
        // 列密钥加密的内容，按文件里的盐重新派生后能解开
        let keys = BackupKeys::generate(PASSWORD, KdfParams::FAST).unwrap();
        let sealed = keys.columns.seal(b"ctx", b"value").unwrap();
        let again = BackupKeys::unlock(PASSWORD, keys.salt, keys.kdf, &keys.check).unwrap();
        assert_eq!(again.columns.open(b"ctx", &sealed).unwrap(), b"value");
    }

    #[test]
    fn 默认参数可以派生() {
        let started = std::time::Instant::now();
        let keys = BackupKeys::generate(PASSWORD, KdfParams::DEFAULT).unwrap();
        assert!(BackupKeys::unlock(PASSWORD, keys.salt, keys.kdf, &keys.check).is_ok());
        assert!(matches!(BackupKeys::unlock("wrong password!", keys.salt, keys.kdf, &keys.check), Err(Error::BackupPassword)));
        // 开发构建给 argon2 开了优化，三次派生应该在几秒以内
        assert!(started.elapsed() < std::time::Duration::from_secs(20), "{:?}", started.elapsed());
    }

    #[test]
    fn 默认文件名带日期和扩展名() {
        let date = chrono::NaiveDate::from_ymd_opt(2026, 12, 11).unwrap();
        assert_eq!(file_name_on(date), "FreeMail-备份-2026-12-11.freemail-backup");
        let today = default_file_name();
        assert!(today.starts_with("FreeMail-备份-20") && today.ends_with(".freemail-backup"), "{today}");
    }

    #[test]
    fn 取消时在块之间停下() {
        let payload = pattern(3 << 16);
        let keys = BackupKeys::generate(PASSWORD, KdfParams::FAST).unwrap();
        let cancel = AtomicBool::new(false);
        let mut seen = Vec::new();
        let mut progress = |p: BackupProgress| {
            seen.push(p);
            if p.done > 0 {
                cancel.store(true, Ordering::Relaxed);
            }
        };
        let mut out = Vec::new();
        let result = write_backup_chunked(
            &mut out,
            &keys,
            &summary(payload.len() as u64),
            &mut Cursor::new(&payload),
            16,
            &mut BackupControl { cancel: &cancel, progress: &mut progress },
        );
        assert!(matches!(result, Err(Error::Cancelled)));
        assert_eq!(seen.last().unwrap().done, 1 << 16, "写完第一块后停下");
        assert!(seen.iter().all(|p| p.phase == BackupPhase::Write && p.total == payload.len() as u64));
    }
}
