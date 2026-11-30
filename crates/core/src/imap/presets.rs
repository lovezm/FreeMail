//! 常见邮箱的 IMAP 服务器预设，用于在添加账号时自动填表。

use crate::model::ImapSecurity;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImapPreset {
    pub host: String,
    pub port: u16,
    pub security: ImapSecurity,
    /// 给用户的提示
    pub hint: Option<String>,
}

const AUTH_CODE_HINT: &str = "需要先在网页版邮箱的设置里开启 IMAP 服务，并使用生成的授权码登录，而不是网页登录密码";
const APP_PASSWORD_HINT: &str = "需要使用应用专用密码登录，而不是账号密码";

/// (域名, 服务器, 提示)。全部使用 993 端口加 SSL/TLS。
const KNOWN: &[(&str, &str, Option<&str>)] = &[
    ("qq.com", "imap.qq.com", Some(AUTH_CODE_HINT)),
    ("vip.qq.com", "imap.qq.com", Some(AUTH_CODE_HINT)),
    ("foxmail.com", "imap.qq.com", Some(AUTH_CODE_HINT)),
    ("163.com", "imap.163.com", Some(AUTH_CODE_HINT)),
    ("126.com", "imap.126.com", Some(AUTH_CODE_HINT)),
    ("yeah.net", "imap.yeah.net", Some(AUTH_CODE_HINT)),
    ("sina.com", "imap.sina.com", Some(AUTH_CODE_HINT)),
    ("sina.cn", "imap.sina.cn", Some(AUTH_CODE_HINT)),
    ("sohu.com", "imap.sohu.com", Some(AUTH_CODE_HINT)),
    ("139.com", "imap.139.com", Some(AUTH_CODE_HINT)),
    ("aliyun.com", "imap.aliyun.com", None),
    ("gmail.com", "imap.gmail.com", Some(APP_PASSWORD_HINT)),
    ("googlemail.com", "imap.gmail.com", Some(APP_PASSWORD_HINT)),
    ("icloud.com", "imap.mail.me.com", Some(APP_PASSWORD_HINT)),
    ("me.com", "imap.mail.me.com", Some(APP_PASSWORD_HINT)),
    ("mac.com", "imap.mail.me.com", Some(APP_PASSWORD_HINT)),
    ("yahoo.com", "imap.mail.yahoo.com", Some(APP_PASSWORD_HINT)),
    ("zoho.com", "imap.zoho.com", None),
    ("yandex.com", "imap.yandex.com", Some(APP_PASSWORD_HINT)),
];

/// 微软个人邮箱的域名。它们不接受密码登录，要走微软登录或批量导入。
const MICROSOFT_DOMAINS: &[&str] = &["outlook.com", "hotmail.com", "live.com", "live.cn", "msn.com"];

/// 邮箱地址是否属于微软个人邮箱。
pub fn is_microsoft(email: &str) -> bool {
    domain_of(email).is_some_and(|domain| MICROSOFT_DOMAINS.contains(&domain.as_str()))
}

/// 根据邮箱地址给出服务器预设。地址里没有域名时返回 `None`。
pub fn lookup(email: &str) -> Option<ImapPreset> {
    let domain = domain_of(email)?;

    if MICROSOFT_DOMAINS.contains(&domain.as_str()) {
        return Some(ImapPreset {
            host: "outlook.office365.com".into(),
            port: 993,
            security: ImapSecurity::Tls,
            hint: Some(
                "微软邮箱不支持密码登录，请改用\u{201c}微软登录\u{201d}或\u{201c}批量导入\u{201d}".into(),
            ),
        });
    }

    if let Some((_, host, hint)) = KNOWN.iter().find(|(known, _, _)| *known == domain) {
        return Some(ImapPreset {
            host: (*host).into(),
            port: 993,
            security: ImapSecurity::Tls,
            hint: hint.map(str::to_string),
        });
    }

    // 不认识的域名按最常见的规则猜一个，并明确告诉用户这是猜的
    Some(ImapPreset {
        host: format!("imap.{domain}"),
        port: 993,
        security: ImapSecurity::Tls,
        hint: Some("服务器地址是按常见规则推测的，请向邮箱服务商核对".into()),
    })
}

fn domain_of(email: &str) -> Option<String> {
    let (_, domain) = email.trim().rsplit_once('@')?;
    let domain = domain.trim().to_ascii_lowercase();
    (domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.')).then_some(domain)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 认识的邮箱给出服务器和提示() {
        let preset = lookup("someone@QQ.com").unwrap();
        assert_eq!((preset.host.as_str(), preset.port), ("imap.qq.com", 993));
        assert_eq!(preset.security, ImapSecurity::Tls);
        assert!(preset.hint.unwrap().contains("授权码"));

        assert_eq!(lookup("a@foxmail.com").unwrap().host, "imap.qq.com");
        assert!(lookup("a@gmail.com").unwrap().hint.unwrap().contains("应用专用密码"));
        assert_eq!(lookup("a@aliyun.com").unwrap().hint, None);
    }

    #[test]
    fn 微软邮箱提示改用其他方式() {
        let preset = lookup("a@hotmail.com").unwrap();
        assert!(preset.hint.unwrap().contains("微软登录"));
        assert!(is_microsoft(" A@Outlook.COM "));
        assert!(!is_microsoft("a@qq.com"));
    }

    #[test]
    fn 不认识的域名给出推测并说明() {
        let preset = lookup("me@my-company.cn").unwrap();
        assert_eq!(preset.host, "imap.my-company.cn");
        assert!(preset.hint.unwrap().contains("推测"));
    }

    #[test]
    fn 地址不完整时不给预设() {
        assert_eq!(lookup("no-at-sign"), None);
        assert_eq!(lookup("a@"), None);
        assert_eq!(lookup("a@localhost"), None);
        assert_eq!(lookup("a@.com"), None);
    }
}
