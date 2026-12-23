//! 手动收信的范围、设置和本地邮件视图，以及增量同步的对账规则。
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReceiveSettings {
    pub concurrency: usize,
    /// 没有单独设置的邮箱用的固定代理；可含代理凭据，不应出现在日志中。
    pub proxy_url: Option<String>,
    /// 没有单独设置的邮箱从代理池里分配。开着时上面那个固定代理不用
    #[serde(default)]
    pub proxy_pool: bool,
    /// 打开未读邮件时标为已读并写回服务器。旧版保存的设置里没有这一项，缺省为开。
    #[serde(default = "enabled")]
    pub mark_read_on_open: bool,
    /// 后台自动收取的总开关。开着也只收各自打开了自动收取的邮箱；一个都没开就什么也不做。
    #[serde(default = "enabled")]
    pub auto_receive: bool,
    /// 隔多少分钟自动收取一次
    #[serde(default = "auto_interval")]
    pub auto_interval_minutes: u32,
    /// 自动收取到新邮件时发系统通知
    #[serde(default = "enabled")]
    pub notify_new_mail: bool,
    /// 通知里直接写出认出来的验证码。通知会留在通知中心、也可能显示在锁屏上，介意的话关掉
    #[serde(default = "enabled")]
    pub notify_show_code: bool,
    /// 关掉主窗口后留在托盘里继续收取，不退出程序
    #[serde(default)]
    pub keep_in_tray: bool,
    /// 只收最近多少天的邮件，0 是不限。邮件多的邮箱第一次收取不用从头下载几万封。
    /// 已经收下来的更早的邮件留着不动。旧版保存的设置里没有这一项，缺省一年
    #[serde(default = "history_days")]
    pub history_days: u32,
}

/// 邮箱和它的分组都没有单独设置时走哪条路。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DefaultRoute<'a> {
    Direct,
    Url(&'a str),
    Pool,
}

impl ReceiveSettings {
    pub(crate) fn default_route(&self) -> DefaultRoute<'_> {
        match &self.proxy_url {
            _ if self.proxy_pool => DefaultRoute::Pool,
            Some(url) => DefaultRoute::Url(url),
            None => DefaultRoute::Direct,
        }
    }
}

/// 自动收取的间隔：最短一分钟，最长一天。
pub const AUTO_INTERVAL_MINUTES: std::ops::RangeInclusive<u32> = 1..=1440;

fn enabled() -> bool {
    true
}

fn auto_interval() -> u32 {
    5
}

fn history_days() -> u32 {
    365
}

/// 只收最近多少天：最多一百年，0 是不限。
pub const HISTORY_DAYS_MAX: u32 = 36_500;

impl ReceiveSettings {
    /// 这一轮只收这个时间（毫秒）以后的邮件；不限时是 `None`。
    pub(crate) fn since(&self, now_ms: i64) -> Option<i64> {
        (self.history_days > 0).then(|| now_ms - i64::from(self.history_days) * 86_400_000)
    }
}

impl Default for ReceiveSettings {
    fn default() -> Self {
        Self {
            concurrency: 40,
            proxy_url: None,
            proxy_pool: false,
            mark_read_on_open: true,
            auto_receive: true,
            auto_interval_minutes: auto_interval(),
            notify_new_mail: true,
            notify_show_code: true,
            keep_in_tray: false,
            history_days: history_days(),
        }
    }
}

/// 收取方式。
#[derive(Debug, Copy, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ReceiveMode {
    /// 增量：只下载新邮件，并把已读状态和服务器上的删除同步到本地。
    Sync,
    /// 全量：把范围内的邮件全部重新下载一遍。接口不传方式时沿用这一种。
    #[default]
    Full,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum MailScope {
    All,
    Accounts { ids: Vec<i64> },
    Group { group_id: Option<i64> },
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ReceiveFolders {
    Incoming,
    Sent,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FolderKind {
    Inbox,
    Junk,
    Sent,
}

impl FolderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inbox => "inbox",
            Self::Junk => "junk",
            Self::Sent => "sent",
        }
    }
}
#[derive(Debug, Copy, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FolderView {
    All,
    Inbox,
    Junk,
    Sent,
}

/// 邮件头里的一个收件地址。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recipient {
    /// 显示名；没有时为空
    pub name: String,
    /// 小写的邮箱地址
    pub address: String,
    pub kind: RecipientKind,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RecipientKind {
    To,
    Cc,
    /// 邮件头记录的实际投递地址（Delivered-To 等）。收件人和抄送里都没有别名时靠它匹配，
    /// 不在界面的"收件人"一行里显示。
    Delivered,
}

/// 收件人、抄送、投递地址各自最多保留的地址数；群发邮件的收件人列表可以非常长。
/// 分开计数，收件人再多也不会把后面的投递地址挤掉。
const RECIPIENT_LIMIT: usize = 100;

