//! 面向界面层的操作入口。把存储、授权、探测这些部件组装起来，
//! 界面层（Tauri 外壳）只调用这里的方法。

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;

use crate::auth::login::PendingLogin;
use crate::auth::microsoft::{self, BUILTIN_CLIENT_ID, LoginMode};
use crate::auth::token::TokenManager;
use crate::error::{Error, Result};
use crate::http::{HttpClient, ReqwestClient};
use crate::imap::check::{self, ConnTestReport};
use crate::imap::conn::{ConnFailureKind, ImapAuth, ImapEndpoint};
use crate::imap::presets;
use crate::import::{self, InvalidLine};
use crate::model::{
    Account, AccountState, AuthKind, Channel, ImapSecurity, NewAccount, Provider, SecretKind,
};
use crate::probe::{self, ChannelTester, LiveTester, ProbeOutcome};
use crate::secrets::{Cipher, KeyStore};
use crate::store::Store;

/// 预览里展示的邮箱个数。
const PREVIEW_SAMPLE: usize = 5;
/// 浏览器登录最长等待时间。
const LOGIN_TIMEOUT: Duration = Duration::from_secs(600);

/// 导入前的预览。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportPreview {
    pub total: usize,
    /// 可以导入的账号数（已去掉格式错误、文本内重复和库里已有的）
    pub valid: usize,
    pub invalid: Vec<InvalidLine>,
    pub duplicates: usize,
    pub existing: usize,
    pub sample: Vec<String>,
}

/// 导入写库的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportInserted {
    pub added: Vec<i64>,
    pub skipped_existing: usize,
    pub invalid: usize,
}

/// 添加自定义 IMAP 账号时用户填写的内容。
#[derive(Debug, Clone)]
pub struct ImapConfigInput {
    pub email: String,
    pub login_name: Option<String>,
    pub password: String,
    pub host: String,
    pub port: u16,
    pub security: ImapSecurity,
    pub accept_invalid_certs: bool,
}

/// 批量探测时每完成一个账号汇报一次。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeReport {
    pub account_id: i64,
    pub email: String,
    pub outcome: ProbeOutcome,
}

pub struct Core {
    store: Arc<Store>,
    tokens: TokenManager,
    tester: Arc<dyn ChannelTester>,
    http: Arc<dyn HttpClient>,
}

impl Core {
    /// 打开数据目录下的数据库，准备好访问网络的各个部件。
    pub fn open(data_dir: &Path, key_store: &dyn KeyStore) -> Result<Self> {
        let cipher = Cipher::load_or_create(key_store)?;
        let store = Arc::new(Store::open(&data_dir.join("freemail.db"), cipher)?);
        let http: Arc<dyn HttpClient> = Arc::new(ReqwestClient::new()?);
        let tester = Arc::new(LiveTester::new(http.clone()));
        Ok(Self::with_parts(store, http, tester))
    }

    /// 用给定的部件组装，测试时用来替换掉网络。
    pub fn with_parts(
        store: Arc<Store>,
        http: Arc<dyn HttpClient>,
        tester: Arc<dyn ChannelTester>,
    ) -> Self {
        Self {
            tokens: TokenManager::new(store.clone(), http.clone()),
            store,
            tester,
            http,
        }
    }

    // ---------- 账号 ----------

    pub fn list_accounts(&self) -> Result<Vec<Account>> {
        self.store.list_accounts()
    }

    pub fn get_account(&self, id: i64) -> Result<Account> {
        self.store.get_account(id)
    }

    pub fn remove_accounts(&self, ids: &[i64]) -> Result<usize> {
        let removed = self.store.delete_accounts(ids)?;
        for id in ids {
            self.tokens.forget(*id);
        }
        Ok(removed)
    }

    // ---------- 四段式导入 ----------

    pub fn import_preview(&self, text: &str) -> Result<ImportPreview> {
        let parsed = import::parse(text);
        let existing = self.store.existing_emails()?;
        let (known, fresh): (Vec<_>, Vec<_>) = parsed
            .entries
            .iter()
            .partition(|entry| existing.contains(&entry.email.to_lowercase()));

        Ok(ImportPreview {
            total: parsed.total,
            valid: fresh.len(),
            duplicates: parsed.duplicates,
            existing: known.len(),
            sample: fresh
                .iter()
                .take(PREVIEW_SAMPLE)
                .map(|entry| entry.email.clone())
                .collect(),
            invalid: parsed.invalid,
        })
    }

