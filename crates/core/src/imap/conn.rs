//! 建立 IMAP 连接并登录。这是唯一打开 IMAP 网络连接的地方。

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_imap::{Authenticator, Client, Session};
use futures::TryStreamExt;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::client::danger::{
    HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
};
use tokio_rustls::rustls::crypto::{self, CryptoProvider};
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tokio_rustls::rustls::{self, ClientConfig, DigitallySignedStruct, SignatureScheme};

use crate::imap::utf7;
use crate::model::ImapSecurity;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
/// 正常的服务器在连接建立后立刻发问候，等这么久还没有就可以断定配置不对。
const GREETING_TIMEOUT: Duration = Duration::from_secs(8);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// 连接所用的字节流。统一成一个类型后，加密、明文、将来的代理都走同一套代码。
pub trait SessionStream: AsyncRead + AsyncWrite + Unpin + Send + fmt::Debug {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + fmt::Debug> SessionStream for T {}

pub type BoxStream = Box<dyn SessionStream>;
pub type ImapSession = Session<BoxStream>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImapEndpoint {
    pub host: String,
    pub port: u16,
    pub security: ImapSecurity,
    /// 接受无法验证的证书（自建服务器的自签名证书）
    pub accept_invalid_certs: bool,
}

#[derive(Clone)]
pub enum ImapAuth {
    Password { user: String, password: String },
    XOAuth2 { user: String, access_token: String },
}

// 手写 Debug，避免密码和令牌被打进日志
impl fmt::Debug for ImapAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImapAuth::Password { user, .. } => write!(f, "Password({user})"),
            ImapAuth::XOAuth2 { user, .. } => write!(f, "XOAuth2({user})"),
        }
    }
}

