//! 从邮件里认出验证码和验证链接，不需要用户配置任何规则。
//!
//! 文字从哪来：有 HTML 正文时自己把它转成文字（块级标签处换行，单元格之间留空格，看不见的内容
//! 跳过），先看这份，再看纯文本正文。没有纯文本部件的邮件，收信时会用现成的转换从 HTML 生成一份：
//! 那份只在 `<br>` 和 `</p>` 处换行，`<div>482913</div><p>This code…` 会粘成 "482913This"，
//! 所以自己转得出来的时候不看它。
//!
//! 验证码只认几种固定的写法（见 `code` 模块），有提示词但对不上写法的不认：宁可漏掉，也不把
//! 订单号、电话、尾号、年份、金额当成验证码。验证链接看链接上的文字和它所在的那句话（见 `link`
//! 模块），取消、退订、"不是我"、订单和活动的确认都不算。

mod code;
mod link;
mod page;
#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};

use code::code_in;
use link::link_in;
use page::Page;

/// 一封邮件里认出的验证信息。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verification {
    pub code: Option<String>,
    pub link: Option<String>,
}

impl Verification {
    pub fn is_empty(&self) -> bool {
        self.code.is_none() && self.link.is_none()
    }
}

/// 认出一封邮件里的验证码和验证链接。`text` 是纯文本正文，`html` 是原始的 HTML 正文。
pub fn detect(subject: &str, text: &str, html: Option<&str>) -> Verification {
    let page = html.map(Page::read);
    let rendered = page.as_ref().map(|page| page.text.as_str()).filter(|rendered| !rendered.trim().is_empty());
    // 纯文本那份是从 HTML 转出来的：自己转的更准，不再看它
    let derived = rendered.is_some() && html.is_some_and(|html| mail_parser::decoders::html::html_to_text(html).trim() == text.trim());
    let text = if derived { "" } else { text };
    Verification { code: code_in(subject, rendered, text), link: link_in(subject, page.as_ref(), text) }
}

/// 正文只看开头这么多字符：验证码都写在前面，后面多是页脚和免责声明。
const SCAN_LIMIT: usize = 20_000;
/// 超过这个大小的 HTML 不看。
const HTML_LIMIT: usize = 4 * 1024 * 1024;
/// 一封邮件里最多看这么多个链接。
const MAX_LINKS: usize = 200;
/// 链接上的文字最多记这么长。
const LABEL_LIMIT: usize = 400;

// ───────────────────────── 两类规则共用的文字处理 ─────────────────────────

/// 整理成便于比较的字符：零宽字符和改变方向的控制符去掉，各种空格换成普通空格，
/// 全角字符和阿拉伯文数字换成半角。
fn normalize(c: char) -> Option<char> {
    let digit = |offset: u32| char::from_digit(offset, 10);
    match c {
        '\r' | '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' => None,
        '\t' | '\u{a0}' | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}' => Some(' '),
        '\u{b}' | '\u{c}' | '\u{2028}' | '\u{2029}' => Some('\n'),
        '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0),
        '\u{660}'..='\u{669}' => digit(c as u32 - 0x660),
        '\u{6f0}'..='\u{6f9}' => digit(c as u32 - 0x6f0),
        other => Some(other),
    }
}

/// 只处理一对一而且不改变字节长度的小写映射，保证下标不变。
fn lowercase(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(only), None) if only.len_utf8() == c.len_utf8() => only,
        _ => c,
    }
}

/// 用空格分词的文字（拉丁、西里尔、阿拉伯字母等）里的字母或数字。中日韩文和泰文不在此列。
fn spaced(c: char) -> bool {
    c.is_alphanumeric() && (c as u32) < 0x0e00
}

/// `low[start..end]` 是一个完整的词：decode 里的 code 不算。
fn bounded(low: &str, start: usize, end: usize) -> bool {
    let word = &low[start..end];
    let glued_before = word.starts_with(spaced) && low[..start].ends_with(spaced);
    let glued_after = word.ends_with(spaced) && low[end..].starts_with(spaced);
    !glued_before && !glued_after
}

fn has_word(low: &str, word: &str) -> bool {
    low.match_indices(word).any(|(at, _)| bounded(low, at, at + word.len()))
}

fn ends_with_word(low: &str, words: &[&str]) -> bool {
    words.iter().any(|word| low.ends_with(word) && bounded(low, low.len() - word.len(), low.len()))
}

fn contains_any(low: &str, words: &[&str]) -> bool {
    words.iter().any(|word| low.contains(word))
}

/// 最后 `chars` 个字符。
fn tail(text: &str, chars: usize) -> &str {
    let start = text.char_indices().rev().nth(chars.saturating_sub(1)).map_or(0, |(at, _)| at);
    &text[start..]
}

/// 开头 `chars` 个字符。
fn head(text: &str, chars: usize) -> &str {
    let end = text.char_indices().nth(chars).map_or(text.len(), |(at, _)| at);
    &text[..end]
}

fn too_long(piece: &str, chars: usize) -> bool {
    piece.len() > 4 * chars || piece.chars().count() > chars
}

/// 句末标点：句点后面要是空白才算，"example.com" 里的不算。
fn ends_sentence(c: char, next: Option<char>) -> bool {
    matches!(c, '\n' | '!' | '?' | '。' | '！' | '？') || (c == '.' && next.is_none_or(char::is_whitespace))
}

/// 最后 `count` 句。结尾的标点不算断句：这句话还没说完，后面就是它指的东西。
fn last_sentences(piece: &str, count: usize) -> &str {
    let mut starts = vec![0];
    let mut chars = piece.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let next = chars.peek().map(|(_, next)| *next);
        if next.is_some() && ends_sentence(c, next) && !piece[at + c.len_utf8()..].trim().is_empty() {
            starts.push(at + c.len_utf8());
        }
    }
    &piece[starts[starts.len().saturating_sub(count)]..]
}

fn url_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&b)
}

/// 网址和邮箱地址占的范围，按位置排好、互不重叠。
fn addresses(low: &str) -> Vec<(usize, usize)> {
    let bytes = low.as_bytes();
    let mut spans = Vec::new();
    for scheme in ["http://", "https://", "www."] {
        let mut covered = 0;
        for (start, _) in low.match_indices(scheme) {
            if start >= covered {
                covered = start + bytes[start..].iter().take_while(|b| url_byte(**b)).count();
                spans.push((start, covered));
            }
        }
    }
    let local = |b: &&u8| b.is_ascii_alphanumeric() || b"._%+-".contains(b);
    for (at, _) in low.match_indices('@') {
        let left = bytes[..at].iter().rev().take(64).take_while(local).count();
        let right = bytes[at + 1..].iter().take(64).take_while(local).count();
        if left > 0 && right > 0 {
            spans.push((at - left, at + 1 + right));
        }
    }
    spans.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in spans {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

fn inside(spans: &[(usize, usize)], start: usize, end: usize) -> bool {
    let next = spans.partition_point(|(from, _)| *from <= start);
    next > 0 && spans[next - 1].1 >= end
}