    /// 把文本里的新账号写入数据库。已存在的邮箱跳过，不覆盖。
    /// 新账号的状态是"未探测"，调用方随后应当对返回的编号做通道探测。
    pub fn import_insert(&self, text: &str) -> Result<ImportInserted> {
        let parsed = import::parse(text);
        let existing = self.store.existing_emails()?;
        let (known, fresh): (Vec<_>, Vec<_>) = parsed
            .entries
            .iter()
            .partition(|entry| existing.contains(&entry.email.to_lowercase()));

        let items: Vec<_> = fresh
            .iter()
            .map(|entry| {
                let mut secrets = vec![(SecretKind::RefreshToken, entry.refresh_token.as_str())];
                // 密码不参与登录，只为将来导出时原样带回
                if !entry.password.is_empty() {
                    secrets.push((SecretKind::Password, entry.password.as_str()));
                }
                (
                    NewAccount::microsoft(entry.email.clone(), Some(entry.client_id.clone())),
                    secrets,
                )
            })
            .collect();

        Ok(ImportInserted {
            added: self.store.insert_accounts(&items)?,
            skipped_existing: known.len(),
            invalid: parsed.invalid.len(),
        })
    }

    // ---------- 通道探测 ----------

    pub async fn probe_account(&self, id: i64) -> Result<ProbeOutcome> {
        probe::probe_account(&self.store, &self.tokens, self.tester.as_ref(), id).await
    }

    /// 并发探测多个账号，同时进行的不超过 `concurrency` 个。
    /// 每完成一个调用一次 `on_done`。已被删除的账号直接跳过。
    pub async fn probe_many(
        &self,
        ids: Vec<i64>,
        concurrency: usize,
        mut on_done: impl FnMut(ProbeReport),
    ) {
        let mut reports = futures::stream::iter(ids)
            .map(|id| async move {
                let email = self.store.get_account(id).ok()?.email;
                let outcome = match self.probe_account(id).await {
                    Ok(outcome) => outcome,
                    // 探测本身出了内部错误（比如凭据解不开），如实记到账号上
                    Err(error) => {
                        let outcome = ProbeOutcome {
                            channel: None,
                            state: AccountState::Error,
                            error: Some(error.to_string()),
                        };
                        let _ = self.store.set_probe_result(
                            id,
                            outcome.channel,
                            outcome.state,
                            outcome.error.as_deref(),
                        );
                        outcome
                    }
                };
                Some(ProbeReport {
                    account_id: id,
                    email,
                    outcome,
                })
            })
            .buffer_unordered(concurrency.max(1));

        while let Some(report) = reports.next().await {
            if let Some(report) = report {
                on_done(report);
            }
        }
    }

    // ---------- 自定义 IMAP ----------

    pub async fn test_imap(&self, input: &ImapConfigInput) -> Result<ConnTestReport> {
        let (endpoint, auth) = validate_imap(input)?;
        Ok(check::run(&endpoint, &auth).await)
    }