/// 建立连接的各个阶段，按发生的先后汇报。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Connect,
    Tls,
    Greeting,
    Login,
    List,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnFailureKind {
    /// 连不上、断开、超时
    Network,
    /// 加密握手或证书问题
    Tls,
    /// 服务器明确拒绝了凭据
    Auth,
    /// 服务器的应答不符合预期
    Protocol,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnFailure {
    pub stage: Stage,
    pub kind: ConnFailureKind,
    /// 给用户看的说明
    pub message: String,
}

impl ConnFailure {
    pub(crate) fn new(stage: Stage, kind: ConnFailureKind, message: impl Into<String>) -> Self {
        Self {
            stage,
            kind,
            message: message.into(),
        }
    }
}

impl From<ConnFailure> for crate::Error {
    fn from(failure: ConnFailure) -> Self {
        match failure.kind {
            ConnFailureKind::Network => crate::Error::Network(failure.message),
            ConnFailureKind::Auth => crate::Error::Auth(failure.message),
            ConnFailureKind::Tls | ConnFailureKind::Protocol => {
                crate::Error::Protocol(failure.message)
            }
        }
    }
}

/// 仅允许向直接连接的环回 IP 明文登录。名字可能经 DNS 指向外部，代理表示另一个网络。
pub(crate) fn direct_loopback(host: &str) -> bool {
    !crate::netroute::proxy_enabled()
        && host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// 连接并登录。每完成一个阶段调用一次 `on_stage`，参数是阶段和它的耗时。
pub async fn connect(
    endpoint: &ImapEndpoint,
    auth: &ImapAuth,
    mut on_stage: impl FnMut(Stage, Duration),
) -> Result<ImapSession, ConnFailure> {
    if endpoint.security == ImapSecurity::None && !direct_loopback(&endpoint.host) {
        return Err(ConnFailure::new(Stage::Tls, ConnFailureKind::Tls,
            "IMAP 登录须使用 TLS 或 STARTTLS；只有直连本机环回地址允许明文测试"));
    }
    let client = open(endpoint, &mut on_stage).await?;

    let started = Instant::now();
    let login = async {
        match auth {
            ImapAuth::Password { user, password } => client.login(user, password).await,
            ImapAuth::XOAuth2 { user, access_token } => {
                client
                    .authenticate("XOAUTH2", XOAuth2::new(user, access_token))
                    .await
            }
        }
    };
    let session = within(Stage::Login, COMMAND_TIMEOUT, login)
        .await?
        .map_err(|(error, _client)| login_failure(&error, endpoint, auth))?;
    on_stage(Stage::Login, started.elapsed());

    Ok(session)
}

/// 只建立连接，到收到服务器问候为止，不登录。
/// 用来在没有账号的情况下检查一份服务器配置是否可用。
pub async fn open(
    endpoint: &ImapEndpoint,
    mut on_stage: impl FnMut(Stage, Duration),
) -> Result<Client<BoxStream>, ConnFailure> {
    let started = Instant::now();
    let tcp = connect_tcp(&endpoint.host, endpoint.port).await?;
    on_stage(Stage::Connect, started.elapsed());

    // 2. 加密与问候。三种方式的先后顺序不同
    let client = match endpoint.security {
        ImapSecurity::Tls => {
            let started = Instant::now();
            let tls = handshake(&endpoint.host, endpoint.accept_invalid_certs, tcp)
                .await
                .map_err(|mut failure| {
                    if endpoint.port == 143 {
                        failure.message.push_str("。143 端口通常应选择 STARTTLS 或不加密");
                    }
                    failure
                })?;
            on_stage(Stage::Tls, started.elapsed());

            let started = Instant::now();
            let mut client = Client::new(Box::new(tls) as BoxStream);
            read_greeting(&mut client, endpoint).await?;
            on_stage(Stage::Greeting, started.elapsed());
            client
        }
        ImapSecurity::StartTls => {
            let started = Instant::now();
            let mut plain = Client::new(tcp);
            read_greeting(&mut plain, endpoint).await?;
            on_stage(Stage::Greeting, started.elapsed());

            let started = Instant::now();
            within(
                Stage::Tls,
                COMMAND_TIMEOUT,
                plain.run_command_and_check_ok("STARTTLS", None),
            )
            .await?
            .map_err(|e| {
                ConnFailure::new(
                    Stage::Tls,
                    ConnFailureKind::Tls,
                    format!("服务器不接受 STARTTLS：{}", describe_imap(&e)),
                )
            })?;
            let tls = handshake(&endpoint.host, endpoint.accept_invalid_certs, plain.into_inner()).await?;
            on_stage(Stage::Tls, started.elapsed());
            Client::new(Box::new(tls) as BoxStream)
        }
        ImapSecurity::None => {
            let started = Instant::now();
            let mut client = Client::new(Box::new(tcp) as BoxStream);
            read_greeting(&mut client, endpoint).await?;
            on_stage(Stage::Greeting, started.elapsed());
            client
        }
    };
    Ok(client)
}

/// 登录后的例行检查：表明客户端身份、列出文件夹、确认收件箱可以打开。
/// 返回解码后的文件夹名。
pub async fn list_folders(session: &mut ImapSession) -> Result<Vec<String>, ConnFailure> {
    let fail = |e: &async_imap::error::Error| {
        ConnFailure::new(Stage::List, ConnFailureKind::Protocol, describe_imap(e))
    };

    identify(session).await?;

    let names: Vec<String> = within(Stage::List, COMMAND_TIMEOUT, async {
        let stream = session.list(Some(""), Some("*")).await?;
        stream
            .map_ok(|name| utf7::decode(name.name()))
            .try_collect()
            .await
    })
    .await?
    .map_err(|e| fail(&e))?;

    within(Stage::List, COMMAND_TIMEOUT, session.examine("INBOX"))
        .await?
        .map_err(|e| {
            ConnFailure::new(
                Stage::List,
                ConnFailureKind::Protocol,
                format!("无法打开收件箱：{}", describe_imap(&e)),
            )
        })?;

    Ok(names)
}

pub(super) async fn identify(session: &mut ImapSession) -> Result<async_imap::types::Capabilities, ConnFailure> {
    // 网易系邮箱要求客户端先用 ID 命令表明身份，否则打开收件箱时会报 Unsafe Login
    let capabilities = within(Stage::List, COMMAND_TIMEOUT, session.capabilities())
        .await?
        .map_err(|e| ConnFailure::new(Stage::List, ConnFailureKind::Protocol, describe_imap(&e)))?;
    if capabilities.has_str("ID") {
        let identity = [
            ("name", Some("FreeMail")),
            ("version", Some(env!("CARGO_PKG_VERSION"))),
        ];
        // 表明身份失败不影响后续操作
        let _ = within(Stage::List, COMMAND_TIMEOUT, session.id(identity)).await?;
    }
    Ok(capabilities)
}

/// 邮局的收信与发信探测共用连接时限、系统信任链、自签名选项及错误说明。
pub(crate) async fn connect_tcp(host: &str, port: u16) -> Result<TcpStream, ConnFailure> {
    let tcp = within(Stage::Connect, CONNECT_TIMEOUT, crate::netroute::connect(host, port))
        .await?
        .map_err(|e| ConnFailure::new(
            Stage::Connect, ConnFailureKind::Network,
            format!("无法连接到 {host}:{port}：{}", describe_io(&e)),
        ))?;
    let _ = tcp.set_nodelay(true);
    Ok(tcp)
}

pub(crate) async fn handshake<S>(
    host: &str,
    accept_invalid_certs: bool,
    stream: S,
) -> Result<tokio_rustls::client::TlsStream<S>, ConnFailure>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let fail = |message: String| ConnFailure::new(Stage::Tls, ConnFailureKind::Tls, message);

    let config = tls_config(accept_invalid_certs)
        .map_err(|e| fail(format!("无法初始化加密组件：{e}")))?;
    let server_name = ServerName::try_from(host.to_owned())
        .map_err(|_| fail(format!("服务器地址 {host} 不是合法的主机名")))?;

    within(
        Stage::Tls,
        HANDSHAKE_TIMEOUT,
        TlsConnector::from(config).connect(server_name, stream),
    )
    .await?
    .map_err(|e| {
        let mut message = format!("加密握手失败：{}", describe_io(&e));
        if !accept_invalid_certs && e.to_string().to_ascii_lowercase().contains("certificate")
        {
            message.push_str("。如果这是自建服务器的自签名证书，可以勾选\u{201c}接受自签名证书\u{201d}");
        }
        fail(message)
    })
}

fn tls_config(accept_invalid_certs: bool) -> Result<Arc<ClientConfig>, rustls::Error> {
    let config = if accept_invalid_certs {
        let provider = CryptoProvider::get_default()
            .cloned()
            .unwrap_or_else(|| Arc::new(crypto::aws_lc_rs::default_provider()));
        ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAnyCert(provider)))
            .with_no_client_auth()
    } else {
        use rustls_platform_verifier::ConfigVerifierExt;
        ClientConfig::with_platform_verifier()?
    };
    Ok(Arc::new(config))
}

