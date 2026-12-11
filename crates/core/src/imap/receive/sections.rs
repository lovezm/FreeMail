//! 大邮件绕开附件：先取正文结构，然后只 PEEK 需要的文本部件。
use super::*;
use async_imap::imap_proto::{BodyContentCommon, BodyStructure as S, ContentEncoding, SectionPath};
use mail_parser::decoders::html::html_to_text;

// 编码后的传输预算略大于展示预算，为 Base64/quoted-printable 留出空间。
const WIRE_PER_FORMAT: usize = 8 * 1024 * 1024;
const MAX_PARTS: usize = 64;

struct Part {
    path: Vec<u32>,
    html: bool,
    header: String,
    size: usize,
}

fn param<'a>(common: &'a BodyContentCommon<'_>, key: &str) -> Option<&'a str> {
    common
        .ty
        .params
        .as_ref()?
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_ref())
}
fn content_id<'a>(s: &'a S<'_>) -> Option<&'a str> {
    match s {
        S::Basic { other, .. } | S::Text { other, .. } | S::Message { other, .. } => {
            other.id.as_deref()
        }
        _ => None,
    }
}

/// MIME 附件即使类型是 text/html 也不是可阅读正文；related 只读根文档。
fn parts(s: &S<'_>, path: &mut Vec<u32>, out: &mut Vec<Part>) {
    if out.len() > MAX_PARTS {
        return;
    }
    let c = match s {
        S::Basic { common, .. }
        | S::Text { common, .. }
        | S::Multipart { common, .. }
        | S::Message { common, .. } => common,
    };
    if c.disposition.as_ref().is_some_and(|d| {
        d.ty.eq_ignore_ascii_case("attachment")
            || d.params
                .as_ref()
                .is_some_and(|v| v.iter().any(|(k, _)| k.eq_ignore_ascii_case("filename")))
    }) || param(c, "name").is_some()
    {
        return;
    }
    match s {
        S::Multipart { bodies, .. } => {
            let related = c.ty.subtype.eq_ignore_ascii_case("related").then(|| {
                param(c, "start")
                    .and_then(|v| bodies.iter().position(|s| content_id(s) == Some(v)))
                    .unwrap_or(0)
            });
            let mut chosen = Vec::new();
            for (i, child) in bodies.iter().enumerate() {
                if related.is_some_and(|j| i != j) {
                    continue;
                }
                path.push(i as u32 + 1);
                if c.ty.subtype.eq_ignore_ascii_case("alternative") {
                    // 同一类型的多个备选仅显示最后一个可识别版本。
                    let mut candidate = Vec::new();
                    parts(child, path, &mut candidate);
                    chosen.retain(|p: &Part| !candidate.iter().any(|q| q.html == p.html));
                    chosen.extend(candidate);
                } else {
                    parts(child, path, out);
                }
                path.pop();
            }
            out.extend(
                chosen
                    .into_iter()
                    .take((MAX_PARTS + 1).saturating_sub(out.len())),
            );
        }
        S::Text { other, .. }
            if c.ty.subtype.eq_ignore_ascii_case("plain")
                || c.ty.subtype.eq_ignore_ascii_case("html") =>
        {
            let html = c.ty.subtype.eq_ignore_ascii_case("html");
            let subtype = if html { "html" } else { "plain" };
            // 从 BODYSTRUCTURE 重构可信形状的 MIME 头，复用 mail-parser 的字符集及传输解码。
            let charset = param(c, "charset")
                .filter(|v| {
                    !v.is_empty()
                        && v.len() <= 64
                        && v.bytes().all(|b| {
                            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b':')
                        })
                })
                .unwrap_or("utf-8"); // 缺省处理与整封解析一致。
            let encoding = match &other.transfer_encoding {
                ContentEncoding::Base64 => "base64",
                ContentEncoding::QuotedPrintable => "quoted-printable",
                _ => "8bit",
            };
            out.push(Part {
                path: if path.is_empty() { vec![1] } else { path.clone() }, html,
                header: format!("Content-Type: text/{subtype}; charset={charset}\r\nContent-Transfer-Encoding: {encoding}\r\n\r\n"),
                size: other.octets as usize,
            });
        }
        _ => {} // 图片、附件、转封邮件等不属于正文。
    }
}

/// 被选作阅读正文的部件号。附件清单据此跳过正文部件，和这里读哪些部件保持一致。
pub(super) fn body_paths(s: &S<'_>) -> BTreeSet<Vec<u32>> {
    let mut found = Vec::new();
    parts(s, &mut vec![], &mut found);
    found.into_iter().take(MAX_PARTS).map(|p| p.path).collect()
}

