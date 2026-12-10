//! 通用别名簿的规则：地址怎么整理、算哪一类、加号地址和整个域名怎么匹配。
//!
//! 这里只放纯函数，不碰数据库。别名只是本机的对应关系（"寄到这个地址的邮件在哪个邮箱里收"），
//! 不含凭据，也不会去服务商那里创建或修改别名。

use serde::{Deserialize, Serialize};

use crate::imap::presets;
use crate::{Error, Result};

/// 备注最多这么多个字。
pub const NOTE_MAX_CHARS: usize = 64;
/// 自动发现最多列出这么多个地址（按出现次数从多到少）。
pub const DISCOVER_LIMIT: usize = 2000;
/// 登记成别名的地址不能再作为登录账号添加。苹果隐藏地址另有苹果的说明。
pub const ALIAS_LOGIN_HINT: &str = "这个地址已在别名簿里登记为别名，邮件由它对应的收信邮箱接收，不能再作为登录账号添加；要添加请先在别名簿里移除它";

/// 别名的种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AliasKind {
    /// 苹果隐藏地址（iCloud 隐藏邮件地址、通过 Apple 登录的隐私转发地址）
    Apple,
    /// 加号别名：name+tag@example.com
    Plus,
    /// 整个域名：*@example.com，寄到这个域名下任何地址的邮件都在同一个邮箱里收
    Domain,
    /// 其他：服务商的别名、转发来的地址等
    Other,
}

impl AliasKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Apple => "apple",
            Self::Plus => "plus",
            Self::Domain => "domain",
            Self::Other => "other",
        }
    }

    pub fn parse(text: &str) -> Result<Self> {
        match text {
            "apple" => Ok(Self::Apple),
            "plus" => Ok(Self::Plus),
            "domain" => Ok(Self::Domain),
            "other" => Ok(Self::Other),
            other => Err(Error::Invalid(format!("无法识别的别名类型：{other}"))),
        }
    }
}

/// 别名簿里的一条。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailAlias {
    /// 小写的地址；整个域名写成 `*@域名`
    pub address: String,
    /// 实际收信的邮箱
    pub account_id: i64,
    pub kind: AliasKind,
    pub note: Option<String>,
    pub created_at: i64,
}

/// 登记或修改一条别名时界面提交的内容。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AliasInput {
    pub address: String,
    pub account_id: i64,
    pub kind: AliasKind,
    #[serde(default)]
    pub note: Option<String>,
}

/// 自动发现的一个收件地址：出现在某个邮箱的邮件里、既不是登录账号也还没登记的地址。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundAddress {
    pub address: String,
    /// 在哪个邮箱的邮件里出现
    pub account_id: i64,
    /// 出现在几封邮件里
    pub hits: u32,
    /// 最近一封的邮件时间（毫秒时间戳）
    pub last_at: i64,
    /// 一键登记时预填的类型
    pub kind: AliasKind,
    /// 已有的规则能认出它时，写是哪条：`*@域名`、某个已登记的地址、邮箱本身，
    /// 或者（见 `belongs_to`）别的邮箱名下的本体
    pub covered_by: Option<String>,
    /// 加号地址的本体是别的邮箱，或登记在别的邮箱下时，写那个邮箱的编号：它只能跟着本体，不能登记到这个邮箱
    pub belongs_to: Option<i64>,
    /// 用户在这个邮箱里忽略过它
    pub dismissed: bool,
    /// 这个地址的域名能不能整域登记（不是公共邮箱、也还没有整域登记）
    pub whole_domain: bool,
}

/// 自动发现时要不要连同已被认出的、已忽略的地址一起列出。默认都不列。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiscoverOptions {
    #[serde(default)]
    pub covered: bool,
    #[serde(default)]
    pub dismissed: bool,
}

/// 自动发现的结果。先按开关挑出要列的地址，再取出现最多的若干个，
/// 所以已被认出的、已忽略的地址再多也挤不掉要处理的地址。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Discovery {
    /// 按出现次数从多到少、最近时间从新到旧排
    pub addresses: Vec<FoundAddress>,
    /// 按这次的开关没有列出的地址个数（已被认出或已忽略）
    pub hidden: u32,
    /// 已忽略的地址个数，不管这次列没列出；没有打开"已被认出"时，不含已被认出的
    pub dismissed: u32,
    /// 符合开关的地址超过上限，只列出了出现最多的那些
    pub truncated: bool,
}

