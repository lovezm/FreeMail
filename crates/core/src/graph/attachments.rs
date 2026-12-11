//! Graph 的附件：列清单（不取内容）、按需流式下载。只发 GET，不会把邮件标成已读。
use super::*;
use crate::attachment::{self, AttachmentInfo, AttachmentKind, AttachmentSink, Manifest};
use crate::receive::InlineImage;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::collections::BTreeSet;

/// 列附件最多翻这么多页（每页 50 个）。
const LIST_PAGES: usize = 10;
/// `$value` 不被支持时退回用 contentBytes 取，只对这么大以内的文件这样做：要整个读进内存。
const FALLBACK_LIMIT: u64 = 10 * 1024 * 1024;
/// 写入上限比清单里的大小多留这么多：Graph 给的大小是估算。
const SLACK: u64 = 64 * 1024;

#[derive(Deserialize)]
struct ListPage {
    #[serde(default)]
    value: Vec<Listed>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
}

/// 列附件时拿到的一项，不含内容。
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Listed {
    pub id: String,
    #[serde(rename = "@odata.type")]
    pub ty: Option<String>,
    pub name: Option<String>,
    pub content_type: Option<String>,
    pub size: Option<u64>,
    pub is_inline: Option<bool>,
    pub content_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Bytes {
    content_bytes: String,
}

/// 能放进网址路径里的一段编号。
pub(super) fn valid_component(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= 4096 && !matches!(id, "." | "..") && !id.chars().any(char::is_control)
}

/// `…/me/messages/{id}/attachments`，编号按路径段编码。
fn base(remote_id: &str) -> Result<Url> {
    if !valid_component(remote_id) {
        return Err(Error::Invalid("邮件标识无效，请重新收取".into()));
    }
    let mut url = Url::parse(BASE).expect("固定的 Graph 基址");
    url.path_segments_mut().expect("HTTPS 地址").pop_if_empty().extend(["me", "messages", remote_id, "attachments"]);
    Ok(url)
}

/// 列出一封邮件的附件，不带内容。返回（附件，后面是不是还有没列完的）。
pub(super) async fn list(http: &dyn HttpClient, token: &str, remote_id: &str) -> Result<(Vec<Listed>, bool)> {
    let base = base(remote_id)?;
    let mut page = base.clone();
    page.query_pairs_mut().append_pair("$select", "id,name,contentType,size,isInline,contentId").append_pair("$top", "50");
    let mut found = Vec::new();
    let mut visited = HashSet::new();
    for _ in 0..LIST_PAGES {
        if !visited.insert(page.clone()) {
            return Err(Error::Protocol("Graph 返回了重复的翻页地址".into()));
        }
        let result: ListPage = get(http, token, page.as_str()).await?;
        found.extend(result.value.into_iter().filter(|a| valid_component(&a.id)));
        let Some(next) = result.next else { return Ok((found, false)) };
        let next = graph_url(&next)?;
        // 翻页只能翻同一封邮件的附件
        if next.path() != base.path() {
            return Err(Error::Protocol("Graph 返回了无效的翻页地址".into()));
        }
        page = next;
    }
    Ok((found, true))
}

fn kind_of(ty: Option<&str>) -> Option<AttachmentKind> {
    match ty {
        None | Some("#microsoft.graph.fileAttachment") => Some(AttachmentKind::File),
        Some("#microsoft.graph.itemAttachment") => Some(AttachmentKind::Message),
        Some("#microsoft.graph.referenceAttachment") => Some(AttachmentKind::Link),
        Some(_) => None,
    }
}

/// 列出来的附件整理成清单。`isInline` 为真、并且 Content-ID 被正文引用的才算内嵌；大小都是估算。
pub(super) fn manifest(listed: &[Listed], more: bool, refs: &BTreeSet<String>) -> Manifest {
    let mut manifest = Manifest { truncated: more, ..Manifest::default() };
    for a in listed {
        let Some(kind) = kind_of(a.ty.as_deref()) else { continue };
        let cid = a.content_id.as_deref().and_then(crate::imap::inline::normalize_cid).map(str::to_owned);
        let inline = kind == AttachmentKind::File && a.is_inline == Some(true) && cid.as_ref().is_some_and(|c| refs.contains(c));
        let raw_name = a.name.as_deref().unwrap_or_default();
        let name = if kind == AttachmentKind::Message { attachment::eml_name(raw_name) } else { attachment::display_name(raw_name) };
        let mime = match a.content_type.as_deref().and_then(|t| t.split(';').next()?.split_once('/')) {
            Some((ty, subtype)) => attachment::normalize_mime(ty, subtype),
            None if kind == AttachmentKind::Message => "message/rfc822".into(),
            None => "application/octet-stream".into(),
        };
        if !inline {
            manifest.count = manifest.count.saturating_add(1);
        }
        if manifest.items.len() >= attachment::MAX_ITEMS {
            manifest.truncated = true;
            continue;
        }
        manifest.items.push(AttachmentInfo {
            part: a.id.clone(),
            name,
            mime,
            size: a.size.unwrap_or(0),
            approx: true,
            inline,
            kind,
            cid,
        });
    }
    manifest
}

/// 收信时调用：有附件、或者 HTML 里引用了内嵌图片时，只列一次附件，同时供清单和内嵌图片使用。
/// 两者都不是时不发请求。列附件失败时清单记为不知道，不影响收这封信，和"可选图片失败不丢信"一致。
pub(super) async fn collect(
    http: &dyn HttpClient,
    token: &str,
    msg_id: &str,
    html: Option<&str>,
    has_attachments: Option<bool>,
) -> (Option<Manifest>, Vec<InlineImage>) {
    let refs = html.map(|h| crate::imap::inline::references_upto(h, attachment::MAX_ITEMS)).unwrap_or_default();
    if has_attachments != Some(true) && refs.is_empty() {
        return (has_attachments.map(|_| Manifest::default()), Vec::new());
    }
    match list(http, token, msg_id).await {
        Ok((listed, more)) => {
            let images = inline::images(http, token, msg_id, html, &listed).await;
            (Some(manifest(&listed, more, &refs)), images)
        }
        Err(_) => (None, Vec::new()),
    }
}

/// 给旧缓存补清单：只列附件，不取内容。
pub(crate) async fn structure(http: &dyn HttpClient, token: &str, remote_id: &str, html: Option<&str>) -> Result<Manifest> {
    let refs = html.map(|h| crate::imap::inline::references_upto(h, attachment::MAX_ITEMS)).unwrap_or_default();
    let (listed, more) = list(http, token, remote_id).await?;
    Ok(manifest(&listed, more, &refs))
}

/// 写入时数着上限，超出就停。
struct Limited<'a> {
    inner: &'a mut dyn AttachmentSink,
    left: u64,
}

