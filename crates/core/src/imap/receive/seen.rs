//! 把本机改过的已读状态写回 IMAP 服务器。
//!
//! 改已读标记是可以安全重复的操作，所以这里的失败都允许下次再试；
//! 这一点和删除、移动"只发一次"的规矩不同。

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use async_imap::imap_proto::{AttributeValue as Attr, MailboxDatum, Response, ResponseCode};
use tokio::time::timeout;

use super::trash::remote_uid;
use super::{classify, command, id_set, list_command, quote_folder};
use crate::imap::conn::{self, ImapAuth, ImapEndpoint, ImapSession};
use crate::imap::utf7;
use crate::receive::FolderKind;
use crate::{Error, Result};

/// 一条命令里最多带多少个邮件编号，避免命令行过长。
const STORE_CHUNK: usize = 200;

/// 一封要改已读状态的邮件。文件夹和标识来自本地缓存，不接受界面传入的值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SeenRequest {
    pub mail_id: i64,
    pub folder: String,
    pub kind: FolderKind,
    pub remote_id: String,
    pub seen: bool,
}

/// 回写的结果。三类合起来正好是请求的全部邮件。
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct SeenReport {
    /// 服务器已确认：（本地行号，写入的已读状态）
    pub stored: Vec<(i64, bool)>,
    /// 不必再试：邮件标识已经失效，或者这个文件夹保存不了已读标记
    pub abandoned: Vec<(i64, String)>,
    /// 这次没成功，下次收取时再试
    pub failed: Vec<(i64, String)>,
}

/// 可写打开文件夹后得到的信息。
struct Opened {
    validity: Option<u32>,
    read_only: bool,
    unstable_uids: bool,
    seen_storable: bool,
}

/// 用一条连接把一个账号的全部已读修改写回服务器。
///
/// 连接或登录失败时返回错误，调用方应当把所有修改都留到下次。
pub(crate) async fn store_seen(
    endpoint: &ImapEndpoint,
    auth: &ImapAuth,
    requests: &[SeenRequest],
) -> Result<SeenReport> {
    let mut report = SeenReport::default();
    if requests.is_empty() {
        return Ok(report);
    }

    let mut session = conn::connect(endpoint, auth, |_, _| {}).await?;
    let caps = conn::identify(&mut session).await?;

    // 缓存里存的是解码后的文件夹名，发命令要用服务器的原始名：列一次文件夹建立对应关系
    let mut listed: Vec<(FolderKind, String, String)> = Vec::new();
    command(&mut session, list_command(&caps), "核对邮件文件夹", |r| {
        if let Response::MailboxData(MailboxDatum::List(info)) = r
            && let Some((kind, _)) = classify(info)
        {
            let raw = if kind == FolderKind::Inbox {
                "INBOX".to_owned()
            } else {
                info.name.to_string()
            };
            listed.push((kind, utf7::decode(&raw), raw));
        }
        Ok(())
    })
    .await?;

    let mut groups: BTreeMap<(&str, &str), Vec<&SeenRequest>> = BTreeMap::new();
    for request in requests {
        groups
            .entry((request.folder.as_str(), request.kind.as_str()))
            .or_default()
            .push(request);
    }

    // 连接一旦断开，后面的文件夹都不必再试
    let mut broken: Option<String> = None;
    for ((folder, _), group) in groups {
        if let Some(reason) = &broken {
            report.failed.extend(group.iter().map(|r| (r.mail_id, reason.clone())));
            continue;
        }
        if let Err(error) = store_folder(&mut session, &listed, folder, &group, &mut report).await {
            let reason = error.to_string();
            // 这个文件夹里还没有结论的邮件都算这次没成功
            let settled: BTreeSet<i64> = report
                .stored
                .iter()
                .map(|(id, _)| *id)
                .chain(report.abandoned.iter().map(|(id, _)| *id))
                .chain(report.failed.iter().map(|(id, _)| *id))
                .collect();
            report.failed.extend(
                group
                    .iter()
                    .filter(|r| !settled.contains(&r.mail_id))
                    .map(|r| (r.mail_id, reason.clone())),
            );
            if matches!(error, Error::Network(_)) {
                broken = Some(reason);
            }
        }
    }

    // 标记已经得到确认，不等待故障服务器的退出应答
    let _ = timeout(Duration::from_secs(2), session.logout()).await;
    Ok(report)
}