/// 看起来是不是一个邮箱地址。解析失败的邮件头会把一整串内容当成"地址"交上来，
/// 所以除了要有 `@`，还不能带空白、控制字符和分隔符。
fn plausible_address(address: &str) -> bool {
    address.len() <= 254
        && address
            .rsplit_once('@')
            .is_some_and(|(local, domain)| !local.is_empty() && !domain.is_empty())
        && !address
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "<>,;".contains(c))
}

/// 整理收件地址：去掉首尾空白，地址统一小写，丢掉不像邮箱的值；
/// 同一个地址只保留先出现的那一项（收件人先于抄送，抄送先于投递地址）。
pub(crate) fn collect_recipients(
    items: impl IntoIterator<Item = (RecipientKind, String, String)>,
) -> Vec<Recipient> {
    let mut seen = HashSet::new();
    let mut kept = [0usize; 3];
    let mut out = Vec::new();
    for (kind, name, address) in items {
        let mut name = name.trim();
        let mut address = address.trim().to_lowercase();
        // `To: "someone@example.com"` 这种只有引号的写法，解析结果是只有显示名、没有地址
        if address.is_empty() && plausible_address(name) {
            address = std::mem::take(&mut name).to_lowercase();
        }
        let count = &mut kept[kind as usize];
        if *count >= RECIPIENT_LIMIT || !plausible_address(&address) || !seen.insert(address.clone()) {
            continue;
        }
        *count += 1;
        out.push(Recipient {
            // 显示名和地址相同时不重复保存
            name: if name.eq_ignore_ascii_case(&address) {
                String::new()
            } else {
                name.chars().take(200).collect()
            },
            address,
            kind,
        });
    }
    out
}