/// 不校验证书链和主机名，只校验握手签名。仅在用户明确勾选"接受自签名证书"时使用。
#[derive(Debug)]
struct AcceptAnyCert(Arc<CryptoProvider>);

impl ServerCertVerifier for AcceptAnyCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// 读取服务器的问候语。连接刚建立时服务器会先说话，必须读掉才能发命令。
async fn read_greeting<T>(client: &mut Client<T>, endpoint: &ImapEndpoint) -> Result<(), ConnFailure>
where
    T: AsyncRead + AsyncWrite + Unpin + fmt::Debug + Send,
{
    let hint = match endpoint.security {
        ImapSecurity::None | ImapSecurity::StartTls if endpoint.port == 993 => {
            "。993 端口通常应选择 SSL/TLS"
        }
        _ => "，端口或加密方式可能不对",
    };
    let fail =
        |detail: &str| ConnFailure::new(Stage::Greeting, ConnFailureKind::Protocol, format!("{detail}{hint}"));

    use async_imap::imap_proto::{Response, Status};
    match tokio::time::timeout(GREETING_TIMEOUT, client.read_response()).await {
        Ok(Ok(Some(response))) => match response.parsed() {
            Response::Data { status: Status::Ok | Status::PreAuth, .. } => Ok(()),
            _ => Err(fail("服务器没有返回可用的 IMAP 问候")),
        },
        Ok(Ok(None)) => Err(fail("服务器没有返回 IMAP 问候就关闭了连接")),
        Ok(Err(_)) => Err(fail("服务器返回的不是 IMAP 问候")),
        // 用明文去连加密端口时，对方在等加密握手，双方都不说话，表现就是超时
        Err(_) => Err(fail("服务器一直没有发来 IMAP 问候")),
    }
}

/// XOAUTH2 认证器。
///
/// 第一次被询问时交出认证串。如果服务器拒绝，它会再发一段错误说明并等待客户端回一个空行，
/// 所以之后的询问一律回空。
struct XOAuth2 {
    response: Option<String>,
}

