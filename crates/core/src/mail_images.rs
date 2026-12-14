//! 只有用户要求显示某一封信的远程图片时才调用。只下载公网位图，不让网页视图发起请求。
mod public_dns;
use crate::{Error, Result};
use reqwest::{Client, header};
use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};
use url::{Host, Url};

const MAX_BYTES: usize = 2 * 1024 * 1024;
static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

fn blocked() -> Error {
    Error::Invalid("仅支持使用标准网页端口的公网图片地址".into())
}

fn allowed_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let [a, b, c, _] = v.octets();
            !(matches!(a, 0 | 10 | 127 | 224..=255)
                || (a == 100 && (64..128).contains(&b))
                || (a == 169 && b == 254)
                || (a == 172 && (16..32).contains(&b))
                || (a == 192
                    && (b == 168 || (b == 0 && (c == 0 || c == 2)) || (b == 88 && c == 99)))
                || (a == 198 && (b == 18 || b == 19 || (b == 51 && c == 100)))
                || (a == 203 && b == 0 && c == 113))
        }
        IpAddr::V6(v) => {
            let [a, b, ..] = v.segments();
            (0x2000..0x4000).contains(&a)
                && !(a == 0x2001 && (b < 0x0200 || b == 0xdb8))
                && !matches!(a, 0x2002 | 0x3ffe | 0x3fff)
        }
    }
}

fn validate(url: &Url) -> Result<()> {
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.as_str().len() > 8192
    {
        return Err(blocked());
    }
    match url.host().ok_or_else(blocked)? {
        Host::Domain(name) => {
            let name = name.trim_end_matches('.');
            if !name.contains('.')
                || [
                    "localhost",
                    "local",
                    "test",
                    "invalid",
                    "internal",
                    "home",
                    "lan",
                    "home.arpa",
                    "onion",
                ]
                .iter()
                .any(|s| name == *s || name.ends_with(&format!(".{s}")))
            {
                return Err(blocked());
            }
        }
        Host::Ipv4(v) if !allowed_ip(v.into()) => return Err(blocked()),
        Host::Ipv6(v) if !allowed_ip(v.into()) => return Err(blocked()),
        _ => {}
    }
    Ok(())
}

// 解析一次、验证每一条地址并固定到该请求。跳转不能重用上一个请求的校验或 DNS 缓存。
fn pinned_client(host: &str, addrs: &[SocketAddr]) -> Result<Client> {
    if addrs.is_empty() || addrs.iter().any(|s| !allowed_ip(s.ip())) {
        return Err(blocked());
    }
    Client::builder()
        .no_proxy()
        .referer(false)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(12))
        .resolve_to_addrs(host, addrs)
        .build()
        .map_err(|_| Error::Network("图片连接初始化失败".into()))
}
pub async fn load(mut url: Url, public_dns: bool) -> Result<String> {
    let _slot = SLOTS.acquire().await.map_err(|_| Error::Cancelled)?;
    tokio::time::timeout(Duration::from_secs(20), async {
        for _ in 0..=3 {
            validate(&url)?;
            let (host, resolved) = match url.host().ok_or_else(blocked)? {
                Host::Domain(name) => {
                    let port = url.port_or_known_default().unwrap();
                    let addrs = tokio::net::lookup_host((name, port))
                        .await
                        .map_err(|_| Error::Network("图片域名解析失败".into()))?
                        .take(65)
                        .collect::<Vec<_>>();
                    let resolved = if public_dns::should_query(&addrs, public_dns)? {
                        public_dns::resolve(name, port).await?
                    } else {
                        addrs
                    };
                    (name.to_owned(), resolved)
                }
                Host::Ipv4(v) => (
                    v.to_string(),
                    vec![SocketAddr::new(
                        v.into(),
                        url.port_or_known_default().unwrap(),
                    )],
                ),
                Host::Ipv6(v) => (
                    v.to_string(),
                    vec![SocketAddr::new(
                        v.into(),
                        url.port_or_known_default().unwrap(),
                    )],
                ),
            };
            let client = pinned_client(&host, &resolved)?;
            let r = client
                .get(url.clone())
                .header(header::ACCEPT, "image/webp,image/png,image/jpeg,image/gif")
                .send()
                .await
                .map_err(|_| Error::Network("连接图片服务器失败".into()))?;
            if matches!(r.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
                let target = r
                    .headers()
                    .get(header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| url.join(s).ok())
                    .ok_or_else(blocked)?;
                if url.scheme() == "https" && target.scheme() != "https" {
                    return Err(blocked());
                }
                url = target;
                continue;
            }
            return read_image_response(r).await;
        }
        Err(Error::Invalid("图片重定向次数过多".into()))
    })
    .await
    .map_err(|_| Error::Network("加载远程图片超时".into()))?
}