/// 处理同一个文件夹里的全部请求。返回错误表示这个文件夹中途失败。
async fn store_folder(
    session: &mut ImapSession,
    listed: &[(FolderKind, String, String)],
    folder: &str,
    group: &[&SeenRequest],
    report: &mut SeenReport,
) -> Result<()> {
    let kind = group[0].kind;
    let mut sources: BTreeSet<&str> = listed
        .iter()
        .filter(|(listed_kind, display, _)| *listed_kind == kind && display == folder)
        .map(|(_, _, raw)| raw.as_str())
        .collect();
    // RFC 规定 INBOX 总是存在，即使文件夹列表里没有列出
    if kind == FolderKind::Inbox && folder == "INBOX" {
        sources.insert("INBOX");
    }
    if sources.len() != 1 {
        return Err(Error::Protocol(
            "服务器上的文件夹已变化，重新收取后会自动处理".into(),
        ));
    }
    let source = sources.pop_first().expect("刚确认过恰好一个");

    let opened = select(session, source).await?;
    if opened.read_only {
        let reason = "这个文件夹是只读的，服务器不接受已读状态的修改";
        report
            .abandoned
            .extend(group.iter().map(|r| (r.mail_id, reason.to_string())));
        return Ok(());
    }
    if !opened.seen_storable {
        let reason = "服务器不支持在这个文件夹保存已读状态";
        report
            .abandoned
            .extend(group.iter().map(|r| (r.mail_id, reason.to_string())));
        return Ok(());
    }

    // 编号只在同一个 UIDVALIDITY 下有效；对不上的说明缓存已经过时
    let mut targets: BTreeMap<bool, Vec<(u32, i64)>> = BTreeMap::new();
    for request in group {
        match remote_uid(&request.remote_id) {
            Ok((validity, uid))
                if !opened.unstable_uids && opened.validity == Some(validity) =>
            {
                targets.entry(request.seen).or_default().push((uid, request.mail_id));
            }
            _ => report.abandoned.push((
                request.mail_id,
                "文件夹的邮件编号已重置，重新收取后以服务器的状态为准".into(),
            )),
        }
    }

    for (seen, mails) in targets {
        for chunk in mails.chunks(STORE_CHUNK) {
            let sign = if seen { '+' } else { '-' };
            let wire = format!(
                r"UID STORE {} {sign}FLAGS (\Seen)",
                id_set(chunk.iter().map(|(uid, _)| *uid))
            );
            // 不用 .SILENT：让服务器把改后的标记回报出来，用来确认确实生效
            let mut echoed: BTreeMap<u32, bool> = BTreeMap::new();
            command(session, &wire, "保存已读状态", |r| {
                if let Response::Fetch(_, attrs) = r {
                    let uid = attrs
                        .iter()
                        .find_map(|a| if let Attr::Uid(v) = a { Some(*v) } else { None });
                    let flagged = attrs.iter().find_map(|a| match a {
                        Attr::Flags(flags) => {
                            Some(flags.iter().any(|f| f.eq_ignore_ascii_case(r"\Seen")))
                        }
                        _ => None,
                    });
                    if let (Some(uid), Some(flagged)) = (uid, flagged) {
                        echoed.insert(uid, flagged);
                    }
                }
                Ok(())
            })
            .await?;
            for (uid, mail_id) in chunk {
                match echoed.get(uid) {
                    Some(actual) if *actual != seen => report
                        .failed
                        .push((*mail_id, "服务器确认了命令，但已读状态没有变化".into())),
                    // 服务器没有回报这一封时，以命令被确认为准
                    _ => report.stored.push((*mail_id, seen)),
                }
            }
        }
    }
    Ok(())
}

/// 以可写方式打开文件夹。
async fn select(session: &mut ImapSession, source: &str) -> Result<Opened> {
    let mut opened = Opened {
        validity: None,
        read_only: false,
        unstable_uids: false,
        // 服务器没有给出可永久保存的标记列表时，按规范视为全部可以保存
        seen_storable: true,
    };
    command(
        session,
        &format!("SELECT {}", quote_folder(source)?),
        "打开邮件文件夹",
        |r| {
            if let Response::Data { outcome, .. } | Response::Done { outcome, .. } = r {
                match outcome.code {
                    Some(ResponseCode::UidValidity(v)) => opened.validity = Some(v),
                    Some(ResponseCode::ReadOnly) => opened.read_only = true,
                    Some(ResponseCode::UidNotSticky) => opened.unstable_uids = true,
                    Some(ResponseCode::PermanentFlags(ref flags)) => {
                        opened.seen_storable =
                            flags.iter().any(|f| f.eq_ignore_ascii_case(r"\Seen"));
                    }
                    _ => {}
                }
            }
            Ok(())
        },
    )
    .await?;
    Ok(opened)
}
