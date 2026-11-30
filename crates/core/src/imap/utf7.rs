//! IMAP 文件夹名使用的改良版 UTF-7 编码（RFC 3501 第 5.1.3 节）。
//!
//! 非 ASCII 的文件夹名（比如"垃圾邮件"）在协议里以 `&...-` 的形式传输，展示前需要解码。

use base64::Engine;
use base64::engine::general_purpose::STANDARD_NO_PAD;

/// 解码文件夹名。遇到不合规的片段时原样保留，不报错：
/// 文件夹名只用于展示和回传给服务器，保留原文比丢弃更安全。
pub fn decode(encoded: &str) -> String {
    let mut output = String::with_capacity(encoded.len());
    let mut rest = encoded;

    while let Some(start) = rest.find('&') {
        output.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('-') else {
            // 没有结束符，剩下的原样保留
            output.push_str(&rest[start..]);
            return output;
        };
        let chunk = &after[..end];
        if chunk.is_empty() {
            // "&-" 表示字面的 "&"
            output.push('&');
        } else {
            match decode_chunk(chunk) {
                Some(text) => output.push_str(&text),
                None => output.push_str(&rest[start..start + end + 2]),
            }
        }
        rest = &after[end + 1..];
    }
    output.push_str(rest);
    output
}

/// 一段 `&` 与 `-` 之间的内容：用 `,` 代替 `/` 的 base64，解出来是 UTF-16BE。
fn decode_chunk(chunk: &str) -> Option<String> {
    let bytes = STANDARD_NO_PAD.decode(chunk.replace(',', "/")).ok()?;
    if bytes.len() % 2 != 0 {
        return None;
    }
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
        .collect();
    String::from_utf16(&units).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 纯英文原样返回() {
        assert_eq!(decode("INBOX"), "INBOX");
        assert_eq!(decode("Sent Items/2024"), "Sent Items/2024");
        assert_eq!(decode(""), "");
    }

    #[test]
    fn 解码中文文件夹名() {
        assert_eq!(decode("&V4NXPpCuTvY-"), "垃圾邮件");
        assert_eq!(decode("&XfJT0ZAB-"), "已发送");
        assert_eq!(decode("&g0l6P3ux-"), "草稿箱");
    }

    #[test]
    fn 中英文混合与多段编码() {
        assert_eq!(decode("Archive/&XfJT0ZAB-/2024"), "Archive/已发送/2024");
        assert_eq!(decode("&V4NXPg-a&kK5O9g-"), "垃圾a邮件");
    }

    #[test]
    fn 转义的连接号() {
        assert_eq!(decode("Tom &- Jerry"), "Tom & Jerry");
        assert_eq!(decode("&-&-"), "&&");
    }

    #[test]
    fn 表情符号用代理对表示() {
        // U+1F600 在 UTF-16 里是 D83D DE00
        assert_eq!(decode("&2D3eAA-"), "😀");
    }

    #[test]
    fn 不合规的输入原样保留() {
        assert_eq!(decode("R&D"), "R&D");
        assert_eq!(decode("&!!!-x"), "&!!!-x");
        // 只解出一个字节，凑不成 UTF-16
        assert_eq!(decode("&AA-"), "&AA-");
    }
}
