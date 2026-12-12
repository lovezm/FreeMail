//! 本地 API：让本机或同一网络里的脚本读邮件。读邮件只用 GET；打开开关后，带访问密钥的脚本可以用 POST 领取和标记邮箱。
//!
//! 这里只管"拿到一个请求，给出一个应答"：验证、找邮箱、读本机缓存、按需触发一次增量收取。
//! 不碰套接字，监听端口由外壳负责，所以全部规则都能脱离网络测试。
//!
//! 验证只有一把"访问密钥"：
//! - 请求带访问密钥本身，可以读所有邮箱；
//! - 请求带某个邮箱的单独令牌，只能读这一个邮箱。单独令牌是
//!   `HMAC-SHA256(密钥 = 访问密钥, 内容 = 小写的邮箱地址)` 的小写十六进制。
//!   地址是别名、加号地址或域名地址时，令牌按请求里写的那个地址算，只能读寄给它的邮件；
//!   `*@域名` 的令牌能读这个邮箱里寄到整个域名的邮件。
//!
//! 令牌放在查询参数 `token` 或请求头 `Authorization: Bearer` 里。完整说明见 `docs/local-api.md`。
//!
//! 领取（`/api/accounts/claim`）和标记（`/api/accounts/used`）两个写接口默认关闭，只认访问密钥本身，
//! 不验证模式下一律拒绝；参数只能写在地址里，写错一律 400，免得悄悄领错号。

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt;
use futures::future::{BoxFuture, Shared};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Sha256;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;

use crate::alias::Via;
use crate::model::{Account, AccountState, now_ms};
use crate::receive::{
    FolderKind, FolderView, MailFilter, MailRow, MailScope, ReceiveFolders, RecipientKind, Wanted, address_part,
    normalize_sender_address,
};
use crate::secrets::{hex, unhex};
use crate::service::watch::{WAIT_LOOKBACK_MS, WAIT_POLL, WAIT_TICK};
use crate::service::{Core, ListState};
use crate::store::Claim;
use crate::take::{NoneReason, Shortage, TakeRange};
use crate::{Error, Result};

pub const DEFAULT_HOST: &str = "0.0.0.0";
pub const DEFAULT_PORT: u16 = 18765;
/// 访问密钥的长度范围。太短的密钥可以被穷举出来。
const KEY_LENGTH: std::ops::RangeInclusive<usize> = 16..=128;
/// 列表接口一次最多返回多少封。
const LIST_LIMIT: usize = 100;
const LIST_DEFAULT: usize = 20;
/// 带 `refresh=1` 的请求最多等收取这么久；到时间还没收完就先返回本机已有的邮件，收取在后台继续。
const REFRESH_WAIT: Duration = Duration::from_secs(20);
/// 同一个邮箱在这段时间内收取过，就不再重复收取。
const REFRESH_INTERVAL: Duration = Duration::from_secs(10);
/// 由接口触发、同时进行的收取数上限。批量脚本会同时等几十个邮箱的验证码，太小了轮不过来。
const REFRESH_PARALLEL: usize = 16;
/// 带 `wait` 的请求最多等这么多秒。
pub const WAIT_LIMIT: usize = 60;
/// 同一个邮箱同时最多这么多个请求在等新邮件。等待的请求一直占着连接，不限的话一个邮箱的令牌就能把连接名额占满。
const WAITERS_PER_MAILBOX: usize = 4;
/// 附件清单还不知道时，联网补清单最多等这么久。
const ATTACHMENT_WAIT: Duration = Duration::from_secs(20);
/// 补清单失败以后这么久之内不再联网补，直接给出上次的原因。
/// 脚本不带 wait 轮询一封升级前的旧邮件时，不会每一轮都去登录一次（反复登录还可能让服务器把账号锁住）。
const FILL_BACKOFF: Duration = Duration::from_secs(120);
/// 本地 API 能下载的单个附件上限。
pub const API_ATTACHMENT_LIMIT: u64 = 100 * 1024 * 1024;
/// 同时下载的附件数上限：从取回到发完都占着一个名额。
const API_DOWNLOADS: usize = 4;
const LEGACY_ATTACHMENTS: &str = "这封邮件来自旧版缓存，重新收取这个邮箱后才能看附件";

/// 领取一个未用邮箱（同时标为已用）。
pub const CLAIM_PATH: &str = "/api/accounts/claim";
/// 把邮箱标为已用或取消已用。
pub const USED_PATH: &str = "/api/accounts/used";

/// 这个路径该用的请求方法：两个写接口只认 POST，其余只认 GET。外壳据此写 405 应答的 Allow 头。
pub fn allowed_method(path: &str) -> &'static str {
    if matches!(path, CLAIM_PATH | USED_PATH) { "POST" } else { "GET" }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LocalApiAuth {
    /// 每个请求都要带访问密钥或邮箱的单独令牌
    Token,
    /// 不验证：能连上端口的人都能读所有邮箱
    None,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalApiSettings {
    pub enabled: bool,
    /// 监听的 IP 地址。`0.0.0.0` 表示所有网卡，`127.0.0.1` 表示只有本机能连。
    pub host: String,
    pub port: u16,
    pub auth: LocalApiAuth,
    /// 访问密钥。改成不验证时也保留着，切回来还是原来那把。
    pub key: String,
    /// 允许带访问密钥的脚本领取和标记邮箱（POST）。默认关闭；不验证时强制关闭。
    /// 旧版本存下的设置里没有这一项，读出来是关闭：解析失败会被当成解密失败，整份设置连同访问密钥都会被换掉
    #[serde(default)]
    pub allow_claim: bool,
}

impl LocalApiSettings {
    /// 第一次使用时的设置：关闭、监听所有网卡、要求令牌，带一把随机生成的访问密钥。
    pub fn fresh() -> Result<Self> {
        Ok(Self {
            enabled: false,
            host: DEFAULT_HOST.into(),
            port: DEFAULT_PORT,
            auth: LocalApiAuth::Token,
            key: generate_key()?,
            allow_claim: false,
        })
    }

    /// 检查并整理用户填写的设置。
    pub fn validated(mut self) -> Result<Self> {
        let host = self.host.trim();
        let ip = if host.eq_ignore_ascii_case("localhost") {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        } else {
            host.trim_start_matches('[').trim_end_matches(']').parse().map_err(|_| {
                Error::Invalid("监听地址要填 IP 地址：0.0.0.0 表示所有网卡，127.0.0.1 表示仅本机".into())
            })?
        };
        self.host = ip.to_string();
        if self.port == 0 {
            return Err(Error::Invalid("端口要在 1 到 65535 之间".into()));
        }
        self.key = self.key.trim().to_owned();
        let plain = |b: u8| b.is_ascii_alphanumeric() || b"-._~".contains(&b);
        if !KEY_LENGTH.contains(&self.key.len()) || !self.key.bytes().all(plain) {
            return Err(Error::Invalid(format!(
                "访问密钥要 {} 到 {} 位，只能用字母、数字和 - . _ ~",
                KEY_LENGTH.start(),
                KEY_LENGTH.end()
            )));
        }
        // 领取和标记只认访问密钥本身：不验证时没有密钥可认，开关一并关掉，换回验证令牌时要重新打开
        if self.auth == LocalApiAuth::None {
            self.allow_claim = false;
        }
        Ok(self)
    }

    /// 要监听的地址。
    pub fn addr(&self) -> Result<SocketAddr> {
        let ip: IpAddr = self.host.parse().map_err(|_| Error::Invalid("监听地址不是 IP 地址".into()))?;
        Ok(SocketAddr::new(ip, self.port))
    }
}

/// 随机生成一把访问密钥（32 位十六进制，128 位随机数）。
pub fn generate_key() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| Error::Protocol("生成访问密钥失败".into()))?;
    Ok(hex(&bytes))
}