impl XOAuth2 {
    fn new(user: &str, access_token: &str) -> Self {
        Self {
            response: Some(format!("user={user}\x01auth=Bearer {access_token}\x01\x01")),
        }
    }
}

impl Authenticator for XOAuth2 {
    type Response = String;

    fn process(&mut self, _challenge: &[u8]) -> String {
        self.response.take().unwrap_or_default()
    }
}

/// RFC 5530 里登录时要区别对待的响应码。只认这几个，别的方括号内容一律当成没有码，服务器原文不往外带。
const LOGIN_CODES: [&str; 9] = [
    "AUTHENTICATIONFAILED", "AUTHORIZATIONFAILED", "EXPIRED", "CONTACTADMIN",
    "PRIVACYREQUIRED", "UNAVAILABLE", "INUSE", "LIMIT", "SERVERBUG",
];

/// 从 NO 的文字里取响应码，返回白名单里的常量（不是服务器给的字节）。
/// async-imap 0.12 把 NO 写成 `code: …, info: Some("…")`；imap-proto 0.17 不认识 RFC 5530 的码，码留在 info 开头。
/// code 已经解析出来（比如 ALERT）时，后面的方括号是正文，不算；找不到 info 时从头读。
fn login_code(reply: &str) -> Option<&'static str> {
    if reply.starts_with("code: Some(") {
        return None;
    }
    const INFO: &str = "info: Some(\"";
    let text = reply.find(INFO).map_or(reply, |at| &reply[at + INFO.len()..]);
    let (code, _) = text.strip_prefix('[')?.split_once(']')?;
    LOGIN_CODES.into_iter().find(|known| known.eq_ignore_ascii_case(code))
}

fn login_failure(
    error: &async_imap::error::Error,
    endpoint: &ImapEndpoint,
    auth: &ImapAuth,
) -> ConnFailure {
    use async_imap::error::Error as ImapError;
    use ConnFailureKind::{Auth, Network, Protocol};

    let (kind, message) = match (error, auth) {
        // 密码登录被服务器明确答复了 NO：按响应码区分临时故障、加密要求和凭据被拒。没有码的仍算凭据被拒
        (ImapError::No(reply), ImapAuth::Password { .. }) => match login_code(reply) {
            Some(code @ ("UNAVAILABLE" | "INUSE" | "LIMIT" | "SERVERBUG")) => {
                (Network, format!("服务器暂时不可用（{code}），请稍后再试"))
            }
            Some("PRIVACYREQUIRED") => (Protocol, "服务器要求加密连接，请检查邮局的加密方式".into()),
            Some("EXPIRED") => (Auth, "登录被拒绝：密码已过期，请到网页版改密码后在这里更新".into()),
            Some("CONTACTADMIN") => (Auth, "登录被拒绝：服务商限制了这个邮箱，请先到网页版处理".into()),
            _ => (Auth, password_rejected(endpoint)),
        },
        (ImapError::Bad(_), ImapAuth::Password { .. }) => (Auth, password_rejected(endpoint)),
        // 令牌登录不看响应码：微软邮箱检测时 IMAP 遇到网络类失败就不再改试 Graph，这里一律算被拒
        (ImapError::No(_) | ImapError::Bad(_), ImapAuth::XOAuth2 { .. }) => {
            (Auth, "登录被拒绝：请检查邮箱是否开启 IMAP，并确认令牌具有相应权限".into())
        }
        (ImapError::Io(_) | ImapError::ConnectionLost, _) => (Network, "登录过程中连接中断或响应格式错误".into()),
        _ => (Protocol, "登录时服务器返回了意外的响应".into()),
    };
    ConnFailure::new(Stage::Login, kind, message)
}

/// 密码登录被拒时的说明。
fn password_rejected(endpoint: &ImapEndpoint) -> String {
    format!("登录被拒绝：{}", password_hint(&endpoint.host).unwrap_or("请检查登录名、密码或邮箱授权码"))
}

