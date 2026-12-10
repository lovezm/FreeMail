//! 账号文本的解析。每行一个账号，几种写法可以混在一起：
//!
//! - 四段式 `邮箱----密码----client_id----refresh_token`：微软账号
//! - 二段式 `邮箱----密码`：自定义邮局的账号
//!
//! 两种都可以在最后再加一段备注。行里有 `----` 时只按它拆；否则看邮箱后面紧跟的符号：
//! 制表符、竖线、英文逗号、中文逗号、两个以上空格、冒号或单个空格。第一行可以是表头，
//! 列的顺序随意。分不清的行报错，不去猜。
//!
//! `src/ipc/importParse.ts` 是这套规则在界面模拟数据里的一份逐字对应的实现，
//! 两边共用 `tests/fixtures/import-cases.json` 里的样例，表头关键词共用 `shared/import-columns.json`。

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use crate::alias::{self, AliasKind};
use crate::imap::presets;

pub const SEPARATOR: &str = "----";
/// 一次最多导入的非空行数。
pub const MAX_LINES: usize = 20_000;
/// 备注的长度上限，和账号备注一致。
const NOTE_MAX_CHARS: usize = 128;
/// 报错片段最多展示的字数。
const PREVIEW_CHARS: usize = 40;

const COLUMNS_JSON: &str = include_str!("../../../shared/import-columns.json");

/// 一行用什么分隔。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Delimiter {
    Dashes,
    Tab,
    Pipe,
    Comma,
    FullWidthComma,
    /// 两个以上的空白（或全角空格）
    Spaces,
    Colon,
    /// 单个半角空格
    Space,
}

impl Delimiter {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dashes => "dashes",
            Self::Tab => "tab",
            Self::Pipe => "pipe",
            Self::Comma => "comma",
            Self::FullWidthComma => "fullComma",
            Self::Spaces => "spaces",
            Self::Colon => "colon",
            Self::Space => "space",
        }
    }

    /// 给用户看的名称。
    pub fn label(self) -> &'static str {
        match self {
            Self::Dashes => "----",
            Self::Tab => "制表符",
            Self::Pipe => "竖线",
            Self::Comma => "英文逗号",
            Self::FullWidthComma => "中文逗号",
            Self::Spaces => "多个空格",
            Self::Colon => "冒号",
            Self::Space => "空格",
        }
    }

    /// 没有表头时，只有表格软件常用的这几种分隔认英文双引号。
    fn quoted(self) -> bool {
        matches!(self, Self::Tab | Self::Comma | Self::FullWidthComma)
    }
}

/// 表头里一列的含义。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Column {
    Email,
    Password,
    ClientId,
    RefreshToken,
    Note,
    /// 不认识的列，导入时不读
    Ignored,
}

impl Column {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Email => "email",
            Self::Password => "password",
            Self::ClientId => "clientId",
            Self::RefreshToken => "refreshToken",
            Self::Note => "note",
            Self::Ignored => "ignored",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Email => "邮箱",
            Self::Password => "密码",
            Self::ClientId => "client_id",
            Self::RefreshToken => "refresh_token",
            Self::Note => "备注",
            Self::Ignored => "不认识的列",
        }
    }
}

/// 认出来的表头。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderInfo {
    pub line_no: usize,
    pub delimiter: Delimiter,
    pub columns: Vec<Column>,
}

/// 四段式解析出的微软账号。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicrosoftEntry {
    pub line_no: usize,
    pub email: String,
    pub password: String,
    pub client_id: String,
    pub refresh_token: String,
    pub note: Option<String>,
    pub delimiter: Delimiter,
}

/// 二段式解析出的密码账号。它用哪个邮局由导入时决定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswordEntry {
    pub line_no: usize,
    pub email: String,
    pub password: String,
    pub note: Option<String>,
    pub delimiter: Delimiter,
}

/// 格式不对的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidLine {
    pub line_no: usize,
    /// 固定的说明文字，不含这一行的任何内容
    pub reason: String,
    /// 邮箱那一格，只在它像邮箱地址时才有，不会带出密码和令牌
    pub preview: String,
    /// 认出了分隔符时是它
    pub delimiter: Option<Delimiter>,
}

/// 文本里重复出现的邮箱（保留第一次出现的那行）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateLine {
    pub line_no: usize,
    pub email: String,
    pub first_line: usize,
    pub delimiter: Delimiter,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Parsed {
    /// 非空行总数，不含认出来的表头
    pub total: usize,
    pub microsoft: Vec<MicrosoftEntry>,
    pub password: Vec<PasswordEntry>,
    pub invalid: Vec<InvalidLine>,
    /// 文本内部重复出现的邮箱数（保留第一次出现的那行）
    pub duplicates: usize,
    pub duplicate_lines: Vec<DuplicateLine>,
    pub header: Option<HeaderInfo>,
}

enum Line {
    Microsoft(MicrosoftEntry),
    Password(PasswordEntry),
}

impl Line {
    fn email(&self) -> &str {
        match self {
            Self::Microsoft(entry) => &entry.email,
            Self::Password(entry) => &entry.email,
        }
    }

    fn delimiter(&self) -> Delimiter {
        match self {
            Self::Microsoft(entry) => entry.delimiter,
            Self::Password(entry) => entry.delimiter,
        }
    }
}

/// 第一遍解析出的一行，去重之前。
struct Row {
    line_no: usize,
    result: Result<Line, String>,
    delimiter: Option<Delimiter>,
    /// 拆出来的段数
    cells: usize,
    /// 邮箱那一格，报错时用来生成片段
    prefix: String,
    /// 邮箱那一格后面还有内容
    more: bool,
}

/// 解析整段文本。空行会被跳过，行号从 1 开始按原文计数。
pub fn parse(text: &str) -> Parsed {
    parse_with_aliases(text, &HashMap::new())
}

/// 非空行是否超过了一次能导入的上限。
pub fn too_many_lines(text: &str) -> bool {
    raw_lines(text).iter().filter(|raw| !raw.trim().is_empty()).count() > MAX_LINES
}