    /// 添加自定义 IMAP 账号。保存前先完整连一次，连不通就不保存。
    pub async fn add_imap(&self, input: &ImapConfigInput) -> Result<Account> {
        let (endpoint, auth) = validate_imap(input)?;
        let email = input.email.trim();
        if self.store.find_account_by_email(email)?.is_some() {
            return Err(Error::Invalid(format!("账号 {email} 已存在")));
        }

        let report = check::run(&endpoint, &auth).await;
        if !report.ok {
            let message = report.error.unwrap_or_else(|| "连接测试失败".into());
            return Err(match report.failure {
                Some(ConnFailureKind::Auth) => Error::Auth(message),
                Some(ConnFailureKind::Network) => Error::Network(message),
                _ => Error::Protocol(message),
            });
        }

        let login_name = input
            .login_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty() && *name != email)
            .map(str::to_string);
        let id = self.store.insert_account(
            &NewAccount {
                email: email.to_string(),
                provider: Provider::Imap,
                channel: Some(Channel::Imap),
                auth_kind: AuthKind::Password,
                login_name,
                imap_host: Some(endpoint.host),
                imap_port: Some(endpoint.port),
                imap_security: Some(endpoint.security),
                tls_accept_invalid: endpoint.accept_invalid_certs,
                oauth_client_id: None,
                state: AccountState::Ok,
            },
            &[(SecretKind::Password, input.password.as_str())],
        )?;
        self.store.get_account(id)
    }

    // ---------- 微软登录 ----------

    /// 开始一次浏览器登录。返回的对象里有需要打开的地址。
    pub async fn begin_ms_login(
        &self,
        mode: LoginMode,
        login_hint: Option<&str>,
    ) -> Result<PendingLogin> {
        PendingLogin::begin(BUILTIN_CLIENT_ID, mode, login_hint).await
    }

    /// 等用户在浏览器里完成登录，然后保存账号并探测通道。
    /// 调用方想取消时直接丢弃这个 future 即可，监听的端口会随之关闭。
    pub async fn finish_ms_login(&self, pending: PendingLogin) -> Result<Account> {
        let code = pending.wait_for_code(LOGIN_TIMEOUT).await?;
        let tokens = pending.exchange(self.http.as_ref(), &code).await?;

        let refresh_token = tokens.refresh_token.as_deref().ok_or_else(|| {
            Error::Auth("微软没有返回刷新令牌，无法保持登录".into())
        })?;
        let email = tokens
            .id_token
            .as_deref()
            .and_then(microsoft::email_from_id_token)
            .ok_or_else(|| Error::Auth("无法从登录结果里确定邮箱地址".into()))?;

        let id = match self.store.find_account_by_email(&email)? {
            // 已有的账号重新登录：换成内置应用和新令牌
            Some(existing) => {
                if existing.provider != Provider::Microsoft {
                    return Err(Error::Invalid(format!(
                        "{email} 已经作为自定义 IMAP 账号添加过，请先删除再用微软登录"
                    )));
                }
                self.store.set_oauth_client(existing.id, None)?;
                self.store
                    .put_secret(existing.id, SecretKind::RefreshToken, refresh_token)?;
                self.tokens.forget(existing.id);
                existing.id
            }
            None => self.store.insert_account(
                &NewAccount::microsoft(email, None),
                &[(SecretKind::RefreshToken, refresh_token)],
            )?,
        };

        self.probe_account(id).await?;
        self.store.get_account(id)
    }
}

