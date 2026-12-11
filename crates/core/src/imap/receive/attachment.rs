//! 附件：按 BODYSTRUCTURE 列清单、按部件分段下载。
//!
//! 从头到尾只发 EXAMINE、`BODYSTRUCTURE` 和 `BODY.PEEK[...]`，不发 SELECT、STORE，
//! 也不发不带 PEEK 的 BODY[]，所以保存附件不会把邮件标成已读。
use super::*;
use async_imap::imap_proto::{BodyStructure as S, ContentEncoding};
use std::borrow::Cow;

use crate::attachment::{
    self, AttachmentInfo, AttachmentKind, AttachmentSink, Disposition, Manifest, PartOutline, Transfer, TransferDecoder,
};

/// 缓存里记的一封邮件在服务器上的位置。
pub(crate) struct RemoteMail<'a> {
    pub folder: &'a str,
    pub kind: FolderKind,
    pub remote_id: &'a str,
}

type Params<'a> = Option<Vec<(Cow<'a, str>, Cow<'a, str>)>>;

fn params(list: &Params<'_>) -> Vec<(String, String)> {
    list.iter().flatten().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// 被封装邮件的主题：信封里是原始的头文字（可能是 RFC 2047 编码字），交给 mail-parser 解。
fn subject(raw: Option<&[u8]>) -> Option<String> {
    let raw = raw.filter(|r| !r.contains(&b'\r') && !r.contains(&b'\n') && r.len() <= 2048)?;
    let mut header = b"Subject: ".to_vec();
    header.extend_from_slice(raw);
    header.extend_from_slice(b"\r\n\r\n");
    let parsed = MessageParser::default().parse_headers(&header)?;
    parsed.subject().map(attachment::display_name).filter(|s| !s.is_empty())
}

/// 把服务器给的结构整理成协议无关的大纲。`body` 是被选作阅读正文的部件号。
pub(super) fn outline_structure(s: &S<'_>, body: &BTreeSet<Vec<u32>>) -> Vec<PartOutline> {
    let mut out = Vec::new();
    walk(s, &mut Vec::new(), None, body, 0, &mut out);
    out
}

fn walk(s: &S<'_>, path: &mut Vec<u32>, parent: Option<&str>, body: &BTreeSet<Vec<u32>>, depth: usize, out: &mut Vec<PartOutline>) {
    if depth > attachment::MAX_DEPTH || out.len() > attachment::MAX_ITEMS * 4 {
        return;
    }
    let (common, other, message_subject) = match s {
        S::Multipart { common, bodies, .. } => {
            let subtype = common.ty.subtype.to_ascii_lowercase();
            for (i, child) in bodies.iter().enumerate() {
                path.push(i as u32 + 1);
                walk(child, path, Some(&subtype), body, depth + 1, out);
                path.pop();
            }
            return;
        }
        S::Basic { common, other, .. } | S::Text { common, other, .. } => (common, other, None),
        S::Message { common, other, envelope, .. } => (common, other, Some(subject(envelope.subject.as_deref()))),
    };
    let leaf = if path.is_empty() { vec![1] } else { path.clone() };
    let mime = attachment::normalize_mime(&common.ty.ty, &common.ty.subtype);
    let disposition = common.disposition.as_ref();
    let disposition_params = disposition.map(|d| params(&d.params)).unwrap_or_default();
    let message = message_subject.is_some() || mime == "message/rfc822" || mime == "message/global";
    let name = attachment::decode_name(&disposition_params, &params(&common.ty.params)).or(message_subject.flatten());
    let wire = u64::from(other.octets);
    let (transfer, size, approx) = match &other.transfer_encoding {
        // 一行 76 个字符加回车换行
        ContentEncoding::Base64 => (Transfer::Base64, (wire - wire / 78 * 2) * 3 / 4, true),
        ContentEncoding::QuotedPrintable => (Transfer::QuotedPrintable, wire, true),
        _ => (Transfer::Identity, wire, false),
    };
    out.push(PartOutline {
        body: body.contains(&leaf),
        path: leaf,
        disposition: Disposition::parse(disposition.map(|d| d.ty.as_ref())),
        name,
        cid: other.id.as_deref().and_then(crate::imap::inline::normalize_cid).map(str::to_owned),
        size,
        approx,
        wire,
        transfer,
        in_alternative: parent == Some("alternative"),
        signature: parent == Some("signed") && attachment::is_signature(&mime),
        message,
        raw: None,
        mime,
    });
}

/// 只读打开文件夹，核对编号空间没变。
async fn examine(session: &mut ImapSession, raw: &str, expected: u32) -> Result<()> {
    let mut validity = None;
    let mut not_sticky = false;
    command(session, &format!("EXAMINE {}", quote_folder(raw)?), "只读打开文件夹", |r| {
        if let Response::Data { outcome, .. } | Response::Done { outcome, .. } = r {
            match &outcome.code {
                Some(ResponseCode::UidValidity(v)) => validity = Some(*v),
                Some(ResponseCode::UidNotSticky) => not_sticky = true,
                _ => {}
            }
        }
        Ok(())
    })
    .await?;
    if not_sticky || validity != Some(expected) {
        return Err(Error::Protocol("文件夹的邮件编号已重置，请重新收取后再操作".into()));
    }
    Ok(())
}

fn gone() -> Error {
    Error::Protocol("服务器上已找不到这封邮件，请重新收取".into())
}

/// 连上、找到文件夹、只读打开，返回会话和邮件编号。
async fn connect_to(endpoint: &ImapEndpoint, auth: &ImapAuth, mail: &RemoteMail<'_>) -> Result<(ImapSession, u32)> {
    let (validity, uid) = trash::remote_uid(mail.remote_id)?;
    let mut session = conn::connect(endpoint, auth, |_, _| {}).await?;
    let caps = conn::identify(&mut session).await?;
    let raw = locate_folder(&mut session, &caps, mail.folder, mail.kind).await?;
    examine(&mut session, &raw, validity).await?;
    Ok((session, uid))
}

/// 一条只读连接，按部件读一封邮件里的附件。全部保存时整个过程只用这一条连接。
pub(crate) struct PartReader {
    session: ImapSession,
    uid: u32,
    outline: Vec<PartOutline>,
    /// 整封不超过 512 KiB
    small: bool,
    /// 整封取回的小邮件原文（取不到结构时，或者清单和服务器给的结构对不上时才取）
    raw: Option<Vec<u8>>,
    /// 按整封原文拆出的结构，和 `raw` 一起取
    fallback: Vec<PartOutline>,
    /// 有命令发出去以后没读到它的完成应答就出了错：这条连接说不清状态了，不能再用
    broken: bool,
}

fn mismatch() -> Error {
    Error::Protocol("附件位置对不上，请重新收取这个邮箱后再试".into())
}

/// 整封取回（只取前 512 KiB），按 mail-parser 的结构拆。
async fn fetch_whole(session: &mut ImapSession, uid: u32) -> Result<(Vec<u8>, Vec<PartOutline>)> {
    let mut raw = None;
    let mut size = None;
    command(session, &format!("UID FETCH {uid} (UID RFC822.SIZE BODY.PEEK[]<0.{RAW_LIMIT}>)"), "取回整封邮件", |r| {
        if let Response::Fetch(_, attrs) = r
            && sections::has_uid(attrs, uid)
        {
            for a in attrs {
                match a {
                    Attr::BodySection { section: None, index: None | Some(0), data: Some(data) } => raw = Some(data.to_vec()),
                    Attr::Rfc822Size(n) => size = Some(*n as usize),
                    _ => {}
                }
            }
        }
        Ok(())
    })
    .await?;
    let raw = raw.ok_or_else(gone)?;
    if raw.len() >= RAW_LIMIT || size.is_some_and(|n| n > raw.len()) {
        return Err(Error::Protocol("服务器没有返回邮件结构，这封邮件太大，无法整封取回".into()));
    }
    let outline = MessageParser::default()
        .parse(&raw)
        .map(|m| attachment::outline_message(&m))
        .ok_or_else(|| Error::Protocol("邮件格式异常，无法拆出附件".into()))?;
    Ok((raw, outline))
}

/// 在结构里找清单里这一项对应的部件：先按部件号，再核对类型和清洗后的名字。
/// 对不上时找唯一一项类型和名字都相同的部件；还找不到就不猜。
fn locate(outline: &[PartOutline], item: &AttachmentInfo) -> Option<PartOutline> {
    let key = |name: &str, mime: &str, kind: AttachmentKind| attachment::safe_file_name(name, mime, kind, 0);
    let wanted = key(&item.name, &item.mime, item.kind);
    let same = |p: &&PartOutline| !p.body && p.mime == item.mime && key(&p.display(), &p.mime, p.kind()) == wanted;
    let path = attachment::parse_part(&item.part);
    if let Some(part) = outline.iter().find(|p| Some(&p.path) == path.as_ref()).filter(same) {
        return Some(part.clone());
    }
    let mut candidates = outline.iter().filter(same);
    match (candidates.next(), candidates.next()) {
        (Some(part), None) => Some(part.clone()),
        _ => None,
    }
}

impl PartReader {
    /// 连上并取一次结构，用来定位和核对附件。取不到结构、而清单说这是小邮件（`small`）时，
    /// 重新连接并整封取回再拆；内存仍有上限。
    pub(crate) async fn open(endpoint: &ImapEndpoint, auth: &ImapAuth, mail: &RemoteMail<'_>, small: bool) -> Result<Self> {
        let (mut session, uid) = connect_to(endpoint, auth, mail).await?;
        let mut found = None;
        let mut size = None;
        let fetched = command(&mut session, &format!("UID FETCH {uid} (UID RFC822.SIZE BODYSTRUCTURE)"), "获取邮件结构", |r| {
            if let Response::Fetch(_, attrs) = r
                && sections::has_uid(attrs, uid)
            {
                for a in attrs {
                    match a {
                        Attr::BodyStructure(s) => found = Some(outline_structure(s, &sections::body_paths(s))),
                        Attr::Rfc822Size(n) => size = Some(*n as usize),
                        _ => {}
                    }
                }
            }
            Ok(())
        })
        .await;
        match (fetched, found) {
            (Ok(()), Some(outline)) => {
                let small = size.is_some_and(|n| n <= RAW_LIMIT);
                Ok(Self { session, uid, outline, small, raw: None, fallback: Vec::new(), broken: false })
            }
            (Ok(()), None) => {
                // 区分"邮件已被移走"和"服务器漏回"
                let present = !search(&mut session, &format!("UID {uid}")).await?.is_empty();
                let _ = timeout(Duration::from_secs(2), session.logout()).await;
                Err(if present { Error::Protocol("服务器没有返回邮件结构，请稍后再试".into()) } else { gone() })
            }
            (Err(_), _) if small => {
                // 这条连接可能已经说不清状态，先退出再重新连
                let _ = timeout(Duration::from_secs(2), session.logout()).await;
                Self::whole(endpoint, auth, mail).await
            }
            (Err(error), _) => Err(error),
        }
    }

    /// 退路：重新连接，整封取回再拆。
    async fn whole(endpoint: &ImapEndpoint, auth: &ImapAuth, mail: &RemoteMail<'_>) -> Result<Self> {
        let (mut session, uid) = connect_to(endpoint, auth, mail).await?;
        let (raw, outline) = fetch_whole(&mut session, uid).await?;
        Ok(Self { session, uid, outline, small: true, raw: Some(raw), fallback: Vec::new(), broken: false })
    }

    /// 按现在服务器上的结构算出清单（给旧缓存补清单用）。
    pub(crate) fn manifest(&self, html: Option<&str>) -> Manifest {
        let refs = html.map(|h| crate::imap::inline::references_upto(h, attachment::MAX_ITEMS)).unwrap_or_default();
        attachment::classify(self.outline.clone(), &refs, self.small)
    }

    /// 找到清单里这一项对应的部件。小邮件的清单是收取时整封解析出来的，名字和类型的解法和服务器给的结构
    /// 可能不同（直接写着 GBK 文件名、multipart/digest 里没写类型的部件），在服务器的结构里对不上时
    /// 在同一条连接上整封取回，按收取时同样的解法再找一次。
    async fn find(&mut self, item: &AttachmentInfo) -> Result<PartOutline> {
        if let Some(part) = locate(&self.outline, item) {
            return Ok(part);
        }
        if self.small && self.raw.is_none() {
            self.broken = true;
            let (raw, outline) = fetch_whole(&mut self.session, self.uid).await?;
            self.broken = false;
            self.raw = Some(raw);
            self.fallback = outline;
        }
        locate(&self.fallback, item).ok_or_else(mismatch)
    }

    /// 上一次读取把连接留在了说不清的状态，调用方要断开重连。
    pub(crate) fn broken(&self) -> bool {
        self.broken
    }

    /// 把一个附件解码后写进 `sink`，每段 `chunk` 字节（正式取 1 MiB），返回写了多少字节。
    pub(crate) async fn read(&mut self, item: &AttachmentInfo, sink: &mut dyn AttachmentSink, chunk: usize) -> Result<u64> {
        let part = self.find(item).await?;
        let mut decoder = TransferDecoder::new(part.transfer);
        let mut out = Vec::new();
        // 整封原文里拆出来的部件带着它在原文里的位置
        if let Some((start, end)) = part.raw {
            let raw = self.raw.as_deref().ok_or_else(mismatch)?;
            decoder.push(raw.get(start..end).unwrap_or_default(), &mut out);
            decoder.finish(&mut out);
            sink.write(&out)?;
            return Ok(out.len() as u64);
        }
        let mut written = 0u64;
        let mut offset = 0u64;
        let chunk = chunk.max(1);
        while offset < part.wire {
            let len = chunk.min(usize::try_from(part.wire - offset).unwrap_or(usize::MAX));
            // 写入出错时这条命令的完成应答还没读：连接作废，下一项重新连
            self.broken = true;
            let got = sections::read_section_at(&mut self.session, self.uid, &part.path, offset, len, "读取附件", |bytes| {
                decoder.push(bytes, &mut out);
                written += out.len() as u64;
                // 解码结果不可能比编码长
                if written > part.wire {
                    return Err(Error::Protocol("服务器返回的附件内容异常，已停止保存".into()));
                }
                if !out.is_empty() {
                    sink.write(&out)?;
                    out.clear();
                }
                Ok(())
            })
            .await?;
            self.broken = false;
            match got {
                None => return Err(Error::Protocol("服务器没有返回附件内容，请稍后再试".into())),
                Some(0) => return Err(Error::Protocol("服务器返回的附件比结构里写的短，请重新收取后再试".into())),
                Some(n) => {
                    offset += n as u64;
                    if n < len && offset < part.wire {
                        return Err(Error::Protocol("服务器返回的附件比结构里写的短，请重新收取后再试".into()));
                    }
                }
            }
        }
        decoder.finish(&mut out);
        written += out.len() as u64;
        if !out.is_empty() {
            sink.write(&out)?;
        }
        Ok(written)
    }

    /// 发 LOGOUT，最多等 2 秒。
    pub(crate) async fn close(mut self) {
        let _ = timeout(Duration::from_secs(2), self.session.logout()).await;
    }
}

/// 给旧缓存补清单：取一次结构，不取内容。`html` 是缓存里的正文，用来判断哪些是内嵌图片。
pub(crate) async fn structure(endpoint: &ImapEndpoint, auth: &ImapAuth, mail: &RemoteMail<'_>, html: Option<&str>) -> Result<Manifest> {
    let reader = PartReader::open(endpoint, auth, mail, false).await?;
    let manifest = reader.manifest(html);
    reader.close().await;
    Ok(manifest)
}