/// `aliases` 是别名簿里登记的完整地址（小写）和类型：这些地址不能作为账号导入。
pub(crate) fn parse_with_aliases(text: &str, aliases: &HashMap<String, AliasKind>) -> Parsed {
    let mut parsed = Parsed::default();
    let mut header: Option<(HeaderInfo, Vec<String>)> = None;
    // 有误的表头在第几行
    let mut bad_header: Option<usize> = None;
    let mut first = true;
    let mut rows = Vec::new();

    for (index, raw) in raw_lines(text).into_iter().enumerate() {
        if raw.trim().is_empty() {
            continue;
        }
        let line_no = index + 1;
        let line = trim_line(raw);
        if std::mem::take(&mut first) {
            match detect_header(line, line_no) {
                HeaderCheck::Header(info, keys) => {
                    header = Some((info, keys));
                    continue;
                }
                HeaderCheck::Bad(reason, delimiter) => {
                    parsed.total += 1;
                    parsed.invalid.push(InvalidLine { line_no, reason, preview: String::new(), delimiter: Some(delimiter) });
                    bad_header = Some(line_no);
                    continue;
                }
                HeaderCheck::NotHeader => {}
            }
        }
        parsed.total += 1;
        rows.push(match (&header, bad_header) {
            (Some((info, keys)), _) => classify_row(line, line_no, info, keys, aliases),
            // 表头已经写明了各列是什么，只是写错了：不能改按段数去猜，否则声明为授权码的列会被当成备注明文写库。
            // 照常拆一遍只为了报错片段和分隔符
            (None, Some(header_line)) => Row {
                result: Err(format!("第 {header_line} 行的表头有误，请先改好表头再导入")),
                ..classify_plain(line, line_no, aliases)
            },
            (None, None) => classify_plain(line, line_no, aliases),
        });
    }
    if header.is_none() && bad_header.is_none() {
        reject_mixed_notes(&mut rows);
    }

    let mut seen: HashMap<String, usize> = HashMap::new();
    for row in rows {
        let line = match row.result {
            Ok(line) => line,
            Err(reason) => {
                parsed.invalid.push(InvalidLine {
                    line_no: row.line_no,
                    reason,
                    preview: preview_of(&row.prefix, row.more),
                    delimiter: row.delimiter,
                });
                continue;
            }
        };
        match seen.entry(line.email().to_lowercase()) {
            Entry::Occupied(first) => {
                parsed.duplicates += 1;
                parsed.duplicate_lines.push(DuplicateLine {
                    line_no: row.line_no,
                    email: line.email().to_string(),
                    first_line: *first.get(),
                    delimiter: line.delimiter(),
                });
            }
            Entry::Vacant(slot) => {
                slot.insert(row.line_no);
                match line {
                    Line::Microsoft(entry) => parsed.microsoft.push(entry),
                    Line::Password(entry) => parsed.password.push(entry),
                }
            }
        }
    }
    parsed.header = header.map(|(info, _)| info);
    parsed
}

/// 按行切开。正文里只有 `\r` 没有 `\n` 时是老式 Mac 的换行。
fn raw_lines(text: &str) -> Vec<&str> {
    // 有些编辑器会在文件开头加一个不可见的标记字符
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.contains('\r') && !text.contains('\n') {
        text.split('\r').collect()
    } else {
        text.lines().collect()
    }
}

/// 只去掉两端的半角、全角空格和回车；制表符要留着，表格软件行尾的空单元格也算一段。
fn trim_line(raw: &str) -> &str {
    raw.trim_matches(|c| c == ' ' || c == '\u{3000}' || c == '\r')
}

fn is_blank(c: char) -> bool {
    c == ' ' || c == '\u{3000}'
}

/// 紧跟在邮箱后面时就能定下分隔方式的单个符号。
fn single_delimiter(c: char) -> Option<Delimiter> {
    match c {
        '\t' => Some(Delimiter::Tab),
        '|' | '｜' => Some(Delimiter::Pipe),
        ',' => Some(Delimiter::Comma),
        '，' => Some(Delimiter::FullWidthComma),
        ':' => Some(Delimiter::Colon),
        _ => None,
    }
}

fn unclosed_quote(segment: usize) -> String {
    format!("第 {segment} 段的英文双引号没有闭合")
}

/// 判断一行用什么分隔。有 `----` 时只认它；否则看第一段后面紧跟的符号。
/// `Ok(None)` 表示整行只有一段。
fn line_delimiter(line: &str) -> Result<Option<Delimiter>, String> {
    if line.contains(SEPARATOR) {
        return Ok(Some(Delimiter::Dashes));
    }
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    // 行首是引号时先读完带引号的那一格，引号里的符号不算
    if chars.first() == Some(&'"') {
        i = 1;
        loop {
            match chars.get(i) {
                None => return Err(unclosed_quote(1)),
                Some('"') if chars.get(i + 1) == Some(&'"') => i += 2,
                Some('"') => {
                    i += 1;
                    break;
                }
                Some(_) => i += 1,
            }
        }
    }
    while let Some(&c) = chars.get(i) {
        if let Some(delimiter) = single_delimiter(c) {
            return Ok(Some(delimiter));
        }
        if is_blank(c) {
            let start = i;
            while chars.get(i).is_some_and(|c| is_blank(*c)) {
                i += 1;
            }
            // 空白后面紧跟单个符号时按那个符号分，两侧的空白各自去掉
            if let Some(delimiter) = chars.get(i).and_then(|c| single_delimiter(*c)) {
                return Ok(Some(delimiter));
            }
            let run = &chars[start..i];
            return Ok(Some(if run.len() >= 2 || run.contains(&'\u{3000}') {
                Delimiter::Spaces
            } else {
                Delimiter::Space
            }));
        }
        i += 1;
    }
    Ok(None)
}

/// `rest` 开头若是分隔符，返回它的长度（字节）。
fn delimiter_len(rest: &str, delimiter: Delimiter) -> Option<usize> {
    let c = rest.chars().next()?;
    match delimiter {
        Delimiter::Dashes => rest.starts_with(SEPARATOR).then_some(SEPARATOR.len()),
        Delimiter::Tab => (c == '\t').then_some(1),
        Delimiter::Pipe => (c == '|' || c == '｜').then(|| c.len_utf8()),
        Delimiter::Comma => (c == ',').then_some(1),
        Delimiter::FullWidthComma => (c == '，').then(|| c.len_utf8()),
        Delimiter::Colon => (c == ':').then_some(1),
        Delimiter::Space => (c == ' ').then_some(1),
        Delimiter::Spaces => {
            let run = &rest[..rest.len() - rest.trim_start_matches(is_blank).len()];
            (run.chars().count() >= 2 || run.contains('\u{3000}')).then_some(run.len())
        }
    }
}

/// 按分隔符拆成各段，每段去掉首尾空白。`quotes` 为真时认 CSV 的英文双引号（`""` 表示一个引号）。
fn split_cells(line: &str, delimiter: Delimiter, quotes: bool) -> Result<Vec<String>, String> {
    let mut cells = Vec::new();
    let mut rest = line;
    loop {
        let (cell, next) = read_cell(rest, delimiter, quotes, cells.len() + 1)?;
        cells.push(cell.trim().to_string());
        match next {
            Some(next) => rest = next,
            None => return Ok(cells),
        }
    }
}

/// 读出一格，返回它的内容和分隔符后面剩下的部分（已经到行尾时为 `None`）。
fn read_cell(text: &str, delimiter: Delimiter, quotes: bool, segment: usize) -> Result<(String, Option<&str>), String> {
    let mut value = String::new();
    let mut pos = 0;
    if quotes {
        let lead = if matches!(delimiter, Delimiter::Space | Delimiter::Spaces) {
            0
        } else {
            text.len() - text.trim_start_matches(is_blank).len()
        };
        if text[lead..].starts_with('"') {
            let body = &text[lead + 1..];
            let mut chars = body.char_indices().peekable();
            let mut closed = None;
            while let Some((i, c)) = chars.next() {
                if c != '"' {
                    value.push(c);
                } else if chars.peek().is_some_and(|(_, next)| *next == '"') {
                    value.push('"');
                    chars.next();
                } else {
                    closed = Some(lead + 1 + i + 1);
                    break;
                }
            }
            pos = closed.ok_or_else(|| unclosed_quote(segment))?;
        }
    }
    let tail = &text[pos..];
    for (i, _) in tail.char_indices() {
        if let Some(len) = delimiter_len(&tail[i..], delimiter) {
            value.push_str(&tail[..i]);
            return Ok((value, Some(&tail[i + len..])));
        }
    }
    value.push_str(tail);
    Ok((value, None))
}

