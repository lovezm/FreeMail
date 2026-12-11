//! 分页收取指定文件夹，保留服务器返回的 HTML 和可读纯文本；写操作只提交一次。
pub(crate) mod attachments;
mod inline;
use std::{collections::HashSet, time::Duration};

use chrono::DateTime;
use serde::{Deserialize, de::DeserializeOwned};
use url::Url;

use crate::{
    Error, Result,
    http::HttpClient,
    receive::{
        FetchedMail, FolderKind, FolderListing, ReceiveFolders, RecipientKind, RemoteState, SyncHooks,
        collect_recipients, display_address,
    },
};

const BASE: &str = "https://graph.microsoft.com/v1.0/";
const SELECT: &str =
    "?$top=8&$select=id,subject,from,toRecipients,ccRecipients,receivedDateTime,isRead,body,hasAttachments";
/// 增量同步的轻量清单：只要标识、已读状态和收到的时间，一页取到接口允许的上限（1000）。
const LISTING: &str = "?$top=1000&$select=id,isRead,receivedDateTime";
/// 取单封邮件时要的字段，与全量收取一致。
const ONE: &str = "$select=id,subject,from,toRecipients,ccRecipients,receivedDateTime,isRead,body,hasAttachments";
const MAX_RETRIES: usize = 3;

fn graph_url(raw: &str) -> Result<Url> {
    // nextLink 由服务端返回。只向 Graph 的同源 HTTPS 接口附加令牌。
    Url::parse(raw)
        .ok()
        .filter(|u| {
            u.scheme() == "https"
                && u.host_str() == Some("graph.microsoft.com")
                && u.port().is_none()
                && u.username().is_empty()
                && u.password().is_none()
                && u.fragment().is_none()
                && u.path().starts_with("/v1.0/")
        })
        .ok_or_else(|| Error::Protocol("Graph 返回了无效的翻页地址".into()))
}

async fn get<T: DeserializeOwned>(http: &dyn HttpClient, token: &str, raw: &str) -> Result<T> {
    match get_optional(http, token, raw, false).await? {
        Some(value) => Ok(value),
        None => unreachable!("没有允许缺失时不会返回空"),
    }
}

/// `missing_ok` 为真时，资源不存在（404、410）返回 `None` 而不是报错。
async fn get_optional<T: DeserializeOwned>(
    http: &dyn HttpClient,
    token: &str,
    raw: &str,
    missing_ok: bool,
) -> Result<Option<T>> {
    graph_url(raw)?;
    for attempt in 0..=MAX_RETRIES {
        let r = http.get_bearer(raw, token).await?;
        match r.status {
            200 => {
                return serde_json::from_str(&r.body)
                    .map(Some)
                    .map_err(|_| Error::Protocol("Graph 返回的邮件或文件夹数据格式有误".into()));
            }
            404 | 410 if missing_ok => return Ok(None),
            401 | 403 => {
                return Err(Error::Auth(format!(
                    "Graph 收信授权无效或缺少读取权限（{}）",
                    r.status
                )));
            }
            429 | 503 if attempt < MAX_RETRIES => {
                let delay = r.retry_after.unwrap_or(1 << attempt);
                if delay > 60 {
                    return Err(Error::Network("Graph 要求稍后再试，请稍后重新收信".into()));
                }
                tokio::time::sleep(Duration::from_secs(delay)).await;
            }
            // 服务器那边的暂时故障，或者限流重试用完了：算网络错误，调用方可以过一会儿再试
            status if status >= 500 || status == 429 => {
                return Err(Error::Network(format!(
                    "微软服务暂时不可用（HTTP {status}），请稍后重新收信"
                )));
            }
            status => {
                return Err(Error::Protocol(format!(
                    "Graph 收信请求失败（HTTP {status}）"
                )));
            }
        }
    }
    unreachable!()
}

#[derive(Deserialize)]
struct Page {
    value: Vec<Message>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Message {
    id: String,
    subject: Option<String>,
    from: Option<Party>,
    // 接口可能省略这两项，也可能给出空值
    #[serde(default)]
    to_recipients: Option<Vec<Party>>,
    #[serde(default)]
    cc_recipients: Option<Vec<Party>>,
    received_date_time: String,
    is_read: bool,
    body: Option<Body>,
    /// 有没有附件（微软不算只有内嵌图片的）；接口没给时当作不知道
    #[serde(default)]
    has_attachments: Option<bool>,
}
#[derive(Deserialize)]
struct Party {
    // 个别条目可能没有这一项或是空值；缺了就当作没有地址，不能让整页邮件解析失败
    #[serde(rename = "emailAddress", default)]
    address: Option<Address>,
}
#[derive(Default, Deserialize)]
struct Address {
    name: Option<String>,
    address: Option<String>,
}
#[derive(Deserialize)]
struct Body {
    #[serde(rename = "contentType")]
    kind: String,
    content: String,
}
/// （接口里的文件夹名，缓存里的文件夹名，类型）
fn folder_table(folders: ReceiveFolders) -> &'static [(&'static str, &'static str, FolderKind)] {
    match folders {
        ReceiveFolders::Incoming => &[
            ("inbox", "收件箱", FolderKind::Inbox),
            ("junkemail", "垃圾邮件", FolderKind::Junk),
        ],
        ReceiveFolders::Sent => &[("sentitems", "已发送", FolderKind::Sent)],
    }
}