/// 检查用户填写的 IMAP 配置，整理成连接参数。
fn validate_imap(input: &ImapConfigInput) -> Result<(ImapEndpoint, ImapAuth)> {
    let email = input.email.trim();
    let host = input.host.trim();

    if !email.contains('@') || email.contains(char::is_whitespace) {
        return Err(Error::Invalid("请填写完整的邮箱地址".into()));
    }
    if presets::is_microsoft(email) {
        return Err(Error::Invalid(
            "微软邮箱不支持密码登录，请改用\u{201c}微软登录\u{201d}或\u{201c}批量导入\u{201d}".into(),
        ));
    }
    if host.is_empty() || host.contains(char::is_whitespace) || host.contains('/') {
        return Err(Error::Invalid("请填写服务器地址，例如 imap.example.com".into()));
    }
    if input.port == 0 {
        return Err(Error::Invalid("端口号应在 1 到 65535 之间".into()));
    }
    if input.password.is_empty() {
        return Err(Error::Invalid("请填写密码或授权码".into()));
    }

    let user = input
        .login_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(email);

    Ok((
        ImapEndpoint {
            host: host.to_string(),
            port: input.port,
            security: input.security,
            accept_invalid_certs: input.accept_invalid_certs,
        },
        ImapAuth::Password {
            user: user.to_string(),
            password: input.password.clone(),
        },
    ))
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    use super::*;
    use crate::http::fake::{FakeHttp, json};
    use crate::probe::tests::FakeTester;
    use crate::store::tests::memory_store;

    const CID: &str = "9e5f94bc-e8a4-4e73-b8be-63364c29d753";

    fn core_with(tester: FakeTester) -> (Core, Arc<Store>, Arc<FakeHttp>) {
        let store = Arc::new(memory_store());
        // 令牌端点一律成功，并轮换出新的刷新令牌
        let http = Arc::new(FakeHttp::new(|_| {
            json(200, r#"{"access_token":"AT","refresh_token":"ROTATED","expires_in":3600}"#)
        }));
        let core = Core::with_parts(store.clone(), http.clone(), Arc::new(tester));
        (core, store, http)
    }

    fn four_part(email: &str, password: &str) -> String {
        format!("{email}----{password}----{CID}----TOKEN-{email}")
    }

    #[tokio::test]
    async fn 预览时区分新账号重复和已存在() {
        let (core, store, _) = core_with(FakeTester::default());
        store
            .insert_account(&NewAccount::microsoft("old@outlook.com", None), &[])
            .unwrap();

        let text = [
            four_part("new1@outlook.com", "p"),
            four_part("OLD@outlook.com", "p"),
            four_part("new2@outlook.com", "p"),
            four_part("new1@outlook.com", "p"),
            "坏掉的一行".to_string(),
        ]
        .join("\n");
        let preview = core.import_preview(&text).unwrap();

        assert_eq!(preview.total, 5);
        assert_eq!(preview.valid, 2);
        assert_eq!(preview.existing, 1);
        assert_eq!(preview.duplicates, 1);
        assert_eq!(preview.invalid.len(), 1);
        assert_eq!(preview.sample, vec!["new1@outlook.com", "new2@outlook.com"]);
        // 预览不写库
        assert_eq!(store.list_accounts().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn 导入后保存各自的应用标识令牌和密码() {
        let (core, store, _) = core_with(FakeTester::default());
        let text = format!(
            "{}\n{}",
            four_part("a@outlook.com", "pw-a"),
            four_part("b@hotmail.com", "")
        );
        let inserted = core.import_insert(&text).unwrap();
        assert_eq!(inserted.added.len(), 2);
        assert_eq!((inserted.skipped_existing, inserted.invalid), (0, 0));

        let a = store.get_account(inserted.added[0]).unwrap();
        assert_eq!(a.provider, Provider::Microsoft);
        assert_eq!(a.oauth_client_id.as_deref(), Some(CID));
        assert_eq!((a.channel, a.state), (None, AccountState::New));
        assert_eq!(
            store.get_secret(a.id, SecretKind::RefreshToken).unwrap().as_deref(),
            Some("TOKEN-a@outlook.com")
        );
        assert_eq!(store.get_secret(a.id, SecretKind::Password).unwrap().as_deref(), Some("pw-a"));
        // 没有密码的行不保存空密码
        assert_eq!(store.get_secret(inserted.added[1], SecretKind::Password).unwrap(), None);

        // 再导入一次：全部跳过，不覆盖
        let again = core.import_insert(&text).unwrap();
        assert!(again.added.is_empty());
        assert_eq!(again.skipped_existing, 2);
    }

    #[tokio::test]
    async fn 批量探测逐个汇报并写回结果() {
        let (core, store, _) = core_with(FakeTester::default());
        let text: Vec<_> = (0..7).map(|i| four_part(&format!("u{i}@outlook.com"), "p")).collect();
        let ids = core.import_insert(&text.join("\n")).unwrap().added;

        let mut reports = Vec::new();
        // 混入一个不存在的编号，应当被跳过
        let mut targets = ids.clone();
        targets.push(9999);
        core.probe_many(targets, 3, |report| reports.push(report)).await;

        assert_eq!(reports.len(), 7);
        assert!(reports.iter().all(|r| r.outcome == ProbeOutcome {
            channel: Some(Channel::Imap),
            state: AccountState::Ok,
            error: None
        }));
        for account in store.list_accounts().unwrap() {
            assert_eq!(account.channel, Some(Channel::Imap));
            // 探测过程中轮换出的令牌已保存
            assert_eq!(
                store.get_secret(account.id, SecretKind::RefreshToken).unwrap().as_deref(),
                Some("ROTATED")
            );
        }
    }

    #[tokio::test]
    async fn 删除账号后不再保留它的令牌缓存() {
        let (core, _, http) = core_with(FakeTester::default());
        let id = core.import_insert(&four_part("a@outlook.com", "p")).unwrap().added[0];
        core.probe_account(id).await.unwrap();
        let before = http.calls().len();

        assert_eq!(core.remove_accounts(&[id]).unwrap(), 1);
        assert!(matches!(core.get_account(id), Err(Error::NotFound)));
        assert!(matches!(core.probe_account(id).await, Err(Error::NotFound)));
        assert_eq!(http.calls().len(), before);
    }

    /// 令牌端点的假应答：身份令牌里带着登录的邮箱。
    fn login_http(email: &str) -> Arc<FakeHttp> {
        use base64::Engine;
        let encode = |text: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(text);
        let id_token = format!(
            "{}.{}.sig",
            encode("{}"),
            encode(&format!(r#"{{"email":"{email}"}}"#))
        );
        let body = format!(
            r#"{{"access_token":"AT","refresh_token":"RT-LOGIN","expires_in":3600,"id_token":"{id_token}"}}"#
        );
        Arc::new(FakeHttp::new(move |_| json(200, &body)))
    }

    /// 模拟用户在浏览器里登录完成后被跳回本机。
    async fn browser_redirect(auth_url: String) {
        use tokio::io::AsyncReadExt;
        let query: std::collections::HashMap<_, _> = url::Url::parse(&auth_url)
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect();
        let port = url::Url::parse(&query["redirect_uri"]).unwrap().port().unwrap();
        let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let request = format!("GET /?code=CODE&state={} HTTP/1.1\r\n\r\n", query["state"]);
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut page = String::new();
        socket.read_to_string(&mut page).await.unwrap();
        assert!(page.contains("登录完成"));
    }

    #[tokio::test]
    async fn 浏览器登录完成后保存账号并探测通道() {
        let store = Arc::new(memory_store());
        let http = login_http("New@Outlook.com");
        let core = Core::with_parts(store.clone(), http.clone(), Arc::new(FakeTester::default()));

        let pending = core.begin_ms_login(LoginMode::Imap, None).await.unwrap();
        let auth_url = pending.auth_url.clone();
        let (account, ()) = tokio::join!(core.finish_ms_login(pending), browser_redirect(auth_url));
        let account = account.unwrap();

        assert_eq!(account.email, "New@Outlook.com");
        assert_eq!(account.provider, Provider::Microsoft);
        // 用内置应用登录的账号不单独记录应用标识
        assert_eq!(account.oauth_client_id, None);
        assert_eq!((account.channel, account.state), (Some(Channel::Imap), AccountState::Ok));
        assert_eq!(
            store.get_secret(account.id, SecretKind::RefreshToken).unwrap().as_deref(),
            Some("RT-LOGIN")
        );

        let calls = http.calls();
        assert_eq!(calls[0].form["grant_type"], "authorization_code");
        assert_eq!(calls[0].form["code"], "CODE");
        assert_eq!(calls[0].form["client_id"], BUILTIN_CLIENT_ID);
    }

    #[tokio::test]
    async fn 已导入的账号重新登录后改用内置应用() {
        let store = Arc::new(memory_store());
        let http = login_http("a@outlook.com");
        let core = Core::with_parts(store.clone(), http.clone(), Arc::new(FakeTester::default()));
        let id = core.import_insert(&four_part("a@outlook.com", "p")).unwrap().added[0];
        store
            .set_probe_result(id, None, AccountState::AuthRequired, Some("令牌失效"))
            .unwrap();

        let pending = core
            .begin_ms_login(LoginMode::Graph, Some("a@outlook.com"))
            .await
            .unwrap();
        let auth_url = pending.auth_url.clone();
        let (account, ()) = tokio::join!(core.finish_ms_login(pending), browser_redirect(auth_url));
        let account = account.unwrap();

        // 还是同一个账号，没有新增
        assert_eq!(account.id, id);
        assert_eq!(store.list_accounts().unwrap().len(), 1);
        assert_eq!(account.oauth_client_id, None);
        assert_eq!(account.state, AccountState::Ok);
        assert_eq!(account.last_error, None);
        // 之后刷新令牌用的是内置应用和新令牌
        let refresh = http
            .calls()
            .into_iter()
            .find(|call| call.form["grant_type"] == "refresh_token")
            .unwrap();
        assert_eq!(refresh.form["client_id"], BUILTIN_CLIENT_ID);
        assert_eq!(refresh.form["refresh_token"], "RT-LOGIN");
    }

    #[tokio::test]
    async fn 登录的邮箱已是自定义账号时拒绝并保持原样() {
        let store = Arc::new(memory_store());
        let http = login_http("me@example.com");
        let core = Core::with_parts(store.clone(), http, Arc::new(FakeTester::default()));
        let port = imap_server(true).await;
        let existing = core.add_imap(&imap_input(port)).await.unwrap();

        let pending = core.begin_ms_login(LoginMode::Imap, None).await.unwrap();
        let auth_url = pending.auth_url.clone();
        let (result, ()) = tokio::join!(core.finish_ms_login(pending), browser_redirect(auth_url));

        assert!(matches!(result, Err(Error::Invalid(m)) if m.contains("自定义 IMAP")));
        assert_eq!(store.get_account(existing.id).unwrap(), existing);
    }

    fn imap_input(port: u16) -> ImapConfigInput {
        ImapConfigInput {
            email: " me@example.com ".into(),
            login_name: Some("me@example.com".into()),
            password: "pw".into(),
            host: " 127.0.0.1 ".into(),
            port,
            security: ImapSecurity::None,
            accept_invalid_certs: false,
        }
    }

    /// 接受任何登录的最小 IMAP 服务器，可以服务多个连接。
    async fn imap_server(accept_login: bool) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let (read, mut write) = socket.into_split();
                    let mut lines = BufReader::new(read).lines();
                    write.write_all(b"* OK ready\r\n").await.ok();
                    while let Ok(Some(line)) = lines.next_line().await {
                        let (tag, command) = line.split_once(' ').unwrap();
                        let reply = if command.starts_with("LOGIN") && !accept_login {
                            format!("{tag} NO wrong password\r\n")
                        } else if command.starts_with("CAPABILITY") {
                            format!("* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n")
                        } else if command.starts_with("LIST") {
                            format!("* LIST () \"/\" \"INBOX\"\r\n{tag} OK\r\n")
                        } else {
                            format!("{tag} OK\r\n")
                        };
                        if write.write_all(reply.as_bytes()).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });
        port
    }

    #[tokio::test]
    async fn 连接通过后保存自定义账号() {
        let (core, store, _) = core_with(FakeTester::default());
        let port = imap_server(true).await;

        let report = core.test_imap(&imap_input(port)).await.unwrap();
        assert!(report.ok, "{report:?}");
        // 只是测试，不保存
        assert!(store.list_accounts().unwrap().is_empty());

        let account = core.add_imap(&imap_input(port)).await.unwrap();
        assert_eq!(account.email, "me@example.com");
        assert_eq!(account.provider, Provider::Imap);
        assert_eq!((account.channel, account.state), (Some(Channel::Imap), AccountState::Ok));
        assert_eq!(account.imap_host.as_deref(), Some("127.0.0.1"));
        assert_eq!(account.imap_port, Some(port));
        // 登录名和邮箱相同时不单独保存
        assert_eq!(account.login_name, None);
        assert_eq!(
            store.get_secret(account.id, SecretKind::Password).unwrap().as_deref(),
            Some("pw")
        );

        let error = core.add_imap(&imap_input(port)).await.unwrap_err();
        assert!(matches!(error, Error::Invalid(m) if m.contains("已存在")));
    }

    #[tokio::test]
    async fn 连接不通时不保存并说明原因() {
        let (core, store, _) = core_with(FakeTester::default());
        let port = imap_server(false).await;

        let error = core.add_imap(&imap_input(port)).await.unwrap_err();
        assert!(matches!(&error, Error::Auth(m) if m.contains("wrong password")), "{error}");
        assert!(store.list_accounts().unwrap().is_empty());
    }

    #[tokio::test]
    async fn 填写不合规时不发起连接() {
        let (core, _, _) = core_with(FakeTester::default());
        let cases: [(&str, fn(&mut ImapConfigInput)); 6] = [
            ("邮箱地址", |i| i.email = "not-an-email".into()),
            ("微软邮箱", |i| i.email = "a@outlook.com".into()),
            ("服务器地址", |i| i.host = "  ".into()),
            ("服务器地址", |i| i.host = "https://imap.example.com/".into()),
            ("端口号", |i| i.port = 0),
            ("密码", |i| i.password.clear()),
        ];
        for (expected, change) in cases {
            let mut input = imap_input(993);
            change(&mut input);
            let error = core.test_imap(&input).await.unwrap_err();
            assert!(
                matches!(&error, Error::Invalid(m) if m.contains(expected)),
                "期望提到“{expected}”，实际：{error}"
            );
        }
    }
}
