//! 通道探测：确定一个账号实际能用哪条收信通道。
//!
//! 微软账号的规则：先试 IMAP（换令牌并实际登录一次），不通再试 Graph。
//! "有 IMAP 权限"不等于"能登录"——Outlook.com 的 IMAP 默认关闭，所以必须真的登录确认。

use std::sync::Arc;

use futures::future::BoxFuture;
use serde::Deserialize;

use crate::auth::microsoft::{self, Resource, TokenFailureKind};
use crate::auth::token::TokenManager;
use crate::error::{Error, Result};
use crate::http::HttpClient;
use crate::imap::check;
use crate::imap::conn::{ConnFailure, ConnFailureKind, ImapAuth, ImapEndpoint, Stage};
use crate::model::{
    Account, AccountState, Channel, ImapSecurity, MailServer, Provider, SecretKind,
};
use crate::store::Store;

const GRAPH_INBOX_URL: &str =
    "https://graph.microsoft.com/v1.0/me/mailFolders/inbox?$select=id";

/// 一次探测的结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeOutcome {
    pub channel: Option<Channel>,
    pub state: AccountState,
    pub error: Option<String>,
}

impl ProbeOutcome {
    fn usable(channel: Channel) -> Self {
        Self {
            channel: Some(channel),
            state: AccountState::Ok,
            error: None,
        }
    }

    /// 没能连上服务器：结论未知，保留账号原来的通道。
    fn unreachable(account: &Account, message: String) -> Self {
        Self {
            channel: account.channel,
            state: AccountState::Error,
            error: Some(message),
        }
    }

    pub fn is_ok(&self) -> bool {
        self.state == AccountState::Ok
    }
}

/// 实际去连服务器验证通道。抽成接口是为了在测试里替换掉网络。
pub trait ChannelTester: Send + Sync {
    /// 登录 IMAP 并打开收件箱。
    fn imap<'a>(
        &'a self,
        endpoint: &'a ImapEndpoint,
        auth: &'a ImapAuth,
    ) -> BoxFuture<'a, std::result::Result<(), ConnFailure>>;

    /// 用访问令牌读一下收件箱的信息。
    fn graph<'a>(&'a self, access_token: &'a str) -> BoxFuture<'a, Result<()>>;
}

/// 真正访问网络的实现。
pub struct LiveTester {
    http: Arc<dyn HttpClient>,
}

impl LiveTester {
    pub fn new(http: Arc<dyn HttpClient>) -> Self {
        Self { http }
    }
}

impl ChannelTester for LiveTester {
    fn imap<'a>(
        &'a self,
        endpoint: &'a ImapEndpoint,
        auth: &'a ImapAuth,
    ) -> BoxFuture<'a, std::result::Result<(), ConnFailure>> {
        Box::pin(async move {
            let report = check::run(endpoint, auth).await;
            match (report.ok, report.steps.last()) {
                (true, _) => Ok(()),
                (false, last) => Err(ConnFailure {
                    stage: last.map(|step| step.stage).unwrap_or(Stage::Connect),
                    kind: report.failure.unwrap_or(ConnFailureKind::Protocol),
                    message: report.error.unwrap_or_else(|| "连接测试失败".into()),
                }),
            }
        })
    }

    fn graph<'a>(&'a self, access_token: &'a str) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let response = self.http.get_bearer(GRAPH_INBOX_URL, access_token).await?;
            if response.is_success() {
                return Ok(());
            }
            let detail = graph_error_message(&response.body)
                .unwrap_or_else(|| format!("HTTP {}", response.status));
            match response.status {
                401 | 403 => Err(Error::Auth(format!("Graph 拒绝了访问：{detail}"))),
                _ => Err(Error::Protocol(format!("Graph 返回错误：{detail}"))),
            }
        })
    }
}

fn graph_error_message(body: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Envelope {
        error: Inner,
    }
    #[derive(Deserialize)]
    struct Inner {
        code: Option<String>,
        message: Option<String>,
    }
    let inner = serde_json::from_str::<Envelope>(body).ok()?.error;
    match (inner.code, inner.message) {
        (Some(code), Some(message)) if !message.is_empty() => Some(format!("{code}: {message}")),
        (Some(code), _) => Some(code),
        (None, Some(message)) => Some(message),
        (None, None) => None,
    }
}

