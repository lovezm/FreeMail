use base64::{Engine as _, engine::general_purpose::STANDARD};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};

use super::*;

async fn server<F, Fut>(interaction: F) -> (u16, JoinHandle<()>)
where
    F: FnOnce(TcpStream) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let done = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        interaction(socket).await;
    });
    (port, done)
}

async fn report(port: u16, security: ImapSecurity, allow_invalid: bool) -> ConnTestReport {
    let ep = SmtpEndpoint {
        host: "127.0.0.1".into(),
        port,
        security,
    };
    run_handshake(&ep, allow_invalid).await.unwrap()
}

async fn command<S: AsyncRead + Unpin>(reader: &mut BufReader<S>, expected: &[u8]) {
    let mut line = Vec::new();
    reader.read_until(b'\n', &mut line).await.unwrap();
    assert_eq!(line, expected);
}

async fn greet<S: AsyncRead + AsyncWrite + Unpin>(peer: &mut BufReader<S>, capabilities: &[u8]) {
    peer.write_all(b"220 local.test SMTP\r\n").await.unwrap();
    command(peer, EHLO).await;
    peer.write_all(capabilities).await.unwrap();
}

fn local_tls() -> TlsAcceptor {
    // 仅测试用的自签名证书，对应公开的全零 Ed25519 种子；无外部工具或真实密钥依赖。
    let cert = STANDARD
        .decode(concat!(
            "MIIBNzCB6qADAgECAhQ8M3n7kOGQb6eo6JB7uJq265/LnzAFBgMrZXAwFDESMBAGA1UEAwwJbG9j",
            "YWxob3N0MB4XDTI2MTEzMDIzMTEyN1oXDTQ2MTEyNTIzMTEyN1owFDESMBAGA1UEAwwJbG9jYWxo",
            "b3N0MCowBQYDK2VwAyEAO2onvM62pC1io6jQKm8Nc2UyFXcd4kOmOsBIoYtZ2imjTjBMMB0GA1Ud",
            "DgQWBBSMMMl+f9VGDOO5YttM11h57s2KvTAPBgNVHRMBAf8EBTADAQH/MBoGA1UdEQQTMBGCCWxv",
            "Y2FsaG9zdIcEfwAAATAFBgMrZXADQQDzqS9Dy60ypPkLs/uqw1gY6wVQCMvZ3Xj6QFvRVscWRiI/",
            "RObLITjhsX3v/K0sS5/bYcYK/AuSsU6ZZhMhIYYJ"
        ))
        .unwrap();
    let mut key = vec![
        0x30, 0x2e, 2, 1, 0, 0x30, 5, 6, 3, 0x2b, 0x65, 0x70, 4, 0x22, 4, 0x20,
    ];
    key.resize(48, 0);
    let config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(cert)],
            PrivatePkcs8KeyDer::from(key).into(),
        )
        .unwrap();
    TlsAcceptor::from(std::sync::Arc::new(config))
}

#[tokio::test]
async fn 明文与直连加密只握手不登录不发信() {
    for security in [ImapSecurity::None, ImapSecurity::Tls] {
        let (port, done) = server(move |tcp| async move {
            let stream: BoxStream = if security == ImapSecurity::Tls {
                Box::new(local_tls().accept(tcp).await.unwrap())
            } else {
                Box::new(tcp)
            };
            let mut peer = BufReader::new(stream);
            greet(&mut peer, b"250-local.test\r\n250 AUTH PLAIN LOGIN\r\n").await;
            command(&mut peer, b"QUIT\r\n").await;
        })
        .await;
        let r = report(port, security, true).await;
        assert!(r.ok, "{r:?}");
        assert_eq!(r.steps.last().unwrap().stage, Stage::Greeting);
        assert!(r.folders.is_empty());
        done.await.unwrap();
    }
}

#[tokio::test]
async fn 升级后重新握手且使用加密后的应答判定结果() {
    for reject_ehlo in [false, true] {
        let (port, done) = server(move |tcp| async move {
            let mut peer = BufReader::new(tcp);
            greet(&mut peer, b"250-local.test\r\n250 sTaRtTlS\r\n").await;
            command(&mut peer, b"STARTTLS\r\n").await;
            peer.write_all(b"220 ready\r\n").await.unwrap();
            let mut secured = BufReader::new(local_tls().accept(peer.into_inner()).await.unwrap());
            command(&mut secured, EHLO).await;
            if reject_ehlo {
                secured.write_all(b"550 refused\r\n").await.unwrap();
            } else {
                secured.write_all(b"250 ok\r\n").await.unwrap();
                command(&mut secured, b"QUIT\r\n").await;
            }
        })
        .await;
        let r = report(port, ImapSecurity::StartTls, true).await;
        assert_eq!(r.ok, !reject_ehlo, "{r:?}");
        assert_eq!(r.steps.last().unwrap().stage, Stage::Tls);
        done.await.unwrap();
    }
}

