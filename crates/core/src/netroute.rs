//! 单次收信的网络路由。直连不读取环境代理；启用代理时，代理失败即失败。
//! scope 不跨 tokio::spawn 继承：在每个账号任务内部调用 with_proxy。
use std::{future::Future, io, sync::Arc};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use percent_encoding::percent_decode_str;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
use tokio_socks::tcp::Socks5Stream;
use url::Url;

use crate::{Error, Result};

struct Route {
    url: Url,
    auth: Option<(String, String)>,
    client: reqwest::Client,
}
tokio::task_local! { static ROUTE: Option<Arc<Route>>; }

fn invalid() -> Error {
    Error::Invalid("请输入 HTTP 或 SOCKS5 代理地址，例如 socks5://127.0.0.1:1080；如需认证请同时填写用户名和密码".into())
}

fn parse(raw: &str) -> Result<(Url, Option<(String, String)>)> {
    if raw.len() > 8192 || raw.chars().any(char::is_control) {
        return Err(invalid());
    }
    let mut url = Url::parse(raw.trim()).map_err(|_| invalid())?;
    if !matches!(url.scheme(), "http" | "socks5" | "socks5h")
        || url.host_str().is_none()
        || !matches!(url.path(), "" | "/")
        || url.fragment().is_some()
        || url.query().is_some()
        || url.port() == Some(0)
    {
        return Err(invalid());
    }
    if url.scheme() == "socks5" {
        url.set_scheme("socks5h").map_err(|_| invalid())?;
    }
    // SOCKS 是 URL 库的非特殊 scheme，先统一主机，再以 HTTP transport 使用的
    // URI 解析器核对。避免一个 transport 接受、另一个忽略无效代理并意外直连。
    let canonical = url::Host::parse(url.host_str().ok_or_else(invalid)?).map_err(|_| invalid())?;
    url.set_host(Some(&canonical.to_string()))
        .map_err(|_| invalid())?;
    url.as_str().parse::<::http::Uri>().map_err(|_| invalid())?;
    let auth = if url.username().is_empty() && url.password().is_none() {
        None
    } else {
        let decode = |s: &str| {
            percent_decode_str(s)
                .decode_utf8()
                .map(|s| s.into_owned())
                .map_err(|_| invalid())
        };
        let user = decode(url.username())?;
        let pass = decode(url.password().ok_or_else(invalid)?)?;
        if user.is_empty()
            || pass.is_empty()
            || user.chars().chain(pass.chars()).any(char::is_control)
            || (url.scheme() == "http" && user.contains(':'))
            || (url.scheme() == "socks5h" && (user.len() > 255 || pass.len() > 255))
        {
            return Err(invalid());
        }
        Some((user, pass))
    };
    Ok((url, auth))
}

pub fn validate_proxy(raw: &str) -> Result<()> {
    parse(raw).map(|_| ())
}

/// 核对一个代理地址并整理成统一的写法：同一个代理不管原来怎么写，整理后是同一个字符串。
pub fn canonical_proxy(raw: &str) -> Result<String> {
    let (mut url, auth) = parse(raw)?;
    // 末尾带不带斜杠是一回事；SOCKS 不写端口就是 1080（HTTP 的 80 由 URL 库自己省掉）
    url.set_path("");
    if url.scheme() == "socks5h" && url.port().is_none() {
        url.set_port(Some(1080)).map_err(|_| invalid())?;
    }
    if let Some((user, pass)) = &auth {
        // 用户名和密码先解码再交给 URL 库重新编码，免得同一对凭据有两种写法。
        // URL 库把 % 当成已经编码过的，不会再编码它：先换成 %25，不然密码里的 %41
        // 下次读出来就成了 A
        let encode = |text: &str| text.replace('%', "%25");
        url.set_username(&encode(user)).map_err(|_| invalid())?;
        url.set_password(Some(&encode(pass))).map_err(|_| invalid())?;
    }
    let canonical = String::from(url);
    // 存下的地址读回来必须还是同一个代理、同一对凭据
    match parse(&canonical) {
        Ok((again, again_auth)) if again_auth == auth && again.host_str().is_some() => Ok(canonical),
        _ => Err(invalid()),
    }
}