/// 国内几家邮箱不接受网页登录密码，要用单独生成的授权码。
fn password_hint(host: &str) -> Option<&'static str> {
    let host = host.to_ascii_lowercase();
    let needs_auth_code = ["qq.com", "163.com", "126.com", "yeah.net", "sina.com", "sohu.com", "139.com"]
        .iter()
        .any(|domain| host.ends_with(domain));
    if needs_auth_code {
        Some("这家邮箱需要先在网页版设置里开启 IMAP，并使用生成的授权码登录，而不是网页登录密码")
    } else if host.ends_with("gmail.com") || host.ends_with("googlemail.com") {
        Some("Gmail 需要使用应用专用密码")
    } else {
        None
    }
}

/// 给一步操作加上时限。超时算作网络问题。
pub(crate) async fn within<T>(
    stage: Stage,
    limit: Duration,
    future: impl Future<Output = T>,
) -> Result<T, ConnFailure> {
    tokio::time::timeout(limit, future).await.map_err(|_| {
        ConnFailure::new(
            stage,
            ConnFailureKind::Network,
            format!("等待服务器响应超过 {} 秒", limit.as_secs()),
        )
    })
}

fn describe_io(error: &std::io::Error) -> String {
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::ConnectionRefused => "连接被拒绝，端口可能不对".into(),
        ErrorKind::TimedOut => "连接超时".into(),
        ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::UnexpectedEof => {
            "连接被对方中断".into()
        }
        _ => {
            let text = error.to_string();
            if text.contains("failed to lookup address") || text.contains("nodename nor servname") {
                "找不到这个服务器地址".into()
            } else {
                text
            }
        }
    }
}

