//! 本地 API：让本机或同一网络里的脚本用一个 GET 请求读邮件。
//!
//! 这里只管"拿到一个请求，给出一个应答"：验证、找邮箱、读本机缓存、按需触发一次增量收取。
//! 不碰套接字，监听端口由外壳负责，所以全部规则都能脱离网络测试。
//!
//! 验证只有一把"访问密钥"：
//! - 请求带访问密钥本身，可以读所有邮箱；
//! - 请求带某个邮箱的单独令牌，只能读这一个邮箱。单独令牌是
//!   `HMAC-SHA256(密钥 = 访问密钥, 内容 = 小写的邮箱地址)` 的小写十六进制。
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

use crate::model::Account;
use crate::receive::{FolderKind, FolderView, MailRow, MailScope, ReceiveFolders, RecipientKind};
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
/// 由接口触发、同时进行的收取数上限。
const REFRESH_PARALLEL: usize = 4;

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
    /// 传入的是隐藏地址时，只看寄给它的邮件
    alias: Option<String>,
}

fn find_mailbox(core: &Core, email: &str) -> Result<Option<Mailbox>> {
    if let Some(account) = core.find_account_by_email(email)? {
        return Ok(Some(Mailbox { account, alias: None }));
    }
    for alias in core.apple_alias_list()? {
        if alias.address.eq_ignore_ascii_case(email) {
            return Ok(Some(Mailbox { account: core.get_account(alias.account_id)?, alias: Some(email.to_owned()) }));
        }
    }
    Ok(None)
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
    // 公元 9999 年以后的时间写不成通用的四位年份格式，当作没有可用的时间
    let date = chrono::DateTime::from_timestamp_millis(row.received_at)
        .filter(|at| row.received_at > 0 && chrono::Datelike::year(at) <= 9999)
        .map(|at| at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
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
    })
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
}

impl Default for LocalApi {
    fn default() -> Self {
        Self { slots: Arc::default(), permits: Arc::new(Semaphore::new(REFRESH_PARALLEL)) }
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
                let aliases = core.apple_alias_list()?;
                let accounts: Vec<Value> = core
                    .list_accounts()?
                    .iter()
                    .map(|account| {
                        let owned: Vec<&str> =
                            aliases.iter().filter(|a| a.account_id == account.id).map(|a| a.address.as_str()).collect();
                        json!({ "email": account.email, "aliases": owned })
                    })
                    .collect();
                Ok(done(json!({ "accounts": accounts })))
            }
            path @ ("/api/mails" | "/api/mails/latest" | "/api/mail") => {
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
                        "FreeMail 里没有这个邮箱。如果它是隐藏地址，请先在程序里把它关联到收件账号",
                    ));
                };
                let (view, folders) = match query.get("folder").unwrap_or("all") {
                    "all" => (FolderView::All, ReceiveFolders::Incoming),
                    "inbox" => (FolderView::Inbox, ReceiveFolders::Incoming),
                    "junk" => (FolderView::Junk, ReceiveFolders::Incoming),
                    "sent" => (FolderView::Sent, ReceiveFolders::Sent),
                    _ => return Ok(bad("folder 只能是 all、inbox、junk 或 sent")),
                };
                let scope = MailScope::Accounts { ids: vec![mailbox.account.id] };
                let alias = mailbox.alias.as_deref();
                let mut body = json!({ "email": email, "account": mailbox.account.email });

                if path == "/api/mail" {
                    let Some(id) = query.get("id").and_then(|id| id.parse::<i64>().ok()) else {
                        return Ok(bad("请用 id 参数给出邮件编号"));
                    };
                    // 编号必须属于这个邮箱；email 是隐藏地址时，还必须是寄给它的
                    let Some(row) = core.mail_row_for(mailbox.account.id, alias, id)? else {
                        return Ok(fail(404, "not_found", "这个邮箱里没有这封邮件"));
                    };
                    body["mail"] = full_mail_json(core, &row)?;
                    return Ok(done(body));
                }

                if query.flag("refresh")? {
                    body["refresh"] = self.refresh(&mailbox.account, folders, refresher).await;
                }
                if path == "/api/mails/latest" {
                    let newest = core.mail_list_for(&scope, view, alias, 0, 1)?.items.into_iter().next();
                    body["mail"] = match newest {
                        Some(row) => full_mail_json(core, &row)?,
                        None => Value::Null,
                    };
                    return Ok(done(body));
                }
                let limit = query.number("limit", LIST_DEFAULT, 1..=LIST_LIMIT)?;
                let offset = query.number("offset", 0, 0..=i32::MAX as usize)?;
                let page = core.mail_list_for(&scope, view, alias, offset, limit)?;
                body["total"] = json!(page.total);
                body["offset"] = json!(offset);
                body["limit"] = json!(limit);
                body["mails"] = page.items.iter().map(mail_json).collect();
                Ok(done(body))
            }
            _ => Ok(fail(404, "not_found", "没有这个接口，可用的接口见 docs/local-api.md")),
        }
    }

    /// 对这个账号做一次增量收取，返回要写进应答的结果。
    ///
    /// 同一个邮箱正在收取时等那一次的结果；刚收取过就不再收；同时进行的收取太多时也不收。
    /// 这几种情况都照常返回本机已有的邮件，只是在 `refresh.status` 里说明。
    async fn refresh(&self, account: &Account, folders: ReceiveFolders, refresher: &dyn MailRefresher) -> Value {
        let key = (account.id, folders == ReceiveFolders::Sent);
        let running = {
            let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
            match slots.get(&key) {
                Some(Slot::Running(running)) => running.clone(),
                Some(Slot::Finished { at, outcome }) if at.elapsed() < REFRESH_INTERVAL => {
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
        match tokio::time::timeout(REFRESH_WAIT, running).await {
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
