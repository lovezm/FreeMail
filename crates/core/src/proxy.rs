//! 代理清单，以及每个邮箱、每个分组走哪条路。这里只有数据结构和批量文本的解析；
//! 清单的存取在 `store/proxy.rs`，真正建立连接在 `netroute`。

use std::collections::HashSet;

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};

use crate::netroute::canonical_proxy;

/// 一个邮箱或分组走哪条路。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum ProxyRoute {
    /// 邮箱跟随所在分组，分组跟随收发设置里的全局选项
    #[default]
    Inherit,
    Direct,
    /// 从代理池里分一个，分到以后固定用它
    Pool,
    /// 指定清单里的某一个代理
    #[serde(rename_all = "camelCase")]
    Fixed { proxy_id: i64 },
}

impl ProxyRoute {
    /// 写进库里的两列：方式，以及指定的代理。
    pub(crate) fn columns(self) -> (&'static str, Option<i64>) {
        match self {
            Self::Inherit => ("inherit", None),
            Self::Direct => ("direct", None),
            Self::Pool => ("pool", None),
            Self::Fixed { proxy_id } => ("fixed", Some(proxy_id)),
        }
    }

    pub(crate) fn from_columns(mode: &str, proxy_id: Option<i64>) -> Option<Self> {
        match (mode, proxy_id) {
            ("inherit", _) => Some(Self::Inherit),
            ("direct", _) => Some(Self::Direct),
            ("pool", _) => Some(Self::Pool),
            ("fixed", Some(proxy_id)) => Some(Self::Fixed { proxy_id }),
            _ => None,
        }
    }
}

/// 清单里的一个代理。密码不出库，这里只有能显示的部分。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyEntry {
    pub id: i64,
    /// `http` 或 `socks5`
    pub scheme: String,
    pub host: String,
    pub port: u16,
    /// 需要认证时的用户名
    pub username: Option<String>,
    pub note: Option<String>,
    /// 参不参与从代理池自动分配
    pub in_pool: bool,
    /// 现在走它的邮箱数：自己指定的、跟随分组指定的、代理池分给它的
    pub accounts: usize,
    /// 指定用它的分组数
    pub groups: usize,
}

/// 批量添加时，没写协议的那些行按哪种协议算。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyScheme {
    Http,
    Socks5,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyImportReport {
    pub added: usize,
    /// 清单里已经有的，或者这次粘贴里重复的
    pub duplicates: usize,
    /// 看不懂的行，从 1 数起。只报行号：行里可能有密码，不往回带
    pub invalid_lines: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyTestReport {
    pub ok: bool,
    /// 经代理连到测试目标用了多少毫秒；失败时是到失败为止的时间
    pub millis: u64,
    pub error: Option<String>,
}

/// 一段粘贴文本解析出来的结果。
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ParsedProxies {
    /// 整理成统一写法的地址，已去重，保持出现的先后
    pub urls: Vec<String>,
    pub repeated: usize,
    pub invalid_lines: Vec<usize>,
}

/// 一次最多粘贴这么多字节，够放几千个代理。
pub(crate) const MAX_IMPORT_BYTES: usize = 512 * 1024;

/// 一行一个代理。认这几种写法：
///
/// - `协议://[用户:密码@]主机:端口`，协议是 http、socks5、socks5h
/// - `主机:端口`
/// - `主机:端口:用户:密码`（密码里可以有冒号）
/// - `用户:密码@主机:端口`，以及反过来的 `主机:端口@用户:密码`
///
/// 后三种前面也可以带上 `协议://`；不带的按 `default` 算。空行和 `#` 开头的行跳过。
pub(crate) fn parse_lines(text: &str, default: ProxyScheme) -> ParsedProxies {
    let mut parsed = ParsedProxies::default();
    let mut seen = HashSet::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let url = match line.split_once("://") {
            Some((scheme, rest)) if KNOWN_SCHEMES.contains(&scheme.to_ascii_lowercase().as_str()) => {
                // 先当成标准地址；不行再当成带了协议的 主机:端口:用户:密码 之类
                canonical_proxy(line).ok().or_else(|| {
                    let scheme = scheme.to_ascii_lowercase();
                    bare_line(rest, if scheme == "http" { "http" } else { "socks5" })
                        .and_then(|url| canonical_proxy(&url).ok())
                })
            }
            _ => bare_line(line, default.as_str()).and_then(|url| canonical_proxy(&url).ok()),
        };
        match url {
            Some(url) if seen.insert(url.clone()) => parsed.urls.push(url),
            Some(_) => parsed.repeated += 1,
            None => parsed.invalid_lines.push(index + 1),
        }
    }
    parsed
}

const KNOWN_SCHEMES: [&str; 3] = ["http", "socks5", "socks5h"];

impl ProxyScheme {
    fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Socks5 => "socks5",
        }
    }
}