// ---------- 表头 ----------

enum HeaderCheck {
    NotHeader,
    /// 认出的表头，以及每一列整理后的写法（用来认出后面重复的表头行）
    Header(HeaderInfo, Vec<String>),
    /// 像表头，但缺列或列重复
    Bad(String, Delimiter),
}

/// 整理表头里的一格：去掉空白、下划线、连字符、斜线和括号，转小写。
fn header_key(cell: &str) -> String {
    cell.chars()
        .filter(|c| !c.is_whitespace() && !"_-/()（）".contains(*c))
        .collect::<String>()
        .to_lowercase()
}

static COLUMN_WORDS: LazyLock<HashMap<String, Column>> = LazyLock::new(|| {
    let table: HashMap<String, Vec<String>> = serde_json::from_str(COLUMNS_JSON).unwrap_or_default();
    let mut words = HashMap::new();
    for (name, column) in [
        ("email", Column::Email),
        ("password", Column::Password),
        ("clientId", Column::ClientId),
        ("refreshToken", Column::RefreshToken),
        ("note", Column::Note),
    ] {
        for word in table.get(name).into_iter().flatten() {
            words.insert(header_key(word), column);
        }
    }
    words
});

fn header_column(key: &str) -> Column {
    COLUMN_WORDS.get(key).copied().unwrap_or(Column::Ignored)
}

/// 第一个非空行是不是表头：没有一格含 `@`，至少两格是认识的列，其中有邮箱列。
fn detect_header(line: &str, line_no: usize) -> HeaderCheck {
    if line.contains('@') {
        return HeaderCheck::NotHeader;
    }
    let Ok(Some(delimiter)) = line_delimiter(line) else {
        return HeaderCheck::NotHeader;
    };
    let Ok(cells) = split_cells(line, delimiter, true) else {
        return HeaderCheck::NotHeader;
    };
    let keys: Vec<String> = cells.iter().map(|cell| header_key(cell)).collect();
    let columns: Vec<Column> = keys.iter().map(|key| header_column(key)).collect();
    let known = columns.iter().filter(|c| **c != Column::Ignored).count();
    if known < 2 || !columns.contains(&Column::Email) {
        return HeaderCheck::NotHeader;
    }
    for column in [Column::Email, Column::Password, Column::ClientId, Column::RefreshToken, Column::Note] {
        if columns.iter().filter(|c| **c == column).count() > 1 {
            return HeaderCheck::Bad(format!("表头里有两列都是{}", column.label()), delimiter);
        }
    }
    let has = |column| columns.contains(&column);
    let microsoft = has(Column::ClientId) && has(Column::RefreshToken);
    if !(has(Column::Password) || microsoft) {
        let reason = match (has(Column::ClientId), has(Column::RefreshToken)) {
            (true, false) => "表头缺少密码列或 refresh_token 列",
            (false, true) => "表头缺少密码列或 client_id 列",
            _ => "表头缺少密码列（微软账号可以用 client_id 和 refresh_token 两列代替）",
        };
        return HeaderCheck::Bad(reason.into(), delimiter);
    }
    HeaderCheck::Header(HeaderInfo { line_no, delimiter, columns }, keys)
}

/// 表格模式：按表头对列。
fn classify_row(
    line: &str,
    line_no: usize,
    header: &HeaderInfo,
    keys: &[String],
    aliases: &HashMap<String, AliasKind>,
) -> Row {
    let delimiter = header.delimiter;
    let mut row = Row { line_no, result: Err(String::new()), delimiter: Some(delimiter), cells: 0, prefix: String::new(), more: true };
    if delimiter != Delimiter::Dashes && line.contains(SEPARATOR) {
        row.result = Err(format!("这一行有 ----，和表头的分隔方式（{}）不一致", delimiter.label()));
        return row;
    }
    let cells = match split_cells(line, delimiter, true) {
        Ok(cells) => cells,
        Err(reason) => {
            row.result = Err(reason);
            return row;
        }
    };
    row.cells = cells.len();
    row.prefix = header_cell(header, &cells, Column::Email).to_string();
    row.result = table_line(line, line_no, header, keys, &cells, aliases);
    row
}

/// 表头里某一列在这一行的内容；没有这一列、或者这一行短了，都当作空。
fn header_cell<'a>(header: &HeaderInfo, cells: &'a [String], column: Column) -> &'a str {
    header
        .columns
        .iter()
        .position(|c| *c == column)
        .and_then(|i| cells.get(i))
        .map_or("", String::as_str)
}

fn table_line(
    line: &str,
    line_no: usize,
    header: &HeaderInfo,
    keys: &[String],
    cells: &[String],
    aliases: &HashMap<String, AliasKind>,
) -> Result<Line, String> {
    let delimiter = header.delimiter;
    if !line.contains('@') && cells.iter().map(|c| header_key(c)).eq(keys.iter().cloned()) {
        return Err("重复的表头行".into());
    }
    if let Some(extra) = cells.get(header.columns.len()..).and_then(|rest| rest.iter().rposition(|c| !c.is_empty())) {
        return Err(format!(
            "比表头多出 {} 列，可能是密码里有{}，请给密码加英文双引号",
            extra + 1,
            delimiter.label()
        ));
    }
    let cell = |column| header_cell(header, cells, column);
    let email = cell(Column::Email);
    check_login_address(email, aliases)?;
    let valid = if delimiter == Delimiter::Dashes { looks_like_email(email) } else { plausible_email(email) };
    if !valid {
        return Err("邮箱这一列不是邮箱地址".into());
    }
    let password = cell(Column::Password);
    let client_id = cell(Column::ClientId);
    let token = cell(Column::RefreshToken);
    // 列名已经写明是备注，只查长度
    let note = check_note(cell(Column::Note), 0, false)?;
    if !client_id.is_empty() || !token.is_empty() {
        if client_id.is_empty() {
            return Err("client_id 为空".into());
        }
        if !is_guid(client_id) {
            return Err("client_id 格式不对，应形如 xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx".into());
        }
        check_token(token)?;
        return Ok(Line::Microsoft(MicrosoftEntry {
            line_no,
            email: email.to_string(),
            password: password.to_string(),
            client_id: client_id.to_ascii_lowercase(),
            refresh_token: token.to_string(),
            note,
            delimiter,
        }));
    }
    if presets::is_microsoft(email) {
        return Err("微软邮箱不能用密码登录，需要填写 client_id 和 refresh_token 两列".into());
    }
    if password.is_empty() {
        return Err("密码为空".into());
    }
    Ok(Line::Password(PasswordEntry {
        line_no,
        email: email.to_string(),
        password: password.to_string(),
        note,
        delimiter,
    }))
}