/// 把接口返回的一封邮件整理成缓存记录，并取回正文里引用的内嵌图片。
async fn convert(
    http: &dyn HttpClient,
    token: &str,
    msg: Message,
    label: &str,
    kind: FolderKind,
) -> Result<FetchedMail> {
    if msg.id.is_empty() {
        return Err(Error::Protocol("Graph 未返回有效邮件标识".into()));
    }
    let sender = msg
        .from
        .and_then(|r| r.address)
        .map(|a| {
            display_address(
                a.name.as_deref().unwrap_or_default(),
                a.address.as_deref().unwrap_or_default(),
            )
        })
        .unwrap_or_default();
    let party = |kind: RecipientKind| {
        move |r: Party| {
            let a = r.address.unwrap_or_default();
            (kind, a.name.unwrap_or_default(), a.address.unwrap_or_default())
        }
    };
    let recipients = collect_recipients(
        msg.to_recipients
            .unwrap_or_default()
            .into_iter()
            .map(party(RecipientKind::To))
            .chain(
                msg.cc_recipients
                    .unwrap_or_default()
                    .into_iter()
                    .map(party(RecipientKind::Cc)),
            ),
    );
    let (body, html, complete) = match msg.body {
        None => (String::new(), None, false),
        Some(b) if b.kind.eq_ignore_ascii_case("html") => (
            mail_parser::decoders::html::html_to_text(&b.content),
            Some(b.content),
            true,
        ),
        Some(b) if b.kind.eq_ignore_ascii_case("text") => (b.content, None, true),
        _ => return Err(Error::Protocol("Graph 返回了未知的正文类型".into())),
    };
    let received_at = DateTime::parse_from_rfc3339(&msg.received_date_time)
        .map_err(|_| Error::Protocol("Graph 邮件日期格式有误".into()))?
        .timestamp_millis();
    let (attachments, inline_images) =
        attachments::collect(http, token, &msg.id, html.as_deref(), msg.has_attachments).await;
    Ok(FetchedMail {
        folder: label.to_owned(),
        kind,
        remote_id: msg.id,
        subject: msg.subject.unwrap_or_default(),
        sender,
        recipients,
        received_at,
        seen: msg.is_read,
        body,
        html,
        complete,
        inline_images,
        attachments,
    })
}

