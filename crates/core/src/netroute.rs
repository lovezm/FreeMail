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