// ---------- 没有表头 ----------

/// 没有表头时按段数解释一行。
fn classify_plain(line: &str, line_no: usize, aliases: &HashMap<String, AliasKind>) -> Row {
    let mut row = Row { line_no, result: Err(String::new()), delimiter: None, cells: 1, prefix: String::new(), more: false };
    let delimiter = match line_delimiter(line) {
        Ok(delimiter) => delimiter,
        Err(reason) => {
            row.result = Err(reason);
            return row;
        }
    };
    row.delimiter = delimiter;
    let mut cells = match delimiter {
        None => vec![line.trim().to_string()],
        Some(d) => match split_cells(line, d, d.quoted()) {
            Ok(cells) => cells,
            Err(reason) => {
                row.result = Err(reason);
                return row;
            }
        },
    };
    let guid_at = |cells: &[String]| if cells.len() >= 4 { (2..cells.len()).find(|&i| is_guid(&cells[i])) } else { None };
    // 表格软件导出时，后面整列为空的单元格也会带出来：去掉最后一个有内容的格之后的空格，
    // 没有 client_id 的行至少留到第 3 段，有 client_id 的行至少留到第 4 段
    if delimiter.is_some_and(|d| d != Delimiter::Dashes) {
        let least = if guid_at(&cells).is_some() { 4 } else { 3 };
        let used = cells.iter().rposition(|cell| !cell.is_empty()).map_or(0, |i| i + 1);
        cells.truncate(used.max(least));
    }
    row.cells = cells.len();
    row.prefix = cells[0].clone();
    row.more = cells.len() > 1;
    row.result = classify_cells(&cells, guid_at(&cells), delimiter, line, line_no, aliases);
    row
}

fn classify_cells(
    cells: &[String],
    guid_at: Option<usize>,
    delimiter: Option<Delimiter>,
    line: &str,
    line_no: usize,
    aliases: &HashMap<String, AliasKind>,
) -> Result<Line, String> {
    let n = cells.len();
    let email = cells[0].as_str();
    check_login_address(email, aliases)?;
    let Some(delimiter) = delimiter.filter(|_| n > 1) else {
        return Err(format!(
            "应为 2 段（邮箱、密码）或 4 段（邮箱、密码、client_id、refresh_token），实际是 {n} 段"
        ));
    };
    check_shape(delimiter, n, guid_at, line)?;
    let valid = if delimiter == Delimiter::Dashes { looks_like_email(email) } else { plausible_email(email) };
    if !valid {
        return Err("第 1 段不是邮箱地址".into());
    }

    let Some(k) = guid_at else {
        if n > 3 {
            return Err("没有找到 client_id（形如 xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx）".into());
        }
        if presets::is_microsoft(email) {
            return Err(if n == 2 {
                "微软邮箱不能用密码登录，需要四段式：邮箱----密码----client_id----refresh_token".into()
            } else {
                "应为 4 段（邮箱、密码、client_id、refresh_token），实际是 3 段".into()
            });
        }
        if cells[1].is_empty() {
            return Err("密码为空".into());
        }
        let note = if n == 3 { check_note(&cells[2], 3, true)? } else { None };
        return Ok(Line::Password(PasswordEntry {
            line_no,
            email: email.to_string(),
            password: cells[1].clone(),
            note,
            delimiter,
        }));
    };

    // client_id 是固定格式的标识，用它来定位。这样用 ---- 分隔时密码里含有分隔符、
    // 或者后两段顺序写反也能正确解析。
    let (password, refresh_token, note) = if delimiter == Delimiter::Dashes {
        if k == n - 1 {
            // 邮箱----密码----refresh_token----client_id
            (cells[1..k - 1].join(SEPARATOR), cells[k - 1].clone(), None)
        } else if k == n - 2 {
            // 邮箱----密码----client_id----refresh_token；也可能是写反了又加了备注，分不清就报错
            if k > 2 && looks_like_token(&cells[k - 1]) && !looks_like_token(&cells[k + 1]) {
                return Err("分不清令牌和备注的位置，请按 邮箱、密码、client_id、refresh_token、备注 的顺序写".into());
            }
            (cells[1..k].join(SEPARATOR), cells[k + 1].clone(), None)
        } else if k == n - 3 {
            // 邮箱----密码----client_id----refresh_token----备注
            (cells[1..k].join(SEPARATOR), cells[k + 1].clone(), check_note(&cells[k + 2], n, true)?)
        } else {
            return Err(format!("client_id 后面有 {} 段，只认 refresh_token 和一段备注", n - k - 1));
        }
    } else {
        match (n, k) {
            (4, 3) => (cells[1].clone(), cells[2].clone(), None),
            (5, 2) => (cells[1].clone(), cells[3].clone(), check_note(&cells[4], n, true)?),
            _ => (cells[1].clone(), cells[3].clone(), None),
        }
    };
    check_token(&refresh_token)?;
    Ok(Line::Microsoft(MicrosoftEntry {
        line_no,
        email: email.to_string(),
        password,
        client_id: cells[k].to_ascii_lowercase(),
        refresh_token,
        note,
        delimiter,
    }))
}

/// 用 `----` 以外的分隔符时，只认几种不会有歧义的形状。
fn check_shape(delimiter: Delimiter, n: usize, guid_at: Option<usize>, line: &str) -> Result<(), String> {
    let label = delimiter.label();
    match delimiter {
        Delimiter::Dashes => Ok(()),
        Delimiter::Space if n != 2 => Err(format!(
            "用单个空格分隔时只认 2 段（邮箱、密码），实际是 {n} 段；密码里有空格、或者还要写令牌和备注时请改用 ---- 分隔"
        )),
        Delimiter::Space => Ok(()),
        Delimiter::Colon if line.contains("//") => {
            Err("这一行有 //（像是网址），用冒号分隔时分不清各段，请改用 ---- 分隔".into())
        }
        Delimiter::Colon => match guid_at {
            None if n == 3 => Err(colon_shape(n)),
            Some(k) if !matches!((n, k), (4, 2) | (4, 3)) => Err(colon_shape(n)),
            _ => Ok(()),
        },
        _ => match guid_at {
            Some(k) if !matches!((n, k), (4, 2) | (4, 3) | (5, 2)) => Err(format!(
                "用{label}分隔时，client_id 只能在第 3 段（后面是 refresh_token，可再加一段备注）或第 4 段（refresh_token 写在它前面），\
                 这一行有 {n} 段、client_id 在第 {} 段；密码或令牌里含有{label}时请改用 ---- 分隔",
                k + 1
            )),
            _ => Ok(()),
        },
    }
}

fn colon_shape(n: usize) -> String {
    format!(
        "用冒号分隔时只认 2 段（邮箱、密码）或 4 段（邮箱、密码、client_id、refresh_token），实际是 {n} 段；\
         密码或令牌里含有冒号、或者要写备注时请改用 ---- 分隔"
    )
}