/// 某个邮箱的单独令牌：`HMAC-SHA256(访问密钥, 小写邮箱)` 的小写十六进制。
pub fn mailbox_token(key: &str, email: &str) -> String {
    hex(&mac(key, &[normalize(email).as_bytes()]).finalize().into_bytes())
}

fn mac(key: &str, parts: &[&[u8]]) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).expect("HMAC 接受任意长度的密钥");
    for part in parts {
        mac.update(part);
    }
    mac
}

fn normalize(email: &str) -> String {
    email.trim().to_lowercase()
}

/// 令牌能读多大范围。
#[derive(Debug, PartialEq, Eq)]
enum Access {
    /// 所有邮箱
    All,
    /// 只有请求里写的那个邮箱
    Mailbox,
}

/// 核对令牌。比较都走 HMAC 的定长比较，耗时不随"对了几位"变化。
fn check_token(key: &str, token: Option<&str>, email: Option<&str>) -> Option<Access> {
    let token = token?.trim();
    // 访问密钥本身：两边各算一次 HMAC 再比，避免直接逐字节比较
    let expected = mac(key, &[b"key:", key.as_bytes()]).finalize().into_bytes();
    if mac(key, &[b"key:", token.as_bytes()]).verify_slice(&expected).is_ok() {
        return Some(Access::All);
    }
    let tag = unhex(token)?;
    mac(key, &[email?.as_bytes()]).verify_slice(&tag).ok().map(|_| Access::Mailbox)
}

/// 外壳从网络上读到的一个请求。
#[derive(Clone, Debug, Default)]
pub struct ApiRequest {
    pub method: String,
    pub path: String,
    /// 问号后面的原始查询串
    pub query: Option<String>,
    pub authorization: Option<String>,
    pub host: Option<String>,
    pub origin: Option<String>,
    /// 请求头 `Sec-Fetch-Site`：浏览器用它说明请求是谁发起的
    pub fetch_site: Option<String>,
    /// 请求带了请求体（Content-Length 大于 0，或者带 Transfer-Encoding）。只有写接口看它：参数要写在地址里
    pub has_body: bool,
}

/// 应答：状态码加一个 JSON 对象。对象里总有 `ok`，失败时还有 `error`。
#[derive(Debug, PartialEq)]
pub struct ApiResponse {
    pub status: u16,
    pub body: Value,
}

fn fail(status: u16, code: &str, message: impl Into<String>) -> ApiResponse {
    ApiResponse { status, body: json!({ "ok": false, "error": { "code": code, "message": message.into() } }) }
}

fn done(mut body: Value) -> ApiResponse {
    body["ok"] = json!(true);
    ApiResponse { status: 200, body }
}

fn bad(message: impl Into<String>) -> ApiResponse {
    fail(400, "bad_request", message)
}

struct Query(Vec<(String, String)>);

impl Query {
    fn parse(raw: Option<&str>) -> Self {
        Self(url::form_urlencoded::parse(raw.unwrap_or_default().as_bytes()).into_owned().collect())
    }

    /// 同名参数只认第一个；空值当作没写。
    fn get(&self, name: &str) -> Option<&str> {
        self.0.iter().find(|(key, _)| key == name).map(|(_, value)| value.trim()).filter(|value| !value.is_empty())
    }

    /// 有参数名和 `name` 只差大小写（英文字母）、又不是它本身的。读接口不拒绝不认识的参数，写错大小写会悄悄变成不筛选
    fn miscased(&self, name: &str) -> bool {
        self.0.iter().any(|(key, _)| key != name && key.eq_ignore_ascii_case(name))
    }

    fn number(
        &self,
        name: &str,
        default: usize,
        range: std::ops::RangeInclusive<usize>,
    ) -> std::result::Result<usize, ApiResponse> {
        match self.get(name) {
            None => Ok(default),
            Some(text) => text
                .parse()
                .ok()
                .filter(|n| range.contains(n))
                .ok_or_else(|| bad(format!("{name} 要是 {} 到 {} 的整数", range.start(), range.end()))),
        }
    }

    fn flag(&self, name: &str) -> std::result::Result<bool, ApiResponse> {
        match self.get(name) {
            None | Some("0" | "false") => Ok(false),
            Some("1" | "true") => Ok(true),
            Some(_) => Err(bad(format!("{name} 只能是 1 或 0"))),
        }
    }

    /// 写接口的参数要写得一丝不差：出现不认识的参数名、同名参数写了几次、值为空或全是空白，都回 400。
    /// 读接口宽松（空值当作没写、多余的参数忽略），写接口这样会悄悄领错号。报错不回显请求里的参数名和值
    fn strict(&self, allowed: &[&str]) -> std::result::Result<(), ApiResponse> {
        let mut seen = HashSet::new();
        for (name, value) in &self.0 {
            if !allowed.contains(&name.as_str()) || !seen.insert(name.as_str()) || value.trim().is_empty() {
                return Err(bad(format!(
                    "这个接口只认 {} 这几个参数，每个只能写一次，而且不能是空值",
                    allowed.join("、")
                )));
            }
        }
        Ok(())
    }

    /// 三态开关：没写或空值是 `None`（不限），写法和 `flag` 认的一致，写错时报错不回显请求里的值。
    fn choice(&self, name: &str) -> std::result::Result<Option<bool>, ApiResponse> {
        match self.get(name) {
            None => Ok(None),
            Some("1" | "true") => Ok(Some(true)),
            Some("0" | "false") => Ok(Some(false)),
            Some(_) => Err(bad(format!("{name} 只能是 1 或 0"))),
        }
    }
}

