//! 账号文本的解析。每行一个账号，两种格式可以混在一起：
//!
//! - 四段式 `邮箱----密码----client_id----refresh_token`：微软账号
//! - 二段式 `邮箱----密码`：自定义邮局的账号

use std::collections::{HashMap, HashSet};

use crate::alias::{self, AliasKind};
use crate::imap::presets;

pub const SEPARATOR: &str = "----";

/// 四段式解析出的微软账号。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicrosoftEntry {
    pub line_no: usize,
    pub email: String,
    pub password: String,
    pub client_id: String,
    pub refresh_token: String,
}

/// 二段式解析出的密码账号。它用哪个邮局由导入时决定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswordEntry {
    pub line_no: usize,
    pub email: String,
    pub password: String,
}

/// 格式不对的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidLine {
    pub line_no: usize,
    pub reason: String,
    /// 该行开头的一小段。只取邮箱部分，不会带出密码和令牌
    pub preview: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Parsed {
    /// 非空行总数
    pub total: usize,
    pub microsoft: Vec<MicrosoftEntry>,
    pub password: Vec<PasswordEntry>,
    pub invalid: Vec<InvalidLine>,
    /// 文本内部重复出现的邮箱数（保留第一次出现的那行）
    pub duplicates: usize,
}

enum Line {
    Microsoft(MicrosoftEntry),
    Password(PasswordEntry),
}

/// 解析整段文本。空行会被跳过，行号从 1 开始按原文计数。
pub fn parse(text: &str) -> Parsed {
    parse_with_aliases(text, &HashMap::new())
}

/// `aliases` 是别名簿里登记的完整地址（小写）和类型：这些地址不能作为账号导入。
pub(crate) fn parse_with_aliases(text: &str, aliases: &HashMap<String, AliasKind>) -> Parsed {
    let mut parsed = Parsed::default();
    let mut seen = HashSet::new();

    // 有些编辑器会在文件开头加一个不可见的标记字符
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);

    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        parsed.total += 1;
        let line_no = index + 1;

        let line = match parse_line(line, line_no, aliases) {
            Ok(line) => line,
            Err(reason) => {
                parsed.invalid.push(InvalidLine {
                    line_no,
                    reason,
                    preview: preview_of(line),
                });
                continue;
            }
        };
        let email = match &line {
            Line::Microsoft(entry) => &entry.email,
            Line::Password(entry) => &entry.email,
        };
        if !seen.insert(email.to_lowercase()) {
            parsed.duplicates += 1;
            continue;
        }
        match line {
            Line::Microsoft(entry) => parsed.microsoft.push(entry),
            Line::Password(entry) => parsed.password.push(entry),
        }
    }
    parsed
}

fn parse_line(line: &str, line_no: usize, aliases: &HashMap<String, AliasKind>) -> Result<Line, String> {
    let parts: Vec<&str> = line.split(SEPARATOR).map(str::trim).collect();

    let email = parts[0];
    if let Some(kind) = aliases.get(&email.to_ascii_lowercase()) {
        return Err(alias::login_hint(*kind).into());
    }
    if let Some(hint) = crate::model::domain_of(email)
        .filter(|_| looks_like_email(email))
        .and_then(|domain| presets::apple_relay_hint(&domain))
    {
        return Err(hint.into());
    }
    match parts.len() {
        2 => {
            if !looks_like_email(email) {
                return Err("第 1 段不是邮箱地址".into());
            }
            if presets::is_microsoft(email) {
                return Err(
                    "微软邮箱不能用密码登录，需要四段式：邮箱----密码----client_id----refresh_token".into(),
                );
            }
            if parts[1].is_empty() {
                return Err("密码为空".into());
            }
            Ok(Line::Password(PasswordEntry {
                line_no,
                email: email.to_string(),
                password: parts[1].to_string(),
            }))
        }
        1 | 3 => Err(format!(
            "应为 2 段（邮箱、密码）或 4 段（邮箱、密码、client_id、refresh_token），实际是 {} 段",
            parts.len()
        )),
        _ => {
            if !looks_like_email(email) {
                return Err("第 1 段不是邮箱地址".into());
            }
            parse_microsoft(&parts, line_no).map(Line::Microsoft)
        }
    }
}

