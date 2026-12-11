//! 核心库统一的错误类型。`Display` 输出的是可以直接给用户看的中文说明。

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("数据库错误：{0}")]
    Db(#[from] rusqlite::Error),

    #[error("系统密钥存储不可用：{0}")]
    Keyring(String),

    #[error("数据解密失败，本机密钥可能已被更换")]
    Crypto,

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
}

impl Error {
    /// 机器可读的错误类别，前端据此决定展示方式。
    pub fn code(&self) -> &'static str {
        match self {
            Error::Db(_) => "db",
            Error::Keyring(_) => "keyring",
            Error::Crypto => "crypto",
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
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;