/// 所有下载路径共用流式字节上限；不因为提前收到 Content-Length 就信任对端。
async fn read_image_response(mut r: reqwest::Response) -> Result<String> {
    if !r.status().is_success() {
        return Err(Error::Network("图片服务器未返回图片".into()));
    }
    let mime = r
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|s| s.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if !matches!(
        mime.as_str(),
        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
    ) {
        return Err(Error::Invalid("不支持此图片类型".into()));
    }
    let too_big = || Error::Invalid("图片超过 2 MiB，已跳过".into());
    if r.content_length().is_some_and(|n| n > MAX_BYTES as u64) {
        return Err(too_big());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = r
        .chunk()
        .await
        .map_err(|_| Error::Network("图片未接收完整".into()))?
    {
        if chunk.len() > MAX_BYTES - bytes.len() {
            return Err(too_big());
        }
        bytes.extend_from_slice(&chunk);
    }
    crate::imap::inline::raster_data(&mime, &bytes)
        .ok_or_else(|| Error::Invalid("图片格式或尺寸不符合要求".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn 拒绝非公网与伪装地址并核对整组解析() {
        for ip in [
            "192.168.1.1",
            "127.0.0.1",
            "169.254.169.254",
            "0.0.0.0",
            "100.127.0.1",
            "172.31.0.1",
            "198.19.255.1",
            "224.0.0.1",
            "::1",
            "::ffff:8.8.8.8",
            "fc00::1",
            "fe80::1",
            "2002:7f00::1",
            "2001:db8::1",
            "64:ff9b::1",
        ] {
            assert!(!allowed_ip(ip.parse().unwrap()), "{ip}");
        }
        assert!(allowed_ip("8.8.8.8".parse().unwrap()));
        assert!(allowed_ip("2606:4700:4700::1111".parse().unwrap()));
        for raw in [
            "http://0x7f000001/a",
            "http://127.1",
            "http://[::1]/",
            "http://printer.local./card",
            "http://intranet/img",
            "https://user@img.example.org/a",
            "http://img.example.org:8080/i",
            "file:///tmp/i",
        ] {
            assert!(validate(&Url::parse(raw).unwrap()).is_err(), "{raw}");
        }
        assert!(
            pinned_client(
                "public.example.org",
                &[
                    "8.8.8.8:443".parse().unwrap(),
                    "127.0.0.1:443".parse().unwrap()
                ]
            )
            .is_err()
        );
        assert!(pinned_client("public.example.org", &[]).is_err());
    }

    // 通过完整的生产 DNS/连接、TLS、响应和位图检查；手动触发，不发送任何邮箱或账号数据。
    #[tokio::test]
    #[ignore = "需显式执行：联网获取 W3C 公开图片；仅在代理虚拟地址时允许公共 DNS 重试"]
    async fn 官方公网位图端到端() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let sample = Url::parse("https://www.w3.org/Icons/valid-html401.png").unwrap();
        let data = match load(sample.clone(), false).await {
            Ok(data) => data,
            Err(Error::ImageDns) => {
                println!("系统 DNS：保留网段，未请求图片；单独启用公共 DNS 再测。");
                load(sample, true).await.unwrap()
            }
            Err(other) => panic!("系统 DNS 图片请求失败：{other}"),
        };
        let bytes = STANDARD
            .decode(data.strip_prefix("data:image/png;base64,").unwrap())
            .unwrap();
        assert!(!bytes.is_empty() && bytes.len() <= MAX_BYTES);
        println!("image/png：{} 字节", bytes.len());
    }

    // 这些字节仅送入与公网请求相同的响应处理，不向生产域名校验/连接注入任何例外。
    async fn serve_response(headers: &str, body: Vec<u8>) -> reqwest::Response {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let headers = format!("HTTP/1.1 200 OK\r\n{headers}Connection: close\r\n\r\n");
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            let _ = sock.read(&mut request).await;
            sock.write_all(headers.as_bytes()).await.unwrap();
            let _ = sock.write_all(&body).await; // 超限客户端可提前断开
        });
        Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!("http://{addr}/test"))
            .send()
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn 离线真实响应只接受完整匹配的位图() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGPQSpkAAAHaAR/7nIohAAAAAElFTkSuQmCC";
        let png = STANDARD.decode(PNG).unwrap();
        let good = serve_response("Content-Type: image/png; charset=binary\r\n", png.clone()).await;
        assert_eq!(
            read_image_response(good).await.unwrap(),
            format!("data:image/png;base64,{PNG}")
        );
        // 服务器把 png 说成 jpeg：按内容给出 image/png
        let mislabeled = serve_response("Content-Type: image/jpeg\r\n", png.clone()).await;
        assert_eq!(
            read_image_response(mislabeled).await.unwrap(),
            format!("data:image/png;base64,{PNG}")
        );
        for (header, bytes) in [
            ("image/svg+xml", b"<svg/>".to_vec()),
            ("image/png", b"not a png".to_vec()),
            ("text/html", png.clone()),
        ] {
            let r = serve_response(&format!("Content-Type: {header}\r\n"), bytes).await;
            assert!(read_image_response(r).await.is_err());
        }
        let short = serve_response(
            &format!(
                "Content-Type: image/png\r\nContent-Length: {}\r\n",
                png.len() + 1
            ),
            png,
        )
        .await;
        assert!(
            read_image_response(short)
                .await
                .unwrap_err()
                .to_string()
                .contains("完整")
        );
    }
    #[tokio::test]
    async fn 离线上限同时覆盖声明长度和无长度流式响应() {
        let oversized = MAX_BYTES + 1;
        let declared = serve_response(
            &format!("Content-Type: image/png\r\nContent-Length: {oversized}\r\n"),
            vec![],
        )
        .await;
        assert!(
            read_image_response(declared)
                .await
                .unwrap_err()
                .to_string()
                .contains("2 MiB")
        );
        let stream = serve_response("Content-Type: image/png\r\n", vec![0; oversized]).await;
        assert!(
            read_image_response(stream)
                .await
                .unwrap_err()
                .to_string()
                .contains("2 MiB")
        );
    }
}