/// `Authorization: Bearer 令牌` 里的令牌。
fn bearer(header: Option<&str>) -> Option<&str> {
    let (scheme, token) = header?.trim().split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then(|| token.trim())
}

/// 请求头 `Host` 是不是 IP 地址或 localhost。
///
/// 不验证令牌时靠它挡住"DNS 重绑定"：恶意网页把自己的域名解析到本机地址后，
/// 浏览器会把它当成同源来读应答，但请求头里的 `Host` 仍然是那个域名。
fn host_is_literal(host: Option<&str>) -> bool {
    let Some(host) = host.map(str::trim) else { return false };
    let name = match host.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or_default(),
        None => match host.rsplit_once(':') {
            Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
            _ => host,
        },
    };
    name.eq_ignore_ascii_case("localhost") || name.parse::<IpAddr>().is_ok()
}

/// 请求里的 `email` 对应到本机的哪个账号。
struct Mailbox {
    account: Account,
    /// 传入的是别名、加号地址或整域登记的地址时，只看寄给它的邮件（可以是 `*@域名`）
    alias: Option<String>,
    /// 是靠哪一条认出来的，写进应答的 `via`
    via: Via,
}

/// 依次看登录账号、别名簿里登记的地址、加号地址、整域登记，见 `Store::resolve_address`。
fn find_mailbox(core: &Core, email: &str) -> Result<Option<Mailbox>> {
    Ok(core
        .resolve_address(email)?
        .map(|(account, found)| Mailbox { account, alias: found.recipient, via: found.via }))
}

fn mail_json(row: &MailRow) -> Value {
    let list = |kind: RecipientKind| match &row.recipients {
        // 升级前收下来的旧邮件还不知道收件人
        None => Value::Null,
        Some(all) => all
            .iter()
            .filter(|r| r.kind == kind)
            .map(|r| json!({ "name": r.name, "address": r.address }))
            .collect(),
    };
    let date = crate::receive::rfc3339(row.received_at);
    json!({
        "id": row.id,
        "account": row.email,
        "folder": match row.kind { FolderKind::Inbox => "inbox", FolderKind::Junk => "junk", FolderKind::Sent => "sent" },
        "subject": row.subject,
        "from": row.sender,
        // "名字 <地址>" 里的地址；本来就只有地址时原样返回。只拆不校验，取值和以前一样：
        // 发件人是纯地址或规范的「名字 <地址>」时原样传回 fromAddress 参数能找到这封，只有名字或写法不规范时不一定
        "fromAddress": address_part(&row.sender),
        "to": list(RecipientKind::To),
        "cc": list(RecipientKind::Cc),
        "date": date,
        "timestamp": row.received_at,
        "seen": row.seen,
        // 从主题和正文里认出的验证码、验证链接；没认出是 null
        "code": row.code,
        "link": row.link,
        // 附件个数（不含内嵌图片）；null 表示还不知道（升级前收下来的邮件，打开一次或全量收取后补上）
        "attachmentCount": row.attachment_count,
    })
}

/// `since` 参数：毫秒时间戳。小于 1e11 的数按秒算（秒到公元 5138 年才有这么大，毫秒在 1973 年就超过了）。
fn since_ms(text: &str) -> Option<i64> {
    let stamp: i64 = text.parse().ok().filter(|stamp| *stamp >= 0)?;
    Some(if stamp < 100_000_000_000 { stamp * 1000 } else { stamp })
}

/// 附件清单的 JSON；补不上是 null 并说明原因。
fn attachments_json(list: Result<crate::service::AttachmentList>, id: i64, email: &str) -> (Value, Option<String>) {
    match list {
        Ok(list) if list.state == ListState::Legacy => (Value::Null, Some(LEGACY_ATTACHMENTS.into())),
        Ok(list) => {
            let items = list
                .items
                .iter()
                .map(|item| {
                    let url = url::form_urlencoded::Serializer::new(String::new())
                        .append_pair("email", email)
                        .append_pair("id", &id.to_string())
                        .append_pair("part", &item.part)
                        .finish();
                    json!({
                        "part": item.part,
                        "name": item.name,
                        "fileName": item.file_name,
                        "type": item.mime,
                        "size": item.size,
                        "approxSize": item.approx,
                        "inline": item.inline,
                        "kind": item.kind,
                        "url": format!("/api/attachment?{url}"),
                    })
                })
                .collect();
            (items, None)
        }
        Err(error) => (Value::Null, Some(error.to_string())),
    }
}

/// 附件应答的 `Content-Disposition`：一律按附件下载。`filename` 是只含字母、数字和 `._-()` 的 ASCII 备用名，
/// `filename*` 是 UTF-8 百分号编码的原名。主名里一个字母数字都不剩时备用名改成 `attachment` 加扩展名。
pub fn content_disposition(file_name: &str) -> String {
    const ATTR: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'!')
        .remove(b'#')
        .remove(b'$')
        .remove(b'&')
        .remove(b'+')
        .remove(b'-')
        .remove(b'.')
        .remove(b'^')
        .remove(b'_')
        .remove(b'`')
        .remove(b'|')
        .remove(b'~');
    let ascii: String = file_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || "._-()".contains(c) { c } else { '_' })
        .collect();
    let (stem, ext) = match ascii.rfind('.') {
        Some(at) if at > 0 => ascii.split_at(at),
        _ => (ascii.as_str(), ""),
    };
    let fallback = if stem.chars().any(|c| c.is_ascii_alphanumeric()) { ascii.clone() } else { format!("attachment{ext}") };
    format!(
        "attachment; filename=\"{fallback}\"; filename*=UTF-8''{}",
        percent_encoding::utf8_percent_encode(file_name, ATTR)
    )
}

/// 附件应答的 `Content-Type`：类型名不合规时一律 application/octet-stream。
pub fn content_type(mime: &str) -> String {
    let token = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$&-^_.+".contains(&b));
    match mime.split_once('/') {
        Some((ty, subtype)) if token(ty) && token(subtype) => mime.to_ascii_lowercase(),
        _ => "application/octet-stream".into(),
    }
}

/// `/api/attachment` 取到的文件：外壳把它当应答体发出去，`path` 丢掉时临时文件随之删除。
/// `permit` 是同时下载的名额，要跟着应答体走到发完或连接断开，不然不读应答的客户端能堆起大量临时文件。
#[derive(Debug)]
pub struct ApiFile {
    pub content_type: String,
    pub content_disposition: String,
    pub len: u64,
    pub path: tempfile::TempPath,
    pub permit: OwnedSemaphorePermit,
}

/// 补清单最近一次失败：邮件编号 → 时间和原因；登录不上按账号记，这个邮箱的旧邮件都先不去补。
#[derive(Default)]
struct FillFailures {
    mails: HashMap<i64, (Instant, Error)>,
    accounts: HashMap<i64, (Instant, Error)>,
}

