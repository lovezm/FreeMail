//! 附件：判断邮件里哪些部件算附件、清洗文件名、传输解码、写到磁盘。
//!
//! 附件内容不进数据库。收信时只记一份清单（文件名、类型、大小、在服务器上怎么找到它），
//! 保存时按需从邮箱服务器取回，边下边写到用户选的位置。
//!
//! IMAP 的大小邮件、给旧缓存补清单、下载前核对，三处都先把邮件结构整理成协议无关的
//! [`PartOutline`]，再交给同一个 [`classify`]，所以结论一致。

mod decode;
mod files;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;

use mail_parser::{MessageParser, MimeHeaders, PartType};
use serde::{Deserialize, Serialize};

pub(crate) use decode::{Transfer, TransferDecoder};
pub(crate) use files::{TempTarget, VecSink};
pub use files::{AttachmentSink, DownloadControl, DownloadProgress, DownloadStage, FileSink};

/// 单个附件超过这个大小，保存前要用户确认一次。
pub const LARGE_ATTACHMENT: u64 = 100 * 1024 * 1024;
/// 清单最多记这么多项，多出来的只计数。
pub(crate) const MAX_ITEMS: usize = 256;
/// 清洗后的文件名最长这么多个 UTF-8 字节，给"名字 (12)"这类序号和各系统的路径上限留出余量。
const MAX_FILE_NAME_BYTES: usize = 200;
/// 结构嵌套最多看这么多层。
pub(crate) const MAX_DEPTH: usize = 32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AttachmentKind {
    /// 普通文件
    #[default]
    File,
    /// 被转发的整封邮件（message/rfc822），保存成 .eml
    Message,
    /// Graph 的云端链接附件，只有链接、没有内容，不能下载
    Link,
}

/// 清单里的一项。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentInfo {
    /// IMAP 部件号（例如 "2.1"）；Graph 附件编号
    pub part: String,
    /// 解码后用于显示的名字（已去控制字符和方向控制符），可以为空
    pub name: String,
    /// 小写的 type/subtype，不合规时是 application/octet-stream
    pub mime: String,
    /// 解码后的字节数
    pub size: u64,
    /// 大小是估算的（IMAP 大邮件按编码长度估、Graph 给的大小）
    #[serde(default)]
    pub approx: bool,
    /// 被 HTML 正文 `cid:` 引用的内嵌资源，界面默认不列
    #[serde(default)]
    pub inline: bool,
    #[serde(default)]
    pub kind: AttachmentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cid: Option<String>,
}

/// 一封邮件的附件清单，加密后存进 `received_mail.attachments`。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    /// 最多 256 项
    pub items: Vec<AttachmentInfo>,
    /// 附件总数（不含内嵌资源），清单截断时比 `items` 里的多
    #[serde(default)]
    pub count: u32,
    #[serde(default)]
    pub truncated: bool,
    /// 整封不超过 512 KiB（IMAP）：下载时取不到结构，可以整封取回再拆
    #[serde(default)]
    pub small: bool,
}

impl Manifest {
    /// 按部件号精确查找。界面和接口传来的编号只用来查这张表。
    pub fn find(&self, part: &str) -> Option<&AttachmentInfo> {
        self.items.iter().find(|item| item.part == part)
    }

    /// "全部保存"会存的项：不含内嵌资源和云端链接。
    pub fn savable(&self) -> impl Iterator<Item = &AttachmentInfo> {
        self.items.iter().filter(|item| !item.inline && item.kind != AttachmentKind::Link)
    }
}

/// 部件头里写的处置方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Disposition {
    None,
    Inline,
    Attachment,
}

impl Disposition {
    pub(crate) fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim) {
            Some(v) if v.eq_ignore_ascii_case("attachment") => Self::Attachment,
            Some(v) if v.eq_ignore_ascii_case("inline") => Self::Inline,
            _ => Self::None,
        }
    }
}