fn parse_microsoft(parts: &[&str], line_no: usize) -> Result<MicrosoftEntry, String> {
    // client_id 是固定格式的标识，用它来定位。这样密码里含有分隔符、
    // 或者后两段顺序写反时也能正确解析。
    let Some(client_index) = (2..parts.len()).find(|&i| is_guid(parts[i])) else {
        return Err("没有找到 client_id（形如 xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx）".into());
    };

    let (password, refresh_token) = if client_index == parts.len() - 1 {
        // 邮箱----密码----refresh_token----client_id
        (
            parts[1..client_index - 1].join(SEPARATOR),
            parts[client_index - 1].to_string(),
        )
    } else {
        // 邮箱----密码----client_id----refresh_token
        (
            parts[1..client_index].join(SEPARATOR),
            parts[client_index + 1..].join(SEPARATOR),
        )
    };

    if refresh_token.is_empty() {
        return Err("refresh_token 为空".into());
    }
    if refresh_token.contains(char::is_whitespace) {
        return Err("refresh_token 中间有空白字符，可能是复制时被截断或换行".into());
    }

    Ok(MicrosoftEntry {
        line_no,
        email: parts[0].to_string(),
        password,
        client_id: parts[client_index].to_ascii_lowercase(),
        refresh_token,
    })
}

pub(crate) fn looks_like_email(text: &str) -> bool {
    match text.split_once('@') {
        Some((local, domain)) => {
            !local.is_empty()
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
                && !text.contains(|c: char| c.is_whitespace() || c.is_control())
                && !domain.contains('@')
        }
        None => false,
    }
}

/// 形如 `8-4-4-4-12` 的十六进制标识。
pub fn is_guid(text: &str) -> bool {
    let groups: Vec<&str> = text.split('-').collect();
    groups.len() == 5
        && groups
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(group, len)| group.len() == len && group.chars().all(|c| c.is_ascii_hexdigit()))
}

/// 报错时展示的片段：只取第一段，并限制长度。
fn preview_of(line: &str) -> String {
    let first = line.split(SEPARATOR).next().unwrap_or("").trim();
    let mut preview: String = first.chars().take(40).collect();
    if first.chars().count() > 40 || line.len() > first.len() {
        preview.push('…');
    }
    preview
}

#[cfg(test)]
mod tests {
    use super::*;

    const CID: &str = "9e5f94bc-e8a4-4e73-b8be-63364c29d753";

    fn line(email: &str) -> String {
        format!("{email}----pass123----{CID}----M.C123_BAY.0.U.-token*value!")
    }

    #[test]
    fn 标准的四段() {
        let parsed = parse(&line("a@outlook.com"));
        assert_eq!(parsed.total, 1);
        assert_eq!(
            parsed.microsoft,
            vec![MicrosoftEntry {
                line_no: 1,
                email: "a@outlook.com".into(),
                password: "pass123".into(),
                client_id: CID.into(),
                refresh_token: "M.C123_BAY.0.U.-token*value!".into(),
            }]
        );
        assert!(parsed.password.is_empty() && parsed.invalid.is_empty());
    }

    #[test]
    fn 苹果隐私转发地址不能作为密码或微软令牌账号导入() {
        let text = format!("a@PrivateRelay.AppleID.COM----p\nb@private.icloud.com----p----{CID}----secret\nmain@icloud.com----p");
        let parsed = parse(&text);
        assert_eq!(parsed.invalid.len(), 2);
        assert!(parsed.invalid.iter().all(|line| line.reason.contains("转发") && !line.preview.contains("secret")));
        assert!(parsed.microsoft.is_empty());
        assert_eq!(parsed.password.len(), 1);
        assert_eq!(parsed.password[0].email, "main@icloud.com");
    }

    #[test]
    fn 标准的二段() {
        let parsed = parse("  me@my-company.cn----p@ss w0rd  ");
        assert_eq!(
            parsed.password,
            vec![PasswordEntry {
                line_no: 1,
                email: "me@my-company.cn".into(),
                password: "p@ss w0rd".into(),
            }]
        );
        assert!(parsed.microsoft.is_empty() && parsed.invalid.is_empty());
    }

    #[test]
    fn 两种格式可以混在一起() {
        let text = format!(
            "\u{feff}{}\r\n\r\nme@corp.com----pw\n   {}  \nyou@qq.com----code\n",
            line("a@outlook.com"),
            line("b@hotmail.com"),
        );
        let parsed = parse(&text);
        assert_eq!(parsed.total, 4);
        let microsoft: Vec<_> = parsed.microsoft.iter().map(|e| (e.line_no, e.email.as_str())).collect();
        assert_eq!(microsoft, vec![(1, "a@outlook.com"), (4, "b@hotmail.com")]);
        let password: Vec<_> = parsed.password.iter().map(|e| (e.line_no, e.email.as_str())).collect();
        assert_eq!(password, vec![(3, "me@corp.com"), (5, "you@qq.com")]);
    }

