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
    /// IMAP 连接的加密方式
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
    pub imap_host: Option<String>,
    pub imap_port: Option<u16>,
    pub imap_security: Option<ImapSecurity>,
    pub tls_accept_invalid: bool,
    /// 微软应用标识，为空表示使用内置应用
    pub oauth_client_id: Option<String>,
    /// 上次换令牌成功的端点，下次优先使用
    pub oauth_token_endpoint: Option<String>,
    pub state: AccountState,
    pub last_error: Option<String>,
    pub created_at: i64,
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
    pub imap_host: Option<String>,
    pub imap_port: Option<u16>,
    pub imap_security: Option<ImapSecurity>,
    pub tls_accept_invalid: bool,
    pub oauth_client_id: Option<String>,
    pub state: AccountState,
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
            imap_host: None,
            imap_port: None,
            imap_security: None,
            tls_accept_invalid: false,
            oauth_client_id: client_id,
            state: AccountState::New,
        }
    }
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
            imap_host: None,
            imap_port: None,
            imap_security: None,
            tls_accept_invalid: false,
            oauth_client_id: None,
            oauth_token_endpoint: None,
            state: AccountState::Ok,
            last_error: None,
            created_at: 0,
        };
        assert_eq!(account.imap_user(), "a@example.com");
        account.login_name = Some("alice".into());
        assert_eq!(account.imap_user(), "alice");
    }
}