/// 微软邮箱 IMAP 服务器的固定地址。
pub fn microsoft_imap_endpoint() -> ImapEndpoint {
    ImapEndpoint {
        host: microsoft::IMAP_HOST.into(),
        port: microsoft::IMAP_PORT,
        security: ImapSecurity::Tls,
        accept_invalid_certs: false,
    }
}

/// 邮局对应的连接参数。
pub fn server_endpoint(server: &MailServer) -> ImapEndpoint {
    ImapEndpoint {
        host: server.host.clone(),
        port: server.port,
        security: server.security,
        accept_invalid_certs: server.accept_invalid_certs,
    }
}

/// 探测一个账号，并把结论写回数据库。
pub async fn probe_account(
    store: &Store,
    tokens: &TokenManager,
    tester: &dyn ChannelTester,
    account_id: i64,
) -> Result<ProbeOutcome> {
    let account = store.get_account(account_id)?;
    let outcome = match account.provider {
        Provider::Microsoft => probe_microsoft(tokens, tester, &account).await,
        Provider::Imap => probe_password(store, tester, &account).await?,
    };
    store.set_probe_result(
        account_id,
        outcome.channel,
        outcome.state,
        outcome.error.as_deref(),
    )?;
    Ok(outcome)
}

async fn probe_microsoft(
    tokens: &TokenManager,
    tester: &dyn ChannelTester,
    account: &Account,
) -> ProbeOutcome {
    // 第一步：IMAP
    let imap_problem = match tokens.access_token(account.id, Resource::Outlook).await {
        Ok(access_token) => {
            let auth = ImapAuth::XOAuth2 {
                user: account.email.clone(),
                access_token,
            };
            match tester.imap(&microsoft_imap_endpoint(), &auth).await {
                Ok(()) => return ProbeOutcome::usable(Channel::Imap),
                Err(failure) if failure.kind == ConnFailureKind::Network => {
                    return ProbeOutcome::unreachable(account, failure.message);
                }
                Err(failure) => {
                    // 服务器拒绝了这个令牌，别让它留在缓存里
                    tokens.invalidate(account.id, Resource::Outlook);
                    Problem {
                        token_dead: false,
                        message: failure.message,
                    }
                }
            }
        }
        Err(failure) if failure.kind == TokenFailureKind::Network => {
            return ProbeOutcome::unreachable(account, failure.message);
        }
        Err(failure) => Problem {
            token_dead: failure.kind == TokenFailureKind::Grant,
            message: failure.message,
        },
    };

    // 第二步：Graph
    let graph_problem = match tokens.access_token(account.id, Resource::Graph).await {
        Ok(access_token) => match tester.graph(&access_token).await {
            Ok(()) => return ProbeOutcome::usable(Channel::Graph),
            Err(Error::Network(message)) => return ProbeOutcome::unreachable(account, message),
            Err(error) => {
                tokens.invalidate(account.id, Resource::Graph);
                Problem {
                    token_dead: false,
                    message: error.to_string(),
                }
            }
        },
        Err(failure) if failure.kind == TokenFailureKind::Network => {
            return ProbeOutcome::unreachable(account, failure.message);
        }
        Err(failure) => Problem {
            token_dead: failure.kind == TokenFailureKind::Grant,
            message: failure.message,
        },
    };

    // 两条通道都不通。只有两边都确认是令牌本身失效时，才要求用户重新授权
    let state = if imap_problem.token_dead && graph_problem.token_dead {
        AccountState::AuthRequired
    } else {
        AccountState::Error
    };
    ProbeOutcome {
        channel: None,
        state,
        error: Some(format!(
            "IMAP：{}；Graph：{}",
            imap_problem.message, graph_problem.message
        )),
    }
}

struct Problem {
    /// 刷新令牌本身已失效（而不是缺权限或被服务器拒绝）
    token_dead: bool,
    message: String,
}