/// 邮件结构里的一个叶子部件，和协议无关。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PartOutline {
    /// IMAP 部件号；单部件邮件的正文是 [1]
    pub path: Vec<u32>,
    pub mime: String,
    pub disposition: Disposition,
    /// 解码后的原始名字；被封装的邮件没有文件名时是它的主题
    pub name: Option<String>,
    pub cid: Option<String>,
    /// 解码后的大小（可能是估算）
    pub size: u64,
    pub approx: bool,
    /// 编码后的长度，按段读取时用
    pub wire: u64,
    pub transfer: Transfer,
    /// 直接父节点是 multipart/alternative
    pub in_alternative: bool,
    /// multipart/signed 里的签名部件
    pub signature: bool,
    /// message/rfc822 或 message/global
    pub message: bool,
    /// 被选作阅读正文的部件
    pub body: bool,
    /// 整封原文里这个部件内容的位置（只有整封下载过的小邮件才有）
    pub raw: Option<(usize, usize)>,
}

impl PartOutline {
    pub(crate) fn part_id(&self) -> String {
        part_id(&self.path)
    }

    pub(crate) fn kind(&self) -> AttachmentKind {
        if self.message { AttachmentKind::Message } else { AttachmentKind::File }
    }

    /// 清单里显示的名字：被封装的邮件补上 .eml。
    pub(crate) fn display(&self) -> String {
        let name = self.name.as_deref().unwrap_or_default();
        if self.message { eml_name(name) } else { display_name(name) }
    }
}

/// 被封装邮件的显示名：有名字而没有 .eml 时补上。
pub(crate) fn eml_name(raw: &str) -> String {
    let name = display_name(raw);
    if !name.is_empty() && !has_extension(&name, "eml") { format!("{name}.eml") } else { name }
}

pub(crate) fn part_id(path: &[u32]) -> String {
    path.iter().map(u32::to_string).collect::<Vec<_>>().join(".")
}

/// 部件号文本换回数字；不是"数字.数字"的写法时为空。
pub(crate) fn parse_part(part: &str) -> Option<Vec<u32>> {
    if part.is_empty() || part.len() > 64 {
        return None;
    }
    part.split('.')
        .map(|n| n.parse::<u32>().ok().filter(|v| *v > 0 && v.to_string() == n))
        .collect()
}

fn has_extension(name: &str, ext: &str) -> bool {
    split_extension(name).1.is_some_and(|e| e[1..].eq_ignore_ascii_case(ext))
}

const SIGNATURE_TYPES: [&str; 3] = ["application/pkcs7-signature", "application/x-pkcs7-signature", "application/pgp-signature"];

pub(crate) fn is_signature(mime: &str) -> bool {
    SIGNATURE_TYPES.contains(&mime)
}

/// 判定每个叶子部件是正文、附件还是内嵌资源。`refs` 是 HTML 正文里 `cid:` 引用的编号。
pub(crate) fn classify(parts: Vec<PartOutline>, refs: &BTreeSet<String>, small: bool) -> Manifest {
    let mut manifest = Manifest { small, ..Manifest::default() };
    for part in parts {
        let inline = if part.message {
            false
        } else if part.body
            // 同一内容的另一种排版（例如 text/enriched）
            || (part.in_alternative && part.disposition != Disposition::Attachment && part.name.is_none())
            || part.signature
        {
            continue;
        } else {
            part.disposition != Disposition::Attachment && part.cid.as_ref().is_some_and(|cid| refs.contains(cid))
        };
        if !inline {
            manifest.count = manifest.count.saturating_add(1);
        }
        if manifest.items.len() >= MAX_ITEMS {
            manifest.truncated = true;
            continue;
        }
        manifest.items.push(AttachmentInfo {
            part: part.part_id(),
            name: part.display(),
            mime: part.mime.clone(),
            size: part.size,
            approx: part.approx,
            inline,
            kind: part.kind(),
            cid: part.cid.clone(),
        });
    }
    manifest
}

/// 规范的小写 type/subtype；不合规时是 application/octet-stream。
pub(crate) fn normalize_mime(ty: &str, subtype: &str) -> String {
    let token = |s: &str| {
        !s.is_empty() && s.len() <= 127 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$&-^_.+".contains(&b))
    };
    let (ty, subtype) = (ty.trim(), subtype.trim());
    if token(ty) && token(subtype) {
        format!("{}/{}", ty.to_ascii_lowercase(), subtype.to_ascii_lowercase())
    } else {
        "application/octet-stream".into()
    }
}

