//! 按 UID 分页同步，分别保存 MIME 的 HTML 原文和纯文本；大邮件按正文部件读取。
pub(crate) mod attachment;
mod cid;
mod sections;
mod seen;
mod trash;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::Duration;
pub(crate) use seen::{SeenRequest, store_seen};
pub use trash::{permanent_delete, trash};

use async_imap::imap_proto::{
    AttributeValue as Attr, MailboxDatum, MailboxListData, NameAttribute, Response, ResponseCode,
    Status,
};
use mail_parser::{HeaderForm, MessageParser, PartType};
use tokio::time::timeout;

use super::{
    conn::{self, ImapAuth, ImapEndpoint, ImapSession},
    utf7,
};
use crate::{
    Error, Result,
    receive::{
        FetchedMail, FolderKind, FolderListing, FolderState, ReceiveFolders, Recipient, RecipientKind,
        RemoteState, SyncHooks, collect_recipients, display_address,
    },
};

const PAGE: usize = 32;
// 即使服务器中存有很大的附件，也不将整封邮件或整页正文装进内存。
const RAW_LIMIT: usize = 512 * 1024;
const TEXT_LIMIT: usize = 4 * 1024 * 1024; // 每个阅读版本的 UTF-8 字节
const BATCH_BYTES: usize = 512 * 1024;
static LARGE_READS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// 只有收到对应命令的 tagged OK 才当作成功；中途断开、NO 或 BAD 都不得触发缓存对账。
async fn command(
    session: &mut ImapSession,
    wire: &str,
    label: &str,
    mut handle: impl FnMut(&Response<'_>) -> Result<()>,
) -> Result<()> {
    let expired = |_| Error::Network(format!("{label}超时"));
    let disconnected = || Error::Network(format!("{label}时连接已断开"));
    let tag = timeout(IDLE_TIMEOUT, session.run_command(wire))
        .await
        .map_err(expired)?
        .map_err(|_| disconnected())?;
    loop {
        let response = timeout(IDLE_TIMEOUT, session.read_response())
            .await
            .map_err(expired)?
            .map_err(|_| disconnected())?
            .ok_or_else(disconnected)?;
        match response.parsed() {
            Response::Done {
                tag: got,
                status: Status::Ok,
                ..
            } if got == &tag => {
                handle(response.parsed())?;
                return Ok(());
            }
            Response::Done { .. } => return Err(Error::Protocol(format!("服务器未确认{label}"))),
            Response::Data {
                status: Status::Bye,
                ..
            } => return Err(disconnected()),
            response => handle(response)?,
        }
    }
}

/// 对原始文件夹名进行引用；解码后的 UTF-7 名只用于展示，不传回服务器。
fn quote_folder(name: &str) -> Result<String> {
    if name.is_empty() || name.chars().any(char::is_control) {
        return Err(Error::Protocol("服务器返回了无效的文件夹名".into()));
    }
    Ok(format!(
        "\"{}\"",
        name.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

async fn search(session: &mut ImapSession, criteria: &str) -> Result<Vec<u32>> {
    let mut ids = None;
    command(
        session,
        &format!("UID SEARCH {criteria}"),
        "查询邮件编号",
        |r| {
            if let Response::MailboxData(MailboxDatum::Search(values)) = r {
                ids.get_or_insert_with(Vec::new).extend_from_slice(values);
            }
            Ok(())
        },
    )
    .await?;
    let mut ids = ids.ok_or_else(|| Error::Protocol("服务器没有返回邮件编号列表".into()))?;
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

fn id_set(ids: impl IntoIterator<Item = u32>) -> String {
    ids.into_iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

/// 只有协议特殊用途标志或已知提供商的精确目录名可以进入同步集合。
/// 不在任意路径中搜关键字，以免「Archive/Spam」等用户目录被误收。
fn classify(info: &MailboxListData<'_>) -> Option<(FolderKind, bool)> {
    use FolderKind as K;
    use NameAttribute as A;
    let flags = &info.name_attributes;
    if flags.contains(&A::NoSelect) {
        return None;
    }
    if info.name.eq_ignore_ascii_case("INBOX") {
        return Some((K::Inbox, true));
    }
    if flags.contains(&A::Junk) {
        return Some((K::Junk, true));
    }
    if flags.contains(&A::Sent) {
        return Some((K::Sent, true));
    }
    if flags
        .iter()
        .any(|f| matches!(f, A::All | A::Archive | A::Drafts | A::Flagged | A::Trash))
    {
        return None;
    }
    let name = utf7::decode(info.name.as_ref()).to_lowercase();
    let mut leaf = name.as_str();
    if let Some(delimiter) = info.delimiter.as_deref() {
        for prefix in ["inbox", "[gmail]", "[google mail]"] {
            if let Some(rest) = name
                .strip_prefix(prefix)
                .and_then(|s| s.strip_prefix(delimiter))
            {
                leaf = rest;
                break;
            }
        }
    }
    let kind = match leaf {
        "junk" | "junk email" | "junk e-mail" | "spam" | "bulk mail" | "垃圾箱" | "垃圾邮件"
        | "垃圾郵件" | "垃圾信件" => K::Junk,
        "sent" | "sent mail" | "sent messages" | "sent items" | "已发送" | "已发送邮件"
        | "已傳送" | "已寄出" | "寄件備份" => K::Sent,
        _ => return None,
    };
    Some((kind, false))
}

// IMAP 能力名称不区分大小写；async-imap 的 has_str 对普通扩展采用精确匹配。
fn has_extension(caps: &async_imap::types::Capabilities, name: &str) -> bool {
    caps.iter().any(
        |c| matches!(c, async_imap::types::Capability::Atom(v) if v.eq_ignore_ascii_case(name)),
    )
}

/// LIST 里的这一项是不是缓存里记的那个来源文件夹，是的话给出发回服务器用的原名。
/// `decode`：缓存里记的是 UTF-7 解码后的名字（只读打开收下来的都是）。
pub(super) fn source_of(info: &MailboxListData<'_>, folder: &str, kind: FolderKind, decode: bool) -> Option<String> {
    let shown = if decode { utf7::decode(&info.name) } else { info.name.to_string() };
    let same_inbox = kind == FolderKind::Inbox && folder == "INBOX" && info.name.eq_ignore_ascii_case("INBOX");
    let (actual, _) = classify(info)?;
    (actual == kind && (shown == folder || same_inbox)).then(|| {
        if kind == FolderKind::Inbox { "INBOX".to_owned() } else { info.name.to_string() }
    })
}

/// 把缓存里的文件夹名换回服务器上的原名，结果必须唯一。RFC 的 INBOX 可以不出现在 LIST 中。
pub(super) async fn locate_folder(
    session: &mut ImapSession,
    caps: &async_imap::types::Capabilities,
    folder: &str,
    kind: FolderKind,
) -> Result<String> {
    let mut sources = BTreeSet::new();
    command(session, list_command(caps), "核对邮件文件夹", |r| {
        if let Response::MailboxData(MailboxDatum::List(info)) = r
            && let Some(source) = source_of(info, folder, kind, true)
        {
            sources.insert(source);
        }
        Ok(())
    })
    .await?;
    if kind == FolderKind::Inbox && folder == "INBOX" {
        sources.insert("INBOX".into());
    }
    match (sources.len(), sources.pop_first()) {
        (1, Some(source)) => Ok(source),
        _ => Err(Error::Protocol("原邮件文件夹已变化，请重新收取".into())),
    }
}

fn list_command(caps: &async_imap::types::Capabilities) -> &'static str {
    if has_extension(caps, "SPECIAL-USE") && has_extension(caps, "LIST-EXTENDED") {
        r#"LIST "" "*" RETURN (SPECIAL-USE)"#
    } else {
        r#"LIST "" "*""#
    }
}

/// 全量：把范围内每个文件夹的邮件全部下载一遍；给了 `since`（毫秒）就只下载那天以后的。
/// 常规收信只同步收件箱与垃圾箱；已发送是独立的一次获取。
pub async fn fetch(
    endpoint: &ImapEndpoint,
    auth: &ImapAuth,
    scope: ReceiveFolders,
    since: Option<i64>,
    save: impl FnMut(&[FetchedMail]) -> Result<()> + Send,
) -> Result<()> {
    walk(endpoint, auth, scope, since, None, save).await.map(|_| ())
}

/// 增量：每个文件夹先取一份不含正文的清单交给 `hooks.choose`，只下载它点名的邮件。
///
/// `choose` 收到的是这个文件夹的完整清单，返回要下载正文的邮件标识。给了 `since` 时，
/// 清单里会标出那天以前的邮件（`older`）。打开文件夹后先问 `hooks`：和上次一样就整个跳过；
/// 只找新邮件时不取清单，只查起点以后的编号。
/// 返回值是这次在服务器上看到的文件夹名，调用方据此清掉已经不存在的文件夹的缓存。
pub(crate) async fn sync_with(
    endpoint: &ImapEndpoint,
    auth: &ImapAuth,
    scope: ReceiveFolders,
    since: Option<i64>,
    hooks: &mut dyn SyncHooks,
    save: impl FnMut(&[FetchedMail]) -> Result<()> + Send,
) -> Result<Vec<String>> {
    walk(endpoint, auth, scope, since, Some(hooks), save).await
}

/// 和 `sync_with` 一样，只是每个文件夹都照常对账：只给出对账函数 `choose`。
#[cfg(test)]
pub(crate) async fn sync(
    endpoint: &ImapEndpoint,
    auth: &ImapAuth,
    scope: ReceiveFolders,
    since: Option<i64>,
    choose: impl FnMut(&FolderListing) -> Result<Vec<String>> + Send,
    save: impl FnMut(&[FetchedMail]) -> Result<()> + Send,
) -> Result<Vec<String>> {
    sync_with(endpoint, auth, scope, since, &mut crate::receive::ChooseOnly(choose), save).await
}

/// 只接受属于当前文件夹当前编号空间的标识。保持调用方给的先后顺序
/// （新邮件排在要补齐的旧缓存前面），只去掉重复项。
fn uids_of(wanted: &[String], validity: u32) -> Vec<u32> {
    let mut picked = BTreeSet::new();
    wanted
        .iter()
        .filter_map(|id| trash::remote_uid(id).ok())
        .filter(|(v, _)| *v == validity)
        .map(|(_, uid)| uid)
        .filter(|uid| picked.insert(*uid))
        .collect()
}

/// `SEARCH SINCE` 用的日期：服务器按天比（不看时分），所以取那一刻所在的那天，宁多勿少。
fn search_date(since_ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(since_ms)
        .unwrap_or_default()
        .format("%-d-%b-%Y")
        .to_string()
}


/// 取文件夹里全部邮件的编号和已读状态，不取正文。`ids` 是刚查到的全部编号（已排序）。
async fn listing(
    session: &mut ImapSession,
    validity: u32,
    ids: &[u32],
) -> Result<Vec<RemoteState>> {
    let (Some(first), Some(last)) = (ids.first(), ids.last()) else {
        return Ok(Vec::new());
    };
    let mut flags = BTreeMap::new();
    command(
        session,
        &format!("UID FETCH {first}:{last} (UID FLAGS)"),
        "核对邮件状态",
        |r| {
            if let Response::Fetch(_, attrs) = r {
                let uid = attrs
                    .iter()
                    .find_map(|a| if let Attr::Uid(v) = a { Some(*v) } else { None });
                let seen = attrs.iter().find_map(|a| match a {
                    Attr::Flags(flags) => {
                        Some(flags.iter().any(|f| f.eq_ignore_ascii_case(r"\Seen")))
                    }
                    _ => None,
                });
                if let (Some(uid), Some(seen)) = (uid, seen) {
                    flags.insert(uid, seen);
                }
            }
            Ok(())
        },
    )
    .await?;
    // 清单会被用来删除本地缓存，所以必须确认它是完整的：
    // 查到了编号却没有返回状态的邮件，要么刚被别的客户端删掉，要么是服务器漏回。
    let missing: Vec<u32> = ids.iter().copied().filter(|uid| !flags.contains_key(uid)).collect();
    for chunk in missing.chunks(256) {
        if !search(session, &format!("UID {}", id_set(chunk.iter().copied())))
            .await?
            .is_empty()
        {
            return Err(Error::Protocol(
                "服务器没有完整返回邮件状态，本地缓存未改动，请重试".into(),
            ));
        }
    }
    Ok(flags
        .into_iter()
        .map(|(uid, seen)| RemoteState {
            remote_id: format!("imap:{validity}:{uid}"),
            seen,
        })
        .collect())
}

async fn walk(
    endpoint: &ImapEndpoint,
    auth: &ImapAuth,
    scope: ReceiveFolders,
    since: Option<i64>,
    mut hooks: Option<&mut dyn SyncHooks>,
    mut save: impl FnMut(&[FetchedMail]) -> Result<()> + Send,
) -> Result<Vec<String>> {
    let mut present = Vec::new();
    let mut session = conn::connect(endpoint, auth, |_, _| {}).await?;
    let caps = conn::identify(&mut session).await?;
    let list = list_command(&caps);
    // 支持 CONDSTORE 的服务器打开文件夹时会报 HIGHESTMODSEQ：标记一改它就变
    let condstore = hooks.is_some() && has_extension(&caps, "CONDSTORE");
    let mut folders = BTreeMap::new();
    command(&mut session, list, "列出文件夹", |r| {
        if let Response::MailboxData(MailboxDatum::List(info)) = r
            && let Some((kind, explicit)) = classify(info)
            && matches!(
                (scope, kind),
                (
                    ReceiveFolders::Incoming,
                    FolderKind::Inbox | FolderKind::Junk
                ) | (ReceiveFolders::Sent, FolderKind::Sent)
            )
        {
            let raw = if matches!(kind, FolderKind::Inbox) {
                "INBOX"
            } else {
                info.name.as_ref()
            };
            folders.insert(raw.to_owned(), (kind, explicit));
        }
        Ok(())
    })
    .await?;
    if matches!(scope, ReceiveFolders::Incoming) {
        // RFC 3501 规定 INBOX 总是存在；LIST 可能受命名空间影响而未列出。
        folders
            .entry("INBOX".into())
            .or_insert((FolderKind::Inbox, true));
    }
    if folders.is_empty() {
        return Err(Error::Protocol("服务器未列出可识别的已发送文件夹".into()));
    }
    let explicit = folders
        .values()
        .filter(|(_, flag)| *flag)
        .map(|(kind, _)| *kind)
        .collect::<Vec<_>>();
    for (raw, (kind, flagged)) in folders {
        if !flagged && explicit.contains(&kind) {
            continue;
        }
        let folder = utf7::decode(&raw);
        let (mut validity, mut uid_next, mut exists, mut mod_seq) = (None, None, None, None);
        let quoted = quote_folder(&raw)?;
        let examine = if condstore { format!("EXAMINE {quoted} (CONDSTORE)") } else { format!("EXAMINE {quoted}") };
        command(&mut session, &examine, "只读打开文件夹", |r| {
            match r {
                Response::Data { outcome, .. } | Response::Done { outcome, .. } => match &outcome.code {
                    Some(ResponseCode::UidValidity(v)) => validity = Some(*v),
                    Some(ResponseCode::UidNext(v)) => uid_next = Some(*v),
                    Some(ResponseCode::HighestModSeq(v)) => mod_seq = Some(*v),
                    _ => {}
                },
                Response::MailboxData(MailboxDatum::Exists(n)) => exists = Some(*n),
                _ => {}
            }
            Ok(())
        })
        .await?;
        let validity = validity
            .filter(|v| *v != 0)
            .ok_or_else(|| Error::Protocol(format!("文件夹「{folder}」缺少有效的 UIDVALIDITY")))?;
        let now = FolderState { validity, uid_next, exists, mod_seq };
        present.push(folder.clone());
        // 照常对账（增量）时，下载完要告诉调用方，让它记下这一次的文件夹状态
        let mut reconciled = false;
        let ids = match hooks.as_mut() {
            None => match since {
                // 全量又限了日期：只要那天以后的
                Some(since) => search(&mut session, &format!("SINCE {}", search_date(since))).await?,
                None => search(&mut session, "ALL").await?,
            },
            Some(hooks) => {
                if hooks.unchanged(&folder, &now)? {
                    continue;
                }
                if let Some(from) = hooks.new_since(&folder, &now)? {
                    // 只找新邮件：起点以后没有新编号就什么也不用做
                    if now.uid_next.is_some_and(|next| next <= from) {
                        continue;
                    }
                    let date = since.map(|since| format!(" SINCE {}", search_date(since))).unwrap_or_default();
                    // `起点:*` 在起点超过最大编号时也会返回最后一封，所以再按起点筛一遍
                    let found: Vec<String> = search(&mut session, &format!("UID {from}:*{date}"))
                        .await?
                        .into_iter()
                        .filter(|uid| *uid >= from)
                        .map(|uid| format!("imap:{validity}:{uid}"))
                        .collect();
                    if found.is_empty() {
                        continue;
                    }
                    uids_of(&hooks.pick_new(&folder, &found, &HashSet::new())?, validity)
                } else {
                    reconciled = true;
                    let recent = match since {
                        Some(since) => Some(search(&mut session, &format!("SINCE {}", search_date(since))).await?),
                        None => None,
                    };
                    // 增量的清单还是要全部：本地已有的更早的邮件也要知道它在服务器上还在不在、读没读
                    let all = search(&mut session, "ALL").await?;
                    let mails = listing(&mut session, validity, &all).await?;
                    let older = match &recent {
                        Some(recent) => {
                            let recent: BTreeSet<u32> = recent.iter().copied().collect();
                            all.iter()
                                .filter(|uid| !recent.contains(uid))
                                .map(|uid| format!("imap:{validity}:{uid}"))
                                .collect()
                        }
                        None => Default::default(),
                    };
                    let wanted = hooks.choose(&FolderListing { folder: folder.clone(), kind, mails, older })?;
                    uids_of(&wanted, validity)
                }
            }
        };
        for page in ids.chunks(PAGE) {
            let mut pending: BTreeSet<u32> = page.iter().copied().collect();
            let request = format!(
                "UID FETCH {} (UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[]<0.{RAW_LIMIT}>)",
                id_set(page.iter().copied())
            );
            let mut batch = Vec::new();
            let mut batch_bytes = 0;
            let mut large = Vec::new();
            command(&mut session, &request, "收取邮件", |r| {
                let Response::Fetch(_, attrs) = r else {
                    return Ok(());
                };
                let Some(uid) = attrs
                    .iter()
                    .find_map(|a| if let Attr::Uid(v) = a { Some(*v) } else { None })
                else {
                    return Ok(());
                };
                if !pending.contains(&uid) {
                    return Ok(());
                }
                let mut bytes = None;
                let mut size = None;
                let mut seen = false;
                let mut date_ms = None;
                for a in attrs {
                    match a {
                        Attr::BodySection {
                            section: None,
                            index: None | Some(0),
                            data: Some(data),
                        } => bytes = Some(data.as_ref()),
                        Attr::Flags(flags) => {
                            seen = flags.iter().any(|f| f.eq_ignore_ascii_case(r"\Seen"))
                        }
                        Attr::InternalDate(value) => {
                            date_ms = chrono::DateTime::parse_from_str(
                                value.trim(),
                                "%d-%b-%Y %H:%M:%S %z",
                            )
                            .ok()
                            .map(|d| d.timestamp_millis())
                        }
                        Attr::Rfc822Size(s) => size = Some(*s as usize),
                        _ => {}
                    }
                }
                // 忽略不含正文的异步 FLAGS 更新。
                if let Some(bytes) = bytes {
                    let prefix = &bytes[..bytes.len().min(RAW_LIMIT)];
                    let clipped = size.map_or(bytes.len() >= RAW_LIMIT, |s| s > prefix.len());
                    let mail = parse_message(
                        prefix,
                        clipped,
                        date_ms,
                        seen,
                        &folder,
                        kind,
                        format!("imap:{validity}:{uid}"),
                    );
                    if clipped {
                        large.push((uid, mail));
                        return Ok(());
                    }
                    batch_bytes += mail.body.len()
                        + mail.html.as_ref().map_or(0, String::len)
                        + mail.subject.len()
                        + mail.sender.len()
                        + mail
                            .inline_images
                            .iter()
                            .map(|im| im.data_url.len())
                            .sum::<usize>();
                    batch.push(mail);
                    if batch_bytes >= BATCH_BYTES {
                        save(&batch)?;
                        batch.clear();
                        batch_bytes = 0;
                    }
                    pending.remove(&uid);
                }
                Ok(())
            })
            .await?;
            if !batch.is_empty() {
                save(&batch)?;
            }
            for (uid, mut mail) in large {
                let _permit = LARGE_READS
                    .acquire()
                    .await
                    .expect("semaphore is never closed");
                if sections::fetch(&mut session, uid, &mut mail).await? {
                    save(std::slice::from_ref(&mail))?;
                    pending.remove(&uid);
                }
            }
            // SEARCH 后可能恰好被其他客户端删除。区分已删除与服务器漏回正文。
            if !pending.is_empty()
                && !search(&mut session, &format!("UID {}", id_set(pending)))
                    .await?
                    .is_empty()
            {
                return Err(Error::Protocol(format!(
                    "文件夹「{folder}」有邮件未完整返回，请重试"
                )));
            }
        }
        // 对完账、要下载的也都下载完了才记：中途失败的话下一轮还得照常对账
        if reconciled && let Some(hooks) = hooks.as_mut() {
            hooks.finished(&folder, &now)?;
        }
    }
    // logout 不影响已获得确认的只读快照，不等待故障服务器。
    let _ = timeout(Duration::from_secs(2), session.logout()).await;
    Ok(present)
}

/// `raw_clipped`：原文只取到了前 512 KiB，只解析邮件头。
fn parse_message(
    raw: &[u8],
    raw_clipped: bool,
    date_ms: Option<i64>,
    seen: bool,
    folder: &str,
    kind: FolderKind,
    remote_id: String,
) -> FetchedMail {
    let mut clipped = raw_clipped;
    let parser = MessageParser::default();
    let parsed = if raw_clipped {
        parser.parse_headers(raw)
    } else {
        parser.parse(raw)
    };
    let mut body = String::new();
    let mut html = None;
    if let Some(message) = &parsed {
        if !clipped {
            for i in 0..message.text_body_count() {
                if message
                    .text_part(i as u32)
                    .is_some_and(|p| p.is_encoding_problem)
                {
                    clipped = true;
                }
                if let Some(part) = message.body_text(i) {
                    clipped |= !append_limited(&mut body, &part);
                }
            }
            // body_html() 会把 text/plain 伪造成 HTML；原文模式仅接受真实 HTML 部件。
            for &id in &message.html_body {
                if let Some(part) = message.part(id)
                    && let PartType::Html(source) = &part.body
                {
                    clipped |= part.is_encoding_problem;
                    clipped |= !append_limited(html.get_or_insert_with(String::new), source);
                }
            }
        }
    } else if !raw.is_empty() {
        body.push_str("〔邮件格式异常，未解析到正文〕");
        clipped = true;
    }
    let sender = parsed
        .as_ref()
        .and_then(|m| m.from()?.first())
        .map(|a| {
            display_address(
                a.name().unwrap_or_default(),
                a.address().unwrap_or_default(),
            )
        })
        .unwrap_or_default();
    let recipients = parsed.as_ref().map(recipients_of).unwrap_or_default();
    let inline_images = parsed
        .as_ref()
        .zip(html.as_deref())
        .map(|(m, h)| cid::from_message(m, h))
        .unwrap_or_default();
    // 整封都在手里时顺手算出附件清单；只解析了邮件头的大邮件由 `sections::fetch` 按结构算
    let attachments = parsed.as_ref().filter(|_| !raw_clipped).map(|m| {
        let refs = html.as_deref().map(|h| crate::imap::inline::references_upto(h, crate::attachment::MAX_ITEMS)).unwrap_or_default();
        crate::attachment::classify(crate::attachment::outline_message(m), &refs, true)
    });
    FetchedMail {
        folder: folder.into(),
        kind,
        remote_id,
        subject: parsed
            .as_ref()
            .and_then(|m| m.subject())
            .unwrap_or_default()
            .into(),
        sender,
        recipients,
        received_at: date_ms
            .or_else(|| parsed.as_ref()?.date().map(|d| d.to_timestamp() * 1000))
            .unwrap_or(0),
        seen,
        body,
        html,
        inline_images,
        attachments,
        complete: !clipped,
    }
}

/// 收件人、抄送，以及邮件头里记录的实际投递地址。
/// 转发别名（例如苹果的隐藏邮件地址）通常就在收件人里；被密送时只有投递地址头里才有。
fn recipients_of(message: &mail_parser::Message) -> Vec<Recipient> {
    fn entries<'a>(
        kind: RecipientKind,
        lists: impl IntoIterator<Item = &'a mail_parser::Address<'a>> + 'a,
    ) -> impl Iterator<Item = (RecipientKind, String, String)> + 'a {
        lists.into_iter().flat_map(|l| l.iter()).map(move |a| {
            (
                kind,
                a.name().unwrap_or_default().to_owned(),
                a.address().unwrap_or_default().to_owned(),
            )
        })
    }
    let delivered: Vec<_> = ["Delivered-To", "X-Original-To"]
        .into_iter()
        .flat_map(|name| message.header_as(name, HeaderForm::Addresses))
        .collect();
    collect_recipients(
        // 规范只允许一个 To、一个 Cc，但重复出现的邮件确实存在，全部读出来
        entries(RecipientKind::To, message.all_to())
            .chain(entries(RecipientKind::Cc, message.all_cc()))
            .chain(entries(
                RecipientKind::Delivered,
                delivered.iter().filter_map(|value| value.as_address()),
            )),
    )
}

/// 始终在 UTF-8 边界截断；异常/超限状态独立保存，不将提示混入原文。
fn append_limited(to: &mut String, next: &str) -> bool {
    if !to.is_empty() && to.len() < TEXT_LIMIT {
        to.push('\n');
    }
    let remaining = TEXT_LIMIT.saturating_sub(to.len());
    let n = next.floor_char_boundary(remaining.min(next.len()));
    to.push_str(&next[..n]);
    n == next.len()
}

#[cfg(test)]
mod tests;
