//! 核心库统一的错误类型。`Display` 输出的是可以直接给用户看的中文说明。

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("数据库错误：{0}")]
    Db(#[from] rusqlite::Error),

    #[error("系统密钥存储不可用：{0}")]
    Keyring(String),

    #[error("数据解密失败，本机密钥可能已被更换")]
    Crypto,

    /// 取不到本机主密钥（钥匙串里没有这一条，或者数据目录里没有 master.key），而库里已有加密的数据。
    /// 这时不生成新密钥：新密钥解不开旧数据，之后写进去的又和旧数据各用一把密钥
    #[error("找不到本机主密钥，而数据库里已有用它加密的数据；为免这些数据再也解不开，程序没有生成新密钥")]
    KeyMissing,

    /// 取到了本机主密钥，但它解不开这份库里抽查的任何一条加密数据：多半是别处的数据目录拷到了这台电脑上
    #[error("本机主密钥和这份数据库对不上，库里加密的数据一条也解不开")]
    KeyMismatch,

    #[error("网络错误：{0}")]
    Network(String),

    #[error("系统将图片域名解析到了代理虚拟地址。可单独选择使用公共 DNS 重试")]
    ImageDns,

    /// 凭据无效：密码错误、令牌失效、没有权限等，需要用户介入
    #[error("{0}")]
    Auth(String),

    /// 输入不合法
    #[error("{0}")]
    Invalid(String),

    /// 服务器按协议拒绝或返回了意外内容
    #[error("{0}")]
    Protocol(String),

    #[error("未找到对应的数据")]
    NotFound,

    #[error("操作已取消")]
    Cancelled,

    /// 备份文件的密码校验值对不上。和 `BackupCorrupt` 分开，界面据此给出不同的说明
    #[error("备份密码不正确")]
    BackupPassword,

    /// 备份文件的结构、认证标签或内容核对不上：被截断、被改动或者本来就坏了
    #[error("备份文件已损坏或被改动，无法恢复")]
    BackupCorrupt,

    #[error("读写文件失败：{0}")]
    Io(#[from] std::io::Error),

    /// 数据库由更新版本的程序建的。显示的文字和以前报 `Invalid` 时一字不差
    #[error("数据库由更新版本的 FreeMail 创建（结构版本 {found}），当前程序只认识到版本 {supported}")]
    SchemaNewer { found: usize, supported: usize },

    /// 需要升级数据库，但升级前没能留下副本，所以没有升级
    #[error("升级数据库前没能留下副本，所以没有升级，数据仍是第 {version} 版：{reason}")]
    UpgradeCopy { version: usize, reason: Box<Error> },

    /// 升级脚本中途出错，已整体撤回。`kept` 只是副本的目录名，不带完整路径
    #[error("数据库从第 {from} 版升级到第 {to} 版没有成功，已整体撤回，数据仍是第 {from} 版；升级前的副本在数据目录的 {kept} 文件夹：{reason}")]
    UpgradeFailed { from: usize, to: usize, kept: String, reason: Box<Error> },
}

impl Error {
    /// 机器可读的错误类别，前端据此决定展示方式。
    pub fn code(&self) -> &'static str {
        match self {
            Error::Db(_) => "db",
            Error::Keyring(_) => "keyring",
            Error::Crypto => "crypto",
            Error::KeyMissing => "key_missing",
            Error::KeyMismatch => "key_mismatch",
            Error::Network(_) => "network",
            Error::ImageDns => "image_dns",
            Error::Auth(_) => "auth",
            Error::Invalid(_) => "invalid",
            Error::Protocol(_) => "protocol",
            Error::NotFound => "not_found",
            Error::Cancelled => "cancelled",
            Error::BackupPassword => "backup_password",
            Error::BackupCorrupt => "backup_corrupt",
            Error::Io(_) => "io",
            Error::SchemaNewer { .. } => "schema_newer",
            Error::UpgradeCopy { .. } => "upgrade_copy",
            Error::UpgradeFailed { .. } => "upgrade_failed",
        }
    }

    /// 启动失败时说明页按哪一类写原因和处理办法：keyring、key_missing、key_mismatch、schema_newer、upgrade_copy、
    /// upgrade_failed、db_busy、db_corrupt、storage、other。按 SQLite 的错误码和系统读写错误的种类细分，
    /// `code()` 对这些一律是 db 或 io，分不出来。
    pub fn startup_kind(&self) -> &'static str {
        use rusqlite::ErrorCode as Sqlite;
        use std::io::ErrorKind as Io;
        match self {
            Error::Keyring(_) => "keyring",
            Error::KeyMissing => "key_missing",
            Error::KeyMismatch => "key_mismatch",
            Error::SchemaNewer { .. } => "schema_newer",
            // 拷副本时读到坏页、库被锁住：按里面那一层说。前者怎么腾空间重试都没用，后者要先关掉别的程序
            Error::UpgradeCopy { reason, .. } => match reason.startup_kind() {
                kind @ ("db_corrupt" | "db_busy") => kind,
                _ => "upgrade_copy",
            },
            // 被占用、磁盘满这两种重试或腾出空间就能好，按里面那一层的原因说
            Error::UpgradeFailed { reason, .. } => match reason.startup_kind() {
                kind @ ("db_busy" | "storage") => kind,
                _ => "upgrade_failed",
            },
            Error::Db(error) => match error.sqlite_error_code() {
                Some(Sqlite::DatabaseBusy | Sqlite::DatabaseLocked) => "db_busy",
                Some(Sqlite::DatabaseCorrupt | Sqlite::NotADatabase) => "db_corrupt",
                Some(
                    Sqlite::DiskFull
                    | Sqlite::ReadOnly
                    | Sqlite::CannotOpen
                    | Sqlite::PermissionDenied
                    | Sqlite::SystemIoFailure,
                ) => "storage",
                _ => "other",
            },
            Error::Io(error) => match error.kind() {
                Io::PermissionDenied | Io::StorageFull | Io::ReadOnlyFilesystem => "storage",
                _ => "other",
            },
            _ => "other",
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::ffi;

    fn sqlite(code: std::ffi::c_int) -> Error {
        Error::Db(rusqlite::Error::SqliteFailure(ffi::Error::new(code), None))
    }

    fn io(kind: std::io::ErrorKind) -> Error {
        Error::Io(kind.into())
    }

    #[test]
    fn 启动失败按错误分类() {
        use std::io::ErrorKind;
        let cases: Vec<(Error, &str)> = vec![
            (sqlite(ffi::SQLITE_BUSY), "db_busy"),
            (sqlite(ffi::SQLITE_LOCKED), "db_busy"),
            (sqlite(ffi::SQLITE_CORRUPT), "db_corrupt"),
            (sqlite(ffi::SQLITE_NOTADB), "db_corrupt"),
            (sqlite(ffi::SQLITE_FULL), "storage"),
            (sqlite(ffi::SQLITE_READONLY), "storage"),
            (sqlite(ffi::SQLITE_CANTOPEN), "storage"),
            (sqlite(ffi::SQLITE_PERM), "storage"),
            (sqlite(ffi::SQLITE_IOERR), "storage"),
            (sqlite(ffi::SQLITE_IOERR_WRITE), "storage"),
            (sqlite(ffi::SQLITE_CONSTRAINT), "other"),
            (sqlite(ffi::SQLITE_ERROR), "other"),
            (Error::Db(rusqlite::Error::QueryReturnedNoRows), "other"),
            (io(ErrorKind::PermissionDenied), "storage"),
            (io(ErrorKind::StorageFull), "storage"),
            (io(ErrorKind::ReadOnlyFilesystem), "storage"),
            (io(ErrorKind::NotFound), "other"),
            (Error::Keyring("用户拒绝了授权".into()), "keyring"),
            (Error::KeyMissing, "key_missing"),
            (Error::KeyMismatch, "key_mismatch"),
            (Error::Crypto, "other"),
            (Error::Network("连不上".into()), "other"),
            (Error::Invalid("不对".into()), "other"),
            (Error::SchemaNewer { found: 22, supported: 21 }, "schema_newer"),
            (Error::UpgradeCopy { version: 20, reason: Box::new(io(ErrorKind::StorageFull)) }, "upgrade_copy"),
            (Error::UpgradeCopy { version: 20, reason: Box::new(sqlite(ffi::SQLITE_FULL)) }, "upgrade_copy"),
            (Error::UpgradeCopy { version: 20, reason: Box::new(Error::Invalid("校验没通过".into())) }, "upgrade_copy"),
            (Error::UpgradeCopy { version: 20, reason: Box::new(sqlite(ffi::SQLITE_CORRUPT)) }, "db_corrupt"),
            (Error::UpgradeCopy { version: 20, reason: Box::new(sqlite(ffi::SQLITE_NOTADB)) }, "db_corrupt"),
            (Error::UpgradeCopy { version: 20, reason: Box::new(sqlite(ffi::SQLITE_BUSY)) }, "db_busy"),
            (Error::UpgradeFailed { from: 20, to: 21, kept: "x".into(), reason: Box::new(sqlite(ffi::SQLITE_BUSY)) }, "db_busy"),
            (Error::UpgradeFailed { from: 20, to: 21, kept: "x".into(), reason: Box::new(sqlite(ffi::SQLITE_FULL)) }, "storage"),
            (Error::UpgradeFailed { from: 20, to: 21, kept: "x".into(), reason: Box::new(sqlite(ffi::SQLITE_ERROR)) }, "upgrade_failed"),
        ];
        for (error, kind) in cases {
            assert_eq!(error.startup_kind(), kind, "{error:?}");
        }
    }

    #[test]
    fn 新错误码与说明文字() {
        let newer = Error::SchemaNewer { found: 99, supported: 21 };
        assert_eq!(newer.code(), "schema_newer");
        assert_eq!(newer.to_string(), "数据库由更新版本的 FreeMail 创建（结构版本 99），当前程序只认识到版本 21");
        let copy = Error::UpgradeCopy { version: 20, reason: Box::new(Error::Invalid("磁盘满了".into())) };
        assert_eq!(copy.code(), "upgrade_copy");
        assert_eq!(copy.to_string(), "升级数据库前没能留下副本，所以没有升级，数据仍是第 20 版：磁盘满了");
        let failed = Error::UpgradeFailed {
            from: 20,
            to: 22,
            kept: "pre-upgrade-v20-20261213-101500".into(),
            reason: Box::new(Error::Invalid("脚本出错".into())),
        };
        assert_eq!(failed.code(), "upgrade_failed");
        let text = failed.to_string();
        assert!(text.contains("第 20 版升级到第 22 版") && text.contains("仍是第 20 版"), "{text}");
        assert!(text.contains("pre-upgrade-v20-20261213-101500") && text.ends_with("脚本出错"), "{text}");
        assert_eq!((Error::KeyMissing.code(), Error::KeyMismatch.code()), ("key_missing", "key_mismatch"));
        assert!(Error::KeyMissing.to_string().contains("没有生成新密钥"));
        assert!(Error::KeyMismatch.to_string().contains("对不上"));
    }
}