/// 自定义 IMAP 账号：用保存的密码登录一次。
async fn probe_password(
    store: &Store,
    tester: &dyn ChannelTester,
    account: &Account,
) -> Result<ProbeOutcome> {
    let missing_server = || ProbeOutcome {
        channel: None,
        state: AccountState::Error,
        error: Some("这个账号没有关联邮局，请在编辑账号里选择一个".into()),
    };
    let Some(server_id) = account.server_id else {
        return Ok(missing_server());
    };
    let server = match store.get_server(server_id) {
        Ok(server) => server,
        Err(Error::NotFound) => return Ok(missing_server()),
        Err(error) => return Err(error),
    };
    let Some(password) = store.get_secret(account.id, SecretKind::Password)? else {
        return Ok(ProbeOutcome {
            channel: Some(Channel::Imap),
            state: AccountState::AuthRequired,
            error: Some("没有保存密码，请重新填写".into()),
        });
    };

    let endpoint = server_endpoint(&server);
    let auth = ImapAuth::Password {
        user: account.imap_user().to_string(),
        password,
    };
    Ok(match tester.imap(&endpoint, &auth).await {
        Ok(()) => ProbeOutcome::usable(Channel::Imap),
        Err(failure) => ProbeOutcome {
            channel: Some(Channel::Imap),
            state: if failure.kind == ConnFailureKind::Auth {
                AccountState::AuthRequired
            } else {
                AccountState::Error
            },
            error: Some(failure.message),
        },
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::auth::microsoft::{TOKEN_URL_CONSUMERS, TOKEN_URL_LIVE};
    use crate::http::HttpResponse;
    use crate::http::fake::{Call, FakeHttp, json};
    use crate::model::{MailServerInput, NewAccount};
    use crate::store::tests::memory_store;

    /// 按预设结果应答的假测试器，并记录收到的调用。
    #[derive(Default)]
    pub(crate) struct FakeTester {
        pub imap_result: Mutex<Option<ConnFailure>>,
        pub graph_result: Mutex<Option<Error>>,
        pub imap_calls: Mutex<Vec<(ImapEndpoint, String)>>,
        pub graph_calls: Mutex<Vec<String>>,
    }

    impl FakeTester {
        pub(crate) fn imap_fails(self, kind: ConnFailureKind, message: &str) -> Self {
            *self.imap_result.lock().unwrap() = Some(ConnFailure {
                stage: Stage::Login,
                kind,
                message: message.into(),
            });
            self
        }

        pub(crate) fn graph_fails(self, error: Error) -> Self {
            *self.graph_result.lock().unwrap() = Some(error);
            self
        }
    }

    impl ChannelTester for FakeTester {
        fn imap<'a>(
            &'a self,
            endpoint: &'a ImapEndpoint,
            auth: &'a ImapAuth,
        ) -> BoxFuture<'a, std::result::Result<(), ConnFailure>> {
            let described = match auth {
                ImapAuth::Password { user, password } => format!("password:{user}:{password}"),
                ImapAuth::XOAuth2 { user, access_token } => format!("xoauth2:{user}:{access_token}"),
            };
            self.imap_calls.lock().unwrap().push((endpoint.clone(), described));
            let result = self.imap_result.lock().unwrap().clone();
            Box::pin(async move { result.map_or(Ok(()), Err) })
        }

        fn graph<'a>(&'a self, access_token: &'a str) -> BoxFuture<'a, Result<()>> {
            self.graph_calls.lock().unwrap().push(access_token.to_string());
            let result = match &*self.graph_result.lock().unwrap() {
                None => Ok(()),
                Some(Error::Network(m)) => Err(Error::Network(m.clone())),
                Some(Error::Auth(m)) => Err(Error::Auth(m.clone())),
                Some(other) => Err(Error::Protocol(other.to_string())),
            };
            Box::pin(async move { result })
        }
    }

    const GRANT: &str = r#"{"error":"invalid_grant","error_description":"AADSTS70008: expired"}"#;
    const SCOPE: &str =
        r#"{"error":"invalid_grant","error_description":"AADSTS70000: scopes unauthorized"}"#;

    /// 令牌端点的假应答：按请求的资源分别决定成败。
    fn token_endpoint(
        imap: std::result::Result<(), &'static str>,
        graph: std::result::Result<(), &'static str>,
    ) -> impl Fn(&Call) -> Result<HttpResponse> + Send + Sync + 'static {
        move |call| {
            let scope = call.form.get("scope").cloned().unwrap_or_default();
            let wanted = if scope.contains("outlook.office.com") {
                Some(imap)
            } else if scope.contains("graph.microsoft.com") {
                Some(graph)
            } else {
                None
            };
            match wanted {
                Some(Ok(())) if scope.contains("outlook") => {
                    json(200, r#"{"access_token":"IMAP-AT","refresh_token":"RT2"}"#)
                }
                Some(Ok(())) => json(200, r#"{"access_token":"GRAPH-AT","refresh_token":"RT2"}"#),
                Some(Err(body)) => json(400, body),
                // 不带权限范围的兜底请求：两边都没成功时也失败
                None => json(400, imap.err().or(graph.err()).unwrap_or(SCOPE)),
            }
        }
    }

    struct Fixture {
        store: Arc<Store>,
        http: Arc<FakeHttp>,
        tokens: TokenManager,
        id: i64,
    }

    fn microsoft_fixture(
        handler: impl Fn(&Call) -> Result<HttpResponse> + Send + Sync + 'static,
    ) -> Fixture {
        let store = Arc::new(memory_store());
        let id = store
            .insert_account(
                &NewAccount::microsoft("a@outlook.com", Some("cid".into())),
                &[(SecretKind::RefreshToken, "RT1")],
            )
            .unwrap();
        let http = Arc::new(FakeHttp::new(handler));
        let tokens = TokenManager::new(store.clone(), http.clone());
        Fixture { store, http, tokens, id }
    }

    #[tokio::test]
    async fn 能登录就走实时通道() {
        let f = microsoft_fixture(token_endpoint(Ok(()), Ok(())));
        let tester = FakeTester::default();

        let outcome = probe_account(&f.store, &f.tokens, &tester, f.id).await.unwrap();
        assert_eq!(outcome, ProbeOutcome::usable(Channel::Imap));

        // 用微软的固定服务器地址和换来的令牌登录
        let calls = tester.imap_calls.lock().unwrap();
        assert_eq!(calls[0].0, microsoft_imap_endpoint());
        assert_eq!(calls[0].1, "xoauth2:a@outlook.com:IMAP-AT");
        // 已经确定通道，不再去试 Graph
        assert!(tester.graph_calls.lock().unwrap().is_empty());

        let account = f.store.get_account(f.id).unwrap();
        assert_eq!((account.channel, account.state), (Some(Channel::Imap), AccountState::Ok));
        assert_eq!(account.last_error, None);
        // 轮换后的新令牌已保存
        assert_eq!(
            f.store.get_secret(f.id, SecretKind::RefreshToken).unwrap().as_deref(),
            Some("RT2")
        );
    }

    #[tokio::test]
    async fn 有权限但登录被拒时退到定时查询通道() {
        let f = microsoft_fixture(token_endpoint(Ok(()), Ok(())));
        let tester = FakeTester::default().imap_fails(ConnFailureKind::Auth, "AUTHENTICATE failed");

        let outcome = probe_account(&f.store, &f.tokens, &tester, f.id).await.unwrap();
        assert_eq!(outcome, ProbeOutcome::usable(Channel::Graph));
        assert_eq!(*tester.graph_calls.lock().unwrap(), vec!["GRAPH-AT".to_string()]);
    }

    #[tokio::test]
    async fn 没有实时通道的权限时退到定时查询通道() {
        let f = microsoft_fixture(token_endpoint(Err(SCOPE), Ok(())));
        let tester = FakeTester::default();

        let outcome = probe_account(&f.store, &f.tokens, &tester, f.id).await.unwrap();
        assert_eq!(outcome, ProbeOutcome::usable(Channel::Graph));
        // 没换到令牌，自然不会去登录
        assert!(tester.imap_calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn 令牌失效时要求重新授权() {
        let f = microsoft_fixture(token_endpoint(Err(GRANT), Err(GRANT)));
        let tester = FakeTester::default();

        let outcome = probe_account(&f.store, &f.tokens, &tester, f.id).await.unwrap();
        assert_eq!(outcome.state, AccountState::AuthRequired);
        assert_eq!(outcome.channel, None);
        let message = outcome.error.unwrap();
        assert!(message.contains("IMAP：") && message.contains("Graph："), "{message}");
        assert_eq!(f.store.get_account(f.id).unwrap().state, AccountState::AuthRequired);

        // 每个资源在两个端点各试一次就停，不反复重试已失效的令牌
        let urls: Vec<_> = f.http.calls().iter().map(|c| c.url.clone()).collect();
        assert_eq!(
            urls,
            vec![TOKEN_URL_CONSUMERS, TOKEN_URL_LIVE, TOKEN_URL_CONSUMERS, TOKEN_URL_LIVE]
        );
    }

    #[tokio::test]
    async fn 两条通道都不通但令牌有效时标为出错而不是重新授权() {
        let f = microsoft_fixture(token_endpoint(Ok(()), Err(SCOPE)));
        let tester = FakeTester::default().imap_fails(ConnFailureKind::Auth, "邮箱没有开启 IMAP");

        let outcome = probe_account(&f.store, &f.tokens, &tester, f.id).await.unwrap();
        assert_eq!(outcome.state, AccountState::Error);
        assert!(outcome.error.unwrap().contains("没有开启 IMAP"));
    }

    #[tokio::test]
    async fn 两条通道的服务器都拒绝时标为出错() {
        let f = microsoft_fixture(token_endpoint(Ok(()), Ok(())));
        let tester = FakeTester::default()
            .imap_fails(ConnFailureKind::Auth, "登录被拒绝")
            .graph_fails(Error::Auth("Graph 拒绝了访问".into()));

        let outcome = probe_account(&f.store, &f.tokens, &tester, f.id).await.unwrap();
        assert_eq!((outcome.channel, outcome.state), (None, AccountState::Error));
    }

    #[tokio::test]
    async fn 断网时保留原通道并且不再继续尝试() {
        let f = microsoft_fixture(|_| Err(Error::Network("无法连接到服务器".into())));
        f.store
            .set_probe_result(f.id, Some(Channel::Graph), AccountState::Ok, None)
            .unwrap();
        let tester = FakeTester::default();

        let outcome = probe_account(&f.store, &f.tokens, &tester, f.id).await.unwrap();
        assert_eq!(outcome.channel, Some(Channel::Graph));
        assert_eq!(outcome.state, AccountState::Error);
        assert!(outcome.error.unwrap().contains("无法连接"));
        assert_eq!(f.http.calls().len(), 1);
    }

    #[tokio::test]
    async fn 登录时断网同样保留原通道() {
        let f = microsoft_fixture(token_endpoint(Ok(()), Ok(())));
        let tester = FakeTester::default().imap_fails(ConnFailureKind::Network, "连接超时");

        let outcome = probe_account(&f.store, &f.tokens, &tester, f.id).await.unwrap();
        assert_eq!(outcome.state, AccountState::Error);
        assert!(tester.graph_calls.lock().unwrap().is_empty());
    }

    fn password_account(store: &Store) -> i64 {
        let server = store
            .save_server(&MailServerInput {
                smtp: None,
                id: None,
                name: "示例邮局".into(),
                host: "imap.example.com".into(),
                port: 143,
                security: ImapSecurity::StartTls,
                accept_invalid_certs: true,
                domains: vec![],
            })
            .unwrap();
        let mut account = NewAccount::password("me@example.com", server.id, AccountState::New);
        account.login_name = Some("me".into());
        store.insert_account(&account, &[(SecretKind::Password, "pw")]).unwrap()
    }

    #[tokio::test]
    async fn 自定义服务器用保存的配置和密码登录() {
        let f = microsoft_fixture(|_| json(500, ""));
        let id = password_account(&f.store);
        let tester = FakeTester::default();

        let outcome = probe_account(&f.store, &f.tokens, &tester, id).await.unwrap();
        assert_eq!(outcome, ProbeOutcome::usable(Channel::Imap));

        let calls = tester.imap_calls.lock().unwrap();
        assert_eq!(
            calls[0].0,
            ImapEndpoint {
                host: "imap.example.com".into(),
                port: 143,
                security: ImapSecurity::StartTls,
                accept_invalid_certs: true,
            }
        );
        assert_eq!(calls[0].1, "password:me:pw");
        // 密码账号不涉及微软的令牌服务
        assert!(f.http.calls().is_empty());
    }

    #[tokio::test]
    async fn 自定义服务器密码错误与连不上分别处理() {
        let f = microsoft_fixture(|_| json(500, ""));
        let id = password_account(&f.store);

        let wrong_password = FakeTester::default().imap_fails(ConnFailureKind::Auth, "密码错误");
        let outcome = probe_account(&f.store, &f.tokens, &wrong_password, id).await.unwrap();
        assert_eq!(outcome.state, AccountState::AuthRequired);

        let offline = FakeTester::default().imap_fails(ConnFailureKind::Network, "连接超时");
        let outcome = probe_account(&f.store, &f.tokens, &offline, id).await.unwrap();
        assert_eq!(outcome.state, AccountState::Error);
        assert_eq!(outcome.channel, Some(Channel::Imap));
    }

    #[tokio::test]
    async fn 修改邮局配置后账号跟着使用新配置() {
        let f = microsoft_fixture(|_| json(500, ""));
        let id = password_account(&f.store);
        let server_id = f.store.get_account(id).unwrap().server_id.unwrap();
        f.store
            .save_server(&MailServerInput {
                smtp: None,
                id: Some(server_id),
                name: "示例邮局".into(),
                host: "new.example.com".into(),
                port: 993,
                security: ImapSecurity::Tls,
                accept_invalid_certs: false,
                domains: vec![],
            })
            .unwrap();

        let tester = FakeTester::default();
        probe_account(&f.store, &f.tokens, &tester, id).await.unwrap();
        let calls = tester.imap_calls.lock().unwrap();
        assert_eq!((calls[0].0.host.as_str(), calls[0].0.port), ("new.example.com", 993));
        assert!(!calls[0].0.accept_invalid_certs);
    }

    #[tokio::test]
    async fn 没有密码的自定义账号需要重新填写() {
        let f = microsoft_fixture(|_| json(500, ""));
        let id = password_account(&f.store);
        f.store.delete_secret(id, SecretKind::Password).unwrap();

        let tester = FakeTester::default();
        let outcome = probe_account(&f.store, &f.tokens, &tester, id).await.unwrap();
        assert_eq!(outcome.state, AccountState::AuthRequired);
        assert!(tester.imap_calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn 查询接口的各种应答() {
        let ok = LiveTester::new(Arc::new(FakeHttp::new(|_| json(200, r#"{"id":"x"}"#))));
        assert!(ok.graph("AT").await.is_ok());

        let denied = Arc::new(FakeHttp::new(|_| {
            json(403, r#"{"error":{"code":"ErrorAccessDenied","message":"Access is denied."}}"#)
        }));
        let error = LiveTester::new(denied.clone()).graph("AT").await.unwrap_err();
        assert!(matches!(&error, Error::Auth(m) if m.contains("ErrorAccessDenied")), "{error}");
        let call = &denied.calls()[0];
        assert_eq!(call.url, GRAPH_INBOX_URL);
        assert_eq!(call.bearer.as_deref(), Some("AT"));

        let broken = LiveTester::new(Arc::new(FakeHttp::new(|_| json(503, "busy"))));
        let error = broken.graph("AT").await.unwrap_err();
        assert!(matches!(&error, Error::Protocol(m) if m.contains("503")), "{error}");
    }
}