/// 同一种分隔符的行里有恰好两段的，三段的行的第 3 段就分不清是备注还是密码的一部分。
fn reject_mixed_notes(rows: &mut [Row]) {
    let two: HashSet<Delimiter> = rows
        .iter()
        .filter(|row| row.cells == 2)
        .filter_map(|row| row.delimiter)
        .filter(|d| *d != Delimiter::Dashes)
        .collect();
    for row in rows.iter_mut() {
        let Some(delimiter) = row.delimiter.filter(|d| two.contains(d)) else {
            continue;
        };
        if row.cells == 3
            && let Ok(Line::Password(entry)) = &row.result
            && entry.note.is_some()
        {
            let label = delimiter.label();
            row.result = Err(format!(
                "同样用{label}分隔的其他行只有两段，这一行的第 3 段分不清是备注还是密码里的{label}；有备注时请每行都写满三段，或改用 ---- 分隔"
            ));
        }
    }
}

// ---------- 各段的检查 ----------

/// 别名簿里登记的地址、苹果的转发地址都不能作为账号导入。
fn check_login_address(email: &str, aliases: &HashMap<String, AliasKind>) -> Result<(), String> {
    if let Some(kind) = aliases.get(&email.to_ascii_lowercase()) {
        return Err(alias::login_hint(*kind).into());
    }
    if let Some(hint) = crate::model::domain_of(email)
        .filter(|_| looks_like_email(email))
        .and_then(|domain| presets::apple_relay_hint(&domain))
    {
        return Err(hint.into());
    }
    Ok(())
}

fn check_token(token: &str) -> Result<(), String> {
    if token.is_empty() {
        return Err("refresh_token 为空".into());
    }
    if token.contains(char::is_whitespace) {
        return Err("refresh_token 中间有空白字符，可能是复制时被截断或换行".into());
    }
    Ok(())
}

/// 检查备注。备注是明文保存的，`strict` 时拒绝像标识或令牌的内容（没有表头时它可能是放错位置的凭据）。
fn check_note(note: &str, segment: usize, strict: bool) -> Result<Option<String>, String> {
    if note.is_empty() {
        return Ok(None);
    }
    if note.chars().count() > NOTE_MAX_CHARS {
        return Err(format!("备注超过 {NOTE_MAX_CHARS} 个字"));
    }
    if strict && is_guid(note) {
        return Err(format!("第 {segment} 段像是 client_id，缺少 refresh_token"));
    }
    if strict && looks_like_token(note) {
        return Err(format!(
            "第 {segment} 段像是令牌或密钥，备注是明文保存的，不能写密码或令牌；如果它属于密码或令牌，请检查分隔符和段数"
        ));
    }
    Ok(Some(note.to_string()))
}

/// 像令牌或密钥：至少 32 个字符，没有空白，只有字母、数字和少数符号，并且字母数字都有。
fn looks_like_token(text: &str) -> bool {
    text.chars().count() >= 32
        && text.chars().all(|c| c.is_ascii_alphanumeric() || "._-*!$~+/=%".contains(c))
        && text.chars().any(|c| c.is_ascii_alphabetic())
        && text.chars().any(|c| c.is_ascii_digit())
}

pub(crate) fn looks_like_email(text: &str) -> bool {
    match text.split_once('@') {
        Some((local, domain)) => {
            !local.is_empty()
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
                && !text.contains(|c: char| c.is_whitespace() || c.is_control())
                && !domain.contains('@')
        }
        None => false,
    }
}

/// 用 `----` 以外的分隔符时，邮箱里不能出现这些分隔用的符号。
fn plausible_email(text: &str) -> bool {
    looks_like_email(text) && !text.contains(|c: char| c.is_whitespace() || ",|｜，:;\"<>()[]".contains(c))
}

/// 形如 `8-4-4-4-12` 的十六进制标识。
pub fn is_guid(text: &str) -> bool {
    let groups: Vec<&str> = text.split('-').collect();
    groups.len() == 5
        && groups
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(group, len)| group.len() == len && group.chars().all(|c| c.is_ascii_hexdigit()))
}

/// 报错时展示的片段：只在邮箱那一格像邮箱地址时展示它，并限制长度；否则不展示，
/// 免得密码写在第一列、或者整行只粘了一个密码时把它带出来。
/// 用较严的判断：邮箱里夹着逗号、分号这类符号时，多半是连同密码一起粘进来的。
fn preview_of(prefix: &str, more: bool) -> String {
    if !plausible_email(prefix) {
        return String::new();
    }
    let mut preview: String = prefix.chars().take(PREVIEW_CHARS).collect();
    if prefix.chars().count() > PREVIEW_CHARS || more {
        preview.push('…');
    }
    preview
}

#[cfg(test)]
mod tests {
    use super::*;

    const CID: &str = "9e5f94bc-e8a4-4e73-b8be-63364c29d753";

    fn line(email: &str) -> String {
        format!("{email}----pass123----{CID}----M.C123_BAY.0.U.-token*value!")
    }

    #[test]
    fn 标准的四段() {
        let parsed = parse(&line("a@outlook.com"));
        assert_eq!(parsed.total, 1);
        assert_eq!(
            parsed.microsoft,
            vec![MicrosoftEntry {
                line_no: 1,
                email: "a@outlook.com".into(),
                password: "pass123".into(),
                client_id: CID.into(),
                refresh_token: "M.C123_BAY.0.U.-token*value!".into(),
                note: None,
                delimiter: Delimiter::Dashes,
            }]
        );
        assert!(parsed.password.is_empty() && parsed.invalid.is_empty());
    }

    #[test]
    fn 苹果隐私转发地址不能作为密码或微软令牌账号导入() {
        let text = format!("a@PrivateRelay.AppleID.COM----p\nb@private.icloud.com----p----{CID}----secret\nmain@icloud.com----p");
        let parsed = parse(&text);
        assert_eq!(parsed.invalid.len(), 2);
        assert!(parsed.invalid.iter().all(|line| line.reason.contains("转发") && !line.preview.contains("secret")));
        assert!(parsed.microsoft.is_empty());
        assert_eq!(parsed.password.len(), 1);
        assert_eq!(parsed.password[0].email, "main@icloud.com");
    }

    #[test]
    fn 标准的二段() {
        let parsed = parse("  me@my-company.cn----p@ss w0rd  ");
        assert_eq!(
            parsed.password,
            vec![PasswordEntry {
                line_no: 1,
                email: "me@my-company.cn".into(),
                password: "p@ss w0rd".into(),
                note: None,
                delimiter: Delimiter::Dashes,
            }]
        );
        assert!(parsed.microsoft.is_empty() && parsed.invalid.is_empty());
    }