/// 整封解析过的小邮件的结构。根部件的编号为 0；单部件邮件的部件号是 [1]。
pub(crate) fn outline_message(m: &mail_parser::Message<'_>) -> Vec<PartOutline> {
    let mut out = Vec::new();
    let body: BTreeSet<u32> = m.text_body.iter().chain(&m.html_body).copied().collect();
    walk_message(m, 0, &mut Vec::new(), None, &body, 0, &mut out);
    out
}

fn walk_message(
    m: &mail_parser::Message<'_>,
    id: u32,
    path: &mut Vec<u32>,
    parent: Option<&str>,
    body: &BTreeSet<u32>,
    depth: usize,
    out: &mut Vec<PartOutline>,
) {
    let Some(part) = m.part(id) else { return };
    if depth > MAX_DEPTH || out.len() > MAX_ITEMS * 4 {
        return;
    }
    let ct = part.content_type();
    let (ty, subtype) = match ct {
        Some(ct) => (ct.ctype().to_owned(), ct.subtype().unwrap_or_default().to_owned()),
        // multipart/digest 里没写类型的部件按 RFC 2046 是 message/rfc822，和服务器给的结构一致
        None if matches!(part.body, PartType::Message(_)) => ("message".to_owned(), "rfc822".to_owned()),
        None => ("text".to_owned(), "plain".to_owned()),
    };
    if let PartType::Multipart(children) = &part.body {
        let subtype = subtype.to_ascii_lowercase();
        for (i, child) in children.iter().enumerate() {
            path.push(i as u32 + 1);
            walk_message(m, *child, path, Some(&subtype), body, depth + 1, out);
            path.pop();
        }
        return;
    }
    let mime = normalize_mime(&ty, &subtype);
    let disposition_header = part.content_disposition();
    let disposition = Disposition::parse(disposition_header.map(|d| d.ctype()));
    let message = matches!(part.body, PartType::Message(_)) || mime == "message/rfc822" || mime == "message/global";
    // 文件名从原始头里的参数解：mail-parser 解 RFC 2231 续行时每段单独解码，
    // 多字节字符跨段（GB18030、UTF-8 都会）就成了乱码
    let header = m.raw_message().get(part.offset_header as usize..part.offset_body as usize).unwrap_or_default();
    let (disposition_params, type_params) = header_params(header);
    let mut name = decode_name(&disposition_params, &type_params)
        .or_else(|| part.attachment_name().map(display_name).filter(|n| !n.is_empty()));
    if message && name.is_none() {
        name = part.message().and_then(|inner| inner.subject()).map(display_name).filter(|n| !n.is_empty());
    }
    let raw = m.raw_message();
    let start = (part.offset_body as usize).min(raw.len());
    let end = (part.offset_end as usize).clamp(start, raw.len());
    let wire = (end - start) as u64;
    let transfer = match part.encoding {
        mail_parser::Encoding::Base64 => Transfer::Base64,
        mail_parser::Encoding::QuotedPrintable => Transfer::QuotedPrintable,
        mail_parser::Encoding::None => Transfer::Identity,
    };
    // 和下载时一样从原文解码来数，文本附件不受字符集转换影响
    let size = decode::decoded_len(&raw[start..end], transfer);
    let text_body = matches!(part.body, PartType::Text(_) | PartType::Html(_));
    out.push(PartOutline {
        path: if path.is_empty() { vec![1] } else { path.clone() },
        disposition,
        name,
        cid: part.content_id().and_then(crate::imap::inline::normalize_cid).map(str::to_owned),
        size,
        approx: false,
        wire,
        transfer,
        in_alternative: parent == Some("alternative"),
        signature: parent == Some("signed") && is_signature(&mime),
        message,
        body: body.contains(&id) && text_body && disposition != Disposition::Attachment,
        raw: Some((start, end)),
        mime,
    })
}

/// MIME 头里的参数：（名字, 值）。
pub(crate) type Params = Vec<(String, String)>;