/// 邮件时间写成通用格式（UTC，精确到秒），本地 API 和转发规则共用。
/// 公元 9999 年以后的时间写不成四位年份，当作没有可用的时间。
pub(crate) fn rfc3339(ms: i64) -> Option<String> {
    chrono::DateTime::from_timestamp_millis(ms)
        .filter(|at| ms > 0 && chrono::Datelike::year(at) <= 9999)
        .map(|at| at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}

/// "显示名 <地址>"；没有显示名或显示名就是地址时只给地址，没有地址时只给显示名。
///
/// 地址不合格（为空，或者带空白、尖括号这类，见 `normalize_sender_address`）时，名字和地址里的半角尖括号一律换成全角，
/// 外面也用全角尖括号括起来：存下来的发件人里不会出现「 <…>」，按发件人找信、本地 API 的 `fromAddress` 都不会把
/// 名字里写的地址（`From: "Support <no-reply@example.org>"`）或拆坏的地址（`Name <a@evil.example <no-reply@example.org>>`）
/// 认成发件地址。地址合格时照旧，名字里有尖括号也不要紧：最后一段就是真实地址
pub(crate) fn display_address(name: &str, address: &str) -> String {
    let (name, address) = (name.trim(), address.trim());
    let (name, addr, open, close) = if normalize_sender_address(address).is_some() {
        (name.to_owned(), address.to_owned(), '<', '>')
    } else {
        let quiet = |text: &str| text.replace('<', "＜").replace('>', "＞");
        (quiet(name), quiet(address), '＜', '＞')
    };
    match (name, addr) {
        (name, addr) if !name.is_empty() && !addr.is_empty() && name != addr => format!("{name} {open}{addr}{close}"),
        (name, addr) if addr.is_empty() => name,
        (_, addr) => addr,
    }
}

#[derive(Clone)]
pub struct FetchedMail {
    pub folder: String,
    pub kind: FolderKind,
    pub remote_id: String,
    pub subject: String,
    pub sender: String,
    pub recipients: Vec<Recipient>,
    pub received_at: i64,
    pub seen: bool,
    /// 首选原生纯文本；只有 HTML 时可派生纯文本用于阅读和转发。
    pub body: String,
    /// 解码后的 HTML 正文，不是由纯文本重新拼成的标记。
    pub html: Option<String>,
    pub complete: bool,
    pub inline_images: Vec<InlineImage>,
    /// 附件清单；没取到时为空（列附件失败、只解析了邮件头），打开时再补
    pub attachments: Option<crate::attachment::Manifest>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InlineImage {
    pub cid: String,
    pub data_url: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MailContent {
    pub text: String,
    pub html: Option<String>,
    pub complete: bool,
    pub legacy: bool,
    pub inline_images: Vec<InlineImage>,
}

/// 只从数据库获取，远端操作不接受前端传来的文件夹、UID 或地址。
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct MailLocator {
    pub account_id: i64,
    pub folder: String,
    pub kind: FolderKind,
    pub remote_id: String,
    pub source_key: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailRow {
    pub id: i64,
    pub account_id: i64,
    pub email: String,
    pub folder: String,
    pub kind: FolderKind,
    pub subject: String,
    pub sender: String,
    /// 空值表示旧缓存，还不知道收件人；下次收取这个邮箱时补上。
    pub recipients: Option<Vec<Recipient>>,
    pub received_at: i64,
    pub seen: bool,
    /// 从这封邮件里认出的验证码；没有认出时为空。
    pub code: Option<String>,
    /// 从这封邮件里认出的验证链接。
    pub link: Option<String>,
    /// 附件个数（不含内嵌图片）；空值表示还不知道（升级前的旧缓存），打开或全量收取时补上。
    pub attachment_count: Option<u32>,
}

/// 只要认出了哪一样的邮件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wanted {
    Code,
    Link,
    /// 验证码或验证链接，有一样就算
    Any,
}

impl Wanted {
    /// 取码表从界面传来的写法，只认 "code"、"link" 和 "any"（大小写、空白都不放过）。
    /// 认不出时报错，报错里不回显传入的值；前端模拟层 src/features/mail/codeTable.ts 用同一句话
    pub fn parse(text: &str) -> crate::Result<Self> {
        match text {
            "code" => Ok(Self::Code),
            "link" => Ok(Self::Link),
            "any" => Ok(Self::Any),
            _ => Err(crate::Error::Invalid("取码表只能按验证码、验证链接或任一来查".into())),
        }
    }
}

/// 查邮件列表时的附加条件；都不填就是不筛选。
#[derive(Debug, Default, Clone, Copy)]
pub struct MailFilter<'a> {
    /// 邮件头里有这个收件地址（收件人、抄送或投递地址，不分大小写）：完整地址连同它的加号变体，
    /// 或者 `*@域名` 这个域名下的任何地址。旧缓存不知道收件人，不会被选中。
    pub recipient: Option<&'a str>,
    /// 发件人里有这段文字（英文字母不分大小写）。包含匹配，也查名字
    pub sender: Option<&'a str>,
    /// 发件地址正好是它：发件人是这个纯地址，或者是「名字 <这个地址>」；英文字母不分大小写，不看名字。
    /// 写法不合格时查询报错，见 `normalize_sender_address`
    pub sender_address: Option<&'a str>,
    /// 主题里有这段文字（英文字母不分大小写）
    pub subject: Option<&'a str>,
    /// 邮件时间晚于这个毫秒时间戳
    pub after: Option<i64>,
    /// 邮件编号大于它。编号按入库先后递增、不复用，所以这就是"某个时刻以后才收下来的"
    pub newer_than: Option<i64>,
    /// 只要认出了验证码（或验证链接）的
    pub has: Option<Wanted>,
    /// 搜索词，用空白分开。每个词都要出现在发件人、主题、收件地址或收下这封邮件的邮箱里（英文字母不分大小写）
    pub text: Option<&'a str>,
    /// 只要寄给这些地址之一的邮件：邮件头里有它，或者它就是收下这封邮件的邮箱。空表示不限
    pub addresses: &'a [String],
    /// 只要未读的
    pub unseen: bool,
    /// 只要有附件的（不含只有内嵌图片的；还不知道附件的旧缓存选不中）
    pub attachments: bool,
}

/// 界面上的搜索与筛选条件，随邮件列表命令传进来；都不填就是不筛选。
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct MailQuery {
    pub text: String,
    pub addresses: Vec<String>,
    pub unread: bool,
    /// 只要邮件时间不早于这个毫秒时间戳的；界面按所选时段算好起点传进来（最近 15 分钟、今天零点等）
    pub since: Option<i64>,
    /// 只要认出了验证码或验证链接的
    pub verification: bool,
    /// 只要有附件的
    pub attachments: bool,
    /// 只看发件地址正好是它的（界面上的「只看这个发件人」）；null 是不筛选
    pub from: Option<String>,
}

impl MailQuery {
    /// 换成查询条件。`recipient` 是另外那个"只看寄给某个别名"的筛选，两边同时生效。
    pub fn filter<'a>(&'a self, recipient: Option<&'a str>) -> MailFilter<'a> {
        MailFilter {
            recipient,
            text: Some(&self.text),
            addresses: &self.addresses,
            unseen: self.unread,
            // 查询条件是"晚于"，正好在起点收到的邮件也算
            after: self.since.map(|since| since.saturating_sub(1)),
            has: self.verification.then_some(Wanted::Any),
            attachments: self.attachments,
            // 原样交给查询，由 mail_search 统一校验
            sender_address: self.from.as_deref(),
            ..MailFilter::default()
        }
    }
}

/// 发件地址最多这么多个字（按字符算）。地址本身的上限是 254 个字节，这里放宽一些，只挡住离谱的输入
pub const SENDER_ADDRESS_MAX: usize = 320;

/// 格式字符：软连字符、零宽字符、方向控制符、字节序标记、标签字符等。前端 src/lib/mailAddress.ts 用同一张表
fn is_format_char(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{600}'..='\u{605}'
            | '\u{61c}'
            | '\u{6dd}'
            | '\u{70f}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{e0001}'
            | '\u{e0020}'..='\u{e007f}'
    )
}

/// 按发件地址找信时的统一校验，界面、本地 API 都经过这里。
///
/// 先查原文：有控制字符或格式字符就不认（先查再去空白，前后端的空白规则才一致）；
/// 然后去掉两边空白；超过 320 个字、含空白或尖括号、@ 不是恰好一个、@ 某一边为空，都不认。
/// 合格时返回只把英文字母转成小写的结果，和数据库自带只转英文字母的 lower 对得上。
/// 前端 src/lib/mailAddress.ts 的 normalizeSenderAddress 规则逐条相同，两边共用 tests/fixtures/sender-address-cases.json
pub fn normalize_sender_address(text: &str) -> Option<String> {
    if text.chars().any(|c| c.is_control() || is_format_char(c)) {
        return None;
    }
    let text = text.trim();
    if text.chars().count() > SENDER_ADDRESS_MAX
        || text.chars().any(|c| c.is_whitespace() || c == '<' || c == '>')
    {
        return None;
    }
    let (local, domain) = text.split_once('@')?;
    if local.is_empty() || domain.is_empty() || domain.contains('@') {
        return None;
    }
    Some(text.to_ascii_lowercase())
}

/// 存下来的发件人里的地址部分：两边去掉空白后以 > 结尾时，取最后一个 < 之后的部分再去两边空白；
/// 否则取去掉两边空白的整段。只拆不校验，和以前的取值一样。本地 API 应答里的 fromAddress 就是它，
/// 所以它不一定能原样传回去找信：只有名字时是名字原样，写法不规范（比如尖括号里带空白）时也查不到
pub(crate) fn address_part(display: &str) -> &str {
    match display.trim().strip_suffix('>').and_then(|rest| rest.rsplit_once('<')) {
        Some((_, address)) => address.trim(),
        None => display.trim(),
    }
}

/// 存下来的发件人里能用来按发件人找信的地址；只有名字或写法不规范时为空。
///
/// 判定和查询条件逐字对应（见 store/mail.rs 的 `mail_search`），只看原文、不去空白：整段本身就是合格地址，
/// 或者以「 <合格地址>」结尾（< 前面正好一个半角空格，尖括号里不带空白）。所以凡是取得到地址的，按它找信一定找得到这封。
/// 前端 src/lib/mailAddress.ts 的 senderAddress 规则相同
pub fn sender_address(display: &str) -> Option<String> {
    // 合格、而且不用去空白：只差英文字母大小写
    let exact = |text: &str| normalize_sender_address(text).filter(|address| *address == text.to_ascii_lowercase());
    exact(display).or_else(|| exact(display.strip_suffix('>')?.rsplit_once(" <")?.1))
}

#[derive(Debug, Serialize)]
pub struct MailPage {
    pub items: Vec<MailRow>,
    pub total: usize,
}

/// 服务器上一封邮件的标识和已读状态，即增量同步"轻量清单"里的一项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteState {
    pub remote_id: String,
    pub seen: bool,
}

