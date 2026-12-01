//! 两种删除共享来源核验；只对一个已核对的 UID 执行移动或永久清除。
use super::*;
use async_imap::types::Capabilities;

fn is_trash(info: &MailboxListData<'_>) -> Option<bool> {
    use NameAttribute as A;
    let flags = &info.name_attributes;
    if flags.contains(&A::NoSelect) || info.name.eq_ignore_ascii_case("INBOX") {
        return None;
    }
    if flags.contains(&A::Trash) {
        return Some(true);
    }
    if flags.iter().any(|f| {
        matches!(
            f,
            A::All | A::Archive | A::Drafts | A::Flagged | A::Junk | A::Sent
        )
    }) {
        return None;
    }
    // 只认根目录或常见系统命名空间，不猜用户自己建立的二级目录。
    let name = utf7::decode(&info.name).to_lowercase();
    let leaf = info
        .delimiter
        .as_deref()
        .and_then(|sep| {
            ["inbox", "[gmail]", "[google mail]"]
                .iter()
                .find_map(|prefix| name.strip_prefix(prefix)?.strip_prefix(sep))
        })
        .unwrap_or(&name);
    matches!(
        leaf,
        "trash"
            | "bin"
            | "deleted items"
            | "deleted messages"
            | "废纸篓"
            | "废件箱"
            | "已删除"
            | "已删除邮件"
            | "已刪除郵件"
            | "垃圾桶"
    )
    .then_some(false)
}

