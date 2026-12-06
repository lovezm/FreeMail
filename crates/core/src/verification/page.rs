//! 把 HTML 正文读成按排版分行的文字和里面的链接。
//!
//! 只做分词，不建文档树：邮件里的 HTML 常常残缺。为了知道哪些内容看不见，记着当前开着的元素：
//! `display:none` 这类藏起来的元素连同里面的东西都跳过；`font-size:0` 只是让文字看不见，
//! 里面的元素重新设了字号就又看得见了（不少邮件模板把每个单元格都写成 `font-size:0`）。

use std::collections::HashMap;

use super::*;
use crate::html::{self, Piece, Tag};

/// 在这些标签的前后换行。
const BLOCKS: &[&str] = &[
    "address", "article", "aside", "blockquote", "body", "br", "caption", "center", "dd", "details", "dialog", "div", "dl",
    "dt", "fieldset", "figcaption", "figure", "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hr", "html",
    "li", "main", "nav", "ol", "option", "p", "pre", "section", "summary", "table", "tbody", "tfoot", "thead", "tr", "ul",
];
/// 没有内容、也就没有结束标签的元素。
const VOID: &[&str] = &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr"];
/// 内容不是正文的元素：脚本、样式、标题。
const RAW_TEXT: &[&str] = &["script", "style", "xmp", "iframe", "noembed", "noframes", "textarea", "title"];
/// 这些块级元素开始时，前面没写结束标签的 `<p>` 就结束了。
const ENDS_PARAGRAPH: &[&str] = &[
    "address", "article", "aside", "blockquote", "center", "dd", "details", "dialog", "div", "dl", "dt", "fieldset",
    "figcaption", "figure", "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hr", "li", "main", "nav", "ol",
    "p", "pre", "section", "summary", "table", "ul",
];
/// 最多记这么多层嵌套，更深的只数个数。
const MAX_DEPTH: usize = 512;

/// HTML 里的一个链接。
pub(super) struct Anchor {
    pub href: String,
    /// 链接上的文字；图片按钮取 alt，都没有时取 title。什么都没有的是空的
    pub label: String,
    /// 在 [`Page::text`] 里的起止；正文太长被截断之后的链接没有
    pub at: Option<(usize, usize)>,
}

/// HTML 正文转出来的文字和里面的链接。
#[derive(Default)]
pub(super) struct Page {
    pub text: String,
    pub anchors: Vec<Anchor>,
}