#[tokio::test]
async fn 自签名未经明确同意会失败() {
    let (port, done) = server(|tcp| async move {
        assert!(local_tls().accept(tcp).await.is_err());
    })
    .await;
    let r = report(port, ImapSecurity::Tls, false).await;
    assert!(!r.ok);
    assert_eq!(r.failure, Some(ConnFailureKind::Tls));
    done.await.unwrap();
}

#[tokio::test]
async fn 缺少升级能力或服务端拒绝或伪造成功都不退回明文() {
    for (capabilities, upgrade) in [
        (
            "250-local.test mentions STARTTLS\r\n250 not-starttls\r\n",
            None,
        ),
        (
            "250-local.test\r\n250 STARTTLS\r\n",
            Some("454 unavailable\r\n"),
        ),
        (
            "250-local.test\r\n250 STARTTLS\r\n",
            Some("220 ok\r\n250 unencrypted\r\n"),
        ),
    ] {
        let (port, done) = server(move |tcp| async move {
            let mut peer = BufReader::new(tcp);
            greet(&mut peer, capabilities.as_bytes()).await;
            if let Some(s) = upgrade {
                command(&mut peer, b"STARTTLS\r\n").await;
                peer.write_all(s.as_bytes()).await.unwrap();
            }
        })
        .await;
        let r = report(port, ImapSecurity::StartTls, false).await;
        assert!(!r.ok);
        assert_eq!(r.steps.last().unwrap().stage, Stage::Tls);
        done.await.unwrap();
    }
}