/// 把没写协议的一行拼成地址。拼不出来返回 `None`；拼出来的还要过 `canonical_proxy` 核对。
///
/// 同一行常常能有几种拆法，比如 `1.2.3.4:8080@user:8888` 既像"主机:端口@用户:密码"，
/// 也像"用户:密码@主机:端口"。能拆的都列出来，挑主机看起来最像主机的那种；
/// 一样像的按 主机:端口:用户:密码、用户:密码@主机:端口、主机:端口@用户:密码 的先后。
fn bare_line(line: &str, scheme: &str) -> Option<String> {
    let mut candidates: Vec<(&str, Option<(&str, &str)>)> = Vec::new();
    // 方括号里的 IPv6 地址本身带冒号，先把它整个取出来
    let host_end = if line.starts_with('[') { line.find(']').map(|i| i + 1) } else { line.find(':') };
    // 主机:端口[:用户:密码]。密码里可以有 @ 和冒号
    if let Some(rest) = host_end.and_then(|end| line[end..].strip_prefix(':')) {
        let host_end = host_end.unwrap_or_default();
        let (port, auth) = match rest.split_once(':') {
            Some((port, auth)) => (port, Some(auth)),
            None => (rest, None),
        };
        if is_port(port) {
            let endpoint = &line[..host_end + 1 + port.len()];
            match auth {
                None => candidates.push((endpoint, None)),
                Some(auth) => {
                    if let Some(pair) = auth.split_once(':') {
                        candidates.push((endpoint, Some(pair)));
                    }
                }
            }
        }
    }
    // 用户:密码@主机:端口（用户名里可以有 @）
    if let Some((left, right)) = line.rsplit_once('@')
        && is_endpoint(right)
        && let Some(pair) = left.split_once(':')
    {
        candidates.push((right, Some(pair)));
    }
    // 主机:端口@用户:密码（密码里可以有 @）
    if let Some((left, right)) = line.split_once('@')
        && is_endpoint(left)
        && let Some(pair) = right.split_once(':')
    {
        candidates.push((left, Some(pair)));
    }
    let (endpoint, auth) = candidates
        .iter()
        .find(|(endpoint, _)| looks_like_host(endpoint_host(endpoint)))
        .or_else(|| candidates.first())
        .copied()?;
    if !plausible_host(endpoint_host(endpoint)) {
        return None;
    }
    let encode = |text: &str| utf8_percent_encode(text, NON_ALPHANUMERIC).to_string();
    Some(match auth {
        Some((user, pass)) => format!("{scheme}://{}:{}@{endpoint}", encode(user), encode(pass)),
        None => format!("{scheme}://{endpoint}"),
    })
}

fn is_port(text: &str) -> bool {
    !text.is_empty() && text.len() <= 5 && text.bytes().all(|b| b.is_ascii_digit())
}

/// 是不是"主机:端口"的样子。只看形状，主机名合不合法留给后面的核对。
fn is_endpoint(text: &str) -> bool {
    text.rsplit_once(':').is_some_and(|(host, port)| {
        !host.is_empty() && is_port(port) && (host.starts_with('[') || !host.contains(':'))
    })
}

fn endpoint_host(endpoint: &str) -> &str {
    endpoint.rsplit_once(':').map_or(endpoint, |(host, _)| host)
}

/// 带点的域名或 IPv4、方括号里的 IPv6、localhost：一看就是主机
fn looks_like_host(host: &str) -> bool {
    host.starts_with('[') || host.contains('.') || host.eq_ignore_ascii_case("localhost")
}

