//! 本地 API：让本机或同一网络里的脚本用一个 GET 请求读邮件。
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

use std::collections::HashMap;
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
use tokio::sync::Semaphore;
use tokio::time::Instant;

use crate::alias::Via;
use crate::model::{Account, now_ms};
use crate::receive::{FolderKind, FolderView, MailFilter, MailRow, MailScope, ReceiveFolders, RecipientKind, Wanted};
use crate::secrets::{hex, unhex};
use crate::service::Core;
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
/// 等新邮件又没说从什么时候算起时，只认邮件时间在请求到达前这么久以内的。
/// 没有它的话，邮箱有积压时第一次收取下载下来的旧验证码也会被当成新的。留出几分钟是为了容忍本机时钟不准。
const WAIT_LOOKBACK_MS: i64 = 5 * 60 * 1000;
/// 等新邮件期间，同一个邮箱每隔这么久收取一次。
const WAIT_POLL: Duration = Duration::from_secs(5);
/// 等新邮件期间，每隔这么久看一眼本机有没有（别处触发的收取也可能把它收下来）。
const WAIT_TICK: Duration = Duration::from_secs(1);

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

/// "名字 <地址>" 里的地址；本来就只有地址时原样返回。
fn address_of(display: &str) -> &str {
    match display.trim().strip_suffix('>').and_then(|rest| rest.rsplit_once('<')) {
        Some((_, address)) => address.trim(),
        None => display.trim(),
    }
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
        "fromAddress": address_of(&row.sender),
        "to": list(RecipientKind::To),
        "cc": list(RecipientKind::Cc),
        "date": date,
        "timestamp": row.received_at,
        "seen": row.seen,
        // 从主题和正文里认出的验证码、验证链接；没认出是 null
        "code": row.code,
        "link": row.link,
    })
}

/// `since` 参数：毫秒时间戳。小于 1e11 的数按秒算（秒到公元 5138 年才有这么大，毫秒在 1973 年就超过了）。
fn since_ms(text: &str) -> Option<i64> {
    let stamp: i64 = text.parse().ok().filter(|stamp| *stamp >= 0)?;
    Some(if stamp < 100_000_000_000 { stamp * 1000 } else { stamp })
}

/// 一封邮件连同正文。
fn full_mail_json(core: &Core, row: &MailRow) -> Result<Value> {
    let content = core.mail_content(row.id)?;
    let mut mail = mail_json(row);
    mail["text"] = json!(content.text);
    mail["html"] = json!(content.html);
    // 很大的邮件只缓存了开头一部分
    mail["complete"] = json!(content.complete);
    Ok(mail)
}

/// 由外壳提供：对一个账号做一次增量收取。
pub trait MailRefresher: Send + Sync {
    /// 返回的任务会被放到后台跑完，即使发起它的请求已经等到超时返回了。
    fn refresh(&self, account: Account, folders: ReceiveFolders) -> BoxFuture<'static, std::result::Result<(), String>>;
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
        if !request.method.eq_ignore_ascii_case("GET") {
            return Ok(fail(405, "method_not_allowed", "只支持 GET 请求"));
        }
        // 浏览器里的网页脚本跨站请求时会带 Origin；这个接口是给脚本和命令行用的
        if request.origin.is_some() {
            return Ok(fail(403, "forbidden", "不接受网页脚本发来的请求"));
        }
        // 网页里的图片、链接这类跨站请求不带 Origin，但浏览器会注明来自别的站点。
        // 不拦的话，不验证令牌时任意网页都能悄悄触发一次收取。直接在地址栏里打开不受影响
        if request.fetch_site.as_deref().is_some_and(|site| !matches!(site.trim(), "none" | "same-origin")) {
            return Ok(fail(403, "forbidden", "不接受从别的网页发起的请求"));
        }
        let open = settings.auth == LocalApiAuth::None;
        if open && !host_is_literal(request.host.as_deref()) {
            return Ok(fail(403, "forbidden", "不验证令牌时只能用 IP 地址或 localhost 访问"));
        }
        let query = Query::parse(request.query.as_deref());
        let token = bearer(request.authorization.as_deref()).or_else(|| query.get("token"));
        // 查询串里的加号按惯例是空格；邮箱地址里不会有空格，所以没转义的 user+tag@ 也认
        let email = query.get("email").map(|email| normalize(&email.replace(' ', "+")));
        let denied = || fail(401, "unauthorized", "缺少令牌，或令牌不对");

        match request.path.as_str() {
            "/" | "/api" | "/api/health" => Ok(done(json!({
                "name": "FreeMail",
                "version": env!("CARGO_PKG_VERSION"),
                "auth": if open { "none" } else { "token" },
            }))),
            "/api/accounts" => {
                if open {
                    return Ok(fail(403, "forbidden", "不验证令牌时不提供邮箱清单；需要清单请改用令牌验证"));
                }
                if check_token(&settings.key, token, None) != Some(Access::All) {
                    return Ok(denied());
                }
                let aliases = core.alias_list()?;
                let accounts: Vec<Value> = core
                    .list_accounts()?
                    .iter()
                    .map(|account| {
                        let owned: Vec<_> = aliases.iter().filter(|a| a.account_id == account.id).collect();
                        json!({
                            "email": account.email,
                            "aliases": owned.iter().map(|a| a.address.as_str()).collect::<Vec<_>>(),
                            "aliasDetails": owned
                                .iter()
                                .map(|a| json!({ "address": a.address, "kind": a.kind, "note": a.note }))
                                .collect::<Vec<_>>(),
                        })
                    })
                    .collect();
                Ok(done(json!({ "accounts": accounts })))
            }
            path @ ("/api/mails" | "/api/mails/latest" | "/api/mail" | "/api/code" | "/api/link") => {
                // 先验令牌，再看邮箱在不在：没有令牌的人探不出本机有哪些邮箱
                if !open && check_token(&settings.key, token, email.as_deref()).is_none() {
                    return Ok(denied());
                }
                let Some(email) = email.filter(|e| e.contains('@') && e.len() <= 254) else {
                    return Ok(bad("请用 email 参数给出完整的邮箱地址"));
                };
                let Some(mailbox) = find_mailbox(core, &email)? else {
                    return Ok(fail(
                        404,
                        "not_found",
                        "FreeMail 里没有这个邮箱。如果它是别名，请先在别名簿里登记",
                    ));
                };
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
                    body["mail"] = full_mail_json(core, &row)?;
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
                let mut filter = MailFilter {
                    recipient: alias,
                    sender: query.get("from"),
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
                        Some(row) => full_mail_json(core, &row)?,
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
