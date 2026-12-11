//! 领域类型。数据库里以小写字符串保存这些枚举。

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// 为"数据库里存成字符串"的枚举生成互转方法。
macro_rules! string_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum $name {
            $(#[serde(rename = $text)] $variant),+
        }

        impl $name {
            pub fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $text),+ }
            }

            pub fn parse(text: &str) -> Result<Self> {
                match text {
                    $($text => Ok(Self::$variant),)+
                    other => Err(Error::Invalid(format!(
                        concat!("无法识别的", stringify!($name), "：{}"),
                        other
                    ))),
                }
            }
        }
    };
}

string_enum! {
    /// 邮箱类型
    Provider { Microsoft => "microsoft", Imap => "imap" }
}

string_enum! {
    /// 收信通道
    Channel { Imap => "imap", Graph => "graph" }
}

string_enum! {
    /// 登录方式
    AuthKind { Password => "password", OAuth2 => "oauth2" }
}

string_enum! {
    /// 账号状态
    AccountState {
        New => "new",
        Ok => "ok",
        AuthRequired => "auth_required",
        Error => "error",
    }
}

string_enum! {
    /// 邮件服务器连接的加密方式（IMAP、SMTP 共用）
    ImapSecurity { Tls => "tls", StartTls => "starttls", None => "none" }
}

string_enum! {
    /// 加密保存的凭据种类
    SecretKind { Password => "password", RefreshToken => "refresh_token" }
}

/// 数据库里的一条账号记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub id: i64,
    pub email: String,
    pub display_name: Option<String>,
    pub provider: Provider,
    /// 实际使用的收信通道，探测成功前为空
    pub channel: Option<Channel>,
    pub auth_kind: AuthKind,
    /// IMAP 登录名，为空时使用邮箱地址
    pub login_name: Option<String>,
    /// 自定义账号所属的邮局；微软账号为空
    pub server_id: Option<i64>,
    /// 所属分组，为空表示未分组
    pub group_id: Option<i64>,
    /// 备注
    pub note: Option<String>,
    /// 微软应用标识，为空表示使用内置应用
    pub oauth_client_id: Option<String>,
    /// 上次换令牌成功的端点，下次优先使用
    pub oauth_token_endpoint: Option<String>,
    pub state: AccountState,
    pub last_error: Option<String>,
    /// 上次通道检测结束的时刻（毫秒时间戳），没检测过为空
    pub last_probe_at: Option<i64>,
    /// 上次收取结束的时刻，不论成败
    pub last_receive_at: Option<i64>,
    /// 上次收取成功的时刻
    pub last_receive_ok_at: Option<i64>,
    /// 上次收取失败的原因；上次收取成功时为空
    pub last_receive_error: Option<String>,
    pub created_at: i64,
    /// 后台自动收取时要不要收这个邮箱
    pub auto_receive: bool,
    /// 这个邮箱联网走哪条路
    pub proxy: crate::proxy::ProxyRoute,
    /// 第一次标为已用的时刻（毫秒），没标过为空
    pub used_at: Option<i64>,
}

impl Account {
    /// IMAP 登录时使用的用户名。
    pub fn imap_user(&self) -> &str {
        self.login_name.as_deref().unwrap_or(&self.email)
    }
}

/// 新建账号时需要提供的字段。
#[derive(Debug, Clone)]
pub struct NewAccount {
    pub email: String,
    pub provider: Provider,
    pub channel: Option<Channel>,
    pub auth_kind: AuthKind,
    pub login_name: Option<String>,
    pub server_id: Option<i64>,
    pub group_id: Option<i64>,
    pub oauth_client_id: Option<String>,
    pub state: AccountState,
    /// 备注，写库前按账号备注的规则整理
    pub note: Option<String>,
}

impl NewAccount {
    /// 微软账号：通道留待探测。
    pub fn microsoft(email: impl Into<String>, client_id: Option<String>) -> Self {
        Self {
            email: email.into(),
            provider: Provider::Microsoft,
            channel: None,
            auth_kind: AuthKind::OAuth2,
            login_name: None,
            server_id: None,
            group_id: None,
            oauth_client_id: client_id,
            state: AccountState::New,
            note: None,
        }
    }

    /// 自定义邮局的密码账号。`state` 由调用方决定：已经验证过登录的填 `Ok`，批量导入的填 `New`。
    pub fn password(email: impl Into<String>, server_id: i64, state: AccountState) -> Self {
        Self {
            email: email.into(),
            provider: Provider::Imap,
            channel: Some(Channel::Imap),
            auth_kind: AuthKind::Password,
            login_name: None,
            server_id: Some(server_id),
            group_id: None,
            oauth_client_id: None,
            state,
            note: None,
        }
    }