/// 把记下的错误再给一次（错误本身不能复制）。
fn replay(error: &Error) -> Error {
    match error {
        Error::Auth(message) => Error::Auth(message.clone()),
        Error::Invalid(message) => Error::Invalid(message.clone()),
        Error::Network(message) => Error::Network(message.clone()),
        Error::NotFound => Error::NotFound,
        other => Error::Protocol(other.to_string()),
    }
}

/// 由外壳提供：对一个账号做一次增量收取，以及领取、标记要用到的两件事。
/// 后两个方法故意不给默认实现，免得忘了接。
pub trait MailRefresher: Send + Sync {
    /// 返回的任务会被放到后台跑完，即使发起它的请求已经等到超时返回了。
    fn refresh(&self, account: Account, folders: ReceiveFolders) -> BoxFuture<'static, std::result::Result<(), String>>;
    /// 现在正在检测的账号编号（快照）。领取时跳过它们，和界面取号的口径一致
    fn probing(&self) -> HashSet<i64>;
    /// 领取或标记改了已用标记以后调用，让界面刷新侧栏
    fn accounts_changed(&self);
}

type Outcome = std::result::Result<(), String>;

enum Slot {
    Running(Shared<BoxFuture<'static, Outcome>>),
    Finished { at: Instant, outcome: Outcome },
}

/// 本地 API 的运行状态：记着每个邮箱最近一次由接口触发的收取，用来合并和限制重复的收取。
pub struct LocalApi {
    /// 键是账号编号加"是不是已发送"
    slots: Arc<Mutex<HashMap<(i64, bool), Slot>>>,
    permits: Arc<Semaphore>,
    /// 同时下载附件的名额
    downloads: Arc<Semaphore>,
    /// 补附件清单最近的失败，见 `FILL_BACKOFF`
    fill_failures: Mutex<FillFailures>,
    /// 每个账号有几个请求正在等新邮件
    waiting: Arc<Mutex<HashMap<i64, usize>>>,
    /// 现在的毫秒时间戳。测试里换成固定的时间
    now: fn() -> i64,
}

impl Default for LocalApi {
    fn default() -> Self {
        Self {
            slots: Arc::default(),
            permits: Arc::new(Semaphore::new(REFRESH_PARALLEL)),
            downloads: Arc::new(Semaphore::new(API_DOWNLOADS)),
            fill_failures: Mutex::default(),
            waiting: Arc::default(),
            now: now_ms,
        }
    }
}

/// 一个正在等新邮件的请求占着的名额；请求结束或被中断时放开。
struct Waiting {
    counts: Arc<Mutex<HashMap<i64, usize>>>,
    account: i64,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let mut counts = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = counts.get_mut(&self.account) {
            *count -= 1;
            if *count == 0 {
                counts.remove(&self.account);
            }
        }
    }
}

/// 过了请求方法、来源和主机检查之后拿到的东西。令牌在这里只是取出来，还没核对。
struct Gate {
    open: bool,
    query: Query,
    token: Option<String>,
    email: Option<String>,
}

/// 所有接口共用的几项检查：请求方法、Origin、Sec-Fetch-Site、不验证时的 Host。
fn gate(settings: &LocalApiSettings, request: &ApiRequest) -> std::result::Result<Gate, ApiResponse> {
    let allowed = allowed_method(&request.path);
    if !request.method.eq_ignore_ascii_case(allowed) {
        let message = if allowed == "GET" { "只支持 GET 请求" } else { "这个接口只支持 POST 请求" };
        return Err(fail(405, "method_not_allowed", message));
    }
    // 浏览器里的网页脚本跨站请求时会带 Origin；这个接口是给脚本和命令行用的
    if request.origin.is_some() {
        return Err(fail(403, "forbidden", "不接受网页脚本发来的请求"));
    }
    // 网页里的图片、链接这类跨站请求不带 Origin，但浏览器会注明来自别的站点。
    // 不拦的话，不验证令牌时任意网页都能悄悄触发一次收取。直接在地址栏里打开不受影响
    if request.fetch_site.as_deref().is_some_and(|site| !matches!(site.trim(), "none" | "same-origin")) {
        return Err(fail(403, "forbidden", "不接受从别的网页发起的请求"));
    }
    let open = settings.auth == LocalApiAuth::None;
    if open && !host_is_literal(request.host.as_deref()) {
        return Err(fail(403, "forbidden", "不验证令牌时只能用 IP 地址或 localhost 访问"));
    }
    let query = Query::parse(request.query.as_deref());
    let token = bearer(request.authorization.as_deref()).or_else(|| query.get("token")).map(str::to_owned);
    // 查询串里的加号按惯例是空格；邮箱地址里不会有空格，所以没转义的 user+tag@ 也认
    let email = query.get("email").map(|email| normalize(&email.replace(' ', "+")));
    Ok(Gate { open, query, token, email })
}

fn denied() -> ApiResponse {
    fail(401, "unauthorized", "缺少令牌，或令牌不对")
}

/// 核对令牌、找到请求里的邮箱。先验令牌，再看邮箱在不在：没有令牌的人探不出本机有哪些邮箱。
fn mailbox_of(core: &Core, settings: &LocalApiSettings, gate: &Gate) -> std::result::Result<(Mailbox, String), Reply> {
    if !gate.open && check_token(&settings.key, gate.token.as_deref(), gate.email.as_deref()).is_none() {
        return Err(denied().into());
    }
    let Some(email) = gate.email.clone().filter(|e| e.contains('@') && e.len() <= 254) else {
        return Err(bad("请用 email 参数给出完整的邮箱地址").into());
    };
    let Some(mailbox) = find_mailbox(core, &email)? else {
        return Err(fail(404, "not_found", "FreeMail 里没有这个邮箱。如果它是别名，请先在别名簿里登记").into());
    };
    Ok((mailbox, email))
}

