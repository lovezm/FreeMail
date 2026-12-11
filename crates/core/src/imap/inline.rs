//! 离线正文只嵌入已经验证的位图，不按文件名、文本片段或模糊前缀匹配 Content-ID。
//! Graph 和 IMAP 共用这些规则；原始 HTML 始终保持不变。
use crate::html::{self, Piece};
use crate::receive::InlineImage;
use base64::{Engine, engine::general_purpose::STANDARD};
use imagesize::ImageType;
use std::collections::BTreeSet;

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

/// 内容不是标记的元素：里面写着的 `<img>` 不是图片。
const RAW_TEXT: &[&str] = &[
    "script", "style", "xmp", "iframe", "noembed", "noframes", "noscript", "textarea", "title",
];

/// 正文里用 `cid:` 引用的图片编号。模板里的、脚本和样式里写着的不算。
pub(crate) fn references(html: &str) -> BTreeSet<String> {
    references_upto(html, MAX_IMAGES)
}

/// 和 `references` 一样，最多收 `limit` 个。附件清单判断哪些是内嵌资源时要看得更全。
pub(crate) fn references_upto(html: &str, limit: usize) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    if html.len() > 4 * 1024 * 1024 {
        return ids;
    }
    let mut template = 0usize;
    html::scan(html, RAW_TEXT, |piece| {
        let Piece::Tag(tag) = piece else { return };
        match (tag.name, tag.closing) {
            ("template", false) => template += 1,
            ("template", true) => template = template.saturating_sub(1),
            ("img", false) if template == 0 && ids.len() < limit => {
                if let Some(src) = tag.attr("src") {
                    let src = src.trim();
                    if let Some(rest) = src.get(4..)
                        && src[..4].eq_ignore_ascii_case("cid:")
                        && rest.len() <= 3 * 255
                        && let Ok(id) = percent_encoding::percent_decode_str(rest).decode_utf8()
                        && let Some(id) = normalize_cid(&id)
                    {
                        ids.insert(id.to_owned());
                    }
                }
            }
            _ => {}
        }
    });
    ids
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
pub(crate) const PNG: &str =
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
