//! 只从邮箱自身读取 HTML 引用的内嵌位图。不请求普通附件正文；可选图片失败不丢信。
use super::*;
use crate::{imap::inline as image, receive::InlineImage};
use base64::{Engine as _, engine::general_purpose::STANDARD};

#[derive(Deserialize)]
struct Attachments {
    value: Vec<Attachment>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Attachment {
    id: String,
    #[serde(rename = "@odata.type")]
    ty: Option<String>,
    content_type: Option<String>,
    content_id: Option<String>,
    size: Option<u64>,
    is_inline: Option<bool>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Bytes {
    content_bytes: String,
}

async fn once<T: DeserializeOwned>(http: &dyn HttpClient, token: &str, url: &Url) -> Option<T> {
    let r = http.get_bearer(url.as_str(), token).await.ok()?;
    if r.status != 200 {
        return None;
    }
    serde_json::from_str(&r.body).ok()
}
fn valid_component(id: &str) -> bool {
    !id.trim().is_empty()
        && id.len() <= 4096
        && !matches!(id, "." | "..")
        && !id.chars().any(char::is_control)
}
pub(super) async fn images(
    http: &dyn HttpClient,
    token: &str,
    id: &str,
    html: Option<&str>,
) -> Vec<InlineImage> {
    let mut images = Vec::new();
    let Some(html) = html else { return images };
    if !valid_component(id)
        || !html
            .as_bytes()
            .windows(4)
            .any(|part| part.eq_ignore_ascii_case(b"cid:"))
    {
        return images;
    }
    let mut wanted = image::references(html);
    if wanted.is_empty() {
        return images;
    }
    let mut base = Url::parse(BASE).expect("固定地址");
    base.path_segments_mut()
        .unwrap()
        .pop_if_empty()
        .extend(["me", "messages", id, "attachments"]);
    let mut page = base.clone();
    page.query_pairs_mut()
        .append_pair("$select", "id,isInline,contentType,contentId,size")
        .append_pair("$top", "50");
    let mut budget = image::MAX_TOTAL_BYTES;
    for _ in 0..3 {
        let Some(result) = once::<Attachments>(http, token, &page).await else {
            break;
        };
        for a in result.value {
            let (Some(cid), Some(mime), Some(size)) = (
                a.content_id.as_deref().and_then(image::normalize_cid),
                a.content_type.as_deref().and_then(image::allowed_mime),
                a.size,
            ) else {
                continue;
            };
            if a.ty.as_deref() != Some("#microsoft.graph.fileAttachment")
                || a.is_inline != Some(true)
                || !valid_component(&a.id)
                || size == 0
                || size > image::MAX_IMAGE_BYTES.min(budget) as u64
                || !wanted.remove(cid)
            {
                continue;
            }
            budget -= size as usize;
            let mut u = base.clone();
            u.path_segments_mut().unwrap().push(&a.id);
            u.query_pairs_mut().append_pair("$select", "contentBytes");
            if let Some(payload) = once::<Bytes>(http, token, &u).await
                && payload.content_bytes.len() <= (size as usize).div_ceil(3) * 4
                && let Ok(bytes) = STANDARD.decode(payload.content_bytes)
                && bytes.len() <= size as usize
                && let Some(img) = image::raster(cid, mime, &bytes)
            {
                images.push(img);
            }
            if wanted.is_empty() || images.len() >= image::MAX_IMAGES || budget == 0 {
                return images;
            }
        }
        let Some(next) = result
            .next
            .as_deref()
            .and_then(|n| graph_url(n).ok())
            .filter(|n| n.path() == base.path() && n != &page)
        else {
            break;
        };
        page = next;
    }
    images
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::fake::{FakeHttp, json};
    #[tokio::test]
    async fn 图像按精确引用取回_不取大附件也不取外部图() {
        let gif = "R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==";
        let bytes = STANDARD.decode(gif).unwrap().len();
        let http = FakeHttp::new(move |c| {
            if c.url.contains("attachments/file%2F1?") {
                return json(200, &serde_json::json!({"contentBytes":gif}).to_string());
            }
            assert!(c.url.contains("messages/mail%2F1/attachments?"));
            json(200,&serde_json::json!({"value":[
                {"id":"document","@odata.type":"#microsoft.graph.fileAttachment","contentId":"logo","contentType":"image/gif","size":bytes,"isInline":false},
                {"id":"wrong","@odata.type":"#microsoft.graph.fileAttachment","contentId":"other","contentType":"image/gif","size":bytes,"isInline":true},
                {"id":"file/1","@odata.type":"#microsoft.graph.fileAttachment","contentId":"logo","contentType":"image/gif","size":bytes,"isInline":true}]
            }).to_string())
        });
        assert!(
            images(
                &http,
                "fixture",
                "mail/1",
                Some("<img src='https://example.invalid/i'>")
            )
            .await
            .is_empty()
        );
        let got = images(&http, "fixture", "mail/1", Some("<img src='cid:logo'>")).await;
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].cid, "logo");
        assert_eq!(http.calls().len(), 2);
    }
}