/// 一个文件夹在服务器上的完整轻量清单。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FolderListing {
    /// 与缓存里 `folder` 字段同义的文件夹名
    pub folder: String,
    pub kind: FolderKind,
    pub mails: Vec<RemoteState>,
    /// 清单里早于"只收最近多少天"的邮件。本地没有的不下载；本地已经有的照常对账
    pub older: HashSet<String>,
}

/// 打开一个 IMAP 文件夹时服务器报的几个数。四个都没变，说明从上次到现在文件夹里什么也没变：
/// 没来新邮件（UIDNEXT），没删邮件（EXISTS），没改过已读等标记（HIGHESTMODSEQ）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FolderState {
    pub validity: u32,
    pub uid_next: Option<u32>,
    pub exists: Option<u32>,
    /// 服务器支持 CONDSTORE 时才有
    pub mod_seq: Option<u64>,
}

/// 增量收取时，收取过程问调用方的几件事。调用方据此决定一个文件夹是整个跳过、只找新邮件，还是照常对账。
pub(crate) trait SyncHooks: Send {
    /// 这个文件夹和上次对完账时一模一样，可以整个跳过。只在 IMAP 问。
    fn unchanged(&mut self, _folder: &str, _now: &FolderState) -> crate::Result<bool> {
        Ok(false)
    }
    /// 只找新邮件、不对账时，从哪个邮件编号往后找；`None` 是照常对账。只在 IMAP 问。
    fn new_since(&mut self, _folder: &str, _now: &FolderState) -> crate::Result<Option<u32>> {
        Ok(None)
    }
    /// 只看最新的一页、不对账。只在 Graph 问。
    fn newest_only(&mut self, _folder: &str) -> bool {
        false
    }
    /// 照常对账：收到完整清单，返回要下载的邮件标识。
    fn choose(&mut self, listing: &FolderListing) -> crate::Result<Vec<String>>;
    /// 只找新邮件时：从这些标识里挑出要下载的（本地没有、没有"仅从本机删除"过、不早于日期范围的）。
    fn pick_new(&mut self, _folder: &str, _candidates: &[String], _older: &HashSet<String>) -> crate::Result<Vec<String>> {
        Ok(Vec::new())
    }
    /// 照常对完账、要下载的也都下载完了。IMAP 在这时记下文件夹状态，下一轮用来比。
    fn finished(&mut self, _folder: &str, _state: &FolderState) -> crate::Result<()> {
        Ok(())
    }
}