/// 从一段原始 MIME 头里取出 Content-Disposition 和 Content-Type 的参数。
/// 头不是 UTF-8 时按 GB18030 解：没按规范编码、直接写着 GBK 文件名的邮件不少。
pub(crate) fn header_params(raw: &[u8]) -> (Params, Params) {
    let text = match std::str::from_utf8(raw) {
        Ok(text) => text.to_owned(),
        Err(_) => match mail_parser::decoders::charsets::map::charset_decoder(b"gb18030") {
            Some(decode) => decode(raw),
            None => String::from_utf8_lossy(raw).into_owned(),
        },
    };
    let mut lines: Vec<String> = Vec::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        match (line.starts_with([' ', '\t']), lines.last_mut()) {
            (true, Some(last)) => {
                last.push(' ');
                last.push_str(line.trim_start());
            }
            _ => lines.push(line.to_owned()),
        }
    }
    let mut disposition = Vec::new();
    let mut content_type = Vec::new();
    for line in &lines {
        let Some((name, value)) = line.split_once(':') else { continue };
        let target = match name.trim() {
            n if n.eq_ignore_ascii_case("content-disposition") => &mut disposition,
            n if n.eq_ignore_ascii_case("content-type") => &mut content_type,
            _ => continue,
        };
        if target.is_empty() {
            *target = split_params(value);
        }
    }
    (disposition, content_type)
}

/// `type; key=value; key="quoted \" value"` 里的参数，类型本身不要。
fn split_params(value: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut chars = value.chars().peekable();
    // 跳过类型
    for c in chars.by_ref() {
        if c == ';' {
            break;
        }
    }
    while chars.peek().is_some() && out.len() < 64 {
        let key: String = chars.by_ref().take_while(|c| *c != '=').collect::<String>().trim().trim_start_matches(';').trim().to_owned();
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        let mut value = String::new();
        if chars.peek() == Some(&'"') {
            chars.next();
            while let Some(c) = chars.next() {
                match c {
                    '\\' => value.extend(chars.next()),
                    '"' => break,
                    c => value.push(c),
                }
            }
            for c in chars.by_ref() {
                if c == ';' {
                    break;
                }
            }
        } else {
            for c in chars.by_ref() {
                if c == ';' {
                    break;
                }
                value.push(c);
            }
            value = value.trim().to_owned();
        }
        if !key.is_empty() {
            out.push((key, value));
        }
    }
    out
}

/// RFC 2231 写法的参数（`filename*=`、`filename*0*=`、`filename*1=`……）：
/// 各段按序号接起来，百分号编码的段先还原成字节，整串再按第一段声明的字符集解码。
fn rfc2231(list: &[(String, String)], base: &str) -> Option<String> {
    let mut segments: Vec<(u32, bool, &str)> = Vec::new();
    for (key, value) in list {
        let key = key.trim().to_ascii_lowercase();
        let Some(rest) = key.strip_prefix(base).and_then(|r| r.strip_prefix('*')) else { continue };
        if rest.is_empty() {
            segments.push((0, true, value));
            continue;
        }
        let (number, encoded) = match rest.strip_suffix('*') {
            Some(number) => (number, true),
            None => (rest, false),
        };
        if let Some(n) = number.parse::<u32>().ok().filter(|n| n.to_string() == number && *n < 64) {
            segments.push((n, encoded, value));
        }
    }
    segments.sort_by_key(|s| s.0);
    segments.dedup_by_key(|s| s.0);
    let mut charset = String::new();
    let mut bytes = Vec::new();
    for (i, (n, encoded, value)) in segments.iter().enumerate() {
        if *n != i as u32 || bytes.len() > 4096 {
            break;
        }
        let mut value: &str = value;
        if i == 0 && *encoded
            && let Some((set, rest)) = value.split_once('\'')
            && let Some((_language, text)) = rest.split_once('\'')
        {
            charset = set.trim().to_owned();
            value = text;
        }
        if *encoded {
            bytes.extend(percent_encoding::percent_decode_str(value));
        } else {
            bytes.extend_from_slice(value.as_bytes());
        }
    }
    if bytes.is_empty() {
        return None;
    }
    let decoder = (!charset.is_empty()).then(|| mail_parser::decoders::charsets::map::charset_decoder(charset.as_bytes())).flatten();
    Some(match decoder {
        Some(decode) => decode(&bytes),
        None => String::from_utf8_lossy(&bytes).into_owned(),
    })
}