/// 代理地址里可以拿出来显示的部分，不含密码。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyParts {
    /// `http` 或 `socks5`
    pub scheme: &'static str,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
}

pub fn proxy_parts(raw: &str) -> Result<ProxyParts> {
    let (url, auth) = parse(raw)?;
    let http = url.scheme() == "http";
    Ok(ProxyParts {
        scheme: if http { "http" } else { "socks5" },
        host: url.host_str().ok_or_else(invalid)?.to_owned(),
        port: url.port().unwrap_or(if http { 80 } else { 1080 }),
        username: auth.map(|(user, _)| user),
    })
}

pub async fn with_proxy<T>(
    raw: Option<&str>,
    future: impl Future<Output = Result<T>>,
) -> Result<T> {
    let route = match raw {
        None => None,
        Some(raw) => {
            let (url, auth) = parse(raw)?;
            let client = crate::http::build_client(Some(&url))?;
            Some(Arc::new(Route { url, auth, client }))
        }
    };
    ROUTE.scope(route, future).await
}

pub(crate) fn proxy_enabled() -> bool {
    ROUTE.try_with(|r| r.is_some()).unwrap_or(false)
}

pub(crate) fn http_client(direct: &reqwest::Client) -> reqwest::Client {
    ROUTE
        .try_with(|r| r.as_ref().map(|r| r.client.clone()))
        .ok()
        .flatten()
        .unwrap_or_else(|| direct.clone())
}

