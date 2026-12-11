//! 新邮件转发规则：规则的数据结构，以及不碰网络和数据库的几件事——目标地址的校验和遮挡、
//! 条件匹配、邮件指纹、按格式拼消息、按格式判断成败、去掉报错里的密钥。
//! 规则的存取在 `store/forward.rs`，入队和发送在 `service/forward.rs`。
//! 浏览器预览的模拟实现 `src/ipc/mockForward.ts` 照这里的规则写，改了这里要一起改。

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

use crate::alias::{self, AddressMatch};
use crate::http::HttpResponse;
use crate::receive::{FolderKind, MailRow, RecipientKind, rfc3339};
use crate::secrets::Cipher;
use crate::{Error, Result};

/// 规则最多这么多条。
pub const MAX_RULES: usize = 50;
/// 规则名称最多这么多个字。
pub const NAME_MAX_CHARS: usize = 40;
/// 每个条件框最多这么多个字、这么多个词。
pub const CONDITION_MAX_CHARS: usize = 200;
pub const CONDITION_MAX_TERMS: usize = 20;
/// 目标地址最多这么多字节。
pub const TARGET_MAX_BYTES: usize = 2048;
/// 消息文字按 UTF-8 截到这么多字节：企业微信文本消息上限 2048 字节，留点余量。
const TEXT_MAX_BYTES: usize = 2000;
/// 消息里的主题先截到这么多个字。
const SUBJECT_MAX_CHARS: usize = 200;
/// 结果摘要最多这么多个字。
const DETAIL_MAX_CHARS: usize = 160;
/// 地址里不短于这么多个字的片段才当成密钥去报错里找：太短的会把正常的字误删。
const SECRET_MIN_CHARS: usize = 4;
/// 路径里不短于这么多个字的一段当成密钥遮住（令牌常放在路径里）。
const LONG_SEGMENT_CHARS: usize = 16;
/// 被遮住的值不短于这么多个字时留前四个字帮着认出是哪个，短的整个遮住：短的留四个字就露得太多了。
const KEEP_HEAD_CHARS: usize = 12;
/// 算邮件指纹时的用途标签。
const FINGERPRINT_CONTEXT: &[u8] = b"freemail:forward-fingerprint:1";

/// 发出去的消息长什么样。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ForwardFormat {
    /// 通用 JSON：把邮件的各项写成字段，交给自己的自动化服务
    Json,
    /// Telegram 机器人的 sendMessage
    Telegram,
    /// 企业微信群机器人
    Wecom,
    /// 飞书群机器人（自定义机器人，不带签名校验）
    Feishu,
}

impl ForwardFormat {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Telegram => "telegram",
            Self::Wecom => "wecom",
            Self::Feishu => "feishu",
        }
    }

    pub(crate) fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "json" => Self::Json,
            "telegram" => Self::Telegram,
            "wecom" => Self::Wecom,
            "feishu" => Self::Feishu,
            _ => return None,
        })
    }
}

/// 规则管哪些邮箱。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ForwardScope {
    All,
    Accounts { ids: Vec<i64> },
    Groups { ids: Vec<i64> },
}

/// 转发的条件。空的框表示不限；一个框里可写多个词（逗号、顿号或换行分开），命中任一即可；
/// 不同的框要同时满足。英文字母不分大小写。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ForwardConditions {
    pub sender: String,
    pub subject: String,
    /// 收件地址：邮件头里的收件人、抄送、投递地址，以及收下这封邮件的邮箱本身。
    /// `*@域名` 是这个域名下的任何地址；完整地址也认它的加号变体
    pub recipient: String,
    /// 只转发认出了验证码或验证链接的
    pub verification_only: bool,
}

/// 界面提交的一条规则。没有实现 `Debug`：里面的目标地址带着机器人密钥。
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ForwardRuleInput {
    pub name: String,
    pub enabled: bool,
    pub scope: ForwardScope,
    pub conditions: ForwardConditions,
    pub format: ForwardFormat,
    /// 目标地址。编辑时为空表示保留已保存的地址；新建时必填
    pub target: Option<String>,
    /// 经哪个代理发；空是直连
    pub proxy_id: Option<i64>,
}

/// 给界面看的一条规则。只有遮过的地址，没有明文。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForwardRule {
    pub id: i64,
    pub name: String,
    pub enabled: bool,
    pub scope: ForwardScope,
    pub conditions: ForwardConditions,
    pub format: ForwardFormat,
    /// 遮住密钥部分的地址；保存的地址解不开（换了本机主密钥）时是一句提示
    pub target_masked: String,
    /// 目标主机；地址解不开时为空
    pub target_host: String,
    pub proxy_id: Option<i64>,
    /// 最近一次发送（含测试消息）的结果
    pub last: Option<ForwardResult>,
    /// 近一天里因为超过每轮上限没有转发的封数
    pub skipped_recent: usize,
    /// 近一天里等了一小时以上还没发出去、不再发的封数
    pub expired_recent: usize,
    pub created_at: i64,
}

/// 一次发送的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForwardResult {
    pub ok: bool,
    /// 对方返回的状态码；没连上时为空
    pub http: Option<u16>,
    /// 失败原因，已去掉密钥、截断；成功时为空
    pub detail: Option<String>,
    /// 是"发送测试消息"的结果
    pub test: bool,
    pub at: i64,
    /// 实际发了几次：失败后重试过一次是 2，没发出去（比如代理已删）是 0
    pub attempts: u8,
}

fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