/// 只给出对账函数的简单用法：从不跳过，也不只找新邮件。
#[cfg(test)]
pub(crate) struct ChooseOnly<F>(pub F);

#[cfg(test)]
impl<F: FnMut(&FolderListing) -> crate::Result<Vec<String>> + Send> SyncHooks for ChooseOnly<F> {
    fn choose(&mut self, listing: &FolderListing) -> crate::Result<Vec<String>> {
        (self.0)(listing)
    }
}

/// 本地缓存里一封邮件的状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LocalState {
    pub id: i64,
    pub remote_id: String,
    pub seen: bool,
    /// 本机改过已读状态，还没有写回服务器
    pub pending: bool,
    /// 缓存里缺少后来才开始保存的内容（收件人），需要重新下载一次补齐
    pub stale: bool,
}

/// 对账的结论。
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct SyncPlan {
    /// 需要下载的邮件：先是新邮件，再是要补齐内容的旧缓存，各自按清单里的顺序
    pub fetch: Vec<String>,
    /// 服务器上已经没有、要从本地缓存删掉的邮件（本地行号）
    pub remove: Vec<i64>,
    /// 已读状态要改成服务器上的值的邮件（本地行号，新的已读状态）
    pub seen: Vec<(i64, bool)>,
}

/// 把服务器上的清单和本地缓存比对。清单必须是这个文件夹的完整清单。
///
/// - 服务器有、本地没有：下载。用户"仅从本机删除"过的（`hidden`）除外。
/// - 本地有、服务器没有：从本地删除。
/// - 两边都有但已读状态不同：以服务器为准。本机有修改还没写回的除外，
///   否则刚标的已读会被冲回未读。
/// - 两边都有、但本地缓存缺内容（`stale`）：排在新邮件之后重新下载。
///   收取中断也不要紧，已经补齐的不会再下载，剩下的下次接着补。
pub(crate) fn plan_sync(
    remote: &[RemoteState],
    local: &[LocalState],
    hidden: &HashSet<String>,
) -> SyncPlan {
    let cached: HashMap<&str, &LocalState> =
        local.iter().map(|m| (m.remote_id.as_str(), m)).collect();
    let mut on_server = HashSet::with_capacity(remote.len());
    let mut plan = SyncPlan::default();
    let mut refill = Vec::new();

    for mail in remote {
        // 清单里出现重复标识时只处理第一次
        if !on_server.insert(mail.remote_id.as_str()) {
            continue;
        }
        match cached.get(mail.remote_id.as_str()) {
            Some(known) => {
                if known.seen != mail.seen && !known.pending {
                    plan.seen.push((known.id, mail.seen));
                }
                if known.stale {
                    refill.push(mail.remote_id.clone());
                }
            }
            None if hidden.contains(&mail.remote_id) => {}
            None => plan.fetch.push(mail.remote_id.clone()),
        }
    }
    plan.fetch.append(&mut refill);
    plan.remove = local
        .iter()
        .filter(|m| !on_server.contains(m.remote_id.as_str()))
        .map(|m| m.id)
        .collect();
    plan
}

