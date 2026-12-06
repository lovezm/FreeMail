//! 邮件里的 HTML 分词：只切出标签和文字，不建文档树。
//!
//! 不用 html5ever 的分词器：它每读到一个属性都要和这个标签已有的属性逐个比较，一个标签带几十万个
//! 不同名的属性时要算几分钟，而这样的邮件谁都能寄来。这里一遍扫过去，每个字节只看一次；找不到
//! 结束符的结构（没闭合的注释、标签、脚本）直接吃到末尾，所以不会反复回头找。
//!
//! 规则照 HTML 标准的分词部分写，省掉了和邮件无关的细节：脚本里再套注释和脚本的转义、CDATA、
//! 外来元素。残缺的 HTML 不报错，能读多少读多少。

use std::borrow::Cow;

use html5ever::data::{C1_REPLACEMENTS, NAMED_ENTITIES};

/// 一个标签最多记这么多个属性，再多的读过去但不记。正常的标签用不到这么多。
const MAX_ATTRS: usize = 64;
/// 最长的字符引用名（不含分号）。
const MAX_REFERENCE: usize = 32;

/// 读到的一段内容。
pub(crate) enum Piece<'a> {
    /// 文字，字符引用已经换成字符
    Text(&'a str),
    Tag(Tag<'a>),
}

/// 一个开始或结束标签。
pub(crate) struct Tag<'a> {
    /// 小写的标签名
    pub name: &'a str,
    /// 是结束标签
    pub closing: bool,
    attrs: &'a [(&'a str, &'a str)],
}

impl Tag<'_> {
    /// 属性的值，字符引用已经换成字符。同名的取第一个；只写了名字的属性是空字符串。
    pub fn attr(&self, name: &str) -> Option<Cow<'_, str>> {
        self.attrs.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| decode(value, true))
    }

    pub fn has(&self, name: &str) -> bool {
        self.attrs.iter().any(|(key, _)| key.eq_ignore_ascii_case(name))
    }
}

fn space(byte: u8) -> bool {
    matches!(byte, b'\t' | b'\n' | b'\x0c' | b'\r' | b' ')
}

fn find(bytes: &[u8], from: usize, wanted: impl Fn(u8) -> bool) -> Option<usize> {
    bytes[from..].iter().position(|byte| wanted(*byte)).map(|at| from + at)
}