    #[test]
    fn 两种格式可以混在一起() {
        let text = format!(
            "\u{feff}{}\r\n\r\nme@corp.com----pw\n   {}  \nyou@qq.com----code\n",
            line("a@outlook.com"),
            line("b@hotmail.com"),
        );
        let parsed = parse(&text);
        assert_eq!(parsed.total, 4);
        let microsoft: Vec<_> = parsed.microsoft.iter().map(|e| (e.line_no, e.email.as_str())).collect();
        assert_eq!(microsoft, vec![(1, "a@outlook.com"), (4, "b@hotmail.com")]);
        let password: Vec<_> = parsed.password.iter().map(|e| (e.line_no, e.email.as_str())).collect();
        assert_eq!(password, vec![(3, "me@corp.com"), (5, "you@qq.com")]);
    }

    #[test]
    fn 四段式后两段顺序写反也能识别() {
        let parsed = parse(&format!("a@outlook.com----pw----TOKEN_VALUE----{CID}"));
        let entry = &parsed.microsoft[0];
        assert_eq!(entry.client_id, CID);
        assert_eq!(entry.refresh_token, "TOKEN_VALUE");
        assert_eq!(entry.password, "pw");
    }

    #[test]
    fn 四段式密码里含有分隔符() {
        let parsed = parse(&format!("a@outlook.com----pa----ss----{CID}----TOKEN"));
        let entry = &parsed.microsoft[0];
        assert_eq!(entry.password, "pa----ss");
        assert_eq!(entry.refresh_token, "TOKEN");
    }

    #[test]
    fn 四段式密码可以为空且大写的标识统一成小写() {
        let parsed = parse(&format!("a@outlook.com--------{}----TOKEN", CID.to_uppercase()));
        let entry = &parsed.microsoft[0];
        assert_eq!(entry.password, "");
        assert_eq!(entry.client_id, CID);
    }

    #[test]
    fn 各种格式错误都给出原因() {
        let text = [
            "a@outlook.com----pw----TOKEN".to_string(),
            format!("not-an-email----pw----{CID}----TOKEN"),
            "a@outlook.com----pw----not-a-guid----TOKEN".to_string(),
            format!("a@outlook.com----pw----{CID}----"),
            format!("a@outlook.com----pw----{CID}----TOK EN"),
            "随便写的一行".to_string(),
            "not-an-email----pw".to_string(),
            "me@corp.com----".to_string(),
            "someone@outlook.com----password".to_string(),
        ]
        .join("\n");
        let parsed = parse(&text);

        assert!(parsed.microsoft.is_empty() && parsed.password.is_empty());
        let reasons: Vec<_> = parsed.invalid.iter().map(|l| (l.line_no, l.reason.as_str())).collect();
        assert_eq!(reasons.len(), 9);
        assert!(reasons[0].1.contains("实际是 3 段"));
        assert!(reasons[1].1.contains("不是邮箱"));
        assert!(reasons[2].1.contains("client_id"));
        assert!(reasons[3].1.contains("refresh_token 为空"));
        assert!(reasons[4].1.contains("空白"));
        assert!(reasons[5].1.contains("实际是 1 段"));
        assert!(reasons[6].1.contains("不是邮箱"));
        assert!(reasons[7].1.contains("密码为空"));
        // 微软邮箱只给了密码：指出需要四段式
        assert!(reasons[8].1.contains("四段式"));
        assert_eq!(reasons[8].0, 9);
    }

    #[test]
    fn 文本内重复的邮箱只保留第一条() {
        let text = format!(
            "{}\n{}\n{}\nme@corp.com----pw\nME@Corp.com----other\na@outlook.com----{}",
            line("a@outlook.com"),
            line("A@Outlook.COM"),
            line("b@outlook.com"),
            "x",
        );
        let parsed = parse(&text);
        // 最后一行是微软邮箱的二段式，属于格式错误，不计入重复
        assert_eq!(parsed.total, 6);
        assert_eq!(parsed.microsoft.len(), 2);
        assert_eq!(parsed.password.len(), 1);
        assert_eq!(parsed.password[0].password, "pw");
        assert_eq!(parsed.duplicates, 2);
        assert_eq!(parsed.invalid.len(), 1);
        assert_eq!(parsed.microsoft[0].line_no, 1);
        let duplicates: Vec<_> = parsed.duplicate_lines.iter().map(|d| (d.line_no, d.first_line)).collect();
        assert_eq!(duplicates, vec![(2, 1), (5, 4)]);
    }

    #[test]
    fn 报错片段不会带出密码和令牌() {
        let parsed = parse("a@outlook.com----SECRET-PASSWORD----SECRET-TOKEN");
        let preview = &parsed.invalid[0].preview;
        assert_eq!(preview, "a@outlook.com…");
        assert!(!preview.contains("SECRET"));

        let long = format!("{}@example.com", "x".repeat(80));
        assert!(parse(&long).invalid[0].preview.chars().count() <= 41);
    }

    #[test]
    fn 空文本() {
        assert_eq!(parse(""), Parsed::default());
        assert_eq!(parse("\n\n  \n"), Parsed::default());
    }

    #[test]
    fn 识别标识格式() {
        assert!(is_guid(CID));
        assert!(!is_guid("9e5f94bc-e8a4-4e73-b8be-63364c29d75"));
        assert!(!is_guid("9e5f94bc-e8a4-4e73-b8be-63364c29d75z"));
        assert!(!is_guid("9e5f94bce8a44e73b8be63364c29d753"));
    }

    // ---------- 新的分隔符、备注和表头 ----------

    fn reason(parsed: &Parsed, line_no: usize) -> &str {
        parsed.invalid.iter().find(|l| l.line_no == line_no).map_or("", |l| l.reason.as_str())
    }

    #[test]
    fn 竖线制表符逗号中文逗号和多个空格都能拆开() {
        let text = "a@example.com|pw-a\n\
                    b@example.com\tpw-b\n\
                    c@example.com,pw-c\n\
                    d@example.com，pw-d\n\
                    e@example.com   pw e\n\
                    f@example.com\u{3000}pw-f\n\
                    g@example.com：x\n\
                    h@example.com ｜ pw-h\n\
                    i@example.com:pw-i\n\
                    j@example.com pw-j";
        let parsed = parse(text);
        let got: Vec<_> = parsed.password.iter().map(|e| (e.email.as_str(), e.password.as_str(), e.delimiter)).collect();
        assert_eq!(
            got,
            vec![
                ("a@example.com", "pw-a", Delimiter::Pipe),
                ("b@example.com", "pw-b", Delimiter::Tab),
                ("c@example.com", "pw-c", Delimiter::Comma),
                ("d@example.com", "pw-d", Delimiter::FullWidthComma),
                ("e@example.com", "pw e", Delimiter::Spaces),
                ("f@example.com", "pw-f", Delimiter::Spaces),
                ("h@example.com", "pw-h", Delimiter::Pipe),
                ("i@example.com", "pw-i", Delimiter::Colon),
                ("j@example.com", "pw-j", Delimiter::Space),
            ]
        );
        // 全角冒号不是分隔符
        assert!(reason(&parsed, 7).contains("实际是 1 段"));
    }

    #[test]
    fn 有四个连字符时只按它拆() {
        let parsed = parse("a@example.com----p|w,x\tq");
        assert_eq!(parsed.password[0].password, "p|w,x\tq");
        assert_eq!(parsed.password[0].delimiter, Delimiter::Dashes);
    }

