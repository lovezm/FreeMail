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

/// 调用者限制输入字节数。按文件开头真正的位图容器签名认出格式，输出它的媒体类型，拒绝过大的解码尺寸。
///
/// 声明的类型要是四种位图之一，实际格式以文件内容为准：声明成 image/jpeg 的 PNG 照样按 PNG 显示。
/// 不看文件结尾：手机截图和一些应用会在图片结束标记后面再写些字节，浏览器照样显示，
/// 要求以结束标记收尾会把这类图片整张挡掉。图片只在禁止脚本的沙箱里当图片显示，结尾多出什么都执行不了。
pub(crate) fn raster_data(mime: &str, bytes: &[u8]) -> Option<String> {
    allowed_mime(mime)?;
    let mime = match imagesize::image_type(bytes).ok()? {
        ImageType::Png if bytes.get(8..16) == Some(b"\0\0\0\rIHDR") => "image/png",
        ImageType::Jpeg if bytes.starts_with(b"\xff\xd8\xff") => "image/jpeg",
        ImageType::Gif => "image/gif",
        ImageType::Webp => "image/webp",
        _ => return None,
    };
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
        assert!(raster("logo", "image/svg+xml", b"<svg/>").is_none());
        assert!(raster("logo", "image/svg+xml", &bytes).is_none(), "声明的不是位图：内容是位图也不要");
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

    /// 最小的 JPEG 头：SOI、1×1 的 SOF0，再是结束标记 EOI。只用来认格式和尺寸，不解码
    const JPEG: &[u8] = b"\xff\xd8\xff\xc0\x00\x11\x08\x00\x01\x00\x01\x03\x01\x22\x00\x02\x11\x01\x03\x11\x01\xff\xd9";

    #[test]
    fn 结束标记后面多出字节的位图照样显示() {
        // 手机截图常见：JPEG 的结束标记后面又写了几十个字节（实际邮件里是 24 个）
        let mut jpeg = JPEG.to_vec();
        jpeg.extend_from_slice(&[0x12, 0x9a, 0x7e, 0x00, 0xff, 0x3c, 0x81, 0x45, 0xd0, 0x66, 0x0b, 0xe2, 0x5f, 0xa4, 0x39, 0xc7]);
        let data = raster("<ii_1@test>", "image/jpeg", &jpeg).expect("结束标记后面多出字节的 JPEG 要认");
        assert_eq!(data.data_url, format!("data:image/jpeg;base64,{}", STANDARD.encode(&jpeg)), "原样给出，不截掉");
        assert!(raster_data("image/jpeg", JPEG).is_some());
        // 没有结束标记的也认：浏览器能显示多少显示多少
        assert!(raster_data("image/jpeg", &JPEG[..JPEG.len() - 2]).is_some());

        let mut png = STANDARD.decode(PNG).unwrap();
        png.extend_from_slice(b"trailing bytes");
        assert!(raster_data("image/png", &png).is_some(), "PNG 的 IEND 后面多出字节也认");
        let mut gif = b"GIF89a\x01\x00\x01\x00\x00\x00\x00;".to_vec();
        assert!(raster_data("image/gif", &gif).is_some());
        gif.extend_from_slice(b"\0\0");
        assert!(raster_data("image/gif", &gif).is_some(), "GIF 结尾不是 ; 也认");
    }

    #[test]
    fn 声明类型和实际格式不一样时按实际格式输出() {
        let png = STANDARD.decode(PNG).unwrap();
        // 按扩展名写成 image/jpeg 的 PNG：按内容给出 image/png
        let data = raster_data("image/jpeg", &png).expect("声明是位图、内容也是位图就认");
        assert!(data.starts_with("data:image/png;base64,"), "{data}");
        assert!(raster_data("image/png", JPEG).unwrap().starts_with("data:image/jpeg;base64,"));
        // 认格式只看开头的签名：签名不对的不要
        assert!(raster_data("image/png", b"\x89PNG\r\n\x1a\n\0\0\0\rXXXX").is_none(), "PNG 第一块不是 IHDR");
        assert!(raster_data("image/jpeg", b"\xff\xd8\x00\x00").is_none());
        assert!(raster_data("image/png", b"<html><script>alert(1)</script></html>").is_none());
    }
}