/// 把 `html` 从头到尾读一遍，每读到一段文字或一个标签就交给 `each`。
///
/// `raw_text` 里的元素（脚本、样式这类）的内容不是标记也不是正文：只给出它的开始和结束标签，
/// 中间的内容跳过。`<plaintext>` 之后的全部内容当作文字。
pub(crate) fn scan(html: &str, raw_text: &[&str], mut each: impl FnMut(Piece<'_>)) {
    let bytes = html.as_bytes();
    let mut name = String::new();
    let mut attrs: Vec<(&str, &str)> = Vec::new();
    // 还没交出去的文字从这里开始
    let mut pending = 0;
    let mut at = 0;
    let text = |from: usize, to: usize, each: &mut dyn FnMut(Piece<'_>)| {
        if from < to {
            each(Piece::Text(&decode(&html[from..to], false)));
        }
    };
    while let Some(open) = find(bytes, at, |byte| byte == b'<') {
        let next = bytes.get(open + 1).copied();
        let closing = next == Some(b'/');
        let first = if closing { bytes.get(open + 2).copied() } else { next };
        match (closing, first) {
            (_, Some(letter)) if letter.is_ascii_alphabetic() => {}
            // 注释、文档类型和其余以 "<!" "<?" "</" 开头的东西都不是正文
            (false, Some(b'!' | b'?')) | (true, Some(_)) => {
                text(pending, open, &mut each);
                let Some(end) = skip_markup(html, open) else { return };
                (pending, at) = (end, end);
                continue;
            }
            // 单独的 "<" 是文字
            _ => {
                at = open + 1;
                continue;
            }
        }
        text(pending, open, &mut each);
        let start = open + 1 + usize::from(closing);
        // 文件在标签中间结束：这个标签不算数，后面也没有内容了
        let Some(name_end) = find(bytes, start, |byte| space(byte) || matches!(byte, b'/' | b'>')) else { return };
        name.clear();
        name.extend(html[start..name_end].chars().map(|c| c.to_ascii_lowercase()));
        attrs.clear();
        let Some(end) = read_attrs(html, name_end, &mut attrs) else { return };
        each(Piece::Tag(Tag { name: &name, closing, attrs: &attrs }));
        (pending, at) = (end, end);
        if closing {
            continue;
        }
        if name == "plaintext" {
            if end < html.len() {
                each(Piece::Text(&html[end..]));
            }
            return;
        }
        if raw_text.contains(&name.as_str()) {
            let Some(close) = raw_end(html, end, &name) else { return };
            (pending, at) = (close, close);
        }
    }
    text(pending, html.len(), &mut each);
}

/// 跳过 `open` 处的注释或别的声明，返回它后面的位置；一直没结束时返回 `None`。
fn skip_markup(html: &str, open: usize) -> Option<usize> {
    let rest = &html[open..];
    if let Some(body) = rest.strip_prefix("<!--") {
        // "<!-->" 和 "<!--->" 是空注释
        if body.starts_with('>') {
            return Some(open + 5);
        }
        if body.starts_with("->") {
            return Some(open + 6);
        }
        let dashes = body.find("--")?;
        let mut at = dashes;
        // "-->" 和 "--!>" 都结束注释
        loop {
            let tail = &body[at + 2..];
            if tail.starts_with('>') {
                return Some(open + 4 + at + 3);
            }
            if tail.starts_with("!>") {
                return Some(open + 4 + at + 4);
            }
            // 连着的短横线挨个往后挪一位看，其余的直接找下一处
            at = if tail.starts_with('-') { at + 1 } else { at + 2 + tail.find("--")? };
        }
    }
    rest.find('>').map(|end| open + end + 1)
}

/// 从标签名后面读属性，直到 ">"。返回 ">" 后面的位置；文件先结束了返回 `None`。
fn read_attrs<'a>(html: &'a str, mut at: usize, attrs: &mut Vec<(&'a str, &'a str)>) -> Option<usize> {
    let bytes = html.as_bytes();
    loop {
        match *bytes.get(at)? {
            b'>' => return Some(at + 1),
            byte if space(byte) || byte == b'/' => at += 1,
            _ => {
                // 属性名：开头的 "=" 也算名字的一部分
                let start = at;
                at = find(bytes, at + 1, |byte| space(byte) || matches!(byte, b'/' | b'>' | b'='))?;
                let key = &html[start..at];
                let mut value = "";
                let mut look = find(bytes, at, |byte| !space(byte))?;
                if bytes[look] == b'=' {
                    look = find(bytes, look + 1, |byte| !space(byte))?;
                    match bytes[look] {
                        quote @ (b'"' | b'\'') => {
                            let close = find(bytes, look + 1, |byte| byte == quote)?;
                            value = &html[look + 1..close];
                            at = close + 1;
                        }
                        b'>' => at = look,
                        _ => {
                            at = find(bytes, look, |byte| space(byte) || byte == b'>')?;
                            value = &html[look..at];
                        }
                    }
                } else {
                    at = look;
                }
                if attrs.len() < MAX_ATTRS {
                    attrs.push((key, value));
                }
            }
        }
    }
}

/// 原样文本元素的内容到哪为止：下一个 `</名字` 而且后面是空白、"/" 或 ">"。没有就返回 `None`。
fn raw_end(html: &str, from: usize, name: &str) -> Option<usize> {
    let bytes = html.as_bytes();
    let mut at = from;
    loop {
        let close = at + html[at..].find("</")?;
        let after = close + 2 + name.len();
        if bytes.get(close + 2..after).is_some_and(|found| found.eq_ignore_ascii_case(name.as_bytes()))
            && bytes.get(after).is_some_and(|byte| space(*byte) || matches!(byte, b'/' | b'>'))
        {
            return Some(close);
        }
        at = close + 2;
    }
}

/// 把字符引用（`&amp;` `&#38;` `&#x26;`）换成字符。`attribute` 是属性值里的规则：
/// 没写分号的名字后面跟着字母、数字或等号时不算引用，免得把网址里的 `&copy=1` 换掉。
pub(crate) fn decode(raw: &str, attribute: bool) -> Cow<'_, str> {
    let Some(first) = raw.find('&') else { return Cow::Borrowed(raw) };
    let mut out = String::with_capacity(raw.len());
    out.push_str(&raw[..first]);
    let mut rest = &raw[first..];
    while let Some(tail) = rest.strip_prefix('&') {
        let used = reference(tail, attribute, &mut out);
        if used == 0 {
            out.push('&');
        }
        let tail = &tail[used..];
        let next = tail.find('&').unwrap_or(tail.len());
        out.push_str(&tail[..next]);
        rest = &tail[next..];
    }
    Cow::Owned(out)
}