/// 核对目标地址，返回整理过的写法。报错只说缺什么，不回显地址。
///
/// 只认 http 和 https 的完整网址；不能带 `#`、控制字符；Telegram 要有 `chat_id` 参数，
/// 企业微信要有 `key` 参数。Telegram 不核对主机，自建的机器人接口也能用。
pub fn validate_target(format: ForwardFormat, raw: &str) -> Result<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(invalid("请填写目标地址"));
    }
    if raw.len() > TARGET_MAX_BYTES {
        return Err(invalid(format!("目标地址太长了，最多 {TARGET_MAX_BYTES} 个字符")));
    }
    if raw.chars().any(char::is_control) {
        return Err(invalid("目标地址里不能有换行、制表符这类字符"));
    }
    if raw.contains('#') {
        return Err(invalid("目标地址里不能带 #"));
    }
    let url = Url::parse(raw)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some_and(|host| !host.is_empty()))
        .ok_or_else(|| invalid("目标地址要是以 http:// 或 https:// 开头的完整网址"))?;
    let has = |key: &str| url.query_pairs().any(|(name, value)| name == key && !value.trim().is_empty());
    match format {
        ForwardFormat::Telegram if !has("chat_id") => {
            return Err(invalid("Telegram 的地址末尾要带上 chat_id 参数，写成 …/sendMessage?chat_id=会话编号"));
        }
        ForwardFormat::Wecom if !has("key") => {
            return Err(invalid("企业微信机器人的地址要带上 key 参数，请从群机器人的设置里整条复制"));
        }
        _ => {}
    }
    let canonical = String::from(url);
    if canonical.len() > TARGET_MAX_BYTES {
        return Err(invalid(format!("目标地址太长了，最多 {TARGET_MAX_BYTES} 个字符")));
    }
    Ok(canonical)
}

/// 遮住一个值：不短于 12 个字的留前四个字，其余换成 `****`；短的整个换掉。
fn keep(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    if text.chars().count() < KEEP_HEAD_CHARS {
        return "****".into();
    }
    let head: String = text.chars().take(4).collect();
    format!("{head}****")
}

/// 路径里的一段要不要遮、遮成什么样。`shown` 是它前面有几个非空的段，
/// `after_hook` 是上一段为 `hook`（飞书的令牌在它后面）。
fn mask_segment(format: ForwardFormat, segment: &str, shown: usize, after_hook: bool) -> String {
    if segment.is_empty() {
        return String::new();
    }
    if format == ForwardFormat::Telegram && segment.len() > 3 && segment.starts_with("bot") {
        return match segment[3..].split_once(':') {
            Some((id, _)) if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) => format!("bot{id}:****"),
            _ => "bot****".into(),
        };
    }
    // 通用格式交给自己的服务或 Zapier 这类平台，令牌常是路径里长短不一的一段：第一段以后的一律遮住
    if format == ForwardFormat::Json && shown > 0 {
        return "****".into();
    }
    if (format == ForwardFormat::Feishu && after_hook) || segment.chars().count() >= LONG_SEGMENT_CHARS {
        return keep(segment);
    }
    segment.to_owned()
}

/// 逐段遮路径，交给 `each`（原来的段，遮过的段）。`mask_target` 和 `secrets_of` 共用，两边的判断一致。
fn walk_path(format: ForwardFormat, path: &str, mut each: impl FnMut(&str, String)) {
    let mut shown = 0;
    let mut after_hook = false;
    for segment in path.split('/') {
        each(segment, mask_segment(format, segment, shown, after_hook));
        after_hook = segment == "hook";
        if !segment.is_empty() {
            shown += 1;
        }
    }
}

/// 给界面看的地址：用户名、查询参数的值遮住（12 个字以上的留前四个字），密码整个遮住；
/// 通用格式第一段以后的路径一律遮住，其他格式遮长的路径段、Telegram 的机器人令牌、飞书的 hook 令牌。
/// 主机照常显示，用来认出是哪个服务（所以密钥放在子域名里的服务遮不住）。Telegram 的 `chat_id` 不是密钥，照常显示。
pub fn mask_target(format: ForwardFormat, raw: &str) -> String {
    let Ok(url) = Url::parse(raw) else {
        return "****".into();
    };
    let mut out = format!("{}://", url.scheme());
    if !url.username().is_empty() || url.password().is_some() {
        out.push_str(&keep(url.username()));
        if url.password().is_some() {
            out.push_str(":****");
        }
        out.push('@');
    }
    out.push_str(url.host_str().unwrap_or_default());
    if let Some(port) = url.port() {
        out.push_str(&format!(":{port}"));
    }
    let mut path: Vec<String> = Vec::new();
    walk_path(format, url.path(), |_, masked| path.push(masked));
    out.push_str(&path.join("/"));
    if let Some(query) = url.query() {
        let pairs: Vec<String> = query
            .split('&')
            .map(|pair| match pair.split_once('=') {
                Some(("chat_id", _)) if format == ForwardFormat::Telegram => pair.to_owned(),
                Some((name, value)) => format!("{name}={}", keep(value)),
                None => keep(pair),
            })
            .collect();
        out.push('?');
        out.push_str(&pairs.join("&"));
    }
    out
}