#[derive(Deserialize)]
struct StatePage {
    value: Vec<State>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct State {
    id: String,
    is_read: bool,
    received_date_time: Option<String>,
}

/// 只收 `since`（毫秒）以后的邮件时附在地址后面的条件。
fn since_filter(since: Option<i64>) -> String {
    since
        .and_then(DateTime::from_timestamp_millis)
        .map(|since| format!("&$filter=receivedDateTime%20ge%20{}", since.format("%Y-%m-%dT%H:%M:%SZ")))
        .unwrap_or_default()
}

/// 清单里这封邮件是不是早于 `since`。看不出时间的当成在范围里，宁可多下载一封。
fn is_older(received: Option<&str>, since: Option<i64>) -> bool {
    match (received.and_then(|text| DateTime::parse_from_rfc3339(text).ok()), since) {
        (Some(received), Some(since)) => received.timestamp_millis() < since,
        _ => false,
    }
}

/// 只看最新的邮件时一次取多少封。整页都是本地没有的，说明新邮件可能不止这些，改回照常对账。
const NEWEST: usize = 50;

/// 增量：每个文件夹先取一份只含标识和已读状态的清单交给 `hooks.choose`，只下载它点名的邮件。
///
/// `choose` 收到的是这个文件夹的完整清单，返回要下载正文的邮件标识。给了 `since` 时，
/// 清单里会标出那以前的邮件（`older`）。`hooks.newest_only` 说只找新邮件时，只取最新的一页，
/// 不对账。返回值是这次处理过的文件夹名。
pub(crate) async fn sync_with<F>(
    http: &dyn HttpClient,
    token: impl Fn() -> F + Send,
    folders: ReceiveFolders,
    since: Option<i64>,
    hooks: &mut dyn SyncHooks,
    mut save: impl FnMut(&[FetchedMail]) -> Result<()> + Send,
) -> Result<Vec<String>>
where
    F: std::future::Future<Output = Result<String>> + Send,
{
    let mut present = Vec::new();
    for (well_known, label, kind) in folder_table(folders) {
        present.push((*label).to_owned());
        let mut wanted = None;
        if hooks.newest_only(label) {
            let url = format!(
                "{BASE}me/mailFolders/{well_known}/messages?$top={NEWEST}&$select=id,isRead,receivedDateTime&$orderby=receivedDateTime%20desc"
            );
            let page: StatePage = get(http, &token().await?, &url).await?;
            let mut candidates = Vec::with_capacity(page.value.len());
            let mut older = HashSet::new();
            for state in page.value {
                if state.id.is_empty() {
                    return Err(Error::Protocol("Graph 未返回有效邮件标识".into()));
                }
                if is_older(state.received_date_time.as_deref(), since) {
                    older.insert(state.id.clone());
                }
                candidates.push(state.id);
            }
            let picked = hooks.pick_new(label, &candidates, &older)?;
            if !(candidates.len() >= NEWEST && picked.len() == candidates.len()) {
                wanted = Some(picked);
            }
        }
        let wanted = match wanted {
            Some(wanted) => wanted,
            None => {
                let mut mails = Vec::new();
                let mut older = HashSet::new();
                let mut next = Some(format!("{BASE}me/mailFolders/{well_known}/messages{LISTING}"));
                let mut visited = HashSet::new();
                while let Some(raw) = next {
                    if !visited.insert(graph_url(&raw)?) {
                        return Err(Error::Protocol("Graph 返回了重复的翻页地址".into()));
                    }
                    let page: StatePage = get(http, &token().await?, &raw).await?;
                    for state in page.value {
                        if state.id.is_empty() {
                            return Err(Error::Protocol("Graph 未返回有效邮件标识".into()));
                        }
                        if is_older(state.received_date_time.as_deref(), since) {
                            older.insert(state.id.clone());
                        }
                        mails.push(RemoteState { remote_id: state.id, seen: state.is_read });
                    }
                    next = page.next;
                }
                hooks.choose(&FolderListing { folder: (*label).to_owned(), kind: *kind, mails, older })?
            }
        };

        for id in wanted {
            let mut url = scoped_message(*kind, &id)?;
            url.set_query(Some(ONE));
            let current = token().await?;
            // 取清单之后刚被删除或移走的邮件：跳过，下次同步自然不再出现
            let Some(msg) = get_optional::<Message>(http, &current, url.as_str(), true).await?
            else {
                continue;
            };
            save(&[convert(http, &current, msg, label, *kind).await?])?;
        }
    }
    Ok(present)
}

/// 和 `sync_with` 一样，只是每个文件夹都照常对账：只给出对账函数 `choose`。
#[cfg(test)]
pub(crate) async fn sync<F>(
    http: &dyn HttpClient,
    token: impl Fn() -> F + Send,
    folders: ReceiveFolders,
    since: Option<i64>,
    choose: impl FnMut(&FolderListing) -> Result<Vec<String>> + Send,
    save: impl FnMut(&[FetchedMail]) -> Result<()> + Send,
) -> Result<Vec<String>>
where
    F: std::future::Future<Output = Result<String>> + Send,
{
    sync_with(http, token, folders, since, &mut crate::receive::ChooseOnly(choose), save).await
}

/// 普通收信不扫描已发送、草稿或已删除文件夹；“已发送”也不触碰收件箱。
pub async fn fetch(
    http: &dyn HttpClient,
    access_token: &str,
    folders: ReceiveFolders,
    save: impl FnMut(&[FetchedMail]) -> Result<()> + Send,
) -> Result<()> {
    fetch_refreshing(
        http,
        || std::future::ready(Ok(access_token.to_owned())),
        folders,
        None,
        save,
    )
    .await
}

/// 每页从令牌管理器获取有效令牌，支持耗时超过令牌有效期的大邮箱。
/// 给了 `since`（毫秒）就只取那以后收到的邮件。
pub async fn fetch_refreshing<F>(
    http: &dyn HttpClient,
    token: impl Fn() -> F + Send,
    folders: ReceiveFolders,
    since: Option<i64>,
    mut save: impl FnMut(&[FetchedMail]) -> Result<()> + Send,
) -> Result<()>
where
    F: std::future::Future<Output = Result<String>> + Send,
{
    for (well_known, label, kind) in folder_table(folders) {
        let mut next = Some(format!(
            "{BASE}me/mailFolders/{well_known}/messages{SELECT}{}",
            since_filter(since)
        ));
        let mut visited = HashSet::new();
        while let Some(raw) = next {
            if !visited.insert(graph_url(&raw)?) {
                return Err(Error::Protocol("Graph 返回了重复的翻页地址".into()));
            }
            let page_token = token().await?;
            let page: Page = get(http, &page_token, &raw).await?;
            let mut batch = Vec::with_capacity(page.value.len());
            for msg in page.value {
                batch.push(convert(http, &page_token, msg, label, *kind).await?);
            }
            if !batch.is_empty() {
                save(&batch)?;
            }
            next = page.next;
        }
    }
    Ok(())
}

fn scoped_action(kind: FolderKind, remote_id: &str, action: &str) -> Result<Url> {
    let mut url = scoped_message(kind, remote_id)?;
    url.path_segments_mut().expect("HTTPS 地址").push(action);
    Ok(url)
}

/// 限定在来源文件夹里的单封邮件地址：邮件已经不在这个文件夹时，服务器会回答找不到。
fn scoped_message(kind: FolderKind, remote_id: &str) -> Result<Url> {
    let folder = match kind {
        FolderKind::Inbox => "inbox",
        FolderKind::Junk => "junkemail",
        FolderKind::Sent => "sentitems",
    };
    if remote_id.trim().is_empty()
        || matches!(remote_id, "." | "..")
        || remote_id.chars().any(char::is_control)
    {
        return Err(Error::Invalid("邮件标识无效，请重新收取".into()));
    }
    let mut url = Url::parse(BASE).expect("固定的 Graph 基址");
    url.path_segments_mut()
        .expect("HTTPS 地址")
        .pop_if_empty()
        .extend(["me", "mailFolders", folder, "messages", remote_id]);
    Ok(url)
}

/// 回写已读的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SeenWrite {
    /// 服务器已确认
    Stored,
    /// 邮件已经不在这个文件夹里，不必再试
    Gone,
}

/// 把一封邮件标为已读或未读。这个操作可以安全重复，所以遇到限流会按服务器的要求等待后重试。
/// https://learn.microsoft.com/graph/api/message-update
pub(crate) async fn set_read(
    http: &dyn HttpClient,
    token: &str,
    kind: FolderKind,
    remote_id: &str,
    seen: bool,
) -> Result<SeenWrite> {
    let url = scoped_message(kind, remote_id)?;
    let body = serde_json::json!({ "isRead": seen });
    for attempt in 0..=MAX_RETRIES {
        let response = http.patch_bearer(url.as_str(), token, &body).await?;
        match response.status {
            200 => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Updated {
                    is_read: bool,
                }
                // 服务器会返回改后的邮件；它给出的状态和要求的不一样就不算成功
                return match serde_json::from_str::<Updated>(&response.body) {
                    Ok(updated) if updated.is_read != seen => Err(Error::Protocol(
                        "微软确认了请求，但已读状态没有变化".into(),
                    )),
                    _ => Ok(SeenWrite::Stored),
                };
            }
            401 | 403 => {
                return Err(Error::Auth(
                    "保存已读状态需要微软邮箱读写权限，请重新授权 Mail.ReadWrite".into(),
                ));
            }
            404 | 410 => return Ok(SeenWrite::Gone),
            429 | 503 if attempt < MAX_RETRIES => {
                let delay = response.retry_after.unwrap_or(1 << attempt);
                if delay > 60 {
                    return Err(Error::Network("微软要求稍后再试，已读状态下次收取时重试".into()));
                }
                tokio::time::sleep(Duration::from_secs(delay)).await;
            }
            status if status >= 500 || status == 429 => {
                return Err(Error::Network(format!(
                    "微软服务暂时不可用（HTTP {status}），已读状态下次收取时重试"
                )));
            }
            status => {
                return Err(Error::Protocol(format!(
                    "微软没有接受已读状态的修改（HTTP {status}）"
                )));
            }
        }
    }
    unreachable!()
}