pub(super) fn has_uid(attrs: &[Attr<'_>], uid: u32) -> bool {
    attrs.iter().any(|a| matches!(a, Attr::Uid(u) if *u == uid))
}

/// false 表示服务器漏回或邮件已并发移走，由上层再用 UID SEARCH 核对。
pub(super) async fn fetch(
    session: &mut ImapSession,
    uid: u32,
    mail: &mut FetchedMail,
) -> Result<bool> {
    let mut plan = None;
    command(
        session,
        &format!("UID FETCH {uid} (UID BODYSTRUCTURE)"),
        "获取邮件正文结构",
        |r| {
            if let Response::Fetch(_, attrs) = r
                && has_uid(attrs, uid)
            {
                for a in attrs {
                    if let Attr::BodyStructure(s) = a {
                        let mut v = Vec::new();
                        parts(s, &mut vec![], &mut v);
                        let body: BTreeSet<Vec<u32>> = v.iter().take(MAX_PARTS).map(|p| p.path.clone()).collect();
                        let outline = super::attachment::outline_structure(s, &body);
                        plan = Some((v, super::cid::Directory::new(s), outline));
                    }
                }
            }
            Ok(())
        },
    )
    .await?;
    let Some((parts, dir, outline)) = plan else {
        return Ok(false);
    };
    mail.body.clear();
    mail.html = None;
    mail.complete = parts.len() <= MAX_PARTS;
    let mut wire = [WIRE_PER_FORMAT; 2];
    for part in parts.into_iter().take(MAX_PARTS) {
        let budget = &mut wire[usize::from(part.html)];
        let len = part.size.min(*budget);
        *budget -= len;
        mail.complete &= len == part.size;
        if len == 0 {
            continue;
        }
        let got = read_section(
            session,
            uid,
            &part.path,
            len,
            "读取邮件正文",
            |bytes| {
                let mut raw = part.header.as_bytes().to_vec();
                raw.extend_from_slice(bytes);
                let parsed = MessageParser::default()
                    .parse(&raw)
                    .ok_or_else(|| Error::Protocol("正文部件解码失败".into()))?;
                let root = parsed.root_part();
                mail.complete &= !root.is_encoding_problem;
                match &root.body {
                    PartType::Text(s) if !part.html => {
                        mail.complete &= append_limited(&mut mail.body, s)
                    }
                    PartType::Html(s) if part.html => {
                        mail.complete &=
                            append_limited(mail.html.get_or_insert_with(String::new), s)
                    }
                    _ => mail.complete = false,
                }
                Ok(())
            },
        )
        .await?;
        if !got {
            return Ok(false);
        }
    }
    if mail.body.is_empty()
        && let Some(html) = &mail.html
    {
        mail.complete &= append_limited(&mut mail.body, &html_to_text(html));
    }
    if let Some(html) = &mail.html {
        mail.inline_images = dir
            .fetch(session, uid, crate::imap::inline::references(html))
            .await?;
    }
    let refs = mail
        .html
        .as_deref()
        .map(|html| crate::imap::inline::references_upto(html, crate::attachment::MAX_ITEMS))
        .unwrap_or_default();
    mail.attachments = Some(crate::attachment::classify(outline, &refs, false));
    Ok(true)
}

/// 读一个部件，长度必须正好是 `len`。false 表示服务器没返回这一段。
pub(super) async fn read_section(
    session: &mut ImapSession,
    uid: u32,
    path: &[u32],
    len: usize,
    label: &str,
    mut handle: impl FnMut(&[u8]) -> Result<()>,
) -> Result<bool> {
    let got = read_section_at(session, uid, path, 0, len, label, |bytes| {
        if bytes.len() != len {
            return Err(Error::Protocol("服务器返回的部件长度不符，请重新收取".into()));
        }
        handle(bytes)
    })
    .await?;
    Ok(got.is_some())
}

/// 读一个部件从 `offset` 起的 `len` 个字节（`BODY.PEEK`，不会标成已读），返回实际拿到的长度；
/// 最后一段可以比 `len` 短。服务器没返回这一段时是 `None`。
pub(super) async fn read_section_at(
    session: &mut ImapSession,
    uid: u32,
    path: &[u32],
    offset: u64,
    len: usize,
    label: &str,
    mut handle: impl FnMut(&[u8]) -> Result<()>,
) -> Result<Option<usize>> {
    let section = crate::attachment::part_id(path);
    let mut got = None;
    command(
        session,
        &format!("UID FETCH {uid} (UID BODY.PEEK[{section}]<{offset}.{len}>)"),
        label,
        |r| {
            if let Response::Fetch(_, attrs) = r
                && has_uid(attrs, uid)
            {
                for a in attrs {
                    if let Attr::BodySection {
                        section: Some(SectionPath::Part(p, None)),
                        index,
                        data: Some(bytes),
                    } = a
                        && p == path
                        && (index.map(u64::from) == Some(offset) || (offset == 0 && index.is_none()))
                    {
                        if got.is_some() || bytes.len() > len {
                            return Err(Error::Protocol(
                                "服务器返回的部件长度不符，请重新收取".into(),
                            ));
                        }
                        got = Some(bytes.len());
                        handle(bytes)?;
                    }
                }
            }
            Ok(())
        },
    )
    .await?;
    Ok(got)
}