/// 地址里的密钥片段（`mask_target` 遮住的那些），连同解码后的写法。
/// 对方的报错里可能原样带着它们，写进结果之前要去掉。长的排在前面，先换长的。
pub(crate) fn secrets_of(format: ForwardFormat, raw: &str) -> Vec<String> {
    let Ok(url) = Url::parse(raw) else {
        return Vec::new();
    };
    let mut found: Vec<String> = Vec::new();
    found.push(url.username().to_owned());
    found.extend(url.password().map(str::to_owned));
    walk_path(format, url.path(), |segment, masked| {
        let telegram = format == ForwardFormat::Telegram && segment.len() > 3 && segment.starts_with("bot");
        if telegram {
            found.push(segment[3..].to_owned());
            found.extend(segment[3..].split_once(':').map(|(_, token)| token.to_owned()));
        } else if masked != segment {
            found.push(segment.to_owned());
        }
    });
    if let Some(query) = url.query() {
        for pair in query.split('&') {
            match pair.split_once('=') {
                Some(("chat_id", _)) if format == ForwardFormat::Telegram => {}
                Some((_, value)) => found.push(value.to_owned()),
                None => found.push(pair.to_owned()),
            }
        }
    }
    let decoded: Vec<String> = found
        .iter()
        .filter_map(|text| {
            percent_encoding::percent_decode_str(&text.replace('+', " ")).decode_utf8().ok().map(|text| text.into_owned())
        })
        .collect();
    found.extend(decoded);
    found.retain(|text| text.chars().count() >= SECRET_MIN_CHARS);
    found.sort_by_key(|text| std::cmp::Reverse(text.len()));
    found.dedup();
    found
}