/// https://learn.microsoft.com/graph/api/message-permanentdelete — 单封、源文件夹限定、无请求体。
pub async fn permanent_delete(
    http: &dyn HttpClient, token: &str, kind: FolderKind, remote_id: &str,
) -> Result<()> {
    let url = scoped_action(kind, remote_id, "permanentDelete")?;
    let response = http.post_bearer(url.as_str(), token, None).await
        .map_err(|_| Error::Network("永久删除结果未知，请先重新收取核对；未自动重试".into()))?;
    match response.status {
        204 => Ok(()),
        401 | 403 => Err(Error::Auth("服务器未授权永久删除，请核对邮箱权限 Mail.ReadWrite".into())),
        404 | 410 => Err(Error::Protocol("邮件可能已离开原文件夹，请重新收取核对".into())),
        405 | 501 => Err(Error::Protocol("该服务器不支持永久删除，本机邮件已保留".into())),
        429 => Err(Error::Network("微软限制了请求频率，请稍后重新收取核对".into())),
        status => Err(Error::Protocol(format!("服务器未确认永久删除（HTTP {status}），请先重新收取核对"))),
    }
}

/// 仅移动到废纸篓，和永久删除是不同的接口。
pub async fn trash(http: &dyn HttpClient, token: &str, kind: FolderKind, remote_id: &str) -> Result<()> {
    let url = scoped_action(kind, remote_id, "move")?;
    let response = http
        .post_bearer(
            url.as_str(),
            token,
            Some(&serde_json::json!({"destinationId":"deleteditems"})),
        )
        .await
        .map_err(|_| {
            Error::Network("移动结果未知，请先重新收取并检查废纸篓，避免重复操作".into())
        })?;
    match response.status {
        201 => {
            #[derive(Deserialize)]
            struct Moved {
                id: String,
            }
            // 请求与响应均使用不可变 ID；只在服务端确认同一封邮件后清理本地缓存。
            if serde_json::from_str::<Moved>(&response.body).is_ok_and(|m| m.id == remote_id) {
                Ok(())
            } else {
                Err(Error::Protocol(
                    "服务器已处理移动，但返回的邮件标识不匹配；请重新收取并检查废纸篓".into(),
                ))
            }
        }
        401 | 403 => Err(Error::Auth(
            "移动邮件需要微软邮箱读写权限，请重新授权 Mail.ReadWrite 后再试".into(),
        )),
        404 | 410 => Err(Error::Protocol("邮件已不在原文件夹，请重新收取".into())),
        429 => Err(Error::Network("微软限制了请求频率，请稍后再试".into())),
        status if status >= 500 => Err(Error::Network(format!(
            "微软服务异常（HTTP {status}），请重新收取并检查废纸篓"
        ))),
        status => Err(Error::Protocol(format!(
            "微软未确认移动邮件（HTTP {status}），请重新收取后核对"
        ))),
    }
}