pub(crate) async fn connect(host: &str, port: u16) -> io::Result<TcpStream> {
    let Some(route) = ROUTE.try_with(Clone::clone).unwrap_or_default() else {
        return TcpStream::connect((host, port)).await;
    };
    let proxy_host = route
        .url
        .host_str()
        .expect("validated proxy")
        .trim_start_matches('[')
        .trim_end_matches(']');
    let is_http = route.url.scheme() == "http";
    let proxy_port = route.url.port().unwrap_or(if is_http { 80 } else { 1080 });
    let mut socket = TcpStream::connect((proxy_host, proxy_port)).await?;
    // 只允许主机，不让非法服务器名变成 CONNECT 的第二个头或请求。
    let host = url::Host::parse(host.trim_start_matches('[').trim_end_matches(']'))
        .or_else(|_| {
            host.trim_start_matches('[')
                .trim_end_matches(']')
                .parse::<std::net::Ipv6Addr>()
                .map(url::Host::Ipv6)
                .map_err(|_| ())
        })
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "邮件服务器主机名无效"))?;
    if is_http {
        let target = format!("{host}:{port}");
        let mut request = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
        if let Some((user, pass)) = &route.auth {
            request.push_str("Proxy-Authorization: Basic ");
            request.push_str(&STANDARD.encode(format!("{user}:{pass}")));
            request.push_str("\r\n");
        }
        request.push_str("\r\n");
        socket.write_all(request.as_bytes()).await?;
        // 不使用带预读的 reader，以免吞掉隧道中紧随响应头的 IMAP 欢迎行。
        let mut head = Vec::new();
        while head.len() < 16 * 1024 {
            head.push(socket.read_u8().await?);
            if head.ends_with(b"\r\n\r\n") {
                let line = head.split(|&b| b == b'\r').next().unwrap_or_default();
                let mut fields = line.split(|&b| b == b' ');
                if matches!(fields.next(), Some(b"HTTP/1.0" | b"HTTP/1.1"))
                    && matches!(fields.next(), Some([b'2', b'0'..=b'9', b'0'..=b'9']))
                {
                    return Ok(socket);
                }
                return Err(io::Error::other(
                    "HTTP 代理拒绝建立隧道，请检查地址、权限或代理凭据",
                ));
            }
        }
        Err(io::Error::other("HTTP 代理响应头过长"))
    } else {
        let target: tokio_socks::TargetAddr<'_> = match &host {
            url::Host::Domain(d) => tokio_socks::TargetAddr::Domain(d.as_str().into(), port),
            url::Host::Ipv4(ip) => tokio_socks::TargetAddr::Ip((*ip, port).into()),
            url::Host::Ipv6(ip) => tokio_socks::TargetAddr::Ip((*ip, port).into()),
        };
        let tunnel = match &route.auth {
            Some((user, pass)) => {
                Socks5Stream::connect_with_password_and_socket(socket, target, user, pass).await
            }
            None => Socks5Stream::connect_with_socket(socket, target).await,
        };
        tunnel
            .map(Socks5Stream::into_inner)
            .map_err(|_| io::Error::other("SOCKS5 隧道连接失败，请检查目标服务器和代理凭据"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{HttpClient, ReqwestClient};
    use tokio::net::TcpListener;

    async fn listener() -> (TcpListener, u16) {
        let l = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = l.local_addr().unwrap().port();
        (l, port)
    }

    async fn read_headers(socket: &mut TcpStream) -> String {
        let mut bytes = Vec::new();
        while !bytes.ends_with(b"\r\n\r\n") && bytes.len() < 16_384 {
            bytes.push(socket.read_u8().await.unwrap());
        }
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn validates_url_and_never_echoes_proxy_secrets() {
        for url in [
            "http://127.0.0.1:3128",
            "socks5h://[::1]:1080",
            "socks5://u:p%40ss@localhost:1080",
        ] {
            validate_proxy(url).unwrap();
        }
        for url in [
            "",
            "http://x:0",
            "https://localhost",
            "ftp://x",
            "socks5://user@x",
            "socks5://x/p",
            "http://x?q=password",
            "http://x/#password",
            "http://u:pass%0dword@x",
        ] {
            let err = validate_proxy(url).unwrap_err().to_string();
            assert!(!err.contains(url) || url.is_empty());
            assert!(!err.contains("password"));
        }
    }
    #[test]
    fn 同一个代理的不同写法整理成同一个字符串且显示部分不含密码() {
        let a = canonical_proxy("socks5://us-er:p%40ss@Proxy.Example:1080").unwrap();
        // 密码里没编码的 @：以最后一个 @ 为界，前面都算凭据
        let b = canonical_proxy("socks5h://us%2Der:p@ss@proxy.example:1080/").unwrap();
        let c = canonical_proxy("socks5h://us%2Der:p%40ss@proxy.example:1080").unwrap();
        assert_eq!((&a, &a), (&b, &c));
        validate_proxy(&a).unwrap();
        assert_eq!(canonical_proxy(&a).unwrap(), a, "整理过的再整理不变");
        assert_eq!(
            proxy_parts(&a).unwrap(),
            ProxyParts { scheme: "socks5", host: "proxy.example".into(), port: 1080, username: Some("us-er".into()) }
        );
        assert_eq!(
            proxy_parts("http://127.0.0.1").unwrap(),
            ProxyParts { scheme: "http", host: "127.0.0.1".into(), port: 80, username: None }
        );
        assert_eq!(canonical_proxy("http://127.0.0.1:80").unwrap(), canonical_proxy("http://127.0.0.1").unwrap());
        assert_eq!(canonical_proxy("socks5://127.0.0.1").unwrap(), "socks5h://127.0.0.1:1080");
    }

    #[test]
    fn 凭据里的百分号整理后原样保留() {
        // 解码后是 p%41ss、ab%ffcd、100%：整理后再读出来必须还是这几个字
        for (raw, user, pass) in [
            ("socks5://user:p%2541ss@1.2.3.4:1080", "user", "p%41ss"),
            ("socks5://user:ab%25ffcd@1.2.3.4:1080", "user", "ab%ffcd"),
            ("http://u%25x:100%25@1.2.3.4:8080", "u%x", "100%"),
        ] {
            let canonical = canonical_proxy(raw).unwrap();
            assert_eq!(canonical_proxy(&canonical).unwrap(), canonical, "整理过的再整理不变");
            let (_, auth) = parse(&canonical).unwrap();
            assert_eq!(auth, Some((user.into(), pass.into())), "{raw} -> {canonical}");
        }
    }

    #[tokio::test]
    async fn imap_http_connect_uses_domain_and_auth_without_consuming_greeting() {
        let (l, port) = listener().await;
        let proxy = tokio::spawn(async move {
            let (mut sock, _) = l.accept().await.unwrap();
            let headers = read_headers(&mut sock).await;
            assert!(headers.starts_with(
                "CONNECT mailbox.invalid:993 HTTP/1.1\r\nHost: mailbox.invalid:993\r\n"
            ));
            assert!(headers.contains(&format!(
                "Proxy-Authorization: Basic {}",
                STANDARD.encode("user:p@ss")
            )));
            sock.write_all(b"HTTP/1.1 200 OK\r\n\r\n* OK")
                .await
                .unwrap();
        });
        with_proxy(
            Some(&format!("http://user:p%40ss@127.0.0.1:{port}")),
            async {
                let mut socket = connect("mailbox.invalid", 993).await?;
                let mut greeting = [0; 4];
                socket.read_exact(&mut greeting).await?;
                assert_eq!(&greeting, b"* OK");
                Ok(())
            },
        )
        .await
        .unwrap();
        proxy.await.unwrap();
    }
    #[tokio::test]
    async fn socks5_domain_resolution_and_credentials_are_sent_to_proxy() {
        let (l, port) = listener().await;
        let proxy = tokio::spawn(async move {
            let (mut sock, _) = l.accept().await.unwrap();
            assert_eq!(sock.read_u8().await.unwrap(), 5);
            let mut methods = vec![0; sock.read_u8().await.unwrap() as usize];
            sock.read_exact(&mut methods).await.unwrap();
            assert!(methods.contains(&2));
            sock.write_all(&[5, 2]).await.unwrap();
            let mut auth = [0; 11];
            sock.read_exact(&mut auth).await.unwrap();
            assert_eq!(&auth, b"\x01\x04user\x04p@ss");
            sock.write_all(&[1, 0]).await.unwrap();
            let mut req = [0; 5];
            sock.read_exact(&mut req).await.unwrap();
            assert_eq!(&req[..4], &[5, 1, 0, 3]);
            let mut target = vec![0; req[4] as usize];
            sock.read_exact(&mut target).await.unwrap();
            assert_eq!(target, b"mailbox.invalid");
            assert_eq!(sock.read_u16().await.unwrap(), 993);
            sock.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 1, 42])
                .await
                .unwrap();
        });
        with_proxy(
            Some(&format!("socks5://user:p%40ss@127.0.0.1:{port}")),
            async {
                assert_eq!(connect("mailbox.invalid", 993).await?.read_u8().await?, 42);
                Ok(())
            },
        )
        .await
        .unwrap();
        proxy.await.unwrap();
    }

    #[tokio::test]
    async fn reqwest_token_graph_and_mail_tcp_share_only_their_scoped_proxy() {
        let (l, port) = listener().await;
        let (direct, direct_port) = listener().await;
        let target = format!("127.0.0.1:{direct_port}");
        let proxy = tokio::spawn(async move {
            for host in ["login.invalid:443", "graph.invalid:443", target.as_str()] {
                let (mut sock, _) = l.accept().await.unwrap();
                let headers = read_headers(&mut sock).await;
                assert!(headers.starts_with(&format!("CONNECT {host} HTTP/1.1\r\n")));
                assert!(!headers.contains("secret-token"));
                sock.write_all(b"HTTP/1.1 407 Denied\r\nContent-Length: 0\r\n\r\n")
                    .await
                    .unwrap();
            }
        });
        let direct_check = tokio::spawn(async move {
            let (mut conn, _) = direct.accept().await.unwrap();
            assert_eq!(conn.read_u8().await.unwrap(), 77);
        });
        let http = ReqwestClient::new().unwrap();
        let raw = format!("http://127.0.0.1:{port}");
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let (a, b) = tokio::join!(
                with_proxy(Some(&raw), async {
                    assert!(
                        http.post_form("https://login.invalid/token", &[("value", "secret-token")])
                            .await
                            .is_err()
                    );
                    assert!(
                        http.get_bearer("https://graph.invalid/page", "secret-token")
                            .await
                            .is_err()
                    );
                    assert!(connect("127.0.0.1", direct_port).await.is_err());
                    Ok(())
                }),
                with_proxy(None, async {
                    connect("127.0.0.1", direct_port)
                        .await?
                        .write_u8(77)
                        .await?;
                    Ok(())
                })
            );
            a.unwrap();
            b.unwrap();
            proxy.await.unwrap();
            direct_check.await.unwrap();
        })
        .await
        .expect("本地代理未收到预期的三类请求");
    }
}
