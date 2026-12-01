//! 将同一封邮件中 HTML 明确引用的 Content-ID 解析为离线位图。
use crate::{imap::inline, receive::InlineImage};
use mail_parser::{Message, MimeHeaders, PartType};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn from_message(message: &Message<'_>, html: &str) -> Vec<InlineImage> {
    let refs = inline::references(html);
    if refs.is_empty() {
        return vec![];
    }
    let mut candidates = BTreeMap::new();
    let mut stack = vec![0];
    while let Some(id) = stack.pop() {
        let Some(part) = message.part(id) else {
            continue;
        };
        if part
            .content_disposition()
            .is_some_and(|d| d.is_attachment())
        {
            continue;
        }
        match &part.body {
            PartType::Multipart(children) => stack.extend(children),
            PartType::Binary(_) | PartType::InlineBinary(_) if !part.is_encoding_problem => {
                let Some(cid) = part.content_id().and_then(inline::normalize_cid) else {
                    continue;
                };
                if !refs.contains(cid) {
                    continue;
                }
                let Some(ct) = part.content_type() else {
                    continue;
                };
                let mime = format!("{}/{}", ct.ctype(), ct.subtype().unwrap_or(""));
                // 同 CID 多个候选时拒绝猜测。先计重复再检查格式/大小。
                candidates
                    .entry(cid)
                    .and_modify(|v| *v = None)
                    .or_insert(Some((mime, part.contents())));
            }
            _ => {} // 转封邮件的资源不能与外层邮件互相解析。
        }
    }
    let mut budget = inline::MAX_TOTAL_BYTES;
    candidates
        .into_iter()
        .filter_map(|(cid, candidate)| {
            let (mime, bytes) = candidate?;
            if bytes.len() > budget {
                return None;
            }
            let image = inline::raster(cid, &mime, bytes)?;
            budget -= bytes.len();
            Some(image)
        })
        .take(inline::MAX_IMAGES)
        .collect()
}

use super::{ImapSession, Result, sections::read_section};
use async_imap::imap_proto::{BodyStructure as S, ContentEncoding};

#[derive(Debug)]
struct Candidate {
    path: Vec<u32>,
    mime: &'static str,
    transfer: &'static str,
    size: usize,
}

/// 元数据也有预算。若命名的内嵌资源过多，保留邮件正文但不猜测不完整目录里的 CID。
pub(super) struct Directory {
    slots: BTreeMap<String, Option<Candidate>>,
    overflow: bool,
}
impl Directory {
    pub(super) fn new(body: &S<'_>) -> Self {
        let mut dir = Self {
            slots: BTreeMap::new(),
            overflow: false,
        };
        dir.walk(body, &mut Vec::new());
        dir
    }

    fn walk(&mut self, node: &S<'_>, path: &mut Vec<u32>) {
        if self.overflow || path.len() > 64 {
            return;
        }
        match node {
            S::Multipart { bodies, common, .. }
                if !common
                    .disposition
                    .as_ref()
                    .is_some_and(|v| v.ty.eq_ignore_ascii_case("attachment")) =>
            {
                for (i, child) in bodies.iter().enumerate() {
                    path.push((i + 1) as u32);
                    self.walk(child, path);
                    path.pop();
                }
            }
            S::Basic { common, other, .. }
                if common.ty.ty.eq_ignore_ascii_case("image")
                    && !common
                        .disposition
                        .as_ref()
                        .is_some_and(|d| d.ty.eq_ignore_ascii_case("attachment")) =>
            {
                let Some(cid) = other.id.as_deref().and_then(inline::normalize_cid) else {
                    return;
                };
                if self.slots.len() >= 256 {
                    self.overflow = true;
                    return;
                }
                let size = other.octets as usize;
                let candidate = inline::allowed_mime(&format!("image/{}", common.ty.subtype))
                    .and_then(|mime| {
                        let transfer = match &other.transfer_encoding {
                            ContentEncoding::Base64 => "base64",
                            ContentEncoding::QuotedPrintable => "quoted-printable",
                            ContentEncoding::Binary
                            | ContentEncoding::SevenBit
                            | ContentEncoding::EightBit => "binary",
                            _ => return None,
                        };
                        (size > 0 && size <= MAX_WIRE_PART).then(|| Candidate {
                            path: if path.is_empty() {
                                vec![1]
                            } else {
                                path.clone()
                            },
                            mime,
                            transfer,
                            size,
                        })
                    });
                self.slots
                    .entry(cid.into())
                    .and_modify(|v| *v = None)
                    .or_insert(candidate);
            }
            _ => {}
        }
    }

    pub(super) async fn fetch(
        self,
        session: &mut ImapSession,
        uid: u32,
        refs: BTreeSet<String>,
    ) -> Result<Vec<InlineImage>> {
        let mut out = Vec::new();
        if self.overflow {
            return Ok(out);
        }
        let mut wire = inline::MAX_TOTAL_BYTES * 2;
        let mut budget = inline::MAX_TOTAL_BYTES;
        for cid in refs.into_iter().take(inline::MAX_IMAGES) {
            let Some(Some(img)) = self.slots.get(&cid) else {
                continue;
            };
            if img.size > wire || budget == 0 {
                continue;
            }
            wire -= img.size;
            read_section(
                session,
                uid,
                &img.path,
                img.size,
                "读取内嵌图片",
                |bytes| {
                    let mut raw = format!(
                        "Content-Type: {}\r\nContent-Transfer-Encoding: {}\r\n\r\n",
                        img.mime, img.transfer
                    )
                    .into_bytes();
                    raw.extend_from_slice(bytes);
                    if let Some(msg) = mail_parser::MessageParser::default().parse(&raw) {
                        let part = msg.root_part();
                        let data = part.contents();
                        if !part.is_encoding_problem
                            && data.len() <= budget
                            && let Some(v) = inline::raster(&cid, img.mime, data)
                        {
                            budget -= data.len();
                            out.push(v);
                        }
                    }
                    Ok(())
                },
            )
            .await?;
        }
        Ok(out)
    }
}
const MAX_WIRE_PART: usize = inline::MAX_IMAGE_BYTES * 2;