/// `/api/accounts`：邮箱清单，可按分组、状态和是否已用筛选。调用前已经核对过访问密钥本身。
///
/// 先查参数的写法（400），再查分组在不在（404）；报错都不回显请求里的值。
/// 不输出代理、登录名、最近一次出错和收取失败的原文这类内容；已用只给是不是，不给标记时刻。
fn account_list(core: &Core, query: &Query) -> std::result::Result<ApiResponse, Reply> {
    let status = match query.get("status") {
        None => None,
        Some(text) => {
            Some(AccountState::parse(text).map_err(|_| bad("status 只能是 new、ok、auth_required 或 error"))?)
        }
    };
    let ungrouped = query.flag("ungrouped")?;
    // 1 只要已用的，0 只要未用的，没写不限
    let used = query.choice("used")?;
    let groups = core.list_groups()?;
    // 分组条件：None 不限，Some(None) 只要未分组的，Some(Some(编号)) 只要这个分组。
    // 分组名在库里是 COLLATE NOCASE UNIQUE（只折叠英文字母），这里用同样的比对，保证最多对上一个
    let wanted: Option<Option<i64>> = match (query.get("group"), ungrouped) {
        (Some(_), true) => return Ok(bad("group 和 ungrouped=1 不能同时用")),
        (Some(name), false) => match groups.iter().find(|g| g.name.trim().eq_ignore_ascii_case(name)) {
            Some(group) => Some(Some(group.id)),
            None => return Ok(fail(404, "not_found", "FreeMail 里没有这个分组")),
        },
        (None, true) => Some(None),
        (None, false) => None,
    };
    let names: HashMap<i64, &str> = groups.iter().map(|g| (g.id, g.name.as_str())).collect();
    let unread = core.mail_unread_counts()?;
    let aliases = core.alias_list()?;
    let accounts: Vec<Value> = core
        .list_accounts()?
        .iter()
        .filter(|account| wanted.is_none_or(|group| account.group_id == group))
        .filter(|account| status.is_none_or(|state| account.state == state))
        .filter(|account| used.is_none_or(|want| account.used_at.is_some() == want))
        .map(|account| {
            let owned: Vec<_> = aliases.iter().filter(|a| a.account_id == account.id).collect();
            json!({
                "email": account.email,
                "aliases": owned.iter().map(|a| a.address.as_str()).collect::<Vec<_>>(),
                "aliasDetails": owned
                    .iter()
                    .map(|a| json!({ "address": a.address, "kind": a.kind, "note": a.note }))
                    .collect::<Vec<_>>(),
                // 未分组是 null
                "group": account.group_id.and_then(|id| names.get(&id).copied()),
                "status": account.state.as_str(),
                "note": account.note,
                "autoReceive": account.auto_receive,
                // 有没有在界面上标为已用
                "used": account.used_at.is_some(),
                // 收件箱加垃圾箱里没读的，不含已发送
                "unread": unread.get(&account.id).copied().unwrap_or(0),
                // 上次成功收取的时刻（毫秒时间戳），没成功过是 null
                "lastReceiveOkAt": account.last_receive_ok_at,
            })
        })
        .collect();
    Ok(done(json!({ "accounts": accounts })))
}

fn no_group() -> ApiResponse {
    fail(404, "not_found", "FreeMail 里没有这个分组")
}

/// 领取不到时的 409：说明原因，另带原因、范围里的邮箱数和各原因的计数，不列地址。
fn none_available(shortage: &Shortage) -> ApiResponse {
    let message = match shortage.reason {
        NoneReason::Empty => "这个范围里没有邮箱".to_owned(),
        NoneReason::AllUsed => format!("这个范围里全部 {} 个邮箱都已用过", shortage.total),
        NoneReason::NotReady => {
            "这个范围里没有能直接用的未用邮箱：都在待检测、正在检测、状态异常或最近一次收取失败".to_owned()
        }
    };
    let mut response = fail(409, "none_available", message);
    response.body["reason"] = json!(shortage.reason.as_str());
    response.body["total"] = json!(shortage.total);
    response.body["counts"] = json!(shortage.counts);
    response
}

/// `/api/accounts/claim`：在范围里按侧栏顺序领取一个未用邮箱，同时标为已用。调用前已经核对过访问密钥、开关和参数名。
///
/// 范围：`group=分组名`（比对和 `/api/accounts` 一致）、`ungrouped=1`，都不写是全部邮箱。
fn claim_account(core: &Core, query: &Query, refresher: &dyn MailRefresher) -> std::result::Result<ApiResponse, Reply> {
    let ungrouped = query.flag("ungrouped")?;
    let groups = core.list_groups()?;
    let range = match (query.get("group"), ungrouped) {
        (Some(_), true) => return Ok(bad("group 和 ungrouped=1 不能同时用")),
        (Some(name), false) => match groups.iter().find(|g| g.name.trim().eq_ignore_ascii_case(name)) {
            Some(group) => TakeRange::Group(Some(group.id)),
            None => return Ok(no_group()),
        },
        (None, true) => TakeRange::Group(None),
        (None, false) => TakeRange::All,
    };
    // 别名先读好：领到以后再出错的话，号已经领走了，脚本却不知道是哪一个
    let aliases = core.alias_list()?;
    let claim = match core.claim_account(range, &refresher.probing()) {
        // 分组在领取开始以后才删掉：不落到未分组里领错号
        Err(Error::NotFound) => return Ok(no_group()),
        other => other?,
    };
    match claim {
        Claim::Taken(claimed) => {
            refresher.accounts_changed();
            let group = claimed.group_id.and_then(|id| groups.iter().find(|g| g.id == id)).map(|g| g.name.as_str());
            let owned: Vec<&str> =
                aliases.iter().filter(|a| a.account_id == claimed.id).map(|a| a.address.as_str()).collect();
            Ok(done(json!({ "email": claimed.email, "group": group, "aliases": owned })))
        }
        Claim::None(shortage) => Ok(none_available(&shortage)),
    }
}

/// `/api/accounts/used?email=…&used=1|0`：把一个邮箱标为已用或取消。只认邮箱本身的地址，不认别名；
/// 标为已用时保留第一次的时刻。调用前已经核对过访问密钥、开关和参数名。
fn mark_used(core: &Core, gate: &Gate, query: &Query, refresher: &dyn MailRefresher) -> std::result::Result<ApiResponse, Reply> {
    let used = match query.get("used") {
        Some("1" | "true") => true,
        Some("0" | "false") => false,
        _ => return Ok(bad("请用 used=1 标为已用，或 used=0 取消")),
    };
    let Some(email) = gate.email.as_deref().filter(|e| e.contains('@') && e.len() <= 254) else {
        return Ok(bad("请用 email 参数给出完整的邮箱地址"));
    };
    let not_found = || fail(404, "not_found", "FreeMail 里没有这个邮箱；这里只认邮箱本身的地址，不认别名");
    let Some(account) = core.find_account_by_email(email)? else {
        return Ok(not_found());
    };
    match core.set_accounts_used(&[account.id], used) {
        Ok(_) => {}
        // 账号在这中间被删了
        Err(Error::Invalid(_)) => return Ok(not_found()),
        Err(error) => return Err(error.into()),
    }
    refresher.accounts_changed();
    Ok(done(json!({ "email": account.email, "used": used })))
}