/// 一个条件框里的词：逗号（全角半角）、顿号、换行分开，去掉空白和空项，转成小写。
pub(crate) fn terms(text: &str) -> Vec<String> {
    text.split([',', '，', '、', '\n'])
        .map(str::trim)
        .filter(|term| !term.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// 这封邮件满不满足条件。已发送的一律不算。
pub(crate) fn matches(conditions: &ForwardConditions, mail: &MailRow) -> bool {
    if mail.kind == FolderKind::Sent {
        return false;
    }
    if conditions.verification_only && mail.code.is_none() && mail.link.is_none() {
        return false;
    }
    let hit = |rule: &str, fields: &[String]| {
        let terms = terms(rule);
        terms.is_empty() || terms.iter().any(|term| fields.iter().any(|field| field.contains(term.as_str())))
    };
    let recipients: Vec<String> = mail
        .recipients
        .iter()
        .flatten()
        .map(|recipient| recipient.address.to_lowercase())
        .chain(std::iter::once(mail.email.to_lowercase()))
        .collect();
    let recipient_terms = terms(&conditions.recipient);
    hit(&conditions.sender, &[mail.sender.to_lowercase()])
        && hit(&conditions.subject, &[mail.subject.to_lowercase()])
        && (recipient_terms.is_empty()
            || recipient_terms.iter().any(|term| recipients.iter().any(|address| recipient_hits(term, address))))
}

/// 收件地址条件里的一个词：`*@域名` 要求域名正好相同（不认子域名）；其他词照旧按包含算，
/// 词是完整地址时它的加号变体也算（`box@example.com` 认 `box+shop@example.com`）。
fn recipient_hits(term: &str, address: &str) -> bool {
    match AddressMatch::parse(term) {
        Some(rule @ AddressMatch::Domain(_)) => rule.matches(address),
        Some(rule) => address.contains(term) || (alias::split(term).is_some() && rule.matches(address)),
        None => false,
    }
}

/// 邮件的指纹：所在邮箱、邮件时间、发件人、主题、验证码、验证链接，用本机主密钥派生的子密钥算
/// HMAC。不能用不带密钥的哈希：投递表里的指纹是明文，同一行能连回邮件的明文列，验证码又只有几位，
/// 拿到数据库的人枚举一遍就能绕过验证码的落库加密。
/// 不含文件夹和行号：邮件在收件箱和垃圾箱之间挪动、换了服务器标识重新入库，都还是同一封。
pub(crate) fn fingerprint(cipher: &Cipher, mail: &MailRow) -> String {
    let account = mail.account_id.to_string();
    let received = mail.received_at.to_string();
    cipher.digest(
        FINGERPRINT_CONTEXT,
        &[
            account.as_bytes(),
            received.as_bytes(),
            mail.sender.as_bytes(),
            mail.subject.as_bytes(),
            mail.code.as_deref().unwrap_or_default().as_bytes(),
            mail.link.as_deref().unwrap_or_default().as_bytes(),
        ],
    )
}

/// 邮件是寄给哪个地址的，和所在邮箱不同时才给：寄给别名、邮件列表的邮件写出来。
fn recipient_of(mail: &MailRow) -> Option<&str> {
    let mailbox = mail.email.to_lowercase();
    let all = mail.recipients.as_deref().unwrap_or_default();
    for kind in [RecipientKind::To, RecipientKind::Cc, RecipientKind::Delivered] {
        if let Some(found) = all
            .iter()
            .find(|recipient| recipient.kind == kind && !recipient.address.is_empty() && recipient.address.to_lowercase() != mailbox)
        {
            return Some(found.address.as_str());
        }
    }
    None
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(max).collect();
    cut.push('…');
    cut
}

/// 按 UTF-8 字节截断，不切开一个字。截过的末尾带省略号，总长仍不超过 `max`。
fn truncate_bytes(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max.saturating_sub('…'.len_utf8());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

/// 本机时区的邮件时间，精确到秒。
fn local_time(ms: i64) -> Option<String> {
    chrono::DateTime::from_timestamp_millis(ms)
        .filter(|at| ms > 0 && chrono::Datelike::year(at) <= 9999)
        .map(|at| at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string())
}

/// 给聊天机器人的那段文字。没有的行省掉。
fn message_text(rule: &str, mail: &MailRow, test: bool) -> String {
    let mut lines = vec![if test {
        format!("FreeMail 测试消息（规则：{rule}）")
    } else {
        format!("FreeMail 新邮件（规则：{rule}）")
    }];
    lines.push(match recipient_of(mail) {
        Some(address) => format!("收件邮箱：{}（寄给 {address}）", mail.email),
        None => format!("收件邮箱：{}", mail.email),
    });
    if !mail.sender.trim().is_empty() {
        lines.push(format!("发件人：{}", mail.sender));
    }
    let subject = mail.subject.trim();
    lines.push(format!(
        "主题：{}",
        if subject.is_empty() { "（无主题）".to_owned() } else { truncate_chars(subject, SUBJECT_MAX_CHARS) }
    ));
    if let Some(code) = &mail.code {
        lines.push(format!("验证码：{code}"));
    }
    if let Some(link) = &mail.link {
        lines.push(format!("验证链接：{link}"));
    }
    if let Some(at) = local_time(mail.received_at) {
        lines.push(format!("时间：{at}"));
    }
    truncate_bytes(&lines.join("\n"), TEXT_MAX_BYTES)
}

/// 按格式拼出实际要 POST 的地址和正文。只用列表上的信息，不发正文和附件。
pub(crate) fn compose(format: ForwardFormat, url: &str, rule: &str, mail: &MailRow, test: bool) -> (String, Value) {
    let text = message_text(rule, mail, test);
    match format {
        ForwardFormat::Json => (
            url.to_owned(),
            json!({
                "event": "mail.received",
                "test": test,
                "rule": rule,
                "mailbox": mail.email,
                "recipient": recipient_of(mail),
                "sender": mail.sender,
                "subject": mail.subject,
                "code": mail.code,
                "link": mail.link,
                "folder": mail.kind.as_str(),
                "receivedAt": rfc3339(mail.received_at),
                "receivedAtMs": mail.received_at,
                "text": text,
            }),
        ),
        ForwardFormat::Telegram => {
            // 会话写在地址的查询参数里；发的时候去掉查询串，放进正文。不用 parse_mode，免得转义出错
            let mut body = json!({ "text": text, "disable_web_page_preview": true });
            let mut post = url.to_owned();
            if let Ok(mut parsed) = Url::parse(url) {
                for (name, value) in parsed.query_pairs() {
                    if name == "chat_id" || name == "message_thread_id" {
                        body[name.as_ref()] = match value.parse::<i64>() {
                            Ok(number) => json!(number),
                            Err(_) => json!(value),
                        };
                    }
                }
                parsed.set_query(None);
                post = parsed.into();
            }
            (post, body)
        }
        ForwardFormat::Wecom => (url.to_owned(), json!({ "msgtype": "text", "text": { "content": text } })),
        // 飞书的文本消息会把 <at user_id="all"> 这类标签当成 @人：主题、发件人都来自外部邮件，
        // 不转义的话任何人发一封邮件就能借机器人在群里 @所有人。消息里没有要保留的标签，整段换掉
        ForwardFormat::Feishu => {
            (url.to_owned(), json!({ "msg_type": "text", "content": { "text": text.replace('<', "＜") } }))
        }
    }
}

/// 对方返回的内容做失败原因：网页不摘，空的说没内容。这里不截断：先截再去密钥的话，
/// 截断处半截的密钥认不出来，会留在结果里。由 `scrub` 去掉密钥以后再截。
fn excerpt(body: &str) -> String {
    let body = body.trim();
    if body.is_empty() {
        "对方没有返回内容".into()
    } else if body.starts_with('<') {
        "对方返回了一个网页，地址可能不对".into()
    } else {
        body.to_owned()
    }
}

/// 按格式判断对方收没收下。先看状态码（跳转算失败，不跟随），再看各家机器人自己的成败字段。
/// 失败时给出原因（还没去掉密钥，调用方要过一遍 `scrub`）。
pub(crate) fn judge(format: ForwardFormat, response: &HttpResponse) -> std::result::Result<(), String> {
    if (300..400).contains(&response.status) {
        return Err("对方要求跳转到别的地址，没有跟随".into());
    }
    let parsed: Option<Value> = serde_json::from_str(&response.body).ok();
    let text = |names: &[&str]| {
        parsed.as_ref().and_then(|value| {
            names.iter().find_map(|name| value.get(*name).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned))
        })
    };
    let number = |names: &[&str]| parsed.as_ref().and_then(|value| names.iter().find_map(|name| value.get(*name).and_then(Value::as_i64)));
    if !response.is_success() {
        return Err(text(&["description", "errmsg", "msg", "StatusMessage", "message", "error"])
            .unwrap_or_else(|| excerpt(&response.body)));
    }
    match format {
        ForwardFormat::Json => Ok(()),
        ForwardFormat::Telegram => match parsed.as_ref().and_then(|value| value.get("ok")).and_then(Value::as_bool) {
            Some(true) => Ok(()),
            Some(false) => Err(text(&["description"]).unwrap_or_else(|| "Telegram 没有接受这条消息".into())),
            None => Err("返回的不是 Telegram 机器人接口的应答，请检查地址".into()),
        },
        ForwardFormat::Wecom => match number(&["errcode"]) {
            Some(0) => Ok(()),
            Some(code) => Err(format!("{}（错误码 {code}）", text(&["errmsg"]).unwrap_or_else(|| "企业微信没有接受这条消息".into()))),
            None => Err("返回的不是企业微信机器人的应答，请检查地址".into()),
        },
        ForwardFormat::Feishu => match number(&["code", "StatusCode"]) {
            Some(0) => Ok(()),
            Some(code) => Err(format!(
                "{}（错误码 {code}）",
                text(&["msg", "StatusMessage"]).unwrap_or_else(|| "飞书没有接受这条消息".into())
            )),
            None => Err("返回的不是飞书机器人的应答，请检查地址".into()),
        },
    }
}

/// 写进结果之前整理失败原因：先把密钥片段换成 `****`，控制字符换成空格，最后才截到 160 个字。
pub(crate) fn scrub(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_owned();
    for secret in secrets {
        if !secret.is_empty() {
            out = out.replace(secret.as_str(), "****");
        }
    }
    let spaced: String = out.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    truncate_chars(&spaced.split_whitespace().collect::<Vec<_>>().join(" "), DETAIL_MAX_CHARS)
}

/// 测试消息用的样例邮件：发件人和验证码都是虚构的。
pub(crate) fn sample_mail(mailbox: &str, now: i64) -> MailRow {
    MailRow {
        id: 0,
        account_id: 0,
        email: mailbox.to_owned(),
        folder: "INBOX".into(),
        kind: FolderKind::Inbox,
        subject: "FreeMail 转发规则测试".into(),
        sender: "FreeMail <test@example.com>".into(),
        recipients: None,
        received_at: now,
        seen: false,
        code: Some("123456".into()),
        link: None,
        attachment_count: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::receive::Recipient;

    fn mail() -> MailRow {
        MailRow {
            id: 7,
            account_id: 3,
            email: "Box@Example.com".into(),
            folder: "INBOX".into(),
            kind: FolderKind::Inbox,
            subject: "Your Login Code".into(),
            sender: "Example Service <No-Reply@Service.Example>".into(),
            recipients: Some(vec![
                Recipient { name: String::new(), address: "alias@example.net".into(), kind: RecipientKind::To },
                Recipient { name: String::new(), address: "box@example.com".into(), kind: RecipientKind::Delivered },
            ]),
            received_at: 1_765_353_731_000,
            seen: true,
            code: Some("482913".into()),
            link: None,
            attachment_count: None,
        }
    }

    fn response(status: u16, body: &str) -> HttpResponse {
        HttpResponse { status, body: body.into(), retry_after: None }
    }

    /// 遮过的写法里不能有密钥里任何不短于 6 个字的片段。
    fn assert_hidden(masked: &str, secret: &str) {
        let chars: Vec<char> = secret.chars().collect();
        for start in 0..chars.len().saturating_sub(5) {
            let piece: String = chars[start..start + 6].iter().collect();
            assert!(!masked.contains(&piece), "遮过的地址 {masked} 里还有密钥片段 {piece}");
        }
    }

    #[test]
    fn 目标地址只认带主机的网页地址且报错不回显地址() -> Result<()> {
        let secret = "zq81-hidden-token-77";
        for raw in [
            String::new(),
            "   ".into(),
            format!("ftp://hooks.example.com/{secret}"),
            format!("http://?{secret}"),
            format!("hooks.example.com/{secret}"),
            format!("https://hooks.example.com/{secret}#frag"),
            format!("https://hooks.example.com/{secret}\n/next"),
            format!("https://hooks.example.com/a\tb/{secret}"),
            format!("https://hooks.example.com/{secret}?pad={}", "x".repeat(TARGET_MAX_BYTES)),
        ] {
            let error = validate_target(ForwardFormat::Json, &raw).unwrap_err().to_string();
            assert!(!error.contains(secret), "{error}");
        }
        // Telegram 缺 chat_id、企业微信缺 key
        let telegram = format!("https://api.telegram.org/bot123456:{secret}/sendMessage");
        let error = validate_target(ForwardFormat::Telegram, &telegram).unwrap_err().to_string();
        assert!(error.contains("chat_id") && !error.contains(secret), "{error}");
        assert!(validate_target(ForwardFormat::Telegram, &format!("{telegram}?chat_id=")).is_err());
        let wecom = "https://qyapi.weixin.qq.com/cgi-bin/webhook/send";
        let error = validate_target(ForwardFormat::Wecom, wecom).unwrap_err().to_string();
        assert!(error.contains("key"), "{error}");
        assert!(validate_target(ForwardFormat::Wecom, &format!("{wecom}?key={secret}")).is_ok());

        // 合格的地址整理一下原样给回来；自建的机器人接口和本机地址都可以
        assert_eq!(
            validate_target(ForwardFormat::Telegram, &format!("  {telegram}?chat_id=-100123 "))?,
            format!("{telegram}?chat_id=-100123")
        );
        assert_eq!(validate_target(ForwardFormat::Json, "HTTP://Hooks.Example.com")?, "http://hooks.example.com/");
        assert!(validate_target(ForwardFormat::Telegram, "http://127.0.0.1:8081/bot1:x/sendMessage?chat_id=5").is_ok());
        assert!(validate_target(ForwardFormat::Feishu, "https://open.feishu.cn/open-apis/bot/v2/hook/abc").is_ok());
        Ok(())
    }

    #[test]
    fn 四种格式的地址遮住密钥部分() {
        let token = "AAH9xk2-qwerty_Example";
        let telegram = format!("https://api.telegram.org/bot123456:{token}/sendMessage?chat_id=-100123");
        let masked = mask_target(ForwardFormat::Telegram, &telegram);
        assert_eq!(masked, "https://api.telegram.org/bot123456:****/sendMessage?chat_id=-100123");
        assert_hidden(&masked, token);

        let key = "693a91f6-7xxx-4bc4-97a0-0ec2sifa5aaa";
        let wecom = format!("https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key={key}");
        let masked = mask_target(ForwardFormat::Wecom, &wecom);
        assert_eq!(masked, "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=693a****");
        assert_hidden(&masked, key);

        let hook = "2f0d8c6e-1b2a-4c3d-9e8f-abcdefabcdef";
        let feishu = format!("https://open.feishu.cn/open-apis/bot/v2/hook/{hook}");
        let masked = mask_target(ForwardFormat::Feishu, &feishu);
        assert_eq!(masked, "https://open.feishu.cn/open-apis/bot/v2/hook/2f0d****");
        assert_hidden(&masked, hook);
        // 短的令牌整段遮住
        assert_eq!(mask_target(ForwardFormat::Feishu, "https://open.feishu.cn/hook/abc"), "https://open.feishu.cn/hook/****");

        let (user, pass, path, query) = ("robot-user", "pw-secret-1", "Zm9vYmFyYmF6cXV4MTIz", "tk-value-9988");
        let json = format!("http://{user}:{pass}@hooks.example.com:8080/v1/{path}/in?token={query}&flag");
        let masked = mask_target(ForwardFormat::Json, &json);
        assert_eq!(
            masked,
            "http://****:****@hooks.example.com:8080/v1/****/****?token=tk-v****&****",
            "通用格式第一段以后的路径都遮住；短的用户名整个遮住；没有值的参数也可能是密钥"
        );
        for secret in [user, pass, path, query] {
            assert_hidden(&masked, secret);
        }
        // 遮掉的片段都能拿来去掉报错里的密钥
        let secrets = secrets_of(ForwardFormat::Json, &json);
        for secret in [user, pass, path, query, "flag"] {
            assert!(secrets.iter().any(|found| found == secret), "{secret} 不在 {secrets:?} 里");
        }

        // Zapier 这类地址的密钥是两段不长的数字和字母，主机照常显示
        let zapier = "https://hooks.zapier.com/hooks/catch/1234567/abcdefg/";
        let masked = mask_target(ForwardFormat::Json, zapier);
        assert_eq!(masked, "https://hooks.zapier.com/hooks/****/****/****/");
        for secret in ["1234567", "abcdefg"] {
            assert_hidden(&masked, secret);
            assert!(secrets_of(ForwardFormat::Json, zapier).contains(&secret.to_owned()), "{secret}");
        }
        // 短的查询参数整个遮住，不留前四个字
        let short = "https://ntfy.example.com/alerts?auth=abc123xyz";
        assert_eq!(mask_target(ForwardFormat::Json, short), "https://ntfy.example.com/alerts?auth=****");
        assert!(secrets_of(ForwardFormat::Json, short).contains(&"abc123xyz".to_owned()));
        // 太短的值不当成密钥去报错里找，免得误删正常的字
        assert!(secrets_of(ForwardFormat::Json, "https://hooks.example.com/in?a=1&b=xyz").is_empty());
        let secrets = secrets_of(ForwardFormat::Telegram, &telegram);
        assert!(secrets.contains(&token.to_owned()) && !secrets.iter().any(|s| s.contains("-100123")), "{secrets:?}");
        assert!(secrets_of(ForwardFormat::Wecom, &wecom).contains(&key.to_owned()));
        assert!(secrets_of(ForwardFormat::Feishu, &feishu).contains(&hook.to_owned()));
        assert_eq!(mask_target(ForwardFormat::Json, "不是地址"), "****");
    }

    #[test]
    fn 条件同时满足且框内任一词命中() {
        let mail = mail();
        let all = ForwardConditions::default();
        assert!(matches(&all, &mail), "空条件匹配一切");

        let when = |sender: &str, subject: &str, recipient: &str| {
            matches(&ForwardConditions { sender: sender.into(), subject: subject.into(), recipient: recipient.into(), verification_only: false }, &mail)
        };
        // 不分大小写；逗号、全角逗号、顿号、换行分词，命中任一即可
        assert!(when("NO-REPLY@service", "", ""));
        assert!(when("nobody, service.example", "", ""));
        assert!(when("nobody，other\n service.EXAMPLE ", "", ""));
        assert!(when("", "注册、login", ""));
        assert!(!when("nobody", "", ""));
        assert!(when(" , ，\n", "", ""), "只有分隔符等于没填");
        // 不同的框要同时满足
        assert!(when("service", "code", ""));
        assert!(!when("service", "invoice", ""));
        // 收件地址看邮件头里的别名，也看收下这封邮件的邮箱本身
        assert!(when("", "", "ALIAS@example.net"));
        assert!(when("", "", "box@example.com"));
        let mut no_headers = mail.clone();
        no_headers.recipients = None;
        assert!(matches(&ForwardConditions { recipient: "box@".into(), ..Default::default() }, &no_headers));
        assert!(!matches(&ForwardConditions { recipient: "alias@".into(), ..Default::default() }, &no_headers));

        // 只要验证码或验证链接的
        let only = ForwardConditions { verification_only: true, ..Default::default() };
        assert!(matches(&only, &mail));
        let mut plain = mail.clone();
        plain.code = None;
        assert!(!matches(&only, &plain));
        plain.link = Some("https://service.example/verify?t=1".into());
        assert!(matches(&only, &plain));

        // 已发送的永远不转发
        let mut sent = mail.clone();
        sent.kind = FolderKind::Sent;
        assert!(!matches(&all, &sent));
    }

    #[test]
    fn 收件地址条件认整域和加号() {
        let to = |address: &str| {
            let mut row = mail();
            row.recipients = Some(vec![
                Recipient { name: String::new(), address: address.into(), kind: RecipientKind::To },
                Recipient { name: String::new(), address: "box@example.com".into(), kind: RecipientKind::Delivered },
            ]);
            row
        };
        let when = |rule: &str, row: &MailRow| matches(&ForwardConditions { recipient: rule.into(), ..Default::default() }, row);
        // *@域名：域名要正好相同，不认子域名，也不认只是开头相同的
        assert!(when("*@CatchAll.example", &to("shop@catchall.example")));
        assert!(when("nobody, *@catchall.example", &to("bank+2fa@catchall.example")));
        assert!(!when("*@catchall.example", &to("shop@sub.catchall.example")));
        assert!(!when("*@catchall.example", &to("shop@catchall.example.evil")));
        assert!(when("*@example.com", &to("shop@elsewhere.example")), "收下这封邮件的邮箱本身也算");
        // 完整地址认加号变体
        assert!(when("alias@example.net", &to("alias+shop@example.net")));
        assert!(when("box@example.com", &to("box+news@example.com")));
        assert!(!when("alias@example.net", &to("xalias+shop@example.net")));
        assert!(!when("first_last@example.net", &to("firstxlast@example.net")));
        // 原来的子串规则照旧
        assert!(when("shop@", &to("alias+shop@example.net")) && when("example.net", &to("alias@example.net")));
        assert!(when("ALIAS", &to("my-alias@example.org")));
        assert!(!when("other.example", &to("alias@example.net")));
    }

    #[test]
    fn 四种格式的消息内容() {
        let mail = mail();
        let (url, body) = compose(ForwardFormat::Json, "https://hooks.example.com/in", "验证码", &mail, false);
        assert_eq!(url, "https://hooks.example.com/in");
        assert_eq!(body["event"], "mail.received");
        assert_eq!(body["test"], false);
        assert_eq!(body["rule"], "验证码");
        assert_eq!(body["mailbox"], "Box@Example.com");
        assert_eq!(body["recipient"], "alias@example.net");
        assert_eq!(body["sender"], mail.sender);
        assert_eq!(body["subject"], "Your Login Code");
        assert_eq!(body["code"], "482913");
        assert!(body["link"].is_null());
        assert_eq!(body["folder"], "inbox");
        assert_eq!(body["receivedAt"], "2025-12-10T08:02:11Z");
        assert_eq!(body["receivedAtMs"], 1_765_353_731_000i64);
        let text = body["text"].as_str().unwrap();
        assert!(text.starts_with("FreeMail 新邮件（规则：验证码）\n收件邮箱：Box@Example.com（寄给 alias@example.net）\n"), "{text}");
        assert!(text.contains("\n验证码：482913\n") && text.contains("\n时间：2025-12-1") && !text.contains("验证链接"), "{text}");

        // Telegram：去掉查询串，会话编号放进正文
        let (url, body) = compose(
            ForwardFormat::Telegram,
            "https://api.telegram.org/bot1:tok/sendMessage?chat_id=-100123&message_thread_id=7&parse_mode=HTML",
            "验证码",
            &mail,
            false,
        );
        assert_eq!(url, "https://api.telegram.org/bot1:tok/sendMessage");
        assert_eq!(body["chat_id"], -100123);
        assert_eq!(body["message_thread_id"], 7);
        assert_eq!(body["disable_web_page_preview"], true);
        assert!(body.get("parse_mode").is_none());
        let (_, body) = compose(ForwardFormat::Telegram, "https://api.telegram.org/bot1:tok/sendMessage?chat_id=@channel", "r", &mail, false);
        assert_eq!(body["chat_id"], "@channel");

        // 企业微信：文字不超过 2048 字节，超长的主题截断
        let mut long = mail.clone();
        long.subject = "很长的主题".repeat(300);
        long.link = Some(format!("https://service.example/verify?t={}", "x".repeat(3000)));
        let (url, body) = compose(ForwardFormat::Wecom, "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=k", "r", &long, false);
        assert!(url.ends_with("?key=k"));
        assert_eq!(body["msgtype"], "text");
        let content = body["text"]["content"].as_str().unwrap();
        assert!(content.len() <= 2048 && content.ends_with('…'), "{}", content.len());
        assert!(!content.contains(&"很长的主题".repeat(41)), "主题应先截到 200 个字");

        // 飞书会把正文里的 <at> 标签当成 @人：外部邮件的主题不能借它 @所有人，其他格式照原样
        let mut mention = mail.clone();
        mention.subject = r#"<at user_id="all">所有人</at> 请点链接"#.into();
        mention.sender = r#"<at user_id="ou_x">某人</at> <a@example.com>"#.into();
        let (_, body) = compose(ForwardFormat::Feishu, "https://open.feishu.cn/open-apis/bot/v2/hook/x", "r", &mention, false);
        let text = body["content"]["text"].as_str().unwrap();
        assert!(!text.contains('<') && text.contains(r#"＜at user_id="all">所有人＜/at> 请点链接"#), "{text}");
        let (_, body) = compose(ForwardFormat::Wecom, "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=k", "r", &mention, false);
        assert!(body["text"]["content"].as_str().unwrap().contains(r#"<at user_id="all">"#));
        let (_, body) = compose(ForwardFormat::Telegram, "https://api.telegram.org/bot1:tok/sendMessage?chat_id=1", "r", &mention, false);
        assert!(body["text"].as_str().unwrap().contains(r#"<at user_id="all">"#));
        let (_, body) = compose(ForwardFormat::Json, "https://hooks.example.com/in", "r", &mention, false);
        assert_eq!(body["subject"], mention.subject);

        // 飞书：测试消息首行不同；没有验证码时不写那一行
        let mut quiet = mail.clone();
        quiet.code = None;
        quiet.recipients = None;
        let (_, body) = compose(ForwardFormat::Feishu, "https://open.feishu.cn/open-apis/bot/v2/hook/x", "r", &quiet, true);
        assert_eq!(body["msg_type"], "text");
        let text = body["content"]["text"].as_str().unwrap();
        assert!(text.starts_with("FreeMail 测试消息（规则：r）\n收件邮箱：Box@Example.com\n"), "{text}");
        assert!(!text.contains("验证码") && !text.contains("寄给"), "{text}");
        let (_, body) = compose(ForwardFormat::Json, "https://hooks.example.com/in", "r", &quiet, true);
        assert_eq!(body["test"], true);
        assert!(body["recipient"].is_null() && body["code"].is_null());
    }

    #[test]
    fn 按格式判断成败() {
        use ForwardFormat::*;
        assert!(judge(Json, &response(204, "")).is_ok());
        assert!(judge(Json, &response(200, "不是 JSON 也行")).is_ok());
        assert!(judge(Json, &response(302, "")).unwrap_err().contains("跳转"));
        assert!(judge(Telegram, &response(301, r#"{"ok":true}"#)).is_err(), "跳转一律算失败");

        assert!(judge(Telegram, &response(200, r#"{"ok":true,"result":{}}"#)).is_ok());
        assert_eq!(judge(Telegram, &response(200, r#"{"ok":false,"description":"Bad Request: chat not found"}"#)).unwrap_err(), "Bad Request: chat not found");
        assert!(judge(Telegram, &response(200, "<html>")).is_err());
        assert_eq!(judge(Telegram, &response(403, r#"{"ok":false,"description":"Forbidden: bot was blocked"}"#)).unwrap_err(), "Forbidden: bot was blocked");

        assert!(judge(Wecom, &response(200, r#"{"errcode":0,"errmsg":"ok"}"#)).is_ok());
        let error = judge(Wecom, &response(200, r#"{"errcode":93000,"errmsg":"invalid webhook url"}"#)).unwrap_err();
        assert!(error.contains("invalid webhook url") && error.contains("93000"), "{error}");
        assert!(judge(Wecom, &response(200, "{}")).is_err());

        assert!(judge(Feishu, &response(200, r#"{"code":0,"data":{},"msg":"success"}"#)).is_ok());
        assert!(judge(Feishu, &response(200, r#"{"Extra":null,"StatusCode":0,"StatusMessage":"success"}"#)).is_ok());
        let error = judge(Feishu, &response(200, r#"{"code":19021,"msg":"sign match fail"}"#)).unwrap_err();
        assert!(error.contains("sign match fail") && error.contains("19021"), "{error}");

        assert_eq!(judge(Json, &response(500, "")).unwrap_err(), "对方没有返回内容");
        assert!(judge(Json, &response(404, "<!doctype html><p>not found</p>")).unwrap_err().contains("网页"));

        // 摘要去掉密钥和控制字符，截到 160 个字
        let secrets = secrets_of(Json, "https://hooks.example.com/in?token=example-secret-42");
        let dirty = format!("bad token example-secret-42\r\n\u{7}{}", "长".repeat(300));
        let clean = scrub(&dirty, &secrets);
        assert!(!clean.contains("example-secret-42") && clean.starts_with("bad token **** 长"), "{clean}");
        assert!(!clean.chars().any(char::is_control));
        assert_eq!(clean.chars().count(), 161, "160 个字加省略号");
        // 编码过的写法也去掉
        let secrets = secrets_of(Json, "https://hooks.example.com/in?token=a%2Fsecret%20value");
        assert_eq!(scrub("echo a/secret value and a%2Fsecret%20value", &secrets), "echo **** and ****");

        // 对方在纯文本报错里把长令牌回显好几次：先去掉密钥再截断，截断处不会留下半截令牌
        let token = "ahovcjqxelszgnuwbmtpkdyfriaeohvcjqxelszgnuwbmtpkdyfriaeohvcjqxel";
        assert_eq!(token.len(), 64);
        let url = format!("https://hooks.example.com/in?token={token}");
        let echoed = format!("POST /in?token={token} rejected; ").repeat(5);
        let detail = judge(Json, &response(401, &echoed)).unwrap_err();
        let clean = scrub(&detail, &secrets_of(Json, &url));
        assert_hidden(&clean, token);
        assert!(clean.starts_with("POST /in?token=**** rejected;"), "{clean}");
        assert!(clean.chars().count() <= 161, "{clean}");
    }

    #[test]
    fn 指纹不随文件夹和行号变且离不开本机主密钥() {
        let cipher = Cipher::from_key(&[1; 32]).unwrap();
        let fingerprint = |mail: &MailRow| fingerprint(&cipher, mail);
        let mail = mail();
        let mut moved = mail.clone();
        moved.id = 99;
        moved.folder = "Junk".into();
        moved.kind = FolderKind::Junk;
        moved.seen = false;
        moved.recipients = None;
        assert_eq!(fingerprint(&mail), fingerprint(&moved));
        assert_eq!(fingerprint(&mail).len(), 64);
        // 换了主密钥，同一封邮件的指纹就不一样：只有数据库、没有主密钥时没法枚举验证码去对指纹
        assert_ne!(fingerprint(&mail), super::fingerprint(&Cipher::from_key(&[2; 32]).unwrap(), &mail));
        for change in [
            |m: &mut MailRow| m.account_id = 4,
            |m: &mut MailRow| m.received_at += 1000,
            |m: &mut MailRow| m.subject.push('!'),
            |m: &mut MailRow| m.sender.push('!'),
            |m: &mut MailRow| m.code = Some("111111".into()),
            |m: &mut MailRow| m.link = Some("https://service.example/v".into()),
        ] {
            let mut other = mail.clone();
            change(&mut other);
            assert_ne!(fingerprint(&mail), fingerprint(&other));
        }
    }
}