impl AttachmentSink for Limited<'_> {
    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        self.left = self
            .left
            .checked_sub(bytes.len() as u64)
            .ok_or_else(|| Error::Protocol("附件比清单里写的大很多，已停止保存".into()))?;
        self.inner.write(bytes)
    }
}

/// 下载一个附件：`…/attachments/{编号}/$value` 流式写进 `sink`，返回写了多少字节。
/// 收到第一个字节之前遇到限流按服务器的要求等待重试；`$value` 不被支持时，10 MiB 以内的文件改用 contentBytes 取。
pub(crate) async fn download(
    http: &dyn HttpClient,
    token: &str,
    remote_id: &str,
    item: &AttachmentInfo,
    sink: &mut dyn AttachmentSink,
) -> Result<u64> {
    if item.kind == AttachmentKind::Link {
        return Err(Error::Invalid("云端附件暂不支持下载".into()));
    }
    if !valid_component(&item.part) {
        return Err(Error::Invalid("附件编号无效，请重新收取".into()));
    }
    let mut url = base(remote_id)?;
    url.path_segments_mut().expect("HTTPS 地址").push(&item.part).push("$value");
    // 转发的邮件按 MIME 给出，里面的附件是 base64 编码的，比清单里的大小大
    let limit = match item.kind {
        AttachmentKind::Message => item.size.saturating_mul(2),
        _ => item.size,
    }
    .saturating_add(SLACK);
    for attempt in 0..=MAX_RETRIES {
        let mut limited = Limited { inner: &mut *sink, left: limit };
        let response = http.get_bearer_stream(url.as_str(), token, &mut limited).await?;
        match response.status {
            200 => return Ok(response.bytes),
            404 | 410 => return Err(Error::Protocol("附件已不在服务器上，请重新收取".into())),
            401 | 403 => {
                return Err(Error::Auth(format!("Graph 读取附件的授权无效或缺少读取权限（{}）", response.status)));
            }
            429 | 503 if attempt < MAX_RETRIES => {
                let delay = response.retry_after.unwrap_or(1 << attempt);
                if delay > 60 {
                    return Err(Error::Network("Graph 要求稍后再试，请稍后再保存附件".into()));
                }
                tokio::time::sleep(Duration::from_secs(delay)).await;
            }
            400 | 405 | 501 if item.kind == AttachmentKind::File && item.size <= FALLBACK_LIMIT => {
                return content_bytes(http, token, remote_id, item, &mut Limited { inner: sink, left: limit }).await;
            }
            429 | 503 => return Err(Error::Network("Graph 一直要求稍后再试，请稍后再保存附件".into())),
            status => return Err(Error::Protocol(format!("Graph 下载附件失败（HTTP {status}）"))),
        }
    }
    unreachable!()
}

/// 退路：`?$select=contentBytes` 整个取回，在内存里解 base64。
async fn content_bytes(
    http: &dyn HttpClient,
    token: &str,
    remote_id: &str,
    item: &AttachmentInfo,
    sink: &mut dyn AttachmentSink,
) -> Result<u64> {
    let mut url = base(remote_id)?;
    url.path_segments_mut().expect("HTTPS 地址").push(&item.part);
    url.query_pairs_mut().append_pair("$select", "contentBytes");
    let payload: Bytes = get(http, token, url.as_str()).await?;
    let bytes = STANDARD
        .decode(payload.content_bytes.trim())
        .map_err(|_| Error::Protocol("Graph 返回的附件内容格式有误".into()))?;
    sink.write(&bytes)?;
    Ok(bytes.len() as u64)
}

#[cfg(test)]
#[path = "attachments_tests.rs"]
mod tests;