impl LocalApi {
    /// 处理一个请求。任何情况下都给出应答，不会把内部错误原样抛给调用方。
    pub async fn handle(
        &self,
        core: &Core,
        settings: &LocalApiSettings,
        request: &ApiRequest,
        refresher: &dyn MailRefresher,
    ) -> ApiResponse {
        match self.respond(core, settings, request, refresher).await {
            Ok(response) | Err(Reply::Early(response)) => response,
            Err(Reply::Failed(Error::Invalid(message))) => bad(message),
            Err(Reply::Failed(Error::NotFound)) => fail(404, "not_found", "没有找到对应的数据"),
            Err(Reply::Failed(error)) => fail(500, "internal", error.to_string()),
        }
    }

    async fn respond(
        &self,
        core: &Core,
        settings: &LocalApiSettings,
        request: &ApiRequest,
        refresher: &dyn MailRefresher,
    ) -> std::result::Result<ApiResponse, Reply> {
        let gate = gate(settings, request)?;
        let (open, query, token) = (gate.open, &gate.query, gate.token.as_deref());

        match request.path.as_str() {
            "/" | "/api" | "/api/health" => Ok(done(json!({
                "name": "FreeMail",
                "version": env!("CARGO_PKG_VERSION"),
                "auth": if open { "none" } else { "token" },
            }))),
            path @ (CLAIM_PATH | USED_PATH) => {
                if open {
                    return Ok(fail(403, "forbidden", "不验证令牌时不能领取或标记邮箱；需要时请改用令牌验证"));
                }
                // 先验访问密钥再看开关：没有密钥的人探不出开关开没开
                if check_token(&settings.key, token, None) != Some(Access::All) {
                    return Ok(denied());
                }
                if !settings.allow_claim {
                    return Ok(fail(
                        403,
                        "forbidden",
                        "领取和标记邮箱没有打开：请在 FreeMail 的「本地 API 服务」设置里打开「允许脚本领取和标记邮箱」",
                    ));
                }
                if request.has_body {
                    return Ok(bad("参数要写在地址里，这个接口不读请求体"));
                }
                if path == CLAIM_PATH {
                    query.strict(&["token", "group", "ungrouped"])?;
                    claim_account(core, query, refresher)
                } else {
                    query.strict(&["token", "email", "used"])?;
                    mark_used(core, &gate, query, refresher)
                }
            }
            "/api/accounts" => {
                if open {
                    return Ok(fail(403, "forbidden", "不验证令牌时不提供邮箱清单；需要清单请改用令牌验证"));
                }
                // 先验令牌再看参数：没有令牌的人探不出本机有哪些分组
                if check_token(&settings.key, token, None) != Some(Access::All) {
                    return Ok(denied());
                }
                account_list(core, query)
            }
            path @ ("/api/mails" | "/api/mails/latest" | "/api/mail" | "/api/code" | "/api/link") => {
                let (mailbox, email) = mailbox_of(core, settings, &gate)?;
                let (view, folders) = match query.get("folder").unwrap_or("all") {
                    "all" => (FolderView::All, ReceiveFolders::Incoming),
                    "inbox" => (FolderView::Inbox, ReceiveFolders::Incoming),
                    "junk" => (FolderView::Junk, ReceiveFolders::Incoming),
                    "sent" => (FolderView::Sent, ReceiveFolders::Sent),
                    _ => return Ok(bad("folder 只能是 all、inbox、junk 或 sent")),
                };
                // 别名簿说的是"寄到这个地址的邮件在哪个邮箱里收"，只管收进来的邮件。
                // 不然 `*@域名` 的令牌能读到用户发给整个域名的全部发件；也不为它去收取已发送
                if mailbox.alias.is_some() && view == FolderView::Sent {
                    return Ok(bad("别名、加号地址和域名地址只能读收到的邮件，folder 不能是 sent"));
                }
                let scope = MailScope::Accounts { ids: vec![mailbox.account.id] };
                let alias = mailbox.alias.as_deref();
                let mut body = json!({ "email": email, "account": mailbox.account.email, "via": mailbox.via.as_str() });

                if path == "/api/mail" {
                    let Some(id) = query.get("id").and_then(|id| id.parse::<i64>().ok()) else {
                        return Ok(bad("请用 id 参数给出邮件编号"));
                    };
                    // 编号必须属于这个邮箱；email 是别名、加号地址或域名地址时，还必须是寄给它的
                    let Some(row) = core.mail_row_for(mailbox.account.id, alias, id)? else {
                        return Ok(fail(404, "not_found", "这个邮箱里没有这封邮件"));
                    };
                    body["mail"] = self.full_mail_json(core, &row, &email).await?;
                    return Ok(done(body));
                }

                let started = Instant::now();
                let since = match query.get("since") {
                    None => None,
                    Some(text) => Some(since_ms(text).ok_or_else(|| bad("since 要是毫秒时间戳"))?),
                };
                // 两个专门的接口要什么是定死的，has 只对列表和最新一封起作用
                let has = match (path, query.get("has")) {
                    ("/api/code", _) => Some(Wanted::Code),
                    ("/api/link", _) => Some(Wanted::Link),
                    (_, None) => None,
                    (_, Some("code")) => Some(Wanted::Code),
                    (_, Some("link")) => Some(Wanted::Link),
                    _ => return Ok(bad("has 只能是 code 或 link")),
                };
                // 读接口不拒绝未知参数，写成 fromaddress 会悄悄变成不筛选：单独拦下。
                // 这几项都在收取和等待之前查，写错时马上报错，不先去收取、也不占等待名额；报错不回显请求里的值
                if query.miscased("fromAddress") {
                    return Ok(bad("参数名是 fromAddress，大小写要一致"));
                }
                // 查询串里的加号按惯例是空格，地址里不会有空格：和 email 参数一样换回来（bounce+xxx@ 这类地址）
                let from_address = query.get("fromAddress").map(|text| text.replace(' ', "+"));
                if let Some(address) = &from_address {
                    if query.get("from").is_some() {
                        return Ok(bad("from 和 fromAddress 不能同时用"));
                    }
                    if normalize_sender_address(address).is_none() {
                        return Ok(bad("fromAddress 要是一个完整的发件地址，例如 no-reply@example.com"));
                    }
                }
                let mut filter = MailFilter {
                    recipient: alias,
                    sender: query.get("from"),
                    sender_address: from_address.as_deref(),
                    subject: query.get("subject"),
                    after: since,
                    newer_than: None,
                    has,
                    ..MailFilter::default()
                };

                if path == "/api/mails" {
                    if query.flag("refresh")? {
                        body["refresh"] = self.refresh(&mailbox.account, folders, refresher, REFRESH_INTERVAL, REFRESH_WAIT).await;
                    }
                    let limit = query.number("limit", LIST_DEFAULT, 1..=LIST_LIMIT)?;
                    let offset = query.number("offset", 0, 0..=i32::MAX as usize)?;
                    let page = core.mail_search(&scope, view, &filter, offset, limit)?;
                    body["total"] = json!(page.total);
                    body["offset"] = json!(offset);
                    body["limit"] = json!(limit);
                    body["mails"] = page.items.iter().map(mail_json).collect();
                    return Ok(done(body));
                }

                // 余下三个接口都是"取符合条件的最新一封"，可以用 wait 等它出现
                let wait = Duration::from_secs(query.number("wait", 0, 0..=WAIT_LIMIT)? as u64);
                let _waiting = match wait.is_zero() {
                    true => None,
                    false => Some(self.wait_slot(mailbox.account.id).ok_or_else(|| {
                        fail(429, "too_many_requests", "这个邮箱已经有好几个请求在等新邮件，请等它们结束再试")
                    })?),
                };
                // 没说从什么时候算起：只认这个请求到达以后才收下来的新邮件。
                // "以后才收下来"看编号；"新"看邮件时间，否则积压的旧邮件这时候下载下来也会被当成新的
                let unanchored = !wait.is_zero() && since.is_none();
                if unanchored {
                    filter.newer_than = Some(core.last_mail_id()?);
                    filter.after = Some((self.now)() - WAIT_LOOKBACK_MS);
                }
                if query.flag("refresh")? {
                    // 要等新邮件时，先收取的这一次也不能超出等待的时限
                    let patience = if wait.is_zero() { REFRESH_WAIT } else { REFRESH_WAIT.min(wait) };
                    body["refresh"] = self.refresh(&mailbox.account, folders, refresher, REFRESH_INTERVAL, patience).await;
                }
                let deadline = started + wait;
                let mut gave_up = false;
                let newest = loop {
                    if let Some(row) = core.mail_search(&scope, view, &filter, 0, 1)?.items.into_iter().next() {
                        break Some(row);
                    }
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() || gave_up {
                        break None;
                    }
                    // 收取可能很慢，而要等的那封邮件往往在它结束之前就已经存进来了：
                    // 所以每次最多陪它等一拍，然后回到开头看一眼本机
                    let report = self.refresh(&mailbox.account, folders, refresher, WAIT_POLL, left.min(WAIT_TICK)).await;
                    match report["status"].as_str() {
                        Some("done" | "timeout") => {}
                        // 登录不上这类问题重试也没用，反复登录还可能让服务器把账号锁住：看最后一眼就返回
                        Some("failed") => gave_up = true,
                        // 刚收过，或者同时收取的邮箱太多轮不到：过一拍再说
                        _ => tokio::time::sleep(WAIT_TICK.min(left)).await,
                    }
                    // 应答里说的是这段时间里收取得怎么样：成功收过一次以后，
                    // 后面那些"刚收过""还没收完"的状态不把它盖掉
                    let settled = body.get("refresh").is_some_and(|last| last["status"] == "done");
                    if !settled || matches!(report["status"].as_str(), Some("done" | "failed")) {
                        body["refresh"] = report;
                    }
                };
                if !wait.is_zero() {
                    body["waited"] = json!(started.elapsed().as_millis() as u64);
                }
                if unanchored && newest.is_none() {
                    // 这段时间收下来了符合条件、但时间太早的邮件：告诉调用方，免得它以为什么都没收到。
                    // 那些如果其实是新邮件，说明这台电脑的时钟快了，改用 since 可以绕开
                    let skipped = core.mail_search(&scope, view, &MailFilter { after: None, ..filter }, 0, 1)?.total;
                    if skipped > 0 {
                        body["skipped"] = json!(skipped);
                    }
                }
                if path == "/api/mails/latest" {
                    body["mail"] = match newest {
                        Some(row) => self.full_mail_json(core, &row, &email).await?,
                        None => Value::Null,
                    };
                } else {
                    body["code"] = json!(newest.as_ref().and_then(|row| row.code.as_deref()));
                    body["link"] = json!(newest.as_ref().and_then(|row| row.link.as_deref()));
                    body["mail"] = newest.as_ref().map_or(Value::Null, mail_json);
                }
                Ok(done(body))
            }
            _ => Ok(fail(404, "not_found", "没有这个接口，可用的接口见 docs/local-api.md")),
        }
    }