/// 按地址找收信邮箱时是靠哪一条认出来的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Via {
    /// 就是登录账号本身
    Account,
    /// 别名簿里登记的地址
    Alias,
    /// 去掉加号以后是登录账号或登记过的地址
    Plus,
    /// 这个域名整域登记了
    Domain,
}

impl Via {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Account => "account",
            Self::Alias => "alias",
            Self::Plus => "plus",
            Self::Domain => "domain",
        }
    }
}

/// 一个地址对应到哪个邮箱，以及只看寄给谁的邮件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    pub account_id: i64,
    /// 为空表示这个邮箱里的邮件都算；否则只要寄给它的（可以是 `*@域名`）
    pub recipient: Option<String>,
    pub via: Via,
}

/// 按最后一个 @ 拆成本地部分和域名，两边都不能为空。
pub fn split(address: &str) -> Option<(&str, &str)> {
    address.rsplit_once('@').filter(|(local, domain)| !local.is_empty() && !domain.is_empty())
}

/// 加号地址最外层的本体：`a+b+c@x` 得到 `a@x`，取第一个加号之前的部分；以加号开头或没有加号的不算。
/// 只用来判断写法（算不算加号地址）；判断归属用 `plus_bases`。
pub fn plus_base(address: &str) -> Option<String> {
    let (local, domain) = split(address)?;
    let (base, _) = local.split_once('+')?;
    (!base.is_empty()).then(|| format!("{base}@{domain}"))
}

/// 加号地址逐级去掉最后一段加号得到的本体，近的在前：`a+b+c@x` 依次是 `a+b@x`、`a@x`。
/// 按地址找邮箱、判断加号地址归谁时按这个顺序查，先查到的算数，和 `AddressMatch` 认嵌套加号的规则一致。
/// 去掉以后本地部分为空的那一级不算（以加号开头）；没有加号时为空。
pub fn plus_bases(address: &str) -> Vec<String> {
    let Some((mut local, domain)) = split(address) else { return Vec::new() };
    let mut out = Vec::new();
    while let Some((base, _)) = local.rsplit_once('+').filter(|(base, _)| !base.is_empty()) {
        out.push(format!("{base}@{domain}"));
        local = base;
    }
    out
}

/// `*@x` 得到 `x`。
pub fn wildcard_domain(address: &str) -> Option<&str> {
    address.strip_prefix("*@").filter(|domain| !domain.is_empty())
}

/// 公共邮箱的域名（内置邮局目录、常见邮箱预设、微软个人邮箱）和苹果转发域名：不能整域登记。
pub(crate) fn is_public_domain(domain: &str) -> bool {
    crate::store::is_catalog_domain(domain).unwrap_or(true)
        || presets::known(domain).is_some()
        || presets::is_microsoft(&format!("x@{domain}"))
        || presets::apple_relay_hint(domain).is_some()
}

fn is_apple_domain(domain: &str) -> bool {
    domain == "icloud.com" || presets::apple_relay_hint(domain).is_some()
}