    #[test]
    fn 邮箱后面紧跟的符号决定分隔() {
        let parsed = parse("a@example.com,pa|ss:w\nb@example.com|pa,ss\nc@example.com:pa,ss\nd@example.com , pa ss");
        let got: Vec<_> = parsed.password.iter().map(|e| (e.password.as_str(), e.delimiter)).collect();
        assert_eq!(
            got,
            vec![
                ("pa|ss:w", Delimiter::Comma),
                ("pa,ss", Delimiter::Pipe),
                ("pa,ss", Delimiter::Colon),
                ("pa ss", Delimiter::Comma),
            ]
        );
    }

    #[test]
    fn 冒号只认两段和四段() {
        let text = format!(
            "a@example.com:pw\n\
             b@example.com:pw:{CID}:TOKEN-B\n\
             c@example.com:pw:TOKEN-C:{CID}\n\
             d@example.com:pw:note\n\
             e@example.com:https://example.net/x\n\
             f@example.com:pw:{CID}:TOKEN:note"
        );
        let parsed = parse(&text);
        assert_eq!(parsed.password.len(), 1);
        let ms: Vec<_> = parsed.microsoft.iter().map(|e| (e.line_no, e.refresh_token.as_str())).collect();
        assert_eq!(ms, vec![(2, "TOKEN-B"), (3, "TOKEN-C")]);
        assert!(reason(&parsed, 4).contains("冒号"));
        assert!(reason(&parsed, 5).contains("//"));
        assert!(reason(&parsed, 6).contains("冒号"));
    }

    #[test]
    fn 单个空格只认两段() {
        let parsed = parse("a@example.com pw\nb@example.com pw note");
        assert_eq!(parsed.password.len(), 1);
        assert!(reason(&parsed, 2).contains("单个空格"));
    }

    #[test]
    fn 两段式和四段式都可以带备注() {
        let text = format!(
            "a@example.com----pw----工作号\n\
             b@example.com----pw----{CID}----TOKEN----备用\n\
             c@example.com\tpw\t{CID}\tTOKEN\t客服\n\
             d@example.com\tpw\t\n\
             e@example.com\tpw\t\t\t"
        );
        let parsed = parse(&text);
        assert!(parsed.invalid.is_empty(), "{:?}", parsed.invalid);
        let notes: Vec<_> = parsed.password.iter().map(|e| (e.line_no, e.note.as_deref())).collect();
        assert_eq!(notes, vec![(1, Some("工作号")), (4, None), (5, None)]);
        let notes: Vec<_> = parsed.microsoft.iter().map(|e| (e.line_no, e.refresh_token.as_str(), e.note.as_deref())).collect();
        assert_eq!(notes, vec![(2, "TOKEN", Some("备用")), (3, "TOKEN", Some("客服"))]);
    }

    #[test]
    fn 像令牌的段不当备注() {
        let token = "M.C123_BAY.0.U.-SECRETtoken0123456789abcdef*value!";
        let text = format!(
            "a@example.com----pw----{token}\n\
             b@example.com----pw----{CID}\n\
             c@example.com----pw----{CID}----TOKEN----{token}"
        );
        let parsed = parse(&text);
        assert!(parsed.password.is_empty() && parsed.microsoft.is_empty());
        assert!(reason(&parsed, 1).contains("像是令牌"));
        assert!(reason(&parsed, 2).contains("缺少 refresh_token"));
        assert!(reason(&parsed, 3).contains("像是令牌"));
        assert!(parsed.invalid.iter().all(|l| !l.reason.contains("SECRET") && !l.preview.contains("SECRET")));
        // 写反顺序又带了备注：分不清令牌和备注
        let parsed = parse(&format!("d@example.com----pw----{token}----{CID}----备注"));
        assert!(reason(&parsed, 1).contains("分不清"));
    }

    #[test]
    fn 同一种分隔符里段数不一致时三段的行报歧义() {
        let parsed = parse("a@example.com,pw\nb@example.com,pa,ss\nc@example.com|pw|备注\nd@example.com----pw----备注\ne@example.com----pw");
        assert_eq!(parsed.password.len(), 4);
        assert!(reason(&parsed, 2).contains("同样用英文逗号分隔的其他行只有两段"));
        // 竖线只有三段的行，没有两段的，备注照收；---- 不参与这条规则
        assert_eq!(parsed.password[1].note.as_deref(), Some("备注"));
        assert_eq!(parsed.password[2].note.as_deref(), Some("备注"));
    }

    #[test]
    fn 带表头的表格按表头对列并跳过表头() {
        let text = "\n备注\t邮箱\t密码\t来源\n\
                    工作号\ta@example.com\tpw-a\t网店\n\
                    \tb@example.com\tpw-b\n\
                    \n\
                    客服\tc@example.com\t\"p\tw\"\t\n";
        let parsed = parse(text);
        assert_eq!(
            parsed.header,
            Some(HeaderInfo {
                line_no: 2,
                delimiter: Delimiter::Tab,
                columns: vec![Column::Note, Column::Email, Column::Password, Column::Ignored],
            })
        );
        assert_eq!(parsed.total, 3);
        let got: Vec<_> = parsed.password.iter().map(|e| (e.line_no, e.email.as_str(), e.password.as_str(), e.note.as_deref())).collect();
        assert_eq!(
            got,
            vec![
                (3, "a@example.com", "pw-a", Some("工作号")),
                (4, "b@example.com", "pw-b", None),
                (6, "c@example.com", "p\tw", Some("客服")),
            ]
        );

        let ms = parse(&format!("Email,Refresh Token,Client ID\nx@example.com,TOKEN-X,{CID}\nemail, refresh_token ,client id"));
        assert_eq!(ms.microsoft[0].refresh_token, "TOKEN-X");
        assert_eq!(ms.microsoft[0].client_id, CID);
        assert_eq!(reason(&ms, 3), "重复的表头行");

        // 只有表头
        let only = parse("邮箱,密码");
        assert_eq!((only.total, only.header.is_some()), (0, true));
    }

    #[test]
    fn 表头缺列或列重复时报错() {
        let parsed = parse("邮箱,备注,说明\na@example.com,pw");
        assert!(parsed.header.is_none());
        assert!(reason(&parsed, 1).contains("两列都是备注"));
        // 其余行不改按段数去猜，一律报错，等用户改好表头
        assert_eq!(parsed.total, 2);
        assert!(parsed.password.is_empty());
        assert_eq!(reason(&parsed, 2), "第 1 行的表头有误，请先改好表头再导入");
        assert_eq!(parsed.invalid[1].preview, "a@example.com…");

        // 授权码和密码都归到密码列：数据行的授权码不能落成明文备注
        for text in ["邮箱\t密码\t授权码\na@example.com\tLoginPass1\tabcdefghijklmnop", "邮箱,授权码,密码\na@example.com,abcdefghijklmnop,LoginPass1"] {
            let parsed = parse(text);
            assert!(reason(&parsed, 1).contains("两列都是密码"));
            assert!(parsed.password.is_empty() && parsed.microsoft.is_empty());
            assert!(reason(&parsed, 2).contains("表头有误"));
        }
        // 声明为备注的列也不能被当成密码导入
        let parsed = parse("邮箱,备注\na@example.com,工作号");
        assert!(parsed.password.is_empty());
        assert!(reason(&parsed, 2).contains("表头有误"));

        let parsed = parse("email,note\na@example.com,pw");
        assert!(reason(&parsed, 1).contains("缺少密码列"));
        let parsed = parse("email,client_id\na@example.com,pw");
        assert!(reason(&parsed, 1).contains("refresh_token"));
        // 认识的列不到两个，或者有邮箱地址，就不是表头
        let parsed = parse("密码,随便\na@example.com,pw");
        assert!(parsed.header.is_none());
        assert!(reason(&parsed, 1).contains("不是邮箱"));
        assert!(parse("a@example.com,password").header.is_none());
    }