    /// 下载附件（`/api/attachment?email=&id=&part=`）。令牌隔离和 `/api/mail` 完全一致；
    /// 内容按需经邮箱的代理取回、写进系统临时目录，外壳发完即删。出错时给出 JSON 应答。
    pub async fn attachment(
        &self,
        core: &Core,
        settings: &LocalApiSettings,
        request: &ApiRequest,
    ) -> std::result::Result<ApiFile, ApiResponse> {
        match self.attachment_file(core, settings, request).await {
            Ok(file) => Ok(file),
            Err(Reply::Early(response)) => Err(response),
            Err(Reply::Failed(error)) => Err(attachment_failure(error)),
        }
    }

    /// 一封邮件连同正文和附件清单。`email` 是请求里写的地址，附件的下载地址里用它。
    async fn full_mail_json(&self, core: &Core, row: &MailRow, email: &str) -> Result<Value> {
        let content = core.mail_content(row.id)?;
        let mut mail = mail_json(row);
        mail["text"] = json!(content.text);
        mail["html"] = json!(content.html);
        // 很大的邮件只缓存了开头一部分
        mail["complete"] = json!(content.complete);
        let list = self.attachment_list(core, row.account_id, row.id).await;
        let (attachments, error) = attachments_json(list, row.id, email);
        mail["attachments"] = attachments;
        if let Some(error) = error {
            mail["attachmentsError"] = json!(error);
        }
        Ok(mail)
    }

    /// 附件清单；还不知道时在 20 秒内联网补一次。补不上时记下原因，两分钟内再问直接给这个原因，不再联网。
    async fn attachment_list(&self, core: &Core, account: i64, id: i64) -> Result<crate::service::AttachmentList> {
        if let Some(list) = core.cached_attachments(id)? {
            return Ok(list);
        }
        if let Some(error) = self.recent_fill_failure(account, id) {
            return Err(error);
        }
        let result = match tokio::time::timeout(ATTACHMENT_WAIT, core.mail_attachments(id)).await {
            Ok(result) => result,
            Err(_) => Err(Error::Network("取附件清单超时，请稍后再试".into())),
        };
        let mut failures = self.fill_failures.lock().unwrap_or_else(|e| e.into_inner());
        match &result {
            Ok(_) => {
                failures.mails.remove(&id);
                failures.accounts.remove(&account);
            }
            Err(error) => {
                let now = Instant::now();
                failures.mails.retain(|_, (at, _)| at.elapsed() < FILL_BACKOFF);
                failures.accounts.retain(|_, (at, _)| at.elapsed() < FILL_BACKOFF);
                match error {
                    Error::Auth(_) => failures.accounts.insert(account, (now, replay(error))),
                    _ => failures.mails.insert(id, (now, replay(error))),
                };
            }
        }
        result
    }