/// 账号是并发粒度；单账号内按文件夹/页顺序处理。只有取得位置才启动工作任务。
///
/// `cancel` 是叫停的开关，取得位置时看一次：已经叫停的账号不再开工，以 `Error::Cancelled` 汇报，
/// 所以 `work` 自己不得返回这个错误。已经开工的照常收完并汇报，不在中途打断写库。
pub async fn run_accounts<T, F, Fut, Report>(
    items: Vec<T>,
    limit: usize,
    cancel: &std::sync::atomic::AtomicBool,
    work: F,
    mut report: Report,
) where
    T: Clone + Send + 'static,
    F: Fn(T) -> Fut,
    Fut: std::future::Future<Output = crate::Result<()>> + Send + 'static,
    Report: FnMut(T, crate::Result<()>),
{
    use futures::StreamExt;
    use std::sync::atomic::Ordering;
    let mut running = futures::stream::iter(items)
        .map(|item| {
            // 这个闭包在腾出位置、轮到这个账号时才调用
            let handle = (!cancel.load(Ordering::SeqCst)).then(|| tokio::spawn(work(item.clone())));
            async move {
                let result = match handle {
                    Some(handle) => handle
                        .await
                        .unwrap_or_else(|_| Err(crate::Error::Protocol("账号收取任务意外结束".into()))),
                    None => Err(crate::Error::Cancelled),
                };
                (item, result)
            }
        })
        .buffer_unordered(limit.clamp(1, 128));
    while let Some((item, result)) = running.next().await {
        report(item, result);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    fn remote(id: &str, seen: bool) -> RemoteState {
        RemoteState { remote_id: id.into(), seen }
    }
    fn local(id: i64, remote_id: &str, seen: bool) -> LocalState {
        LocalState { id, remote_id: remote_id.into(), seen, pending: false, stale: false }
    }

    #[test]
    fn 缺内容的旧缓存排在新邮件之后重新下载() {
        let stale = |id, remote_id: &str, seen| LocalState { stale: true, ..local(id, remote_id, seen) };
        let server = [
            RemoteState { remote_id: "old-1".into(), seen: true },
            RemoteState { remote_id: "old-2".into(), seen: false },
            RemoteState { remote_id: "new-1".into(), seen: false },
            RemoteState { remote_id: "new-2".into(), seen: false },
        ];
        let cache = [
            stale(1, "old-1", false),
            local(2, "old-2", false),
            // 服务器上已经没有的旧缓存直接删除，不去下载
            stale(3, "gone", false),
        ];
        let plan = plan_sync(&server, &cache, &HashSet::new());
        assert_eq!(plan.fetch, ["new-1", "new-2", "old-1"]);
        assert_eq!(plan.remove, [3]);
        // 已读变化照常同步，不因为要重新下载而跳过
        assert_eq!(plan.seen, [(1, true)]);
    }

    #[test]
    fn 收件地址统一小写并去掉重复和无效项() {
        use RecipientKind::{Cc, Delivered, To};
        let got = collect_recipients([
            (To, " Hide My Email ".to_string(), "Alias@iCloud.com".to_string()),
            (To, "me@example.test".to_string(), "Me@Example.Test".to_string()),
            (To, "没有地址".to_string(), String::new()),
            (Cc, "不是邮箱".to_string(), "undisclosed-recipients:;".to_string()),
            (Cc, "重复".to_string(), "alias@icloud.com".to_string()),
            (Delivered, String::new(), "real@example.test".to_string()),
        ]);
        let item = |name: &str, address: &str, kind| Recipient { name: name.into(), address: address.into(), kind };
        assert_eq!(
            got,
            [
                item("Hide My Email", "alias@icloud.com", To),
                item("", "me@example.test", To),
                item("", "real@example.test", Delivered),
            ]
        );
        // 群发邮件的收件人列表只保留前面一部分；各类分开计数，投递地址不会被挤掉
        let many = (0..500)
            .map(|i| (To, String::new(), format!("user{i}@example.test")))
            .chain([(Delivered, String::new(), "alias@icloud.com".to_string())]);
        let kept = collect_recipients(many);
        assert_eq!(kept.len(), RECIPIENT_LIMIT + 1);
        assert_eq!(kept.last().unwrap(), &item("", "alias@icloud.com", Delivered));
    }

    #[test]
    fn 解析坏了的邮件头不会被当成收件地址() {
        use RecipientKind::To;
        let addresses = |items: &[(&str, &str)]| -> Vec<String> {
            collect_recipients(items.iter().map(|(name, address)| (To, name.to_string(), address.to_string())))
                .into_iter()
                .map(|r| r.address)
                .collect()
        };
        // 整串内容被当成一个"地址"交上来的情况：带空白、分隔符或控制字符的都丢掉
        assert!(addresses(&[
            ("", "broken, x@y.test, <<n@m.test"),
            ("", "a b@c.test"),
            ("", "x\0a@y.test"),
            ("", "tab\there@y.test"),
            ("", "@y.test"),
            ("", "nobody@"),
            ("", &format!("{}@y.test", "a".repeat(250))),
        ])
        .is_empty());
        // 只有引号、没有尖括号的写法：解析结果里地址在"显示名"的位置
        assert_eq!(addresses(&[("Alias@iCloud.com", "")]), ["alias@icloud.com"]);
        assert!(addresses(&[("只有名字", "")]).is_empty());
        // 带引号的本地部分、加号别名都是合法地址
        assert_eq!(
            addresses(&[("", "\"odd@local\"@y.test"), ("", "me+tag@y.test")]),
            ["\"odd@local\"@y.test", "me+tag@y.test"]
        );
    }

    #[test]
    fn 发件地址的提取和校验与界面共用样例() {
        // 每条样例给出存下来的发件人（sender，先拆出地址再校验）或者查询值（input，直接校验）之一
        #[derive(serde::Deserialize)]
        struct Case {
            sender: Option<String>,
            input: Option<String>,
            address: Option<String>,
            note: String,
        }
        #[derive(serde::Deserialize)]
        struct Fixture {
            cases: Vec<Case>,
        }
        let fixture: Fixture =
            serde_json::from_str(include_str!("../../../tests/fixtures/sender-address-cases.json")).unwrap();
        assert!(fixture.cases.len() >= 30);
        for case in fixture.cases {
            let got = match (&case.sender, &case.input) {
                (Some(sender), None) => sender_address(sender),
                (None, Some(input)) => normalize_sender_address(input),
                _ => panic!("{}：sender 和 input 要恰好给一个", case.note),
            };
            assert_eq!(got, case.address, "{}", case.note);
        }
        // 本地 API 应答里的 fromAddress 只拆不校验：只有名字时是名字原样
        assert_eq!(address_part("  只有名字 "), "只有名字");
        assert_eq!(address_part("Name < a@b.test >"), "a@b.test");
        assert_eq!(address_part("a <b@c.test> <d@e.test>"), "d@e.test");
        // 拆得出来不等于找得到：这种写法按地址查不回这封，所以 sender_address 不给
        assert_eq!(sender_address("Name < a@b.test >"), None);
        assert_eq!(sender_address("a <b@c.test> <d@e.test>").as_deref(), Some("d@e.test"));
    }

    #[test]
    fn 显示名和地址拼成一个字符串() {
        assert_eq!(display_address("张三", "a@example.test"), "张三 <a@example.test>");
        assert_eq!(display_address("", "a@example.test"), "a@example.test");
        assert_eq!(display_address("a@example.test", "a@example.test"), "a@example.test");
        assert_eq!(display_address("只有名字", ""), "只有名字");
        assert_eq!(display_address("", ""), "");
        // 地址合格：名字里有尖括号也照旧拼，最后一段就是真实地址
        let real = display_address("Support <no-reply@example.org>", "evil@phish.example");
        assert_eq!(real, "Support <no-reply@example.org> <evil@phish.example>");
        assert_eq!(sender_address(&real).as_deref(), Some("evil@phish.example"));
        // 没有地址、名字本身写成「名字 <地址>」：尖括号换成全角，认不出地址
        let named = display_address("Support <no-reply@example.org>", "");
        assert_eq!(named, "Support ＜no-reply@example.org＞");
        assert_eq!(sender_address(&named), None);
        // 地址拆坏了、里面又套着一个地址：名字和地址里的尖括号都换掉，外面也用全角括起来
        let broken = display_address("Name >", "a@evil.example <no-reply@example.org");
        assert_eq!(broken, "Name ＞ ＜a@evil.example ＜no-reply@example.org＞");
        assert_eq!(sender_address(&broken), None);
        assert_eq!(sender_address(&display_address("", "a@evil.example <no-reply@example.org")), None);
        // 地址不合格但没有尖括号：内容不变，只是外面换成全角
        assert_eq!(display_address("Bob", "bob@@example.test"), "Bob ＜bob@@example.test＞");
        assert_eq!(display_address("", "bob@@example.test"), "bob@@example.test");
    }

    #[test]
    fn 对账得出新邮件已消失和已读变化() {
        let server = [remote("a", true), remote("b", false), remote("c", false), remote("d", true)];
        let cache = [local(1, "a", false), local(2, "b", false), local(9, "gone", true)];
        let plan = plan_sync(&server, &cache, &HashSet::new());

        // c、d 是新邮件，按清单顺序下载
        assert_eq!(plan.fetch, vec!["c", "d"]);
        // gone 在服务器上已经没有
        assert_eq!(plan.remove, vec![9]);
        // a 在别处被读过；b 没有变化，不出现在结论里
        assert_eq!(plan.seen, vec![(1, true)]);
    }

    #[test]
    fn 完全一致时什么都不用做() {
        let server = [remote("a", true), remote("b", false)];
        let cache = [local(1, "a", true), local(2, "b", false)];
        assert_eq!(plan_sync(&server, &cache, &HashSet::new()), SyncPlan::default());
        assert_eq!(plan_sync(&[], &[], &HashSet::new()), SyncPlan::default());
    }

    #[test]
    fn 本机删除过的邮件不会再下载回来() {
        let hidden: HashSet<String> = ["b".to_string()].into();
        let plan = plan_sync(&[remote("a", false), remote("b", false)], &[], &hidden);
        assert_eq!(plan.fetch, vec!["a"]);
        assert!(plan.remove.is_empty());
    }

    #[test]
    fn 还没写回的已读修改不被服务器的旧状态覆盖() {
        let mut waiting = local(1, "a", true);
        waiting.pending = true;
        let plan = plan_sync(&[remote("a", false)], &[waiting.clone()], &HashSet::new());
        assert!(plan.seen.is_empty());

        // 但服务器上已经删掉的邮件，即使有待回写也要从本地移除
        let plan = plan_sync(&[], &[waiting], &HashSet::new());
        assert_eq!(plan.remove, vec![1]);
    }

    #[test]
    fn 文件夹标识变化后旧缓存全部移除并重新下载() {
        // IMAP 的邮件标识里带着 UIDVALIDITY，它一变，新旧标识就没有任何交集
        let server = [remote("imap:2:1", false), remote("imap:2:2", true)];
        let cache = [local(1, "imap:1:1", true), local(2, "imap:1:2", true)];
        let plan = plan_sync(&server, &cache, &HashSet::new());
        assert_eq!(plan.fetch, vec!["imap:2:1", "imap:2:2"]);
        assert_eq!(plan.remove, vec![1, 2]);
        assert!(plan.seen.is_empty());
    }

    #[test]
    fn 服务器清空后本地也清空() {
        let cache = [local(1, "a", false), local(2, "b", true)];
        let plan = plan_sync(&[], &cache, &HashSet::new());
        assert_eq!(plan.remove, vec![1, 2]);
        assert!(plan.fetch.is_empty());
    }

    #[test]
    fn 清单里的重复标识只处理一次() {
        let plan = plan_sync(&[remote("a", false), remote("a", true)], &[], &HashSet::new());
        assert_eq!(plan.fetch, vec!["a"]);
    }

    #[test]
    fn 旧版设置里没有新开关时缺省为开() {
        let old: ReceiveSettings =
            serde_json::from_str(r#"{"concurrency":8,"proxyUrl":null}"#).unwrap();
        assert!(old.mark_read_on_open);
        assert_eq!(old.concurrency, 8);
        let off: ReceiveSettings =
            serde_json::from_str(r#"{"concurrency":8,"proxyUrl":null,"markReadOnOpen":false}"#).unwrap();
        assert!(!off.mark_read_on_open);
        // 只收最近多少天：旧版没有这一项，缺省一年；0 是不限
        assert_eq!(old.history_days, 365);
        assert_eq!(old.since(400 * 86_400_000), Some(35 * 86_400_000));
        assert_eq!(ReceiveSettings { history_days: 0, ..old }.since(1), None);
        // 接口不传收取方式时沿用全量
        assert_eq!(ReceiveMode::default(), ReceiveMode::Full);
        assert_eq!(serde_json::to_string(&ReceiveMode::Sync).unwrap(), r#""sync""#);
    }
    #[tokio::test(start_paused = true)]
    async fn 单个账号失败不会中断其他账号且严格限制并行数() {
        for limit in [1, 3, 40] {
            let active = Arc::new(AtomicUsize::new(0));
            let peak = Arc::new(AtomicUsize::new(0));
            let mut result = Vec::new();
            run_accounts(
                (0..64).collect(),
                limit,
                &std::sync::atomic::AtomicBool::new(false),
                |n| {
                    let active = active.clone();
                    let peak = peak.clone();
                    async move {
                        let count = active.fetch_add(1, Ordering::SeqCst) + 1;
                        peak.fetch_max(count, Ordering::SeqCst);
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                        active.fetch_sub(1, Ordering::SeqCst);
                        if n == 2 {
                            Err(crate::Error::NotFound)
                        } else {
                            Ok(())
                        }
                    }
                },
                |n, r| result.push((n, r.is_ok())),
            )
            .await;
            assert_eq!(result.len(), 64);
            assert_eq!(result.iter().filter(|(_, ok)| !ok).count(), 1);
            assert_eq!(peak.load(Ordering::SeqCst), limit);
        }
    }

    /// 跑一批 10 个、并发 3 的收取，叫停的时机由 `drive` 决定。返回开工次数和每个账号的汇报结果。
    async fn run_with_stop(
        cancel: &std::sync::atomic::AtomicBool,
        gate: Arc<tokio::sync::Semaphore>,
        started: Arc<AtomicUsize>,
        drive: impl std::future::Future<Output = ()>,
    ) -> Vec<(usize, Result<(), &'static str>)> {
        let mut reports = Vec::new();
        let run = run_accounts(
            (0..10).collect(),
            3,
            cancel,
            |n: usize| {
                started.fetch_add(1, Ordering::SeqCst);
                let gate = gate.clone();
                async move {
                    let _permit = gate.acquire().await.unwrap();
                    if n == 1 { Err(crate::Error::NotFound) } else { Ok(()) }
                }
            },
            |n, r: crate::Result<()>| reports.push((n, r.map_err(|e| e.code()))),
        );
        tokio::join!(run, drive);
        reports.sort_by_key(|(n, _)| *n);
        reports
    }

    #[tokio::test]
    async fn 叫停以后排着的账号不再开工已开工的照常汇报() {
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let started = Arc::new(AtomicUsize::new(0));
        let drive = {
            let (gate, started, cancel) = (gate.clone(), started.clone(), &cancel);
            async move {
                // 三个位置都占上以后叫停，再放行正在收的三个
                while started.load(Ordering::SeqCst) < 3 {
                    tokio::task::yield_now().await;
                }
                cancel.store(true, Ordering::SeqCst);
                gate.add_permits(3);
            }
        };
        let reports = run_with_stop(&cancel, gate, started.clone(), drive).await;
        assert_eq!(started.load(Ordering::SeqCst), 3, "叫停以后不再开工");
        assert_eq!(reports.len(), 10, "每个账号都有汇报");
        assert_eq!(&reports[..3], &[(0, Ok(())), (1, Err("not_found")), (2, Ok(()))], "已开工的照常收完，失败照常报");
        assert!(reports[3..].iter().all(|(_, r)| *r == Err("cancelled")), "没开工的以叫停汇报：{reports:?}");
    }

    #[tokio::test]
    async fn 一开始就叫停时一个都不开工() {
        let cancel = std::sync::atomic::AtomicBool::new(true);
        let started = Arc::new(AtomicUsize::new(0));
        let reports = run_with_stop(&cancel, Arc::new(tokio::sync::Semaphore::new(10)), started.clone(), async {}).await;
        assert_eq!(started.load(Ordering::SeqCst), 0);
        assert_eq!(reports.len(), 10);
        assert!(reports.iter().all(|(_, r)| *r == Err("cancelled")));
    }
}