fn describe_imap(error: &async_imap::error::Error) -> String {
    use async_imap::error::Error as ImapError;
    match error {
        // 登录后的服务器自由文本也可能包含邮箱、密码甚至原始认证串。
        // 保留可诊断的常见拒绝类别，但不展示对端任意文本或解析器上下文。
        ImapError::No(reply) | ImapError::Bad(reply) if reply.to_ascii_lowercase().contains("unsafe login") =>
            "服务器限制了客户端登录，请检查 IMAP 服务和客户端授权设置".into(),
        ImapError::No(_) | ImapError::Bad(_) => "服务器拒绝了请求".into(),
        ImapError::Io(_) | ImapError::ConnectionLost => "连接中断或响应格式错误".into(),
        _ => "服务器返回了无效的响应".into(),
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    use super::*;

    /// 一个按固定剧本应答的明文 IMAP 服务器。返回监听端口和它收到的所有命令行。
    async fn scripted_server(
        greeting: &'static str,
        reply: impl Fn(&str, &str) -> Vec<String> + Send + 'static,
    ) -> (u16, tokio::task::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let (read, mut write) = socket.into_split();
            let mut lines = BufReader::new(read).lines();
            let mut received = Vec::new();
            if !greeting.is_empty() {
                write.write_all(greeting.as_bytes()).await.unwrap();
            }
            while let Ok(Some(line)) = lines.next_line().await {
                received.push(line.clone());
                let (tag, command) = line.split_once(' ').unwrap_or(("", line.as_str()));
                for response in reply(tag, command) {
                    if write.write_all(response.as_bytes()).await.is_err() {
                        return received;
                    }
                }
            }
            received
        });
        (port, handle)
    }

    fn endpoint(port: u16) -> ImapEndpoint {
        ImapEndpoint {
            host: "127.0.0.1".into(),
            port,
            security: ImapSecurity::None,
            accept_invalid_certs: false,
        }
    }

    #[tokio::test]
    async fn 服务器拒绝服务或未发送问候时不报告握手成功() {
        for greeting in ["* BYE maintenance\r\n", "* 1 EXISTS\r\n"] {
            let (port, server) = scripted_server(greeting, |_, _| vec![]).await;
            let failure = open(&endpoint(port), |_, _| {}).await.unwrap_err();
            assert_eq!(failure.stage, Stage::Greeting);
            assert_eq!(failure.kind, ConnFailureKind::Protocol);
            assert!(server.await.unwrap().is_empty());
        }
    }

    fn password() -> ImapAuth {
        ImapAuth::Password {
            user: "alice".into(),
            password: "secret".into(),
        }
    }

    #[tokio::test]
    async fn 密码登录成功并按顺序汇报阶段() {
        let (port, server) = scripted_server("* OK ready\r\n", |tag, command| {
            if command.starts_with("LOGIN") {
                vec![format!("{tag} OK logged in\r\n")]
            } else {
                vec![format!("{tag} OK\r\n")]
            }
        })
        .await;

        let mut stages = Vec::new();
        let session = connect(&endpoint(port), &password(), |stage, _| stages.push(stage))
            .await
            .unwrap();
        drop(session);

        assert_eq!(stages, vec![Stage::Connect, Stage::Greeting, Stage::Login]);
        let received = server.await.unwrap();
        assert!(received[0].contains("LOGIN \"alice\" \"secret\""), "{received:?}");
    }

    #[tokio::test]
    async fn 密码错误归为认证失败但不显示服务器回显() {
        let (port, _server) = scripted_server("* OK ready\r\n", |tag, _| {
            vec![format!("{tag} NO [AUTHENTICATIONFAILED] password=secret\r\n")]
        })
        .await;

        let failure = connect(&endpoint(port), &password(), |_, _| {}).await.unwrap_err();
        assert_eq!(failure.stage, Stage::Login);
        assert_eq!(failure.kind, ConnFailureKind::Auth);
        assert_eq!(
            failure.message,
            "登录被拒绝：请检查登录名、密码或邮箱授权码"
        );
    }

    #[tokio::test]
    async fn 密码登录按响应码区分临时故障加密要求和凭据被拒且不回显原文() {
        use ConnFailureKind::{Auth, Network, Protocol};
        let temporary = |code: &str| (Network, format!("服务器暂时不可用（{code}），请稍后再试"));
        let rejected = || (Auth, "登录被拒绝：请检查登录名、密码或邮箱授权码".to_string());
        let cases = [
            ("[UNAVAILABLE] ", temporary("UNAVAILABLE")),
            ("[INUSE] ", temporary("INUSE")),
            ("[LIMIT] ", temporary("LIMIT")),
            ("[SERVERBUG] ", temporary("SERVERBUG")),
            // 小写的码也认，文案里写白名单里的大写常量
            ("[unavailable] ", temporary("UNAVAILABLE")),
            ("[PRIVACYREQUIRED] ", (Protocol, "服务器要求加密连接，请检查邮局的加密方式".to_string())),
            ("[EXPIRED] ", (Auth, "登录被拒绝：密码已过期，请到网页版改密码后在这里更新".to_string())),
            ("[CONTACTADMIN] ", (Auth, "登录被拒绝：服务商限制了这个邮箱，请先到网页版处理".to_string())),
            ("[AUTHENTICATIONFAILED] ", rejected()),
            ("[AUTHORIZATIONFAILED] ", rejected()),
            // 没有码、白名单外的码、先出现解析器认得的码、码不在开头：都算被拒
            ("", rejected()),
            ("[OVERQUOTA] ", rejected()),
            ("[ALERT] [UNAVAILABLE] ", rejected()),
            ("x [UNAVAILABLE] ", rejected()),
        ];
        for (code, (kind, message)) in cases {
            let line = format!("NO {code}password=secret token=SECRET-TEXT\r\n");
            let (port, _server) = scripted_server("* OK ready\r\n", move |tag, _| vec![format!("{tag} {line}")]).await;
            let failure = connect(&endpoint(port), &password(), |_, _| {}).await.unwrap_err();
            assert_eq!((failure.stage, failure.kind, failure.message.as_str()), (Stage::Login, kind, message.as_str()), "{code:?}");
            let shown = crate::Error::from(failure).to_string();
            for secret in ["secret", "SECRET", "password="] {
                assert!(!shown.contains(secret), "{code:?}：{shown}");
            }
        }
    }

    #[test]
    fn 响应码只从紧跟的方括号取且只认白名单() {
        assert_eq!(login_code(r#"code: None, info: Some("[UNAVAILABLE] x")"#), Some("UNAVAILABLE"));
        assert_eq!(login_code(r#"code: None, info: Some("[inUse] x")"#), Some("INUSE"));
        assert_eq!(login_code("[LIMIT] x"), Some("LIMIT"), "没有 info 时从头读");
        assert_eq!(login_code(r#"code: Some(Alert), info: Some("[UNAVAILABLE]")"#), None, "认得的码后面是正文");
        for reply in [
            r#"code: None, info: Some("x [UNAVAILABLE]")"#,
            r#"code: None, info: Some("[UNAVAILABLE x")"#,
            "code: None, info: None",
            r#"code: None, info: Some("[OVERQUOTA] x")"#,
            r#"code: None, info: Some("[UNAVAILABLE2] x")"#,
        ] {
            assert_eq!(login_code(reply), None, "{reply}");
        }
    }

    #[tokio::test]
    async fn 令牌登录收到临时故障码仍算被拒() {
        let tag_holder = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let holder = tag_holder.clone();
        let step = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (port, _server) = scripted_server("* OK ready\r\n", move |tag, _| {
            match step.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
                0 => {
                    *holder.lock().unwrap() = tag.to_string();
                    vec!["+ \r\n".into()]
                }
                1 => vec!["+ eyJzdGF0dXMiOiI0MDAifQ==\r\n".into()],
                _ => vec![format!("{} NO [UNAVAILABLE] password=secret\r\n", holder.lock().unwrap())],
            }
        })
        .await;
        let auth = ImapAuth::XOAuth2 {
            user: "a@outlook.com".into(),
            access_token: "TOKEN".into(),
        };
        let failure = connect(&endpoint(port), &auth, |_, _| {}).await.unwrap_err();
        assert_eq!(failure.kind, ConnFailureKind::Auth, "微软邮箱检测靠它决定要不要改试 Graph");
        assert!(failure.message.contains("邮箱是否开启 IMAP"), "{}", failure.message);
        assert!(!failure.message.contains("secret") && !failure.message.contains("UNAVAILABLE"));
    }

    #[tokio::test]
    async fn 令牌登录发送正确的认证串() {
        // 剧本只负责请求客户端继续，收到认证串后不再答复
        let (port, server) = scripted_server("* OK ready\r\n", |_, command| {
            if command.starts_with("AUTHENTICATE") {
                vec!["+ \r\n".to_string()]
            } else {
                vec![]
            }
        })
        .await;
        let auth = ImapAuth::XOAuth2 {
            user: "a@outlook.com".into(),
            access_token: "TOKEN".into(),
        };
        let attempt = tokio::time::timeout(
            Duration::from_millis(500),
            connect(&endpoint(port), &auth, |_, _| {}),
        )
        .await;
        assert!(attempt.is_err(), "服务器没有答复，连接应当还在等待");

        let received = server.await.unwrap();
        assert!(received[0].ends_with("AUTHENTICATE XOAUTH2"), "{received:?}");
        use base64::Engine;
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(received[1].trim())
            .unwrap();
        assert_eq!(decoded, b"user=a@outlook.com\x01auth=Bearer TOKEN\x01\x01");
    }

    #[tokio::test]
    async fn 令牌被拒时回空行并报告认证失败() {
        let tag_holder = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let holder = tag_holder.clone();
        let step = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (port, server) = scripted_server("* OK ready\r\n", move |tag, command| {
            let n = step.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            match n {
                0 => {
                    assert!(command.starts_with("AUTHENTICATE"));
                    *holder.lock().unwrap() = tag.to_string();
                    vec!["+ \r\n".into()]
                }
                // 收到认证串：先发一段错误说明，等客户端回空行
                1 => vec!["+ eyJzdGF0dXMiOiI0MDAifQ==\r\n".into()],
                // 收到空行：给出最终的拒绝
                _ => vec![format!("{} NO AUTHENTICATE failed. BAD\r\n", holder.lock().unwrap())],
            }
        })
        .await;

        let auth = ImapAuth::XOAuth2 {
            user: "a@outlook.com".into(),
            access_token: "BAD".into(),
        };
        let failure = connect(&endpoint(port), &auth, |_, _| {}).await.unwrap_err();
        assert_eq!(failure.kind, ConnFailureKind::Auth);
        assert!(!failure.message.contains("BAD"));
        assert!(failure.message.contains("邮箱是否开启 IMAP"));

        let received = server.await.unwrap();
        assert_eq!(received[2], "", "被拒后应当回一个空行：{received:?}");
    }

    #[tokio::test]
    async fn 端口没有服务时报告连接失败() {
        // 绑定后立即释放，得到一个大概率空闲的端口
        let port = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
        let failure = connect(&endpoint(port), &password(), |_, _| {}).await.unwrap_err();
        assert_eq!(failure.stage, Stage::Connect);
        assert_eq!(failure.kind, ConnFailureKind::Network);
    }

    #[tokio::test]
    async fn 对方不是邮件服务器时在问候阶段失败() {
        let (port, _server) = scripted_server("HTTP/1.1 400 Bad Request\r\n\r\n", |_, _| vec![]).await;
        let failure = connect(&endpoint(port), &password(), |_, _| {}).await.unwrap_err();
        assert_eq!(failure.stage, Stage::Greeting);
        assert_eq!(failure.kind, ConnFailureKind::Protocol);
    }

    #[tokio::test]
    async fn 对明文端口做加密握手时失败在加密阶段() {
        let (port, _server) = scripted_server("* OK ready\r\n", |_, _| vec![]).await;
        let mut target = endpoint(port);
        target.security = ImapSecurity::Tls;
        let failure = connect(&target, &password(), |_, _| {}).await.unwrap_err();
        assert_eq!(failure.stage, Stage::Tls);
    }

    #[tokio::test]
    async fn 列出文件夹并解码中文名() {
        let (port, _server) = scripted_server("* OK ready\r\n", |tag, command| {
            if command.starts_with("CAPABILITY") {
                vec![
                    "* CAPABILITY IMAP4rev1 ID IDLE\r\n".into(),
                    format!("{tag} OK\r\n"),
                ]
            } else if command.starts_with("ID") {
                vec!["* ID NIL\r\n".into(), format!("{tag} OK\r\n")]
            } else if command.starts_with("LIST") {
                vec![
                    "* LIST (\\HasNoChildren) \"/\" \"INBOX\"\r\n".into(),
                    "* LIST (\\HasNoChildren \\Junk) \"/\" \"&V4NXPpCuTvY-\"\r\n".into(),
                    format!("{tag} OK\r\n"),
                ]
            } else if command.starts_with("EXAMINE") {
                vec![
                    "* 3 EXISTS\r\n".into(),
                    "* OK [UIDVALIDITY 1] ok\r\n".into(),
                    format!("{tag} OK [READ-ONLY] done\r\n"),
                ]
            } else {
                vec![format!("{tag} OK\r\n")]
            }
        })
        .await;

        let mut session = connect(&endpoint(port), &password(), |_, _| {}).await.unwrap();
        let folders = list_folders(&mut session).await.unwrap();
        assert_eq!(folders, vec!["INBOX".to_string(), "垃圾邮件".to_string()]);
    }

    #[tokio::test]
    async fn 收件箱登录受限时给出中文提示但不回显原文() {
        let (port, _server) = scripted_server("* OK ready\r\n", |tag, command| {
            if command.starts_with("CAPABILITY") {
                vec!["* CAPABILITY IMAP4rev1\r\n".into(), format!("{tag} OK\r\n")]
            } else if command.starts_with("EXAMINE") {
                vec![format!("{tag} NO Unsafe Login. Please contact kefu@188.com for help\r\n")]
            } else {
                vec![format!("{tag} OK\r\n")]
            }
        })
        .await;

        let mut session = connect(&endpoint(port), &password(), |_, _| {}).await.unwrap();
        let failure = list_folders(&mut session).await.unwrap_err();
        assert_eq!(failure.stage, Stage::List);
        assert_eq!(
            failure.message,
            "无法打开收件箱：服务器限制了客户端登录，请检查 IMAP 服务和客户端授权设置"
        );
    }

    #[tokio::test]
    async fn 远端及经过代理的明文登录在连接前拒绝() {
        let mut ep = endpoint(143);
        ep.host = "192.0.2.1".into();
        let auth = password();
        let err = connect(&ep, &auth, |_,_| panic!("不应发起连接")).await.unwrap_err();
        assert_eq!(err.kind, ConnFailureKind::Tls);
        ep.host = "127.0.0.1".into();
        let result = crate::netroute::with_proxy(Some("http://127.0.0.1:1"), async {
            connect(&ep, &auth, |_,_| panic!("不应访问代理")).await.map_err(crate::Error::from)
        }).await;
        assert!(result.unwrap_err().to_string().contains("直连本机"));
    }

    #[test]
    fn 调试输出不包含密码和令牌() {
        let text = format!(
            "{:?} {:?}",
            password(),
            ImapAuth::XOAuth2 {
                user: "u".into(),
                access_token: "TOKEN".into()
            }
        );
        assert!(!text.contains("secret") && !text.contains("TOKEN"), "{text}");
    }
}