    fn recent_fill_failure(&self, account: i64, id: i64) -> Option<Error> {
        let failures = self.fill_failures.lock().unwrap_or_else(|e| e.into_inner());
        let recent = |entry: Option<&(Instant, Error)>| entry.filter(|(at, _)| at.elapsed() < FILL_BACKOFF).map(|(_, error)| replay(error));
        recent(failures.accounts.get(&account)).or_else(|| recent(failures.mails.get(&id)))
    }

    async fn attachment_file(
        &self,
        core: &Core,
        settings: &LocalApiSettings,
        request: &ApiRequest,
    ) -> std::result::Result<ApiFile, Reply> {
        let gate = gate(settings, request)?;
        let (mailbox, _) = mailbox_of(core, settings, &gate)?;
        let Some(id) = gate.query.get("id").and_then(|id| id.parse::<i64>().ok()) else {
            return Err(bad("请用 id 参数给出邮件编号").into());
        };
        let Some(part) = gate.query.get("part").filter(|p| p.chars().count() <= 4096 && !p.chars().any(char::is_control)) else {
            return Err(bad("请用 part 参数给出附件编号（见单封邮件里 attachments 的 part）").into());
        };
        // 编号必须属于这个邮箱；email 是别名、加号地址或域名地址时，还必须是寄给它的收信
        if core.mail_row_for(mailbox.account.id, mailbox.alias.as_deref(), id)?.is_none() {
            return Err(fail(404, "not_found", "这个邮箱里没有这封邮件").into());
        }
        let list = self.attachment_list(core, mailbox.account.id, id).await?;
        if list.state == ListState::Legacy {
            return Err(fail(404, "not_found", LEGACY_ATTACHMENTS).into());
        }
        let Some(item) = list.items.iter().find(|item| item.part == part) else {
            return Err(fail(404, "not_found", "这封邮件里没有这个附件").into());
        };
        if item.kind == crate::attachment::AttachmentKind::Link {
            return Err(bad("云端附件暂不支持下载").into());
        }
        if item.size > API_ATTACHMENT_LIMIT {
            return Err(fail(413, "too_large", "附件超过 100 MiB，请在 FreeMail 里保存").into());
        }
        // 名额从开始取回占到发完：交给外壳的应答体，应答体被丢掉时才放开
        let Ok(permit) = self.downloads.clone().try_acquire_owned() else {
            return Err(fail(429, "too_many_requests", "同时下载的附件太多，请等前面的下完再试").into());
        };
        let file = core.attachment_to_temp(id, part, API_ATTACHMENT_LIMIT).await?;
        Ok(ApiFile {
            content_type: content_type(&file.view.mime),
            content_disposition: content_disposition(&file.view.file_name),
            len: file.bytes,
            path: file.path,
            permit,
        })
    }

    /// 给一个要等新邮件的请求占一个名额；这个邮箱等着的请求已经太多时返回 `None`。
    fn wait_slot(&self, account: i64) -> Option<Waiting> {
        let mut counts = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
        let count = counts.entry(account).or_default();
        if *count >= WAITERS_PER_MAILBOX {
            return None;
        }
        *count += 1;
        Some(Waiting { counts: self.waiting.clone(), account })
    }

    /// 对这个账号做一次增量收取，返回要写进应答的结果。
    ///
    /// 同一个邮箱正在收取时等那一次的结果；`interval` 之内收取过就不再收；同时进行的收取太多时也不收。
    /// 这几种情况都照常返回本机已有的邮件，只是在 `refresh.status` 里说明。最多等 `patience` 这么久。
    async fn refresh(
        &self,
        account: &Account,
        folders: ReceiveFolders,
        refresher: &dyn MailRefresher,
        interval: Duration,
        patience: Duration,
    ) -> Value {
        let key = (account.id, folders == ReceiveFolders::Sent);
        let running = {
            let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
            match slots.get(&key) {
                Some(Slot::Running(running)) => running.clone(),
                Some(Slot::Finished { at, outcome }) if at.elapsed() < interval => {
                    return match outcome {
                        Ok(()) => json!({ "status": "recent" }),
                        Err(error) => json!({ "status": "failed", "error": error }),
                    };
                }
                _ => {
                    let Ok(permit) = self.permits.clone().try_acquire_owned() else {
                        return json!({ "status": "busy" });
                    };
                    let job = refresher.refresh(account.clone(), folders);
                    let shared = self.slots.clone();
                    // 放到后台跑：发起它的请求等到超时返回后，收取照常做完
                    let task = tokio::spawn(async move {
                        let outcome = AssertUnwindSafe(job)
                            .catch_unwind()
                            .await
                            .unwrap_or_else(|_| Err("收取时程序内部出错".into()));
                        let finished = Slot::Finished { at: Instant::now(), outcome: outcome.clone() };
                        shared.lock().unwrap_or_else(|e| e.into_inner()).insert(key, finished);
                        drop(permit);
                        outcome
                    });
                    let running: Shared<BoxFuture<'static, Outcome>> =
                        async move { task.await.unwrap_or_else(|_| Err("收取任务被中止".into())) }.boxed().shared();
                    slots.insert(key, Slot::Running(running.clone()));
                    running
                }
            }
        };
        match tokio::time::timeout(patience, running).await {
            Ok(Ok(())) => json!({ "status": "done" }),
            Ok(Err(error)) => json!({ "status": "failed", "error": error }),
            Err(_) => json!({ "status": "timeout" }),
        }
    }
}

/// 下载附件出错时的应答。读写临时文件的错误只给固定说明：系统给的说明里带着临时文件的完整路径，
/// Windows 上还会带出本机用户名。
fn attachment_failure(error: Error) -> ApiResponse {
    match error {
        Error::Invalid(message) => bad(message),
        Error::NotFound => fail(404, "not_found", "没有找到对应的数据"),
        error @ (Error::Network(_) | Error::Protocol(_) | Error::Auth(_)) => fail(502, "upstream", error.to_string()),
        Error::Io(_) => fail(500, "internal", "读写临时文件失败，请检查系统临时目录的剩余空间"),
        error => fail(500, "internal", error.to_string()),
    }
}

/// `respond` 里提前结束的两种情况：已经有了要返回的应答，或者读本机数据出了错。
enum Reply {
    Early(ApiResponse),
    Failed(Error),
}

impl From<ApiResponse> for Reply {
    fn from(response: ApiResponse) -> Self {
        Self::Early(response)
    }
}

impl From<Error> for Reply {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

#[cfg(test)]
mod tests;