    pub fn in_group(mut self, group_id: Option<i64>) -> Self {
        self.group_id = group_id;
        self
    }

    pub fn with_note(mut self, note: Option<String>) -> Self {
        self.note = note;
        self
    }
}

/// 编辑账号时整体替换的那些字段。凭据（密码、刷新令牌）另行保存。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountUpdate {
    pub login_name: Option<String>,
    pub server_id: Option<i64>,
    pub group_id: Option<i64>,
    pub note: Option<String>,
    pub oauth_client_id: Option<String>,
}

/// 账号分组。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub id: i64,
    pub name: String,
    /// 组里跟随分组的邮箱走哪条路
    pub proxy: crate::proxy::ProxyRoute,
}

/// 可选的发信服务器；不从收信地址猜测，也不包含账号凭据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmtpEndpoint {
    pub host: String,
    pub port: u16,
    pub security: ImapSecurity,
}

/// 接受主机名、IP 和方括号 IPv6；端口和加密方式必须单独填写。
pub fn clean_server_host(host: &str) -> Result<String> {
    let invalid = || Error::Invalid("请填写服务器地址（主机名或 IP），不要带协议、端口或路径".into());
    let host = host.trim();
    if let Some(address) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return address.parse::<std::net::Ipv6Addr>()
            .map(|ip| ip.to_string()).map_err(|_| invalid());
    }
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return Ok(ip.to_string());
    }
    if host.is_empty() || host.chars().any(|c| c.is_control() || c.is_whitespace() || ":/@?#%\\".contains(c)) {
        return Err(invalid());
    }
    let Ok(url::Host::Domain(domain)) = url::Host::parse(host) else {
        return Err(invalid());
    };
    let name = domain.strip_suffix('.').unwrap_or(&domain);
    let valid = name.len() <= 253 && name.split('.').all(|label| {
        !label.is_empty() && label.len() <= 63 && !label.starts_with('-') && !label.ends_with('-')
            && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    if !valid {
        return Err(invalid());
    }
    Ok(name.to_owned())
}

/// 邮局：一份保存下来的服务器配置，外加归它管的域名。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailServer {
    pub id: i64,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub security: ImapSecurity,
    pub accept_invalid_certs: bool,
    pub smtp: Option<SmtpEndpoint>,
    /// 归属这个邮局的域名（小写）
    pub domains: Vec<String>,
}

/// 新建或修改邮局时提交的内容。`id` 为空表示新建。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailServerInput {
    pub id: Option<i64>,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub security: ImapSecurity,
    pub accept_invalid_certs: bool,
    pub smtp: Option<SmtpEndpoint>,
    pub domains: Vec<String>,
}

/// 取邮箱地址里的域名（小写）。地址里没有合法域名时返回 `None`。
pub fn domain_of(email: &str) -> Option<String> {
    let (local, domain) = email.trim().rsplit_once('@')?;
    let domain = domain.trim().to_ascii_lowercase();
    let valid = !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains(char::is_whitespace);
    valid.then_some(domain)
}

/// 当前时间的毫秒时间戳。
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 枚举与字符串互转() {
        assert_eq!(Channel::parse("graph").unwrap(), Channel::Graph);
        assert_eq!(AccountState::AuthRequired.as_str(), "auth_required");
        assert!(Provider::parse("gmail").is_err());
    }

    #[test]
    fn 登录名缺省为邮箱地址() {
        let mut account = Account {
            id: 1,
            email: "a@example.com".into(),
            display_name: None,
            provider: Provider::Imap,
            channel: Some(Channel::Imap),
            auth_kind: AuthKind::Password,
            login_name: None,
            server_id: Some(1),
            group_id: None,
            note: None,
            oauth_client_id: None,
            oauth_token_endpoint: None,
            state: AccountState::Ok,
            last_error: None,
            last_probe_at: None,
            last_receive_at: None,
            last_receive_ok_at: None,
            last_receive_error: None,
            created_at: 0,
            auto_receive: false,
            proxy: Default::default(),
            used_at: None,
        };
        assert_eq!(account.imap_user(), "a@example.com");
        account.login_name = Some("alice".into());
        assert_eq!(account.imap_user(), "alice");
    }

    #[test]
    fn 取邮箱域名() {
        assert_eq!(domain_of(" Someone@Example.COM ").as_deref(), Some("example.com"));
        assert_eq!(domain_of("a@b@mail.example.cn").as_deref(), Some("mail.example.cn"));
        for bad in ["no-at-sign", "a@", "@example.com", "a@localhost", "a@.com", "a@example."] {
            assert_eq!(domain_of(bad), None, "{bad}");
        }
    }
}