/// 普通写法的参数值，可能是 RFC 2047 的编码字（`=?GBK?B?...?=`），交给 mail-parser 解。
fn encoded_words(value: &str) -> Option<String> {
    if !value.contains("=?") {
        return Some(value.to_owned());
    }
    if value.contains(['\r', '\n', '\0']) {
        return None;
    }
    let header = format!(
        "Content-Disposition: attachment; filename=\"{}\"\r\n\r\n",
        value.replace('\\', "\\\\").replace('"', "\\\"")
    );
    let parsed = MessageParser::default().parse_headers(header.as_bytes())?;
    parsed.root_part().attachment_name().map(str::to_owned)
}

/// 附件的名字：先看处置里的 filename，再看类型里的 name；RFC 2231 写法优先于普通写法。
/// IMAP 的 BODYSTRUCTURE 只给参数，整封解析的小邮件从原始头里取参数，两边都走这里。
pub(crate) fn decode_name(disposition: &[(String, String)], content_type: &[(String, String)]) -> Option<String> {
    for (list, base) in [(disposition, "filename"), (content_type, "name")] {
        let plain = list
            .iter()
            .find(|(key, value)| key.trim().eq_ignore_ascii_case(base) && !value.contains(['\r', '\n', '\0']))
            .and_then(|(_, value)| encoded_words(value));
        if let Some(name) = rfc2231(list, base).or(plain).map(|name| display_name(&name)).filter(|name| !name.is_empty()) {
            return Some(name);
        }
    }
    None
}

/// 用于显示的名字：去掉控制字符、方向控制符和零宽字符，去掉首尾空白，最长 255 个字符。
/// 方向控制符（例如 U+202E）能把 `invoice` + 控制符 + `fdp.exe` 显示成 `invoiceexe.pdf`。
pub fn display_name(raw: &str) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
    };
    let kept: String = raw.chars().filter(|c| !hidden(*c)).collect();
    let kept = kept.trim();
    if kept.chars().count() <= 255 {
        return kept.to_owned();
    }
    // 太长时截主名，扩展名留着
    let (stem, ext) = split_extension(kept);
    let ext = ext.unwrap_or_default();
    let mut out: String = stem.chars().take(255 - ext.chars().count()).collect();
    out.push_str(ext);
    out
}

/// 最后一个点之后的 1 到 16 个 ASCII 字母数字算扩展名，返回（主名, 带点的扩展名）。
fn split_extension(name: &str) -> (&str, Option<&str>) {
    match name.rfind('.') {
        Some(at) if at > 0 => {
            let ext = &name[at + 1..];
            if (1..=16).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
                (&name[..at], Some(&name[at..]))
            } else {
                (name, None)
            }
        }
        _ => (name, None),
    }
}

/// 按字符边界把主名截短，让整个名字不超过 200 个 UTF-8 字节，扩展名保留。
fn fit(stem: &str, ext: &str) -> String {
    let room = MAX_FILE_NAME_BYTES.saturating_sub(ext.len());
    let mut cut = stem.len().min(room);
    while !stem.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}{ext}", stem[..cut].trim_end())
}

fn extension_for(mime: &str, kind: AttachmentKind) -> &'static str {
    if kind == AttachmentKind::Message {
        return ".eml";
    }
    match mime {
        "application/pdf" => ".pdf",
        "application/zip" | "application/x-zip-compressed" => ".zip",
        "image/png" => ".png",
        "image/jpeg" | "image/jpg" => ".jpg",
        "image/gif" => ".gif",
        "image/webp" => ".webp",
        "text/plain" => ".txt",
        "text/html" => ".html",
        "text/csv" => ".csv",
        "text/calendar" => ".ics",
        "application/json" => ".json",
        "application/xml" | "text/xml" => ".xml",
        "application/msword" => ".doc",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => ".docx",
        "application/vnd.ms-excel" => ".xls",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => ".xlsx",
        "application/vnd.ms-powerpoint" => ".ppt",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => ".pptx",
        "audio/mpeg" => ".mp3",
        "video/mp4" => ".mp4",
        "application/vnd.rar" | "application/x-rar-compressed" => ".rar",
        "application/x-7z-compressed" => ".7z",
        "application/gzip" | "application/x-gzip" => ".gz",
        "message/rfc822" | "message/global" => ".eml",
        _ => ".bin",
    }
}