/// 返回 Ok 表示微软已受理（202），不等同于收件人已收到。超时/断线也绝不自动重发。
pub async fn send(
    http: &dyn HttpClient,
    token: &str,
    from: &str,
    to: &str,
    subject: &str,
    body: &str,
) -> Result<()> {
    let payload = serde_json::json!({
        "message": {
            "from": {"emailAddress": {"address":from}},
            "subject": subject,
            "body": {"contentType":"Text", "content":body},
            "toRecipients":[{"emailAddress":{"address":to}}]
        },
        "saveToSentItems": true
    });
    let response = http
        .post_bearer(
            "https://graph.microsoft.com/v1.0/me/sendMail",
            token,
            Some(&payload),
        )
        .await
        .map_err(|_| Error::Network("发送结果未知，请先检查已发送邮件，避免重复发送".into()))?;
    match response.status {
        202 => Ok(()),
        401 | 403 => Err(Error::Auth(
            "请核对确认的发件邮箱与登录的微软账号，并重新授权 Mail.Send".into(),
        )),
        429 => Err(Error::Network("微软限制了发信频率，请稍后再试".into())),
        status if status >= 500 => Err(Error::Network(format!(
            "微软服务异常（HTTP {status}），请先检查已发送邮件，避免重复发送"
        ))),
        status => Err(Error::Protocol(format!(
            "微软未接受发信请求（HTTP {status}）"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{
        HttpResponse,
        fake::{FakeHttp, json},
    };
    use crate::receive::Recipient;
    use serde_json::json as value;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn mail(id: &str) -> serde_json::Value {
        value!({"id":id,"subject":"例信","from":{"emailAddress":{"name":"发件人","address":"mail@example.test"}},
            "toRecipients":[{"emailAddress":{"name":"Hide My Email","address":"Alias-One@iCloud.com"}},
                {"emailAddress":{"name":"me@example.test","address":"me@example.test"}}],
            "ccRecipients":[{"emailAddress":{"name":"抄送","address":"cc@example.test"}},
                {"emailAddress":{"name":"重复","address":"alias-one@icloud.com"}}],
            "receivedDateTime":"2025-01-01T00:00:00.012Z","isRead":false,
            "body":{"contentType":"HTML","content":"<p>你好 &amp; 👋</p><script>evil()</script>"}})
    }

    #[tokio::test]
    async fn incoming_pages_and_empty_junk_have_independent_requests() {
        let next = format!("{BASE}me/mailFolders/inbox/messages?$skiptoken=a%2Bb");
        let http = FakeHttp::new(move |call| {
            if call.url == next {
                json(200, &value!({"value":[mail("2")]}).to_string())
            } else if call.url.contains("/inbox/") {
                json(
                    200,
                    &value!({"value":[mail("1")],"@odata.nextLink":next}).to_string(),
                )
            } else {
                assert!(call.url.contains("/junkemail/"));
                json(200, r#"{"value":[]}"#)
            }
        });
        let mut rows = Vec::new();
        let count = AtomicUsize::new(0);
        fetch_refreshing(
            &http,
            || std::future::ready(Ok(count.fetch_add(1, Ordering::SeqCst).to_string())),
            ReceiveFolders::Incoming,
            None,
            |page| {
                assert_eq!(page.len(), 1);
                rows.extend_from_slice(page);
                Ok(())
            },
        )
        .await
        .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].remote_id, "2");
        assert_eq!(rows[0].kind, FolderKind::Inbox);
        assert_eq!(rows[0].body.trim(), "你好 & 👋");
        assert_eq!(
            rows[0].html.as_deref(),
            Some("<p>你好 &amp; 👋</p><script>evil()</script>")
        );
        assert!(rows[0].complete);
        assert_eq!(rows[0].received_at, 1_735_689_600_012);
        assert_eq!(rows[0].sender, "发件人 <mail@example.test>");
        // 地址统一小写；显示名就是地址时不重复保存；抄送里重复的地址只留收件人里那一项
        let to = |name: &str, address: &str, kind| Recipient {
            name: name.into(),
            address: address.into(),
            kind,
        };
        assert_eq!(
            rows[0].recipients,
            vec![
                to("Hide My Email", "alias-one@icloud.com", RecipientKind::To),
                to("", "me@example.test", RecipientKind::To),
                to("抄送", "cc@example.test", RecipientKind::Cc),
            ]
        );
        let calls = http.calls();
        assert!(
            calls[0].url.contains("$select=id,subject,from,toRecipients,ccRecipients,"),
            "{}",
            calls[0].url
        );
        assert_eq!(
            calls
                .iter()
                .map(|c| c.bearer.clone().unwrap())
                .collect::<Vec<_>>(),
            ["0", "1", "2"]
        );
    }

    #[tokio::test]
    async fn 接口省略收件人或给出空值时当作没有收件人() {
        let http = FakeHttp::new(|call| {
            if call.url.contains("/junkemail/") {
                return json(200, r#"{"value":[]}"#);
            }
            let mut omitted = mail("omitted");
            omitted.as_object_mut().unwrap().remove("toRecipients");
            omitted.as_object_mut().unwrap().remove("ccRecipients");
            let mut empty = mail("null");
            empty["toRecipients"] = value!(null);
            empty["ccRecipients"] = value!([{"emailAddress":{"name":"只有名字"}}]);
            // 条目本身残缺：没有 emailAddress，或者它是空值；发件人同理
            let mut broken = mail("broken");
            broken["toRecipients"] = value!([{}, {"emailAddress": null}, {"emailAddress":{"address":"Kept@Example.Test"}}]);
            broken["from"] = value!({"emailAddress": null});
            json(200, &value!({"value":[omitted, empty, broken]}).to_string())
        });
        let mut rows = Vec::new();
        fetch(&http, "t", ReceiveFolders::Incoming, |page| {
            rows.extend_from_slice(page);
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(rows.len(), 3);
        assert!(rows[0].recipients.is_empty());
        assert!(rows[1].recipients.is_empty());
        assert_eq!(rows[2].sender, "");
        let kept: Vec<&str> = rows[2].recipients.iter().map(|r| r.address.as_str()).collect();
        assert_eq!(kept, ["kept@example.test", "cc@example.test", "alias-one@icloud.com"]);
    }

    #[tokio::test]
    async fn preserves_native_text_without_inventing_html_or_recoding_literals() {
        let http = FakeHttp::new(|_| {
            let mut text = mail("text-id");
            text["body"] = value!({"contentType":"TeXt","content":"<literal>　普通正文\n&amp;"});
            let mut missing = mail("missing-body-id");
            missing["body"] = value!(null);
            json(200, &value!({"value":[text,missing]}).to_string())
        });
        fetch(&http, "test", ReceiveFolders::Sent, |p| {
            assert_eq!(p[0].body, "<literal>　普通正文\n&amp;");
            assert!(p[0].html.is_none() && p[0].complete);
            assert!(p[1].html.is_none() && !p[1].complete);
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn move_is_folder_scoped_encodes_one_id_segment_and_confirms_exact_immutable_id() {
        let id = "A/B+%?#=";
        for (folder, path) in [
            (FolderKind::Inbox, "inbox"),
            (FolderKind::Junk, "junkemail"),
            (FolderKind::Sent, "sentitems"),
        ] {
            let http = FakeHttp::new(move |c| {
                assert_eq!(
                    c.url,
                    format!("{BASE}me/mailFolders/{path}/messages/A%2FB+%25%3F%23=/move")
                );
                assert_eq!(c.bearer.as_deref(), Some("write-token"));
                assert_eq!(c.json, Some(value!({"destinationId":"deleteditems"})));
                json(201, &value!({"id":id}).to_string())
            });
            trash(&http, "write-token", folder, id).await.unwrap();
            assert_eq!(http.calls().len(), 1);
        }
        let http = FakeHttp::new(|_| panic!("不应对无效标识发出网络请求"));
        for id in ["", " ", ".", "..", "bad\rid"] {
            assert!(
                trash(&http, "write-token", FolderKind::Inbox, id)
                    .await
                    .is_err()
            );
        }
    }

    #[tokio::test]
    async fn permanent_delete_exact_source_and_id_requires_explicit_confirmation() {
        let id = "A/B+%?#=";
        for (kind, folder) in [(FolderKind::Inbox, "inbox"), (FolderKind::Junk, "junkemail"), (FolderKind::Sent, "sentitems")] {
            for status in [204, 200, 201, 202, 401, 403, 404, 405, 410, 429, 501, 503] {
                let http = FakeHttp::new(move |call| {
                    assert_eq!(call.url, format!("{BASE}me/mailFolders/{folder}/messages/A%2FB+%25%3F%23=/permanentDelete"));
                    assert!(call.json.is_none() && call.form.is_empty());
                    assert_eq!(call.bearer.as_deref(), Some("write"));
                    json(status, "")
                });
                assert_eq!(permanent_delete(&http, "write", kind, id).await.is_ok(), status == 204);
                assert_eq!(http.calls().len(), 1);
            }
        }
        let http = FakeHttp::new(|_| Err(Error::Network("断线".into())));
        for invalid in ["", " ", ".", "..", "a\rb"] {
            assert!(permanent_delete(&http, "write", FolderKind::Inbox, invalid).await.is_err());
        }
        assert!(http.calls().is_empty());
        assert!(permanent_delete(&http, "write", FolderKind::Inbox, "id").await.unwrap_err().to_string().contains("未知"));
        assert_eq!(http.calls().len(), 1);
    }

    #[tokio::test]
    async fn move_never_repeats_ambiguous_writes_and_does_not_treat_disappeared_item_as_success() {
        for (status, body, hint) in [
            (201, r#"{"id":"other"}"#, "标识"),
            (204, "", "核对"),
            (403, "", "Mail.ReadWrite"),
            (404, "", "重新收取"),
            (429, "", "频率"),
            (503, "", "废纸篓"),
        ] {
            let http = FakeHttp::new(move |_| json(status, body));
            let err = trash(&http, "token", FolderKind::Inbox, "id")
                .await
                .unwrap_err()
                .to_string();
            assert!(err.contains(hint), "{err}");
            assert_eq!(http.calls().len(), 1);
        }
        let http = FakeHttp::new(|_| Err(Error::Network("连接中断".into())));
        let err = trash(&http, "token", FolderKind::Sent, "id")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("结果未知"));
        assert_eq!(http.calls().len(), 1);
    }
    #[tokio::test]
    async fn sent_history_is_separate() {
        let http = FakeHttp::new(|c| {
            assert!(c.url.contains("/sentitems/messages"));
            json(200, &value!({"value":[mail("s")]}).to_string())
        });
        fetch(&http, "test", ReceiveFolders::Sent, |p| {
            assert_eq!(p[0].kind, FolderKind::Sent);
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(http.calls().len(), 1);
    }

    #[tokio::test]
    async fn rejects_foreign_insecure_and_cyclic_next_links_before_next_http_request() {
        for next in [
            "http://graph.microsoft.com/v1.0/x",
            "https://graph.microsoft.com:8443/v1.0/x",
            "https://graph.microsoft.com@fake.test/v1.0/x",
            "/v1.0/x",
            "cycle",
        ] {
            let http = FakeHttp::new(move |c| {
                json(
                    200,
                    &value!({"value":[],"@odata.nextLink":if next=="cycle"{&c.url}else{next}})
                        .to_string(),
                )
            });
            assert!(
                fetch(&http, "test", ReceiveFolders::Sent, |_| Ok(()))
                    .await
                    .is_err()
            );
            assert_eq!(http.calls().len(), 1);
        }
    }
    #[tokio::test(start_paused = true)]
    async fn throttling_honors_retry_after_but_bounds_attempts_and_delay() {
        for (wait, expected_calls) in [(5, 4), (90, 1)] {
            let http = FakeHttp::new(move |_| {
                Ok(HttpResponse {
                    status: 429,
                    body: "".into(),
                    retry_after: Some(wait),
                })
            });
            let start = tokio::time::Instant::now();
            assert!(
                fetch(&http, "test", ReceiveFolders::Sent, |_| Ok(()))
                    .await
                    .is_err()
            );
            assert_eq!(http.calls().len(), expected_calls);
            assert_eq!(
                start.elapsed(),
                Duration::from_secs(wait * (expected_calls as u64 - 1))
            );
        }
    }

    #[tokio::test]
    async fn send_posts_one_text_request_saves_copy_and_does_not_retry_on_error() {
        for status in [202, 200, 403, 429, 503] {
            let http = FakeHttp::new(move |c| {
                assert_eq!(c.url, "https://graph.microsoft.com/v1.0/me/sendMail");
                assert_eq!(c.bearer.as_deref(), Some("test"));
                let payload = c.json.as_ref().unwrap();
                assert_eq!(
                    payload["message"]["body"],
                    value!({"contentType":"Text","content":"<例文>"})
                );
                assert_eq!(payload["message"]["subject"], "标题");
                assert_eq!(
                    payload["message"]["from"]["emailAddress"]["address"],
                    "from@example.test"
                );
                assert_eq!(
                    payload["message"]["toRecipients"][0]["emailAddress"]["address"],
                    "to@example.test"
                );
                assert_eq!(payload["saveToSentItems"], true);
                json(status, "")
            });
            let result = send(
                &http,
                "test",
                "from@example.test",
                "to@example.test",
                "标题",
                "<例文>",
            )
            .await;
            assert_eq!(result.is_ok(), status == 202);
            if status == 403 {
                assert!(result.unwrap_err().to_string().contains("Mail.Send"));
            }
            assert_eq!(http.calls().len(), 1);
        }
    }

    // ---------- 增量同步与已读回写 ----------

    fn state(id: &str, read: bool) -> serde_json::Value {
        value!({"id": id, "isRead": read})
    }

    #[tokio::test]
    async fn 只收最近的邮件时全量带上日期条件增量标出更早的() {
        let since = DateTime::parse_from_rfc3339("2025-06-01T00:00:00Z").unwrap().timestamp_millis();
        let urls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = urls.clone();
        let http = FakeHttp::new(move |call| {
            log.lock().unwrap().push(call.url.clone());
            if call.url.contains("/inbox/") && call.url.contains("$select=id,isRead,receivedDateTime") {
                json(200, &value!({"value":[
                    {"id":"old","isRead":true,"receivedDateTime":"2025-05-31T23:59:59Z"},
                    {"id":"new","isRead":false,"receivedDateTime":"2025-06-01T00:00:00Z"},
                    {"id":"undated","isRead":false}
                ]}).to_string())
            } else {
                json(200, r#"{"value":[]}"#)
            }
        });
        let token = || std::future::ready(Ok("t".to_string()));
        fetch_refreshing(&http, token, ReceiveFolders::Incoming, Some(since), |_| Ok(())).await.unwrap();
        let mut older = None;
        sync(
            &http,
            token,
            ReceiveFolders::Incoming,
            Some(since),
            |listing| {
                if listing.kind == FolderKind::Inbox {
                    older = Some(listing.older.clone());
                    // 清单本身还是完整的：本地已有的旧邮件要靠它对账
                    assert_eq!(listing.mails.len(), 3);
                }
                Ok(vec![])
            },
            |_| Ok(()),
        )
        .await
        .unwrap();
        // 看不出时间的当成在范围里
        assert_eq!(older.unwrap(), HashSet::from(["old".to_string()]));
        let urls = urls.lock().unwrap();
        let full: Vec<&String> = urls.iter().filter(|url| url.contains("$select=id,subject")).collect();
        assert_eq!(full.len(), 2, "{urls:?}");
        assert!(
            full.iter().all(|url| url.ends_with("&$filter=receivedDateTime%20ge%202025-06-01T00:00:00Z")),
            "{urls:?}"
        );
        assert!(!urls.iter().any(|url| url.contains("isRead,receivedDateTime") && url.contains("$filter")), "增量的清单不加条件");
    }

    #[tokio::test]
    async fn 增量清单翻页且只为点名的邮件逐封请求() {
        let next = format!("{BASE}me/mailFolders/inbox/messages?$skiptoken=p2");
        let http = FakeHttp::new(move |call| {
            assert_eq!(call.method, "GET");
            if call.url == next {
                json(200, &value!({"value":[state("3", false)]}).to_string())
            } else if call.url.contains("/inbox/messages?") {
                json(200, &value!({"value":[state("1", true), state("2", false)],"@odata.nextLink":next}).to_string())
            } else if call.url.contains("/junkemail/messages?") {
                json(200, r#"{"value":[]}"#)
            } else {
                assert!(call.url.contains("/inbox/messages/3?"), "{}", call.url);
                json(200, &mail("3").to_string())
            }
        });
        let count = AtomicUsize::new(0);
        let mut listings = Vec::new();
        let mut saved = Vec::new();
        let present = sync(
            &http,
            || std::future::ready(Ok(count.fetch_add(1, Ordering::SeqCst).to_string())),
            ReceiveFolders::Incoming,
            None,
            |listing| {
                listings.push(listing.clone());
                // 只有收件箱里的 3 号是本地没有的
                Ok(if listing.kind == FolderKind::Inbox { vec!["3".into()] } else { vec![] })
            },
            |page| {
                saved.extend_from_slice(page);
                Ok(())
            },
        )
        .await
        .unwrap();

        assert_eq!(present, vec!["收件箱", "垃圾邮件"]);
        assert_eq!(
            listings[0],
            FolderListing {
                folder: "收件箱".into(),
                kind: FolderKind::Inbox,
                mails: vec![
                    RemoteState { remote_id: "1".into(), seen: true },
                    RemoteState { remote_id: "2".into(), seen: false },
                    RemoteState { remote_id: "3".into(), seen: false },
                ],
                older: HashSet::new(),
            }
        );
        assert!(listings[1].mails.is_empty());
        assert_eq!(saved.len(), 1);
        assert_eq!((saved[0].remote_id.as_str(), saved[0].folder.as_str()), ("3", "收件箱"));
        assert!(saved[0].html.is_some());

        let calls = http.calls();
        // 清单请求一页取到上限，而且不要正文
        assert!(calls[0].url.ends_with("/inbox/messages?$top=1000&$select=id,isRead,receivedDateTime"), "{}", calls[0].url);
        // 两页清单、一封正文、一页垃圾箱清单：共 4 次，每次都重新取令牌
        assert_eq!(calls.len(), 4);
        assert_eq!(
            calls.iter().map(|c| c.bearer.clone().unwrap()).collect::<Vec<_>>(),
            ["0", "1", "2", "3"]
        );
        assert!(
            calls[2].url.ends_with(
                "?$select=id,subject,from,toRecipients,ccRecipients,receivedDateTime,isRead,body,hasAttachments"
            ),
            "{}",
            calls[2].url
        );
        assert_eq!(saved[0].recipients[0].address, "alias-one@icloud.com");
    }

    #[tokio::test]
    async fn 取清单之后刚被删除的邮件直接跳过() {
        let http = FakeHttp::new(|call| {
            if call.url.contains("/messages?") {
                json(200, &value!({"value":[state("gone", false), state("kept", false)]}).to_string())
            } else if call.url.contains("/messages/gone?") {
                json(404, r#"{"error":{"code":"ErrorItemNotFound"}}"#)
            } else {
                json(200, &mail("kept").to_string())
            }
        });
        let mut saved = Vec::new();
        sync(
            &http,
            || std::future::ready(Ok("t".to_string())),
            ReceiveFolders::Sent,
            None,
            |listing| Ok(listing.mails.iter().map(|m| m.remote_id.clone()).collect()),
            |page| {
                saved.extend(page.iter().map(|m| m.remote_id.clone()));
                Ok(())
            },
        )
        .await
        .unwrap();
        assert_eq!(saved, vec!["kept"]);
    }

    #[tokio::test]
    async fn 清单取不完整时不交给调用方对账() {
        let next = format!("{BASE}me/mailFolders/sentitems/messages?$skiptoken=p2");
        let second = next.clone();
        let http = FakeHttp::new(move |call| {
            if call.url == second {
                json(500, "")
            } else {
                json(200, &value!({"value":[state("1", false)],"@odata.nextLink":next}).to_string())
            }
        });
        let result = sync(
            &http,
            || std::future::ready(Ok("t".to_string())),
            ReceiveFolders::Sent,
            None,
            |_| panic!("清单不完整，不应对账"),
            |_| panic!("不应保存"),
        )
        .await;
        // 服务器的暂时故障算网络错误：等验证码、自动收取过一会儿会再试
        assert!(matches!(result, Err(Error::Network(_))), "{result:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn 收信遇到服务器暂时故障或限流用完算网络错误() {
        for (status, calls) in [(500, 1), (502, 1), (504, 1), (503, 4), (429, 4)] {
            let http = FakeHttp::new(move |_| json(status, ""));
            let error = fetch(&http, "t", ReceiveFolders::Sent, |_| Ok(())).await.unwrap_err();
            assert!(matches!(&error, Error::Network(m) if m.contains(&status.to_string())), "{status}：{error:?}");
            assert_eq!(http.calls().len(), calls, "{status}");
        }
        // 别的失败重试也没用，照旧算协议错误
        for status in [400, 404, 409] {
            let http = FakeHttp::new(move |_| json(status, ""));
            let error = fetch(&http, "t", ReceiveFolders::Sent, |_| Ok(())).await.unwrap_err();
            assert!(matches!(error, Error::Protocol(_)), "{status}：{error:?}");
        }
    }

    #[tokio::test]
    async fn 回写已读只发一次修改请求并限定在来源文件夹() {
        let http = FakeHttp::new(|_| json(200, r#"{"id":"a/b+c","isRead":true}"#));
        let outcome = set_read(&http, "token", FolderKind::Junk, "a/b+c", true).await.unwrap();
        assert_eq!(outcome, SeenWrite::Stored);

        let calls = http.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].method, "PATCH");
        // 标识里的斜杠被编码，不会变成路径的一部分
        assert_eq!(calls[0].url, format!("{BASE}me/mailFolders/junkemail/messages/a%2Fb+c"));
        assert_eq!(calls[0].bearer.as_deref(), Some("token"));
        assert_eq!(calls[0].json, Some(value!({"isRead": true})));

        let http = FakeHttp::new(|_| json(200, r#"{"isRead":false}"#));
        set_read(&http, "t", FolderKind::Inbox, "x", false).await.unwrap();
        assert_eq!(http.calls()[0].json, Some(value!({"isRead": false})));
    }

    #[tokio::test]
    async fn 回写已读的各种应答() {
        let answer = |status: u16, body: &'static str| FakeHttp::new(move |_| json(status, body));

        // 邮件已经不在这个文件夹：不必再试
        for status in [404, 410] {
            assert_eq!(
                set_read(&answer(status, ""), "t", FolderKind::Inbox, "x", true).await.unwrap(),
                SeenWrite::Gone
            );
        }
        // 没有写权限：需要重新授权
        for status in [401, 403] {
            let error = set_read(&answer(status, ""), "t", FolderKind::Inbox, "x", true).await.unwrap_err();
            assert!(matches!(&error, Error::Auth(m) if m.contains("Mail.ReadWrite")), "{error}");
        }
        // 服务端故障：下次再试
        let error = set_read(&answer(500, ""), "t", FolderKind::Inbox, "x", true).await.unwrap_err();
        assert!(matches!(error, Error::Network(_)));
        // 请求被拒绝
        let error = set_read(&answer(400, ""), "t", FolderKind::Inbox, "x", true).await.unwrap_err();
        assert!(matches!(error, Error::Protocol(_)));
        // 状态码是成功，但返回的状态和要求的不一样
        let error = set_read(&answer(200, r#"{"isRead":false}"#), "t", FolderKind::Inbox, "x", true)
            .await
            .unwrap_err();
        assert!(matches!(&error, Error::Protocol(m) if m.contains("没有变化")), "{error}");
        // 没有返回内容时以状态码为准
        assert_eq!(
            set_read(&answer(200, ""), "t", FolderKind::Inbox, "x", true).await.unwrap(),
            SeenWrite::Stored
        );
        // 标识不合法时不发请求
        let http = answer(200, "");
        assert!(set_read(&http, "t", FolderKind::Inbox, "..", true).await.is_err());
        assert!(http.calls().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn 回写已读遇到限流时按要求等待后重试() {
        let count = std::sync::Arc::new(AtomicUsize::new(0));
        let seen = count.clone();
        let http = FakeHttp::new(move |_| {
            if seen.fetch_add(1, Ordering::SeqCst) < 2 {
                Ok(HttpResponse { status: 429, body: String::new(), retry_after: Some(3) })
            } else {
                json(200, r#"{"isRead":true}"#)
            }
        });
        let started = tokio::time::Instant::now();
        assert_eq!(
            set_read(&http, "t", FolderKind::Inbox, "x", true).await.unwrap(),
            SeenWrite::Stored
        );
        assert_eq!(count.load(Ordering::SeqCst), 3);
        assert_eq!(started.elapsed(), Duration::from_secs(6));

        // 一直限流：重试到上限后放弃，留待下次
        let http = FakeHttp::new(|_| Ok(HttpResponse { status: 429, body: String::new(), retry_after: None }));
        let error = set_read(&http, "t", FolderKind::Inbox, "x", true).await.unwrap_err();
        assert!(matches!(error, Error::Network(_)));
        assert_eq!(http.calls().len(), MAX_RETRIES + 1);
    }
}