/// 没写协议的行里，主机只能是英文字母、数字、点和连字符，每一段都不空，也不能全是数字
/// （`12:30` 这种不是代理）。方括号里的 IPv6 交给后面的核对。
fn plausible_host(host: &str) -> bool {
    if host.starts_with('[') {
        return true;
    }
    let labels_ok = host.split('.').all(|label| {
        !label.is_empty()
            && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !label.starts_with('-')
            && !label.ends_with('-')
    });
    let dotted_quad = host.split('.').count() == 4 && host.split('.').all(|l| l.parse::<u8>().is_ok());
    labels_ok && (dotted_quad || !host.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 路由和库里两列互相对得上() {
        for route in [ProxyRoute::Inherit, ProxyRoute::Direct, ProxyRoute::Pool, ProxyRoute::Fixed { proxy_id: 7 }] {
            let (mode, id) = route.columns();
            assert_eq!(ProxyRoute::from_columns(mode, id), Some(route));
        }
        assert_eq!(ProxyRoute::from_columns("fixed", None), None, "指定了却没有代理编号");
        assert_eq!(ProxyRoute::from_columns("tor", None), None);
    }

    #[test]
    fn 界面传来的路由能读回去() {
        let read = |json: &str| serde_json::from_str::<ProxyRoute>(json);
        assert_eq!(read(r#"{"mode":"inherit"}"#).unwrap(), ProxyRoute::Inherit);
        assert_eq!(read(r#"{"mode":"pool"}"#).unwrap(), ProxyRoute::Pool);
        assert_eq!(read(r#"{"mode":"fixed","proxyId":3}"#).unwrap(), ProxyRoute::Fixed { proxy_id: 3 });
        assert!(read(r#"{"mode":"fixed"}"#).is_err());
        assert_eq!(
            serde_json::to_string(&ProxyRoute::Fixed { proxy_id: 3 }).unwrap(),
            r#"{"mode":"fixed","proxyId":3}"#
        );
    }

    #[test]
    fn 认得常见的几种写法() {
        let text = "\
# 供应商给的清单
socks5://10.0.0.1:1080
http://user:p%40ss@10.0.0.2:8080

10.0.0.3:1080
10.0.0.4:1080:alice:se:cr@t
bob:pa ss@10.0.0.5:3128
10.0.0.6:3128@carol:word
[2001:db8::1]:1080
[2001:db8::2]:1080:dave:pw
proxy.example.com:9000
";
        let parsed = parse_lines(text, ProxyScheme::Socks5);
        assert_eq!(parsed.invalid_lines, Vec::<usize>::new());
        assert_eq!(parsed.repeated, 0);
        assert_eq!(
            parsed.urls,
            [
                "socks5h://10.0.0.1:1080",
                "http://user:p%40ss@10.0.0.2:8080/",
                "socks5h://10.0.0.3:1080",
                "socks5h://alice:se%3Acr%40t@10.0.0.4:1080",
                "socks5h://bob:pa%20ss@10.0.0.5:3128",
                "socks5h://carol:word@10.0.0.6:3128",
                "socks5h://[2001:db8::1]:1080",
                "socks5h://dave:pw@[2001:db8::2]:1080",
                "socks5h://proxy.example.com:9000",
            ]
        );
        // 没写协议的按选的协议算，写了的不受影响
        let http = parse_lines("10.0.0.3:1080\nsocks5://10.0.0.1:1080", ProxyScheme::Http);
        assert_eq!(http.urls, ["http://10.0.0.3:1080/", "socks5h://10.0.0.1:1080"]);
    }

    #[test]
    fn 几种拆法都说得通时挑主机像主机的那种() {
        let text = "\
1.2.3.4:8080@user:8888
1.2.3.4:8080@user:123456
user:123:x@host.example:8080
socks5://1.2.3.5:1080:alice:pw
http://1.2.3.6:3128:bob:pw
1.2.3.7:1080:carol:p%41ss
myproxy:1080
";
        let parsed = parse_lines(text, ProxyScheme::Socks5);
        assert_eq!(parsed.invalid_lines, Vec::<usize>::new());
        assert_eq!(
            parsed.urls,
            [
                "socks5h://user:8888@1.2.3.4:8080",
                "socks5h://user:123456@1.2.3.4:8080",
                "socks5h://user:123%3Ax@host.example:8080",
                "socks5h://alice:pw@1.2.3.5:1080",
                "http://bob:pw@1.2.3.6:3128/",
                // 密码就是 p%41ss 这几个字，不是 pAss
                "socks5h://carol:p%2541ss@1.2.3.7:1080",
                "socks5h://myproxy:1080",
            ]
        );
    }

    #[test]
    fn 明显不是代理的行不收() {
        let parsed = parse_lines("12:30\n总计:100\n-:80\n.:80\na..b:80\n300.1.1.1:80\n", ProxyScheme::Socks5);
        assert_eq!(parsed.urls, Vec::<String>::new());
        assert_eq!(parsed.invalid_lines, [1, 2, 3, 4, 5, 6]);
        // SOCKS 不写端口就是 1080，和写了的是同一个
        let same = parse_lines("socks5://1.2.3.4\nsocks5://1.2.3.4:1080\n", ProxyScheme::Http);
        assert_eq!((same.urls.len(), same.repeated), (1, 1));
    }

    #[test]
    fn 看不懂的行只报行号且重复的只留一个() {
        let text = "\
10.0.0.1:1080
10.0.0.1
10.0.0.1:1080:only-user
https://10.0.0.1:443
socks5://10.0.0.1:1080
user:secret-word@nowhere
10.0.0.1:0
ftp://10.0.0.9:21
socks5h://10.0.0.1:1080/
10.0.0.1:99999
host name:1080
";
        let parsed = parse_lines(text, ProxyScheme::Socks5);
        assert_eq!(parsed.urls, ["socks5h://10.0.0.1:1080"]);
        assert_eq!(parsed.repeated, 2, "第 5、9 行和第 1 行是同一个");
        assert_eq!(parsed.invalid_lines, [2, 3, 4, 6, 7, 8, 10, 11]);
    }
}