    #[test]
    fn 四段式后两段顺序写反也能识别() {
        let parsed = parse(&format!("a@outlook.com----pw----TOKEN_VALUE----{CID}"));
        let entry = &parsed.microsoft[0];
        assert_eq!(entry.client_id, CID);
        assert_eq!(entry.refresh_token, "TOKEN_VALUE");
        assert_eq!(entry.password, "pw");
    }

    #[test]
    fn 四段式密码里含有分隔符() {
        let parsed = parse(&format!("a@outlook.com----pa----ss----{CID}----TOKEN"));
        let entry = &parsed.microsoft[0];
        assert_eq!(entry.password, "pa----ss");
        assert_eq!(entry.refresh_token, "TOKEN");
    }

    #[test]
    fn 四段式密码可以为空且大写的标识统一成小写() {
        let parsed = parse(&format!("a@outlook.com--------{}----TOKEN", CID.to_uppercase()));
        let entry = &parsed.microsoft[0];
        assert_eq!(entry.password, "");
        assert_eq!(entry.client_id, CID);
    }

    #[test]
    fn 各种格式错误都给出原因() {
        let text = [
            "a@outlook.com----pw----TOKEN".to_string(),
            format!("not-an-email----pw----{CID}----TOKEN"),
            "a@outlook.com----pw----not-a-guid----TOKEN".to_string(),
            format!("a@outlook.com----pw----{CID}----"),
            format!("a@outlook.com----pw----{CID}----TOK EN"),
            "随便写的一行".to_string(),
            "not-an-email----pw".to_string(),
            "me@corp.com----".to_string(),
            "someone@outlook.com----password".to_string(),
        ]
        .join("\n");
        let parsed = parse(&text);

        assert!(parsed.microsoft.is_empty() && parsed.password.is_empty());
        let reasons: Vec<_> = parsed.invalid.iter().map(|l| (l.line_no, l.reason.as_str())).collect();
        assert_eq!(reasons.len(), 9);
        assert!(reasons[0].1.contains("实际是 3 段"));
        assert!(reasons[1].1.contains("不是邮箱"));
        assert!(reasons[2].1.contains("client_id"));
        assert!(reasons[3].1.contains("refresh_token 为空"));
        assert!(reasons[4].1.contains("空白"));
        assert!(reasons[5].1.contains("实际是 1 段"));
        assert!(reasons[6].1.contains("不是邮箱"));
        assert!(reasons[7].1.contains("密码为空"));
        // 微软邮箱只给了密码：指出需要四段式
        assert!(reasons[8].1.contains("四段式"));
        assert_eq!(reasons[8].0, 9);
    }

    #[test]
    fn 文本内重复的邮箱只保留第一条() {
        let text = format!(
            "{}\n{}\n{}\nme@corp.com----pw\nME@Corp.com----other\na@outlook.com----{}",
            line("a@outlook.com"),
            line("A@Outlook.COM"),
            line("b@outlook.com"),
            "x",
        );
        let parsed = parse(&text);
        // 最后一行是微软邮箱的二段式，属于格式错误，不计入重复
        assert_eq!(parsed.total, 6);
        assert_eq!(parsed.microsoft.len(), 2);
        assert_eq!(parsed.password.len(), 1);
        assert_eq!(parsed.password[0].password, "pw");
        assert_eq!(parsed.duplicates, 2);
        assert_eq!(parsed.invalid.len(), 1);
        assert_eq!(parsed.microsoft[0].line_no, 1);
    }

    #[test]
    fn 报错片段不会带出密码和令牌() {
        let parsed = parse("a@outlook.com----SECRET-PASSWORD----SECRET-TOKEN");
        let preview = &parsed.invalid[0].preview;
        assert_eq!(preview, "a@outlook.com…");
        assert!(!preview.contains("SECRET"));

        let long = format!("{}@example.com", "x".repeat(80));
        assert!(parse(&long).invalid[0].preview.chars().count() <= 41);
    }

    #[test]
    fn 空文本() {
        assert_eq!(parse(""), Parsed::default());
        assert_eq!(parse("\n\n  \n"), Parsed::default());
    }

    #[test]
    fn 识别标识格式() {
        assert!(is_guid(CID));
        assert!(!is_guid("9e5f94bc-e8a4-4e73-b8be-63364c29d75"));
        assert!(!is_guid("9e5f94bc-e8a4-4e73-b8be-63364c29d75z"));
        assert!(!is_guid("9e5f94bce8a44e73b8be63364c29d753"));
    }
}