impl Page {
    pub fn read(html: &str) -> Self {
        if html.len() > HTML_LIMIT {
            return Self::default();
        }
        let mut reader = Reader::default();
        html::scan(html, RAW_TEXT, |piece| match piece {
            Piece::Text(text) => reader.write(text),
            Piece::Tag(tag) => reader.tag(&tag),
        });
        reader.close();
        Self { text: reader.text, anchors: reader.anchors }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Gap {
    #[default]
    None,
    Space,
    Line,
}

/// 正在读的那个链接。
struct Draft {
    href: String,
    label: String,
    title: String,
    start: Option<usize>,
    /// 文字之间有空白，下一个字前面要补一个空格
    space: bool,
    /// 文字后面已经到了另一块内容，不再往里加
    sealed: bool,
}

/// 可以省略结束标签的几种元素，还开着而且在当前这一层够得着。
const PARAGRAPH: u8 = 1;
const ITEM: u8 = 2;
const CELL: u8 = 4;
const ROW: u8 = 8;

/// 一个开着的元素。
struct Open {
    name: Box<str>,
    /// 它或者外层的元素被藏起来了
    hidden: bool,
    /// 这里的字号是零
    zero: bool,
    /// 够得着的、可以省略结束标签的元素
    reach: u8,
}

#[derive(Default)]
struct Reader {
    text: String,
    /// 已经写了多少个字符
    count: usize,
    /// 下一个字前面要补的空白
    gap: Gap,
    stack: Vec<Open>,
    /// 每种元素开着几个：结束标签对不上任何一个时不用翻整个栈
    counts: HashMap<Box<str>, usize>,
    /// 超出 [`MAX_DEPTH`] 没有记下来的元素个数
    beyond: usize,
    open: Option<Draft>,
    anchors: Vec<Anchor>,
}

impl Reader {
    fn hidden(&self) -> bool {
        self.stack.last().is_some_and(|top| top.hidden)
    }

    fn zero(&self) -> bool {
        self.stack.last().is_some_and(|top| top.zero)
    }

    fn reach(&self) -> u8 {
        self.stack.last().map_or(0, |top| top.reach)
    }

    /// 把欠着的空白写进去，返回当前写到的位置。
    fn settle(&mut self) -> usize {
        let gap = std::mem::take(&mut self.gap);
        if self.count < SCAN_LIMIT && !self.text.is_empty() {
            match gap {
                Gap::Line if !self.text.ends_with('\n') => self.text.push('\n'),
                Gap::Space if !self.text.ends_with([' ', '\n']) => self.text.push(' '),
                _ => {}
            }
        }
        self.text.len()
    }

    fn write(&mut self, piece: &str) {
        if self.hidden() || self.zero() {
            return;
        }
        for c in piece.chars() {
            if c.is_ascii_whitespace() {
                if self.gap == Gap::None {
                    self.gap = Gap::Space;
                }
                if let Some(draft) = self.open.as_mut() {
                    draft.space = true;
                }
                continue;
            }
            self.settle();
            if self.count < SCAN_LIMIT {
                self.text.push(c);
                self.count += 1;
            }
            if let Some(draft) = self.open.as_mut()
                && !draft.sealed
                && draft.label.len() < LABEL_LIMIT
            {
                if std::mem::take(&mut draft.space) && !draft.label.is_empty() {
                    draft.label.push(' ');
                }
                draft.label.push(c);
            }
        }
    }

    fn close(&mut self) {
        let Some(draft) = self.open.take() else { return };
        let label = if draft.label.trim().is_empty() { draft.title } else { draft.label };
        if self.anchors.len() < MAX_LINKS {
            self.anchors.push(Anchor { href: draft.href, label, at: draft.start.map(|start| (start, self.text.len())) });
        }
    }

    /// 一直弹到弹出了 `wanted` 认的那个元素为止。调用的人保证栈里有这样一个。
    fn pop_through(&mut self, wanted: impl Fn(&str) -> bool) {
        while let Some(top) = self.stack.pop() {
            if let Some(count) = self.counts.get_mut(&top.name) {
                *count -= 1;
                if *count == 0 {
                    self.counts.remove(&top.name);
                }
            }
            if wanted(&top.name) {
                break;
            }
        }
    }

    /// 新元素开始时，前面省略了结束标签的元素到此为止。
    fn imply(&mut self, name: &str) {
        let cell = |open: &str| matches!(open, "td" | "th");
        if ENDS_PARAGRAPH.contains(&name) && self.reach() & PARAGRAPH != 0 {
            self.pop_through(|open| open == "p");
        }
        match name {
            "li" if self.reach() & ITEM != 0 => self.pop_through(|open| open == "li"),
            "td" | "th" if self.reach() & CELL != 0 => self.pop_through(cell),
            "tr" | "tbody" | "thead" | "tfoot" => {
                if self.reach() & CELL != 0 {
                    self.pop_through(cell);
                }
                if self.reach() & ROW != 0 {
                    self.pop_through(|open| open == "tr");
                }
            }
            _ => {}
        }
    }

    fn push(&mut self, name: &str, hidden: bool, zero: bool) {
        if self.stack.len() >= MAX_DEPTH {
            self.beyond += 1;
            return;
        }
        let outer = self.reach();
        let reach = match name {
            // 表格里面是另一层：里面的单元格不会结束外面的
            "table" => 0,
            "ul" | "ol" => outer & !ITEM,
            "td" | "th" => outer & !(PARAGRAPH | ITEM) | CELL,
            "tr" => outer & !CELL | ROW,
            "li" => outer & !PARAGRAPH | ITEM,
            "p" => outer | PARAGRAPH,
            _ => outer,
        };
        *self.counts.entry(name.into()).or_default() += 1;
        self.stack.push(Open { name: name.into(), hidden, zero, reach });
    }

    fn tag(&mut self, tag: &Tag) {
        let name = tag.name;
        if tag.closing {
            if name == "a" {
                self.close();
            }
            // 没记下来的元素都在最里层，结束标签先算它们的
            if self.beyond > 0 {
                self.beyond -= 1;
            } else if self.counts.contains_key(name) {
                self.pop_through(|open| open == name);
            }
        } else {
            self.imply(name);
        }
        let style = tag.attr("style").map(|style| styled(&style)).unwrap_or_default();
        let hidden = self.hidden() || (!tag.closing && (name == "template" || tag.has("hidden") || style.hidden));
        if !hidden {
            self.show(tag);
        }
        if !tag.closing && !VOID.contains(&name) {
            let zero = style.zero.unwrap_or(self.zero());
            self.push(name, hidden, zero);
        }
    }

    /// 一个看得见的标签对文字和链接的影响。
    fn show(&mut self, tag: &Tag) {
        let name = tag.name;
        let start = !tag.closing;
        match name {
            "a" => {
                self.close();
                if start && let Some(href) = tag.attr("href") {
                    let position = self.settle();
                    self.open = Some(Draft {
                        // 浏览器会去掉地址里的换行；折行后的缩进一起去掉
                        href: href.lines().map(str::trim).collect(),
                        label: String::new(),
                        title: head(&tag.attr("title").unwrap_or_default(), LABEL_LIMIT).to_owned(),
                        start: (self.count < SCAN_LIMIT).then_some(position),
                        space: false,
                        sealed: false,
                    });
                }
            }
            "area" if start => {
                if let Some(href) = tag.attr("href")
                    && self.anchors.len() < MAX_LINKS
                {
                    let label = tag.attr("alt").or(tag.attr("title")).unwrap_or_default();
                    let label = head(&label, LABEL_LIMIT).to_owned();
                    self.anchors.push(Anchor { href: href.lines().map(str::trim).collect(), label, at: None });
                }
            }
            // 图片按钮的文字写在 alt 里
            "img" if start => {
                if let Some(draft) = self.open.as_mut()
                    && !draft.sealed
                    && draft.label.len() < LABEL_LIMIT
                    && let Some(alt) = tag.attr("alt").or(tag.attr("title"))
                    && !alt.trim().is_empty()
                {
                    if !draft.label.is_empty() {
                        draft.label.push(' ');
                    }
                    draft.label.push_str(head(alt.trim(), LABEL_LIMIT));
                    draft.space = true;
                }
            }
            "td" | "th" => {
                if self.gap == Gap::None {
                    self.gap = Gap::Space;
                }
            }
            _ if BLOCKS.contains(&name) => {
                self.gap = Gap::Line;
                // 链接里的文字后面又起了一块：那是没闭合的链接把后文吞进来了
                if let Some(draft) = self.open.as_mut()
                    && !draft.label.trim().is_empty()
                {
                    draft.sealed = true;
                }
            }
            _ => {}
        }
    }
}

/// 行内样式里和"看不看得见"有关的部分。
#[derive(Default)]
struct Styled {
    /// 整个元素藏起来了
    hidden: bool,
    /// 字号是不是零；没写字号时沿用外层的
    zero: Option<bool>,
}

fn styled(style: &str) -> Styled {
    let mut gone = [false; 4];
    let mut zero = None;
    for declaration in style.split(';') {
        let Some((property, value)) = declaration.split_once(':') else { continue };
        let value = value.trim().to_ascii_lowercase();
        let number = || {
            let digits = value.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(value.len());
            value[..digits].parse::<f32>().ok()
        };
        // 同一个属性写了几遍时后面的算数
        match property.trim().to_ascii_lowercase().as_str() {
            "display" => gone[0] = value.starts_with("none"),
            "visibility" => gone[1] = value.starts_with("hidden") || value.starts_with("collapse"),
            "opacity" => gone[2] = number() == Some(0.0),
            "max-height" => gone[3] = number() == Some(0.0),
            "font-size" => zero = number().map(|size| size == 0.0).or(zero),
            _ => {}
        }
    }
    Styled { hidden: gone.contains(&true), zero }
}