/// Windows 不允许的设备名，大小写不分，后面带不带扩展名都算。
fn reserved(stem: &str) -> bool {
    let upper = stem.trim_end().to_uppercase();
    if ["CON", "PRN", "AUX", "NUL"].contains(&upper.as_str()) {
        return true;
    }
    let digit = |rest: &str| {
        let mut chars = rest.chars();
        matches!((chars.next(), chars.next()), (Some('0'..='9' | '¹' | '²' | '³'), None))
    };
    upper.strip_prefix("COM").is_some_and(digit) || upper.strip_prefix("LPT").is_some_and(digit)
}

/// 能放心写进任何文件系统的文件名。`index` 从 1 开始，没有名字时生成"附件-1.pdf"。
pub fn safe_file_name(name: &str, mime: &str, kind: AttachmentKind, index: usize) -> String {
    let shown = display_name(name);
    let replaced: String = shown
        .chars()
        .map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c })
        .collect();
    let trimmed = replaced.trim_matches(|c: char| c == '.' || c.is_whitespace());
    let mut out = if trimmed.chars().all(|c| c == '_' || c == '.') {
        format!("附件-{index}{}", extension_for(mime, kind))
    } else {
        let first = trimmed.split('.').next().unwrap_or_default();
        if reserved(first) { format!("_{trimmed}") } else { trimmed.to_owned() }
    };
    if kind == AttachmentKind::Message && !has_extension(&out, "eml") {
        out.push_str(".eml");
    }
    let (stem, ext) = split_extension(&out);
    fit(stem, ext.unwrap_or_default())
}

/// "报告.pdf" 的第 n 个替身"报告 (n).pdf"；加了序号之后再按 200 字节截一次。
pub(crate) fn numbered(name: &str, n: usize) -> String {
    let (stem, ext) = split_extension(name);
    fit(stem, &format!(" ({n}){}", ext.unwrap_or_default()))
}

const RISKY_EXTENSIONS: &[&str] = &[
    // Windows 上双击就运行的程序、脚本、安装包、快捷方式和控制台
    "exe", "com", "bat", "cmd", "scr", "pif", "msi", "msp", "msix", "appx", "appinstaller", "ps1", "psm1", "vbs", "vbe", "js",
    "jse", "wsf", "wsh", "wsc", "sct", "hta", "cpl", "msc", "chm", "xll", "jar", "jnlp", "lnk", "url", "scf", "reg", "inf",
    "cab", "settingcontent-ms", "library-ms",
    // macOS：程序、终端脚本和终端配置、脚本编辑器和自动操作的脚本、位置文件、安装包和磁盘映像
    "app", "command", "tool", "terminal", "term", "scpt", "applescript", "workflow", "webloc", "inetloc", "fileloc", "sh", "dmg",
    "pkg", "iso", "img", "vhd", "vhdx",
    // 会被浏览器当网页打开、能运行脚本的
    "html", "htm", "xhtml", "svg", "mht", "mhtml",
];

const RISKY_TYPES: &[&str] = &[
    "application/x-msdownload",
    "application/x-msdos-program",
    "application/x-ms-installer",
    "application/x-msi",
    "application/x-executable",
    "application/x-sh",
    "application/x-shellscript",
    "application/vnd.microsoft.portable-executable",
    "application/java-archive",
    "application/x-apple-diskimage",
    "application/x-java-jnlp-file",
    "application/vnd.ms-htmlhelp",
    "application/hta",
    "text/html",
    "application/xhtml+xml",
    "image/svg+xml",
];

/// 打开时能执行代码（或被浏览器当网页执行）的文件。界面上给出提示。
/// 扩展名取最后一个点之后的全部：`.settingcontent-ms` 这类带连字符的也要认出来。
pub fn is_risky(file_name: &str, mime: &str) -> bool {
    let name = file_name.trim().trim_end_matches(|c: char| c == '.' || c.is_whitespace());
    let ext = name.rsplit_once('.').filter(|(stem, _)| !stem.is_empty()).map(|(_, ext)| ext.trim().to_ascii_lowercase());
    ext.is_some_and(|e| RISKY_EXTENSIONS.contains(&e.as_str())) || RISKY_TYPES.contains(&mime.to_ascii_lowercase().as_str())
}