/// 把缓存里的邮件标识拆回 (UIDVALIDITY, UID)。
pub(super) fn remote_uid(remote: &str) -> Result<(u32, u32)> {
    let invalid = || Error::Invalid("邮件编号无效，请重新收取".into());
    let (v, u) = remote
        .strip_prefix("imap:")
        .and_then(|s| s.split_once(':'))
        .ok_or_else(invalid)?;
    let parse = |s: &str| {
        s.parse::<u32>()
            .ok()
            .filter(|v| *v > 0 && v.to_string() == s)
            .ok_or_else(invalid)
    };
    Ok((parse(v)?, parse(u)?))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Removal {
    Trash,
    Permanent,
}

pub async fn trash(
    endpoint: &ImapEndpoint,
    auth: &ImapAuth,
    folder: &str,
    kind: FolderKind,
    remote_id: &str,
) -> Result<()> {
    remove(endpoint, auth, folder, kind, remote_id, Removal::Trash).await
}

/// 仅使用服务器的定向清除；返回成功前核对原文件夹。断线不重发，也不回滚并发标记。
pub async fn permanent_delete(
    endpoint: &ImapEndpoint,
    auth: &ImapAuth,
    folder: &str,
    kind: FolderKind,
    remote_id: &str,
) -> Result<()> {
    remove(endpoint, auth, folder, kind, remote_id, Removal::Permanent).await
}

fn known_gmail_host(host: &str) -> bool {
    ["imap.gmail.com", "imap.googlemail.com"]
        .iter()
        .any(|name| host.trim_end_matches('.').eq_ignore_ascii_case(name))
}

fn gmail_permanent_error() -> Error {
    Error::Protocol(
        "Gmail 的删除规则可能只移除标签或归档；请在 Gmail 网页版永久删除，邮件未改动".into(),
    )
}

async fn remove(
    endpoint: &ImapEndpoint,
    auth: &ImapAuth,
    folder: &str,
    kind: FolderKind,
    remote_id: &str,
    mode: Removal,
) -> Result<()> {
    let (expected_validity, uid) = remote_uid(remote_id)?;
    if mode == Removal::Permanent && known_gmail_host(&endpoint.host) {
        return Err(gmail_permanent_error());
    }
    let mut session = conn::connect(endpoint, auth, |_, _| {}).await?;
    let caps = conn::identify(&mut session).await?;
    let use_rev2 = negotiate(&mut session, &caps, mode).await?;
    let (source, target) =
        resolve_folders(&mut session, &caps, folder, kind, mode, use_rev2).await?;
    select_writable(&mut session, &source, expected_validity, mode).await?;
    if !uid_present(&mut session, uid, use_rev2).await? {
        return Err(Error::Protocol("原邮件已不在此文件夹，请重新收取".into()));
    }
    match target {
        Target::Trash(target) => {
            command(
                &mut session,
                &format!("UID MOVE {uid} {target}"),
                "移入废纸篓（请重新收取以核对状态）",
                |_| Ok(()),
            )
            .await?;
            if uid_present(&mut session, uid, use_rev2)
                .await
                .map_err(|_| {
                    Error::Protocol("移动命令已确认，但原文件夹状态未核实；请重新收取".into())
                })?
            {
                return Err(Error::Protocol(
                    "服务器仍列出原邮件，请重新收取核对；未再次执行移动".into(),
                ));
            }
        }
        Target::Permanent => {
            command(
                &mut session,
                &format!(r"UID STORE {uid} +FLAGS.SILENT (\Deleted)"),
                "设置本封邮件的删除标记",
                |_| Ok(()),
            )
            .await
            .map_err(|_| {
                Error::Protocol(
                    "服务器未确认删除标记，邮件状态未确定；请重新收取核对，未再次执行".into(),
                )
            })?;
            let uncertain = || {
                Error::Protocol(
                    "永久删除结果未确定，邮件可能仍带有删除标记；请重新收取核对，未再次执行".into(),
                )
            };
            let mut reported_expunge = false;
            command(
                &mut session,
                &format!("UID EXPUNGE {uid}"),
                "永久删除本封邮件",
                |r| {
                    reported_expunge |= matches!(r, Response::Expunge(seq) if *seq > 0);
                    Ok(())
                },
            )
            .await
            .map_err(|_| uncertain())?;
            // 裸 tagged OK 也可能表示没有匹配；即使另一会话刚移走原信，也不当作永久删除成功。
            if !reported_expunge
                || uid_present(&mut session, uid, use_rev2)
                    .await
                    .map_err(|_| uncertain())?
            {
                return Err(uncertain());
            }
        }
    }
    // LOGOUT 不像 CLOSE 会永久清除文件夹标记为 Deleted 的其他邮件。
    let _ = timeout(Duration::from_secs(2), session.logout()).await;
    Ok(())
}

async fn negotiate(session: &mut ImapSession, caps: &Capabilities, mode: Removal) -> Result<bool> {
    let rev2 = has_extension(caps, "IMAP4rev2");
    let (extension, capability_error) = match mode {
        Removal::Trash => (
            "MOVE",
            "此服务器不支持安全移入废纸篓（UID MOVE），邮件未改动",
        ),
        Removal::Permanent => {
            if has_extension(caps, "X-GM-EXT-1") {
                return Err(gmail_permanent_error());
            }
            (
                "UIDPLUS",
                "此服务器不支持按单封编号永久删除（UID EXPUNGE），邮件未改动",
            )
        }
    };
    if has_extension(caps, extension) && caps.has_str("IMAP4rev1") {
        return Ok(false);
    }
    if !rev2 {
        return Err(Error::Protocol(capability_error.into()));
    }
    // 双版本服务器默认在 rev1 模式；只有明确启用 rev2 后才能依赖其内置定向操作。
    if caps.has_str("IMAP4rev1") {
        let mut enabled = false;
        command(session, "ENABLE IMAP4rev2", "启用按编号操作", |r| {
            // imap-proto 将 ENABLED 和 CAPABILITY 都解码为 Capabilities。
            // 只采纳请求的单项 ENABLED；普通 CAPABILITY 还必须含有 IMAP4rev1。
            if let Response::Capabilities(values) = r
                && let [async_imap::imap_proto::Capability::Atom(name)] = values.as_slice()
                && name.eq_ignore_ascii_case("IMAP4rev2")
            {
                enabled = true;
            }
            Ok(())
        })
        .await?;
        if !enabled {
            return Err(Error::Protocol(
                "服务器未确认启用按编号操作，邮件未改动".into(),
            ));
        }
    }
    Ok(true)
}

enum Target {
    Trash(String),
    Permanent,
}

async fn resolve_folders(
    session: &mut ImapSession,
    caps: &Capabilities,
    folder: &str,
    kind: FolderKind,
    mode: Removal,
    use_rev2: bool,
) -> Result<(String, Target)> {
    let mut sources = BTreeSet::new();
    let mut destinations = BTreeMap::new();
    command(session, list_command(caps), "核对邮件文件夹", |r| {
        if let Response::MailboxData(MailboxDatum::List(info)) = r {
            if let Some(flagged) = is_trash(info) {
                destinations.insert(info.name.to_string(), flagged);
            } else {
                let display_name = if use_rev2 {
                    info.name.to_string()
                } else {
                    utf7::decode(&info.name)
                };
                let same_inbox = kind == FolderKind::Inbox
                    && folder == "INBOX"
                    && info.name.eq_ignore_ascii_case("INBOX");
                if let Some((actual_kind, _)) = classify(info)
                    && actual_kind == kind
                    && (display_name == folder || same_inbox)
                {
                    sources.insert(if kind == FolderKind::Inbox {
                        "INBOX".to_owned()
                    } else {
                        info.name.to_string()
                    });
                }
            }
        }
        Ok(())
    })
    .await?;
    // RFC 的 INBOX 可以不出现在 LIST 中，其他来源必须由 LIST 唯一确认。
    if kind == FolderKind::Inbox && folder == "INBOX" {
        sources.insert("INBOX".into());
    }
    if sources.len() != 1 {
        return Err(Error::Protocol("原邮件文件夹已变化，请重新收取".into()));
    }
    let source = sources.pop_first().unwrap();
    let target = match mode {
        Removal::Trash => {
            if destinations.values().any(|v| *v) {
                destinations.retain(|_, flag| *flag);
            }
            if destinations.len() != 1 {
                return Err(Error::Protocol("未找到唯一的废纸篓，邮件未改动".into()));
            }
            let (target, _) = destinations.pop_first().unwrap();
            if source == target {
                return Err(Error::Protocol("来源与废纸篓相同，邮件未改动".into()));
            }
            Target::Trash(quote_folder(&target)?)
        }
        Removal::Permanent => Target::Permanent,
    };
    Ok((source, target))
}

async fn select_writable(
    session: &mut ImapSession,
    source: &str,
    expected_validity: u32,
    mode: Removal,
) -> Result<()> {
    let mut validity = None;
    let mut read_only = false;
    let mut nonpersistent_uid = false;
    let mut deleted_disallowed = false;
    command(
        session,
        &format!("SELECT {}", quote_folder(source)?),
        "打开原邮件文件夹",
        |r| {
            if let Response::Data { outcome, .. } | Response::Done { outcome, .. } = r {
                match outcome.code {
                    Some(ResponseCode::UidValidity(v)) => validity = Some(v),
                    Some(ResponseCode::ReadOnly) => read_only = true,
                    Some(ResponseCode::UidNotSticky) => nonpersistent_uid = true,
                    Some(ResponseCode::PermanentFlags(ref flags)) => {
                        deleted_disallowed =
                            !flags.iter().any(|f| f.eq_ignore_ascii_case(r"\Deleted"));
                    }
                    _ => {}
                }
            }
            Ok(())
        },
    )
    .await?;
    if nonpersistent_uid || validity != Some(expected_validity) {
        return Err(Error::Protocol(
            "文件夹邮件编号已重置，请重新收取后再操作".into(),
        ));
    }
    if read_only {
        return Err(Error::Protocol("邮件文件夹为只读，邮件未改动".into()));
    }
    if mode == Removal::Permanent && deleted_disallowed {
        return Err(Error::Protocol(
            "原文件夹不允许设置删除标记，邮件未改动".into(),
        ));
    }
    Ok(())
}

/// 旧版使用 SEARCH 的显式空结果；已启用的 rev2 默认返回 ESEARCH，改用无需读正文的 UID FETCH。
async fn uid_present(session: &mut ImapSession, uid: u32, use_rev2: bool) -> Result<bool> {
    if !use_rev2 {
        let ids = search(session, &format!("UID {uid}")).await?;
        return match ids.as_slice() {
            [] => Ok(false),
            [found] if *found == uid => Ok(true),
            _ => Err(Error::Protocol("服务器返回了不相符的邮件编号".into())),
        };
    }
    let mut present = false;
    command(
        session,
        &format!("UID FETCH {uid} (UID)"),
        "核对单封邮件编号",
        |r| {
            if let Response::Fetch(_, attrs) = r {
                for attr in attrs {
                    if let Attr::Uid(found) = attr {
                        if *found != uid {
                            return Err(Error::Protocol("服务器返回了不相符的邮件编号".into()));
                        }
                        present = true;
                    }
                }
            }
            Ok(())
        },
    )
    .await?;
    Ok(present)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 远端编号只接收一个规范的正整数而非集合() {
        assert_eq!(remote_uid("imap:7:42").unwrap(), (7, 42));
        for invalid in [
            "imap:7:42,99",
            "imap:7:42:*",
            "imap:7:*",
            "imap:7:0",
            "imap:0:42",
            "imap:7:042",
            "imap:7:-1",
            "imap:7:4294967296",
            "imap:7:42\r\n",
        ] {
            assert!(remote_uid(invalid).is_err());
        }
    }

    #[test]
    fn 谷歌已知收信端点大小写及末尾域名点同等识别() {
        assert!(known_gmail_host("IMAP.GMAIL.COM."));
        assert!(known_gmail_host("imap.googlemail.com"));
        assert!(!known_gmail_host("imap.gmail.com.example.invalid"));
    }
}
