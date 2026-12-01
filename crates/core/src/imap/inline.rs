//! 离线正文只嵌入已经验证的位图，不按文件名、文本片段或模糊前缀匹配 Content-ID。
//! Graph 和 IMAP 共用这些规则；原始 HTML 始终保持不变。
use crate::receive::InlineImage;
use base64::{Engine, engine::general_purpose::STANDARD};
use html5ever::tokenizer::{
    BufferQueue, EndTag, StartTag, TagToken, Token, TokenSink, TokenSinkResult, Tokenizer,
    states::RawKind,
};
use imagesize::ImageType;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
};

pub(crate) const MAX_IMAGES: usize = 12;
pub(crate) const MAX_IMAGE_BYTES: usize = 512 * 1024;
pub(crate) const MAX_TOTAL_BYTES: usize = 2 * 1024 * 1024;

pub(crate) fn normalize_cid(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    let cid = trimmed
        .strip_prefix('<')
        .and_then(|v| v.strip_suffix('>'))
        .unwrap_or(trimmed);
    (!cid.is_empty()
        && cid.len() <= 255
        && cid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".!#$%&'*+-=?^_`{|}~@".contains(&b)))
    .then_some(cid)
}

#[derive(Default)]
struct RefSink {
    ids: RefCell<BTreeSet<String>>,
    template: Cell<usize>,
}
impl TokenSink for RefSink {
    type Handle = ();
    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        if let TagToken(tag) = token {
            let name = tag.name.as_ref();
            if tag.kind == EndTag && name == "template" {
                self.template.set(self.template.get().saturating_sub(1));
            }
            if tag.kind == StartTag {
                match name {
                    "template" => self.template.set(self.template.get() + 1),
                    "script" => return TokenSinkResult::RawData(RawKind::ScriptData),
                    "style" | "xmp" | "iframe" | "noembed" | "noframes" | "noscript" => {
                        return TokenSinkResult::RawData(RawKind::Rawtext);
                    }
                    "textarea" | "title" => return TokenSinkResult::RawData(RawKind::Rcdata),
                    "plaintext" => return TokenSinkResult::Plaintext,
                    "img" if self.template.get() == 0 && self.ids.borrow().len() < MAX_IMAGES => {
                        if let Some(attr) =
                            tag.attrs.iter().find(|a| a.name.local.as_ref() == "src")
                        {
                            let src = attr.value.trim();
                            if let Some(rest) = src.get(4..)
                                && src[..4].eq_ignore_ascii_case("cid:")
                                && rest.len() <= 3 * 255
                                && let Ok(id) =
                                    percent_encoding::percent_decode_str(rest).decode_utf8()
                                && let Some(id) = normalize_cid(&id)
                            {
                                self.ids.borrow_mut().insert(id.to_owned());
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        TokenSinkResult::Continue
    }
}

pub(crate) fn references(html: &str) -> BTreeSet<String> {
    if html.len() > 4 * 1024 * 1024 {
        return BTreeSet::new();
    }
    let queue = BufferQueue::default();
    queue.push_back(html.into());
    let tok = Tokenizer::new(RefSink::default(), Default::default());
    let _ = tok.feed(&queue);
    tok.end();
    tok.sink.ids.into_inner()
}

pub(crate) fn allowed_mime(mime: &str) -> Option<&'static str> {
    match mime.split(';').next()?.trim().to_ascii_lowercase().as_str() {
        "image/png" => Some("image/png"),
        "image/jpeg" | "image/jpg" => Some("image/jpeg"),
        "image/gif" => Some("image/gif"),
        "image/webp" => Some("image/webp"),
        _ => None,
    }
}

/// 调用者限制输入字节数。只按真正的位图容器签名输出固定媒体类型，拒绝过大的解码尺寸。
pub(crate) fn raster_data(mime: &str, bytes: &[u8]) -> Option<String> {
    let mime = allowed_mime(mime)?;
    let valid = match (mime, imagesize::image_type(bytes).ok()?) {
        ("image/png", ImageType::Png) => {
            bytes.get(8..16) == Some(b"\0\0\0\rIHDR") && bytes.ends_with(b"\0\0\0\0IEND\xaeB`\x82")
        }
        ("image/jpeg", ImageType::Jpeg) => {
            bytes.starts_with(b"\xff\xd8\xff") && bytes.ends_with(b"\xff\xd9")
        }
        ("image/gif", ImageType::Gif) => bytes.ends_with(b";"),
        ("image/webp", ImageType::Webp) => bytes
            .get(4..8)
            .is_some_and(|v| u32::from_le_bytes(v.try_into().unwrap()) as usize == bytes.len() - 8),
        _ => false,
    };
    if !valid {
        return None;
    }
    let size = imagesize::blob_size(bytes).ok()?;
    if size.width == 0
        || size.height == 0
        || size.width > 8192
        || size.height > 8192
        || size.width.checked_mul(size.height)? > 8_000_000
    {
        return None;
    }
    Some(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
}

pub(crate) fn raster(cid: &str, mime: &str, bytes: &[u8]) -> Option<InlineImage> {
    if bytes.len() > MAX_IMAGE_BYTES {
        return None;
    }
    Some(InlineImage {
        cid: normalize_cid(cid)?.into(),
        data_url: raster_data(mime, bytes)?,
    })
}

#[cfg(test)]
pub(super) const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGPQSpkAAAHaAR/7nIohAAAAAElFTkSuQmCC";

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn 精确解析图片引用而非文本脚本或链接() {
        let html = r#"<span>cid:text</span><!-- <img src=cid:comment> -->
            <title><img src=cid:title></title><textarea><img src=cid:textarea></textarea>
            <script>"<img src=cid:script>"</script><template><img src=cid:hidden></template>
            <a href=cid:href>链接</a><img src="https://fixture.invalid/cid:remote">
            <IMG ALT="cid:alt" SRC="CID:Logo%40test"><img src='cid:x&amp;y'><img src='cid:x&amp;y'>"#;
        assert_eq!(
            references(html).into_iter().collect::<Vec<_>>(),
            ["Logo@test", "x&y"]
        );
        assert!(normalize_cid("a b@test").is_none());
    }
    #[test]
    fn 位图验证声明类型签名尺寸和上限() {
        let bytes = STANDARD.decode(PNG).unwrap();
        assert!(raster("<logo@test>", "image/png", &bytes).is_some());
        assert!(raster("logo", "image/jpeg", &bytes).is_none());
        assert!(raster("logo", "image/svg+xml", b"<svg/>").is_none());
        assert!(raster_data("image/png", b"<svg/>").is_none());
        let mut large = bytes;
        large[16..20].copy_from_slice(&9000_u32.to_be_bytes());
        assert!(raster("logo", "image/png", &large).is_none());
        let many = (0..100)
            .map(|i| format!("<img src=cid:{i}>"))
            .collect::<String>();
        assert_eq!(references(&many).len(), MAX_IMAGES);
        assert!(raster("logo", "image/png", &vec![0; MAX_IMAGE_BYTES + 1]).is_none());
    }
}