/// 域名：至少两段，每段 1 到 63 个小写字母、数字或连字符，不以连字符开头或结尾。
fn valid_domain(domain: &str) -> bool {
    domain.len() <= 253
        && domain.contains('.')
        && domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/// 本地部分：不带引号和空白，点号不在两头、不连着写。
fn valid_local(local: &str) -> bool {
    local.len() <= 64
        && local != "*"
        && !local.starts_with('.')
        && !local.ends_with('.')
        && !local.contains("..")
        && local.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_`{|}~.".contains(&b))
}

/// 整理并检查别名地址：去掉首尾空白、转小写，只收英文字符（国际化域名要写成 xn-- 的形式）。
pub fn normalize(address: &str, kind: AliasKind) -> Result<String> {
    let address = address.trim().to_ascii_lowercase();
    if address.is_empty() {
        return Err(Error::Invalid("请填写别名地址".into()));
    }
    if !address.is_ascii() || address.len() > 254 {
        return Err(Error::Invalid("别名地址只能用英文字符，最长 254 个字符；中文域名请写成 xn-- 开头的形式".into()));
    }
    if let Some(domain) = address.strip_prefix("*@") {
        if kind != AliasKind::Domain {
            return Err(Error::Invalid("*@域名 只能登记为「整个域名」".into()));
        }
        if !valid_domain(domain) {
            return Err(Error::Invalid("整个域名要写成 *@域名，例如 *@mydomain.example".into()));
        }
        if is_public_domain(domain) {
            return Err(Error::Invalid("公共邮箱的域名不能整域登记，请登记完整地址".into()));
        }
        return Ok(address);
    }
    if kind == AliasKind::Domain {
        return Err(Error::Invalid("整个域名要写成 *@域名，例如 *@mydomain.example".into()));
    }
    let valid = address.parse::<lettre::Address>().is_ok()
        && split(&address).is_some_and(|(local, domain)| valid_local(local) && valid_domain(domain));
    if !valid {
        return Err(Error::Invalid("请填写完整有效的邮箱地址，例如 alias@example.com".into()));
    }
    let (_, domain) = split(&address).unwrap_or_default();
    match kind {
        AliasKind::Apple if !is_apple_domain(domain) => Err(Error::Invalid(
            "苹果隐藏地址只能是 icloud.com 或苹果隐私转发域名下的地址".into(),
        )),
        AliasKind::Plus if plus_base(&address).is_none() => Err(Error::Invalid(
            "加号别名的 @ 前面要有加号，例如 name+shop@example.com".into(),
        )),
        _ => Ok(address),
    }
}

/// 整理备注：去掉首尾空白；空的当作没写；最多 64 个字，不能有控制字符。
pub fn clean_note(note: Option<&str>) -> Result<Option<String>> {
    let Some(note) = note.map(str::trim).filter(|note| !note.is_empty()) else {
        return Ok(None);
    };
    if note.chars().count() > NOTE_MAX_CHARS {
        return Err(Error::Invalid(format!("别名备注最多 {NOTE_MAX_CHARS} 个字")));
    }
    if note.chars().any(char::is_control) {
        return Err(Error::Invalid("别名备注里不能有换行或控制字符".into()));
    }
    Ok(Some(note.to_owned()))
}

/// 按写法猜类型：`*@` 开头是整个域名，苹果的域名是苹果隐藏地址，本地部分有加号是加号别名，其余是其他。
pub fn guess_kind(address: &str) -> AliasKind {
    let address = address.trim().to_ascii_lowercase();
    if address.starts_with("*@") {
        return AliasKind::Domain;
    }
    match split(&address) {
        Some((_, domain)) if is_apple_domain(domain) => AliasKind::Apple,
        _ if plus_base(&address).is_some() => AliasKind::Plus,
        _ => AliasKind::Other,
    }
}

/// 这个地址登记成了别名、又被拿去当登录账号添加时的说明。
pub fn login_hint(kind: AliasKind) -> &'static str {
    match kind {
        AliasKind::Apple => presets::apple_hidden_hint(),
        _ => ALIAS_LOGIN_HINT,
    }
}

/// 收件地址的筛选条件：一个完整地址（连同它的加号变体），或者整个域名。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddressMatch {
    Exact(String),
    Domain(String),
}

impl AddressMatch {
    /// 空白返回 `None`；`*@d` 是整个域名，其余按完整地址算。
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().to_lowercase();
        if text.is_empty() {
            return None;
        }
        Some(match wildcard_domain(&text) {
            Some(domain) => Self::Domain(domain.to_owned()),
            None => Self::Exact(text),
        })
    }

    /// 完整地址认它本身和它的加号变体（`a@x` 认 `a+任何东西@x`）；整个域名只认域名完全相同的，
    /// 不认子域名，也不认 `@d.evil` 这种只是开头相同的。
    pub fn matches(&self, address: &str) -> bool {
        let address = address.trim().to_lowercase();
        match self {
            Self::Exact(exact) => {
                address == *exact
                    || match (split(exact), split(&address)) {
                        (Some((local, domain)), Some((their_local, their_domain))) => {
                            their_domain == domain
                                && their_local.strip_prefix(local).is_some_and(|rest| rest.starts_with('+'))
                        }
                        _ => false,
                    }
            }
            Self::Domain(domain) => split(&address).is_some_and(|(_, theirs)| theirs == domain),
        }
    }

    /// 给数据库查询用的两个参数："等于"用的地址和 LIKE 模式（已转义，SQL 里要写 `ESCAPE '\'`）。
    /// 和 `matches` 的规则一致。
    pub fn sql_args(&self) -> (Option<String>, Option<String>) {
        match self {
            Self::Exact(exact) => (
                Some(exact.clone()),
                split(exact).map(|(local, domain)| format!("{}+%@{}", like_escape(local), like_escape(domain))),
            ),
            Self::Domain(domain) => (None, Some(format!("%@{}", like_escape(domain)))),
        }
    }
}

/// LIKE 模式里的 `\`、`%`、`_` 当普通字符。不转义的话 `first_last` 里的 `_` 会匹配任意一个字。
fn like_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// 这个邮箱的规则能不能认出这个地址；能的话给出是哪条：某个已登记的地址（含它的加号变体）、
/// 邮箱本身的加号变体，或者 `*@域名`。完整地址的规则优先于整域登记。
pub fn coverage(address: &str, account_email: &str, aliases_of_account: &[&MailAlias]) -> Option<String> {
    let exact = std::iter::once(account_email.to_lowercase())
        .chain(aliases_of_account.iter().filter(|a| a.kind != AliasKind::Domain).map(|a| a.address.clone()));
    for rule in exact {
        if AddressMatch::Exact(rule.clone()).matches(address) {
            return Some(rule);
        }
    }
    aliases_of_account
        .iter()
        .filter(|a| a.kind == AliasKind::Domain)
        .find(|a| AddressMatch::parse(&a.address).is_some_and(|rule| rule.matches(address)))
        .map(|a| a.address.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 别名写法的整理与校验() {
        use AliasKind::*;
        // 大小写和首尾空白
        assert_eq!(normalize("  Shop.Alias@Example.COM \n", Other).unwrap(), "shop.alias@example.com");
        assert_eq!(normalize(" *@MyDomain.Example ", Domain).unwrap(), "*@mydomain.example");
        assert_eq!(normalize("first_last+news@example.com", Plus).unwrap(), "first_last+news@example.com");
        // 通配只能配整个域名；整个域名只能写成通配
        assert!(normalize("*@mydomain.example", Other).is_err());
        assert!(normalize("*@mydomain.example", Plus).is_err());
        assert!(normalize("shop@mydomain.example", Domain).is_err());
        for bad in ["*@", "*@localhost", "*@-bad.example", "*@a..example", "*@sub.*.example", "*@*.example"] {
            assert!(normalize(bad, Domain).is_err(), "{bad}");
        }
        // 公共邮箱和苹果转发域名不能整域登记
        for public in ["*@gmail.com", "*@icloud.com", "*@qq.com", "*@outlook.com", "*@privaterelay.appleid.com", "*@private.icloud.com", "*@sina.com"] {
            let error = normalize(public, Domain).unwrap_err().to_string();
            assert!(error.contains("公共邮箱"), "{public}: {error}");
        }
        // 引号、空白、控制字符、不完整、两个 @、本地部分只有通配
        for bad in ["\"a b\"@example.com", "a b@example.com", "a\tb@example.com", "a\nb@example.com", "@example.com", "a@", "a@b@example.com",
            "a@localhost", "a..b@example.com", ".a@example.com", "a.@example.com", "名字@example.com", "a@例子.com", "*@x"] {
            assert!(normalize(bad, Other).is_err(), "{bad:?}");
        }
        assert!(normalize(&format!("{}@example.com", "a".repeat(65)), Other).is_err());
        assert!(normalize(&format!("a@{}.example", "b".repeat(250)), Other).is_err());
        assert!(normalize("", Other).is_err());
        // 苹果类型只认 icloud.com 和苹果转发域名
        assert_eq!(normalize("Sample-Alias9x@iCloud.com", Apple).unwrap(), "sample-alias9x@icloud.com");
        assert!(normalize("x@privaterelay.appleid.com", Apple).is_ok());
        assert!(normalize("x@private.icloud.com", Apple).is_ok());
        assert!(normalize("x@example.com", Apple).is_err());
        assert!(normalize("x@private.icloud.com.example", Apple).is_err());
        // 加号类型必须有加号，且加号不能打头
        assert!(normalize("plain@example.com", Plus).is_err());
        assert!(normalize("+tag@example.com", Plus).is_err());
        assert!(normalize("a+b+c@example.com", Plus).is_ok());
        // 备注
        assert_eq!(clean_note(Some("  转发来的  ")).unwrap().as_deref(), Some("转发来的"));
        assert_eq!(clean_note(Some("   ")).unwrap(), None);
        assert_eq!(clean_note(None).unwrap(), None);
        assert!(clean_note(Some(&"字".repeat(64))).is_ok());
        assert!(clean_note(Some(&"字".repeat(65))).is_err());
        assert!(clean_note(Some("两\n行")).is_err());
    }

    #[test]
    fn 收件地址规则的匹配与转义() {
        let exact = AddressMatch::parse(" Alias@Example.COM ").unwrap();
        assert_eq!(exact, AddressMatch::Exact("alias@example.com".into()));
        for yes in ["alias@example.com", "ALIAS@example.com", "alias+shop@example.com", "alias+@example.com", "alias+a+b@example.com"] {
            assert!(exact.matches(yes), "{yes}");
        }
        for no in ["xalias@example.com", "aliasx@example.com", "alias@example.com.evil", "alias@x.example.com", "alias-shop@example.com", "alias@evil.example"] {
            assert!(!exact.matches(no), "{no}");
        }
        let domain = AddressMatch::parse("*@Catchall.Example").unwrap();
        assert_eq!(domain, AddressMatch::Domain("catchall.example".into()));
        assert!(domain.matches("shop@catchall.example") && domain.matches("a+b@CATCHALL.example"));
        for no in ["shop@sub.catchall.example", "shop@catchall.example.evil", "shop@xcatchall.example", "catchall.example"] {
            assert!(!domain.matches(no), "{no}");
        }
        assert_eq!(AddressMatch::parse("   "), None);
        // 交给数据库的参数：LIKE 里的 _ 和 % 都转义了
        assert_eq!(
            AddressMatch::parse("first_last@ex_ample.com").unwrap().sql_args(),
            (Some("first_last@ex_ample.com".into()), Some(r"first\_last+%@ex\_ample.com".into()))
        );
        assert_eq!(AddressMatch::parse("*@a%b.example").unwrap().sql_args(), (None, Some(r"%@a\%b.example".into())));
        assert!(!AddressMatch::parse("first_last@example.com").unwrap().matches("firstxlast@example.com"));
        // 写的不是完整地址时只按原样比较
        assert_eq!(AddressMatch::parse("nobody").unwrap().sql_args(), (Some("nobody".into()), None));
        // 加号本体与通配
        assert_eq!(plus_base("a+b+c@x.example").as_deref(), Some("a@x.example"));
        assert_eq!(plus_base("+b@x.example"), None);
        assert_eq!(plus_base("plain@x.example"), None);
        // 逐级去掉最后一段加号，近的在前；每一级都是 AddressMatch 认得的本体
        assert_eq!(plus_bases("a+b+c@x.example"), ["a+b@x.example", "a@x.example"]);
        assert_eq!(plus_bases("a++b@x.example"), ["a+@x.example", "a@x.example"]);
        assert_eq!(plus_bases("+b@x.example"), Vec::<String>::new());
        assert_eq!(plus_bases("plain@x.example"), Vec::<String>::new());
        for base in plus_bases("a+b+c@x.example") {
            assert!(AddressMatch::Exact(base.clone()).matches("a+b+c@x.example"), "{base}");
        }
        assert_eq!(wildcard_domain("*@x.example"), Some("x.example"));
        assert_eq!(wildcard_domain("a@x.example"), None);
        // 规则覆盖：完整地址优先于整域登记
        let alias = |address: &str, kind| MailAlias { address: address.into(), account_id: 1, kind, note: None, created_at: 0 };
        let rules = [alias("*@catchall.example", AliasKind::Domain), alias("shop@catchall.example", AliasKind::Other)];
        let refs: Vec<&MailAlias> = rules.iter().collect();
        assert_eq!(coverage("shop+x@catchall.example", "owner@example.test", &refs).as_deref(), Some("shop@catchall.example"));
        assert_eq!(coverage("bank@catchall.example", "owner@example.test", &refs).as_deref(), Some("*@catchall.example"));
        assert_eq!(coverage("owner+news@example.test", "Owner@Example.test", &refs).as_deref(), Some("owner@example.test"));
        assert_eq!(coverage("team@forward.example.net", "owner@example.test", &refs), None);
    }

    #[test]
    fn 猜类型() {
        assert_eq!(guess_kind(" *@catchall.example "), AliasKind::Domain);
        assert_eq!(guess_kind("sample-alias9x@iCloud.com"), AliasKind::Apple);
        assert_eq!(guess_kind("x@privaterelay.appleid.com"), AliasKind::Apple);
        assert_eq!(guess_kind("owner+news@example.test"), AliasKind::Plus);
        assert_eq!(guess_kind("+news@example.test"), AliasKind::Other);
        assert_eq!(guess_kind("team-7@forward.example.net"), AliasKind::Other);
        assert_eq!(login_hint(AliasKind::Other), ALIAS_LOGIN_HINT);
        assert_eq!(login_hint(AliasKind::Apple), presets::apple_hidden_hint());
        assert_eq!(AliasKind::parse("domain").unwrap(), AliasKind::Domain);
        assert!(AliasKind::parse("regex").is_err());
    }
}
