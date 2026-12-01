//! 用户明确同意时，仅替换清一色 198.18/15 的合成记录；不绕过对私有地址的拒绝。
//! 固定受信 HTTPS 解析端点与连接 IP。发给解析商的数据只有图片主机名和记录类型。
use super::{allowed_ip, blocked, pinned_client};
use crate::{Error, Result};
use reqwest::{Client, header};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::Duration,
};

const DNS_HOST: &str = "cloudflare-dns.com";
const DNS_ENDPOINT: &str = "https://cloudflare-dns.com/dns-query";
const DNS_LIMIT: usize = 32 * 1024;

fn invalid() -> Error {
    Error::Network("公共 DNS 没有返回可验证的公网图片地址".into())
}

pub(super) fn should_query(addrs: &[SocketAddr], opted_in: bool) -> Result<bool> {
    if addrs.is_empty() || addrs.len() > 64 {
        return Err(blocked());
    }
    if addrs
        .iter()
        .all(|a| matches!(a.ip(), IpAddr::V4(ip) if matches!(ip.octets(), [198, 18 | 19, _, _])))
    {
        if opted_in {
            Ok(true)
        } else {
            Err(Error::ImageDns)
        }
    } else if addrs.iter().all(|a| allowed_ip(a.ip())) {
        Ok(false)
    } else {
        Err(blocked())
    }
}

#[derive(Deserialize)]
struct Question {
    name: String,
    #[serde(rename = "type")]
    kind: u16,
}
#[derive(Deserialize)]
struct Record {
    name: String,
    #[serde(rename = "type")]
    kind: u16,
    data: String,
}
#[derive(Deserialize)]
struct Reply {
    #[serde(rename = "Status")]
    status: u16,
    #[serde(rename = "TC")]
    truncated: bool,
    #[serde(rename = "Question")]
    question: Vec<Question>,
    #[serde(rename = "Answer", default)]
    answer: Vec<Record>,
}
fn dns_name(name: &str) -> Option<String> {
    let n = name.strip_suffix('.').unwrap_or(name);
    (n.len() <= 253
        && n.contains('.')
        && n.split('.').all(|part| {
            !part.is_empty()
                && part.len() <= 63
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        }))
    .then(|| n.to_ascii_lowercase())
}

/// 只接受匹配问句、CNAME 链终点所属的记录。混入任一非公网地址时拒绝整批。
fn addresses(bytes: &[u8], asked: &str, kind: u16, port: u16) -> Result<Vec<SocketAddr>> {
    let r: Reply = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    let q = dns_name(asked).ok_or_else(invalid)?;
    if r.status != 0
        || r.truncated
        || r.question.len() != 1
        || dns_name(&r.question[0].name).as_ref() != Some(&q)
        || r.question[0].kind != kind
        || r.answer.len() > 64
    {
        return Err(invalid());
    }
    let mut alias = BTreeMap::new();
    let mut records = Vec::new();
    for row in r.answer {
        let owner = dns_name(&row.name).ok_or_else(invalid)?;
        if row.kind == 5 {
            let target = dns_name(&row.data).ok_or_else(invalid)?;
            if alias.insert(owner, target).is_some() {
                return Err(invalid());
            }
        } else if row.kind == kind {
            let ip: IpAddr = row.data.parse().map_err(|_| invalid())?;
            if !matches!((ip, kind), (IpAddr::V4(_), 1) | (IpAddr::V6(_), 28)) || !allowed_ip(ip) {
                return Err(blocked());
            }
            records.push((owner, ip));
        } else {
            return Err(invalid());
        }
    }
    let mut end = q;
    let mut visited = BTreeSet::from([end.clone()]);
    while let Some(next) = alias.remove(&end) {
        if visited.len() > 12 || !visited.insert(next.clone()) {
            return Err(invalid());
        }
        end = next;
    }
    if !alias.is_empty() || records.iter().any(|(n, _)| n != &end) {
        return Err(invalid());
    }
    Ok(records
        .into_iter()
        .map(|(_, ip)| SocketAddr::new(ip, port))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect())
}