    #[test]
    fn 比表头多出的列报错() {
        let parsed = parse("邮箱,密码\na@example.com,pa,ss\nb@example.com,pw,,\nc@example.com----pw");
        assert!(reason(&parsed, 2).contains("比表头多出 1 列"));
        assert!(reason(&parsed, 2).contains("英文逗号"));
        assert_eq!(parsed.password[0].email, "b@example.com");
        assert!(reason(&parsed, 4).contains("----"));
    }

    #[test]
    fn 引号里的逗号和制表符() {
        let parsed = parse("\"a@example.com\",\"pa,ss\"\"word\"\nb@example.com\t\"p\tw\"\nc@example.com,\"pw");
        assert_eq!(parsed.password[0].password, "pa,ss\"word");
        assert_eq!(parsed.password[1].password, "p\tw");
        assert!(reason(&parsed, 3).contains("引号没有闭合"));
        // 竖线不认引号：引号原样留在密码里
        assert_eq!(parse("d@example.com|\"p|w\"").password[0].password, "\"p");
    }

    #[test]
    fn 报错片段只展示像邮箱的那一段() {
        let parsed = parse(&format!(
            "SECRET-PASSWORD----a@example.com----{CID}----SECRET-TOKEN\nSECRET-ONLY-PASSWORD\nb@example.com----SECRET----x----y"
        ));
        let previews: Vec<_> = parsed.invalid.iter().map(|l| l.preview.as_str()).collect();
        assert_eq!(previews, vec!["", "", "b@example.com…"]);
        assert!(!format!("{:?}", parsed.invalid).contains("SECRET"));

        // 表格里密码列在前、邮箱列写错时也不展示
        let table = parse("密码,邮箱\nSECRET-PASSWORD,not-an-email\nSECRET-PASSWORD,c@example.com,SECRET-EXTRA");
        let previews: Vec<_> = table.invalid.iter().map(|l| l.preview.as_str()).collect();
        assert_eq!(previews, vec!["", "c@example.com…"]);
        assert!(!format!("{:?}", table.invalid).contains("SECRET"));
    }

    #[test]
    fn 老式换行全角空格和行尾空单元格() {
        let parsed = parse("a@example.com,pw\rb@example.com\u{3000}\u{3000}pw b\u{3000}\rc@example.com\tpw\t");
        let got: Vec<_> = parsed.password.iter().map(|e| (e.line_no, e.password.as_str())).collect();
        assert_eq!(got, vec![(1, "pw"), (2, "pw b"), (3, "pw")]);
    }

    #[test]
    fn 行数上限() {
        let many = "a@example.com----pw\n".repeat(MAX_LINES);
        assert!(!too_many_lines(&many));
        assert!(too_many_lines(&format!("{many}\n\nb@example.com----pw")));
    }

    #[test]
    fn 表头关键词表能读出来() {
        assert_eq!(header_column(&header_key("Refresh_Token")), Column::RefreshToken);
        assert_eq!(header_column(&header_key("密码/授权码")), Column::Password);
        assert_eq!(header_column(&header_key("客户端 ID")), Column::ClientId);
        assert_eq!(header_column(&header_key("邮箱（主）")), Column::Ignored);
    }

    #[test]
    fn 与界面模拟共用的样例() {
        #[derive(serde::Deserialize)]
        struct Case {
            name: String,
            text: String,
            #[serde(default)]
            header: Option<serde_json::Value>,
            total: Option<usize>,
            rows: Vec<serde_json::Value>,
        }
        let cases: Vec<Case> = serde_json::from_str(include_str!("../../../tests/fixtures/import-cases.json")).unwrap();
        assert!(cases.len() >= 20);
        for case in cases {
            let parsed = parse(&case.text);
            let name = &case.name;
            let header = parsed.header.as_ref().map(|h| {
                serde_json::json!({
                    "line": h.line_no,
                    "delimiter": h.delimiter.as_str(),
                    "columns": h.columns.iter().map(|c| c.as_str()).collect::<Vec<_>>(),
                })
            });
            assert_eq!(header, case.header, "{name}：表头");
            if let Some(total) = case.total {
                assert_eq!(parsed.total, total, "{name}：总行数");
            }
            let mut actual: Vec<(usize, serde_json::Value)> = Vec::new();
            for e in &parsed.microsoft {
                actual.push((e.line_no, serde_json::json!({
                    "line": e.line_no, "kind": "microsoft", "email": e.email, "password": e.password,
                    "clientId": e.client_id, "refreshToken": e.refresh_token, "note": e.note, "delimiter": e.delimiter.as_str(),
                })));
            }
            for e in &parsed.password {
                actual.push((e.line_no, serde_json::json!({
                    "line": e.line_no, "kind": "password", "email": e.email, "password": e.password,
                    "note": e.note, "delimiter": e.delimiter.as_str(),
                })));
            }
            for e in &parsed.duplicate_lines {
                actual.push((e.line_no, serde_json::json!({ "line": e.line_no, "duplicateOf": e.first_line })));
            }
            for e in &parsed.invalid {
                actual.push((e.line_no, serde_json::json!({ "line": e.line_no, "invalid": e.reason, "preview": e.preview })));
            }
            actual.sort_by_key(|(line, _)| *line);
            assert_eq!(actual.len(), case.rows.len(), "{name}：行数");
            for ((_, got), want) in actual.iter().zip(&case.rows) {
                match want.get("invalid").and_then(|v| v.as_str()) {
                    // 格式错误只比较原因里的关键字，以及可选的报错片段
                    Some(part) => {
                        assert_eq!(got["line"], want["line"], "{name}");
                        let reason = got["invalid"].as_str().unwrap_or_default();
                        assert!(reason.contains(part), "{name}：第 {} 行的原因“{reason}”里没有“{part}”", want["line"]);
                        if let Some(preview) = want.get("preview") {
                            assert_eq!(&got["preview"], preview, "{name}：报错片段");
                        }
                    }
                    None => {
                        let mut want = want.clone();
                        if want.get("kind").is_some() && want.get("note").is_none() {
                            want["note"] = serde_json::Value::Null;
                        }
                        assert_eq!(got, &want, "{name}");
                    }
                }
            }
        }
    }
}