/// 读 "&" 后面的字符引用，把它代表的字符写进 `out`，返回用掉了多少字节；不是引用时返回 0。
fn reference(tail: &str, attribute: bool, out: &mut String) -> usize {
    let bytes = tail.as_bytes();
    if let Some(number) = tail.strip_prefix('#') {
        let hex = number.starts_with(['x', 'X']);
        let digits = &number[usize::from(hex)..];
        let radix = if hex { 16 } else { 10 };
        let count = digits.bytes().take_while(|byte| char::from(*byte).is_digit(radix)).count();
        if count == 0 {
            return 0;
        }
        // 数字再长也只关心它是不是超出了范围
        let value = digits[..count].bytes().fold(0u32, |sum, byte| {
            sum.saturating_mul(radix).saturating_add(char::from(byte).to_digit(radix).unwrap_or(0)).min(0x11_0000)
        });
        out.push(match value {
            0x80..=0x9f => C1_REPLACEMENTS[(value - 0x80) as usize].or(char::from_u32(value)).unwrap_or('\u{fffd}'),
            0 => '\u{fffd}',
            _ => char::from_u32(value).unwrap_or('\u{fffd}'),
        });
        let used = 1 + usize::from(hex) + count;
        return used + usize::from(bytes.get(used) == Some(&b';'));
    }
    let run = bytes.iter().take(MAX_REFERENCE).take_while(|byte| byte.is_ascii_alphanumeric()).count();
    let named = |key: &str| NAMED_ENTITIES.get(key).copied().filter(|(first, _)| *first != 0);
    // 先看带分号的完整写法，再从长到短找不带分号的老写法（&nbsp &amp 这些）
    let full = (bytes.get(run) == Some(&b';')).then(|| named(&tail[..=run]).map(|found| (found, run + 1))).flatten();
    let found = full.or_else(|| (2..=run).rev().find_map(|len| named(&tail[..len]).map(|found| (found, len))));
    let Some(((first, second), used)) = found else { return 0 };
    let unfinished = bytes[used - 1] != b';';
    if attribute && unfinished && bytes.get(used).is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'=') {
        return 0;
    }
    out.extend(char::from_u32(first));
    out.extend(char::from_u32(second).filter(|_| second != 0));
    used
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// 把读到的内容写成一行，便于比较：标签写成 `<名字 属性=值>`，文字原样。
    fn read(html: &str) -> String {
        let mut out = String::new();
        scan(html, &["script", "style", "title", "textarea"], |piece| match piece {
            Piece::Text(text) => out.push_str(text),
            Piece::Tag(tag) => {
                out.push_str(if tag.closing { "</" } else { "<" });
                out.push_str(tag.name);
                for (key, _) in tag.attrs {
                    out.push_str(&format!(" {key}={}", tag.attr(key).unwrap_or_default()));
                }
                out.push('>');
            }
        });
        out
    }

    #[test]
    fn 切出标签属性和文字() {
        for (html, expected) in [
            ("a<b>c</b>d", "a<b>c</b>d"),
            ("<A HREF=\"x y\" Title='t' hidden data-n=5>go</A >", "<a HREF=x y Title=t hidden= data-n=5>go</a>"),
            ("<br/><img src=a.png / alt = \"\">", "<br><img src=a.png alt=>"),
            ("<a href=x>y", "<a href=x>y"),
            // 属性值里的 ">" 和另一种引号不结束标签
            ("<a title=\"1 > 0\" alt='say \"hi\"'>t</a>", "<a title=1 > 0 alt=say \"hi\">t</a>"),
            // 重复的属性都记着，取值时用第一个
            ("<a href=1 href=2>", "<a href=1 href=1>"),
            // 不是标签的 "<"
            ("1 < 2 and a<3 <> </> x", "1 < 2 and a<3 <>  x"),
            ("<p>one<p>two", "<p>one<p>two"),
            ("<a =x y==z>", "<a =x= y==z>"),
        ] {
            assert_eq!(read(html), expected, "{html:?}");
        }
    }

    #[test]
    fn 注释声明和原样文本里的内容不是正文() {
        for (html, expected) in [
            ("a<!-- <b>x</b> -->b", "ab"),
            ("a<!---->b<!-->c<!--->d<!--x--!>e<!-- - -- x -->f", "abcdef"),
            ("a<!--[if mso]><b>x</b><![endif]-->b", "ab"),
            ("<!DOCTYPE html><?xml version=\"1.0\"?>a</ x>b", "ab"),
            ("a<script>if (a<b && c>d) '<b>'</script>b", "a<script></script>b"),
            ("<STYLE>p{}</sty</STYLE x>t", "<style></style x=>t"),
            ("<title>a &amp; <b></title>c", "<title></title>c"),
            // 名字只是开头相同的不算结束标签
            ("<script>1</scripts>2</script>3", "<script></script>3"),
            ("<plaintext>a<b>&amp;", "<plaintext>a<b>&amp;"),
        ] {
            assert_eq!(read(html), expected, "{html:?}");
        }
    }

    #[test]
    fn 没写完的结构不留下半截内容() {
        for (html, expected) in [
            ("a<b", "a"),
            ("a<b title=\"x", "a"),
            ("a<b title='x> y", "a"),
            ("a<!-- b", "a"),
            ("a<!doctype", "a"),
            ("a<script>b", "a<script>"),
            ("a<", "a<"),
            ("a</", "a</"),
            ("", ""),
        ] {
            assert_eq!(read(html), expected, "{html:?}");
        }
    }

    #[test]
    fn 字符引用换成字符() {
        for (raw, attribute, expected) in [
            ("a &amp; b &lt;c&gt; &quot;d&quot; &#39;e&#x27; &nbsp;.", false, "a & b <c> \"d\" 'e' \u{a0}."),
            ("&#65;&#x41;&#X41;&#65", false, "AAAA"),
            // 不带分号的老写法，取最长的那个
            ("&amp &copy2026 &notit; &notin;", false, "& ©2026 ¬it; ∉"),
            // 属性值里后面跟着字母、数字或等号的不算
            ("?a=1&copy=2&amp;b=3&lt", true, "?a=1&copy=2&b=3<"),
            ("?a=1&copy=2", false, "?a=1©=2"),
            // 不是引用的原样留着
            ("a & b &; &# &#x; &zzz; &#xZ; R&D", false, "a & b &; &# &#x; &zzz; &#xZ; R&D"),
            // 越界的编号、代理项和零
            ("&#0;&#xD800;&#x110000;&#99999999999999999999;", false, "\u{fffd}\u{fffd}\u{fffd}\u{fffd}"),
            // Windows-1252 的那一段
            ("&#128;&#150;&#x9f;", false, "€–Ÿ"),
            // 两个码位的
            ("&NotEqualTilde;", false, "\u{2242}\u{338}"),
            ("&zwnj;&shy;&eacute;&Eacute;", false, "\u{200c}\u{ad}éÉ"),
            ("&&amp;&", false, "&&&"),
        ] {
            assert_eq!(decode(raw, attribute), expected, "{raw:?}");
        }
    }

    #[test]
    fn 多字节的字不会切坏() {
        assert_eq!(read("验证<b 标题=\"值\" x=é>码&amp;é</b>完"), "验证<b 标题=值 x=é>码&é</b>完");
        assert_eq!(read("é<é>&é;<a é>"), "é<é>&é;<a é=>");
    }

    #[test]
    fn 属性再多内容再怪也一遍读完() {
        let mut bomb = String::from("<a href=x");
        for index in 0..520_000 {
            bomb.push_str(&format!(" a{index}"));
        }
        bomb.push_str(">t</a>");
        let size = 4 * 1024 * 1024;
        let mut inputs = vec![bomb];
        for unit in ["<a/", "<", "<!--", "<!---", "</", "&", "&#", "&amp", "<a b=\"", "<a b='>", "<script>", "</script", "<a =", "--", "&a"] {
            inputs.push(unit.repeat(size / unit.len()));
        }
        inputs.push(format!("<script>{}", "</scrip".repeat(size / 7)));
        inputs.push(format!("<!--{}", "--!".repeat(size / 3)));
        for html in inputs {
            let started = Instant::now();
            let mut pieces = 0usize;
            scan(&html, &["script"], |_| pieces += 1);
            let took = started.elapsed();
            assert!(took < Duration::from_secs(3), "{:?}… 用了 {took:?}", &html[..12]);
            std::hint::black_box(pieces);
        }
    }

    #[test]
    fn 一个标签只记前面的属性() {
        let mut html = String::from("<a first=1");
        for index in 0..200 {
            html.push_str(&format!(" a{index}=v"));
        }
        html.push_str(" href=late>");
        scan(&html, &[], |piece| {
            if let Piece::Tag(tag) = piece {
                assert_eq!(tag.attr("first").as_deref(), Some("1"));
                assert_eq!(tag.attr("a62").as_deref(), Some("v"));
                assert!(!tag.has("a63") && !tag.has("href"));
            }
        });
    }
}