async fn query(client: &Client, host: &str, kind: u16, port: u16) -> Result<Vec<SocketAddr>> {
    let mut r = client
        .get(DNS_ENDPOINT)
        .query(&[
            ("name", host),
            ("type", if kind == 1 { "A" } else { "AAAA" }),
        ])
        .header(header::ACCEPT, "application/dns-json")
        .timeout(Duration::from_secs(6))
        .send()
        .await
        .map_err(|_| invalid())?;
    if r.status() != reqwest::StatusCode::OK
        || !r
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/dns-json"))
        || r.content_length().is_some_and(|n| n > DNS_LIMIT as u64)
    {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = r.chunk().await.map_err(|_| invalid())? {
        if chunk.len() > DNS_LIMIT - bytes.len() {
            return Err(invalid());
        }
        bytes.extend_from_slice(&chunk);
    }
    addresses(&bytes, host, kind, port)
}

pub(super) async fn resolve(name: &str, port: u16) -> Result<Vec<SocketAddr>> {
    let host = dns_name(name).ok_or_else(invalid)?;
    let bootstrap = [
        SocketAddr::from((Ipv4Addr::new(1, 1, 1, 1), 443)),
        SocketAddr::from((Ipv4Addr::new(1, 0, 0, 1), 443)),
    ];
    // 复用不跟重定向/无代理/无 Cookie、完整 TLS 验证并固定地址的客户端。
    let client = pinned_client(DNS_HOST, &bootstrap)?;
    for kind in [1, 28] {
        let ips = query(&client, &host, kind, port).await?;
        if !ips.is_empty() {
            return Ok(ips);
        }
    }
    Err(invalid())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn 只在全为代理虚拟地址时询问且必须单独同意() {
        let a = |s: &str| s.parse::<SocketAddr>().unwrap();
        let fake = [a("198.18.0.1:443"), a("198.19.255.255:443")];
        assert!(matches!(should_query(&fake, false), Err(Error::ImageDns)));
        assert_eq!(should_query(&fake, false).unwrap_err().code(), "image_dns");
        assert!(should_query(&fake, true).unwrap());
        for other in ["127.0.0.1:443", "10.0.0.1:443", "8.8.8.8:443"] {
            assert!(should_query(&[fake[0], a(other)], true).is_err());
        }
        assert!(should_query(&[a("10.0.0.1:443")], true).is_err());
        assert!(should_query(&[], true).is_err());
        assert!(should_query(&[fake[0]; 65], true).is_err());
        assert!(!should_query(&[a("8.8.8.8:443")], true).unwrap());
    }
    #[test]
    fn 解析核对问题类型别名和每一个地址() {
        let good = r#"{"Status":0,"TC":false,"Question":[{"name":"test.example.","type":1}],"Answer":[{"name":"test.example.","type":5,"data":"CDN.example."},{"name":"cdn.example.","type":1,"data":"8.8.8.8"}]}"#;
        let decode = |s: &str| addresses(s.as_bytes(), "TEST.EXAMPLE", 1, 443);
        assert_eq!(decode(good).unwrap(), ["8.8.8.8:443".parse().unwrap()]);
        for bad in [
            good.replace("8.8.8.8", "10.0.0.1"),
            good.replace("8.8.8.8", "198.18.12.3"),
            good.replace("8.8.8.8", "::1"),
            good.replace("CDN.example.", "test.example."),
            good.replace(r#"{"name":"cdn.example.","type":1"#,r#"{"name":"cdn.example.","type":5,"data":"test.example."},{"name":"test.example.","type":1"#),
            good.replace("cdn.example.", "unrelated.example."),
            good.replace("\"type\":1", "\"type\":28"),
            good.replace("false", "true"),
            good.replace("Status\":0", "Status\":3"),
            good.replace("test.example.", "other.example."),
        ] {
            assert!(decode(&bad).is_err());
        }
    }
}