#[tokio::test]
async fn 对错协议与异常多行或超长问候报错() {
    for greeting in [
        b"* OK IMAP4rev1\r\n".to_vec(),
        b"220-hello\r\n250 ok\r\n".to_vec(),
        b"220-too many lines\r\n".repeat(65),
        vec![b'x'; 512],
    ] {
        let (port, done) = server(move |mut tcp| async move {
            tcp.write_all(&greeting).await.unwrap();
        })
        .await;
        let r = report(port, ImapSecurity::None, false).await;
        assert_eq!(r.failure, Some(ConnFailureKind::Protocol));
        assert_eq!(r.steps.last().unwrap().stage, Stage::Greeting);
        done.await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn 即使不关闭连接也有回复时限() {
    let (ours, _silent_peer) = tokio::io::duplex(1024);
    let mut peer = BufReader::new(Box::new(ours) as BoxStream);
    let err = exchange(&mut peer, None, Stage::Greeting)
        .await
        .unwrap_err();
    assert_eq!(err.kind, ConnFailureKind::Network);
}

use super::submission::{draft, submit};
use crate::{Error, imap::conn::ImapAuth};

fn test_auth(mech: &str) -> ImapAuth {
    if mech == "XOAUTH2" {
        ImapAuth::XOAuth2 {
            user: "a@example.test".into(),
            access_token: "test-access".into(),
        }
    } else {
        ImapAuth::Password {
            user: "a@example.test".into(),
            password: "test-password".into(),
        }
    }
}

fn plain_endpoint(port: u16) -> SmtpEndpoint {
    SmtpEndpoint {
        host: "127.0.0.1".into(),
        port,
        security: ImapSecurity::None,
    }
}

#[derive(Copy, Clone)]
enum Final {
    Confirm,
    Reject,
    Lost,
    BadAuth,
}

async fn local_submit(mech: &'static str, outcome: Final, encrypted: bool) -> crate::Result<()> {
    let (port, done) = server(move |tcp| async move {
        let caps = format!("250-local.test\r\n250 AUTH {mech}\r\n");
        let mut peer: Peer = if encrypted {
            let mut plain = BufReader::new(tcp);
            // 加密前声明错误的登录方式，验证它不会被沿用。
            greet(
                &mut plain,
                b"250-local.test\r\n250-AUTH wrong\r\n250 STARTTLS\r\n",
            )
            .await;
            command(&mut plain, b"STARTTLS\r\n").await;
            plain.write_all(b"220 upgrade\r\n").await.unwrap();
            let tls = local_tls().accept(plain.into_inner()).await.unwrap();
            let mut peer = BufReader::new(Box::new(tls) as BoxStream);
            command(&mut peer, EHLO).await;
            peer.write_all(caps.as_bytes()).await.unwrap();
            peer
        } else {
            let mut peer = BufReader::new(Box::new(tcp) as BoxStream);
            greet(&mut peer, caps.as_bytes()).await;
            peer
        };
        command(&mut peer, format!("AUTH {mech}\r\n").as_bytes()).await;
        let expected = match mech {
            "PLAIN" => vec![b"\0a@example.test\0test-password".as_slice()],
            "LOGIN" => vec![b"a@example.test".as_slice(), b"test-password".as_slice()],
            "XOAUTH2" => vec![b"user=a@example.test\x01auth=Bearer test-access\x01\x01".as_slice()],
            _ => unreachable!(),
        };
        for item in expected {
            peer.write_all(b"334 continue\r\n").await.unwrap();
            command(
                &mut peer,
                format!("{}\r\n", STANDARD.encode(item)).as_bytes(),
            )
            .await;
        }
        if matches!(outcome, Final::BadAuth) {
            peer.write_all(b"535 rejected test-password\r\n")
                .await
                .unwrap();
            return;
        }
        peer.write_all(b"235 logged in\r\n").await.unwrap();
        command(&mut peer, b"MAIL FROM:<a@example.test>\r\n").await;
        peer.write_all(b"250 ok\r\n").await.unwrap();
        command(&mut peer, b"RCPT TO:<b@example.test>\r\n").await;
        peer.write_all(b"251 accepted\r\n").await.unwrap();
        command(&mut peer, b"DATA\r\n").await;
        peer.write_all(b"354 send body\r\n").await.unwrap();
        let mut mime = Vec::new();
        loop {
            let mut line = Vec::new();
            assert!(peer.read_until(b'\n', &mut line).await.unwrap() > 0);
            if line == b".\r\n" {
                break;
            }
            if line.starts_with(b"..") {
                line.remove(0);
            }
            mime.extend(line);
        }
        let parsed = mail_parser::MessageParser::default().parse(&mime).unwrap();
        assert_eq!(parsed.subject(), Some("测试主题"));
        assert_eq!(
            parsed.body_text(0).unwrap().trim_end(),
            "hello\r\n.\r\n.last line"
        );
        match outcome {
            Final::Confirm => {
                peer.write_all(b"250 queued\r\n").await.unwrap();
                command(&mut peer, b"QUIT\r\n").await;
            }
            Final::Reject => peer.write_all(b"552 rejected\r\n").await.unwrap(),
            Final::Lost => {}
            Final::BadAuth => unreachable!(),
        }
    })
    .await;
    let mut ep = plain_endpoint(port);
    if encrypted {
        ep.security = ImapSecurity::StartTls;
    }
    let m = draft(
        "a@example.test",
        "b@example.test",
        "测试主题",
        "hello\r.\n.last line",
    )
    .unwrap();
    let result = submit(&ep, true, &test_auth(mech), &m).await;
    done.await.unwrap();
    result
}

#[tokio::test]
async fn 密码和微软授权均可提交且正确处理点号与中文主题() {
    for mech in ["PLAIN", "LOGIN", "XOAUTH2"] {
        local_submit(mech, Final::Confirm, mech == "XOAUTH2")
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn 区分认证失败末端拒绝与提交后状态未知() {
    let err = local_submit("PLAIN", Final::BadAuth, false)
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Auth(_)));
    assert!(!err.to_string().contains("test-password"));
    let err = local_submit("PLAIN", Final::Reject, false)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("未受理") && err.to_string().contains("552"));
    let err = local_submit("PLAIN", Final::Lost, false).await.unwrap_err();
    assert!(err.to_string().contains("状态未知"));
}

#[test]
fn 发件前拦截头换行多收件人和超长正文() {
    let from = "a@example.test";
    for to in [
        "a@example.test,b@example.test",
        "b@example.test\r\nBcc: c@example.test",
        "nobody",
    ] {
        assert!(draft(from, to, "主题", "正文").is_err());
    }
    assert!(draft(from, "b@example.test", "主题\r\nX-Test: yes", "正文").is_err());
    assert!(draft(from, "b@example.test", "主题", &"a".repeat(1024 * 1024 + 1)).is_err());
}

#[tokio::test]
async fn 禁止远程明文及通过代理向回环地址发送明文凭据() {
    let draft = draft("a@example.test", "b@example.test", "主题", "正文").unwrap();
    let mut ep = plain_endpoint(25);
    let auth = test_auth("PLAIN");
    ep.host = "192.0.2.1".into();
    assert!(matches!(
        submit(&ep, false, &auth, &draft).await,
        Err(Error::Invalid(_))
    ));
    ep.host = "127.0.0.1".into();
    let r = crate::netroute::with_proxy(
        Some("http://127.0.0.1:1"),
        submit(&ep, false, &auth, &draft),
    )
    .await;
    assert!(matches!(r, Err(Error::Invalid(_))));
}
