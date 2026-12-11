//! 访问令牌管理。
//!
//! 这是唯一读写刷新令牌的地方。它负责：缓存访问令牌、快过期时刷新、
//! 依次尝试各个端点和权限范围，以及把微软轮换出来的新刷新令牌先存好再返回。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::auth::microsoft::{
    self, BUILTIN_CLIENT_ID, Resource, TOKEN_URL_CONSUMERS, TOKEN_URL_LIVE, TokenFailure,
    TokenFailureKind, TokenSet,
};
use crate::http::HttpClient;
use crate::model::Account;
use crate::store::Store;

/// 访问令牌剩余有效期少于这个值就提前刷新。
const EXPIRY_MARGIN: Duration = Duration::from_secs(300);

struct Cached {
    reported_expiry_ms: Option<i64>,
    access_token: String,
    expires_at: Instant,
}

pub struct TokenManager {
    store: Arc<Store>,
    http: Arc<dyn HttpClient>,
    cache: Mutex<HashMap<(i64, Resource), Cached>>,
    /// 每个账号一把锁：同一账号的两次刷新不能并发，否则会互相覆盖轮换后的刷新令牌
    locks: Mutex<HashMap<i64, Arc<tokio::sync::Mutex<()>>>>,
    /// 最近一次换令牌确认刷新令牌本身失效（Grant）的时刻（毫秒时间戳）。换令牌成功、forget 时去掉。
    /// 收取据此判断授权错误是不是凭据失效（见 `revoked_since`）
    revoked: Mutex<HashMap<i64, i64>>,
}

impl TokenManager {
    pub fn new(store: Arc<Store>, http: Arc<dyn HttpClient>) -> Self {
        Self {
            store,
            http,
            cache: Mutex::new(HashMap::new()),
            locks: Mutex::new(HashMap::new()),
            revoked: Mutex::new(HashMap::new()),
        }
    }

    /// 取得某个账号面向某个资源的访问令牌，必要时刷新。
    pub async fn access_token(
        &self,
        account_id: i64,
        resource: Resource,
    ) -> Result<String, TokenFailure> {
        self.get_or_refresh(account_id, resource, false).await
    }

    /// 用户明确验证时一定与微软兑换；不先删除缓存，临时网络失败不破坏尚可用的授权。
    pub(crate) async fn verify_read_grant(
        &self, account_id: i64, resource: Resource,
    ) -> Result<(), TokenFailure> {
        self.get_or_refresh(account_id, resource, true).await.map(drop)
    }

    /// 仅读取当前进程中该收信资源的缓存元数据，不解密凭据或发出网络请求。
    pub(crate) fn reported_expiry_ms(&self, account_id: i64, resource: Resource) -> Option<i64> {
        let cache = self.cache.lock().unwrap();
        let cached = cache.get(&(account_id, resource))?;
        if cached.expires_at <= Instant::now() { return None; }
        cached.reported_expiry_ms
    }

    async fn get_or_refresh(
        &self, account_id: i64, resource: Resource, verify: bool,
    ) -> Result<String, TokenFailure> {
        if !verify && let Some(token) = self.cached(account_id, resource) {
            return Ok(token);
        }

        let lock = self.account_lock(account_id);
        let _guard = lock.lock().await;
        // 收信等待期间可能已刷新；只有主动验证绕过缓存并仍使用同一把锁。
        if !verify && let Some(token) = self.cached(account_id, resource) {
            return Ok(token);
        }
        let tokens = match self.exchange(account_id, resource, verify).await {
            Ok(tokens) => tokens,
            Err(failure) => {
                if failure.kind == TokenFailureKind::Grant {
                    self.mark_revoked(account_id, &lock);
                }
                return Err(failure);
            }
        };
        // forget 与发布缓存以相同顺序持锁；旧刷新不能重新填入刚失效的缓存。
        let locks = self.locks.lock().unwrap();
        if !locks.get(&account_id).is_some_and(|current|Arc::ptr_eq(current,&lock)) {
            return Err(TokenFailure::new(TokenFailureKind::Other,"账号授权已变更，请重新操作"));
        }
        self.revoked.lock().unwrap().remove(&account_id);
        self.cache.lock().unwrap().insert(
            (account_id, resource),
            Cached {
                access_token: tokens.access_token.clone(),
                expires_at: tokens.expires_at,
                reported_expiry_ms: tokens.reported_expiry_ms,
            },
        );
        Ok(tokens.access_token)
    }

    /// 读出刷新令牌并与微软兑换。没存刷新令牌和刷新令牌被拒一样算 Grant。
    async fn exchange(
        &self, account_id: i64, resource: Resource, verify: bool,
    ) -> Result<TokenSet, TokenFailure> {
        let (account, refresh_token) = self.store.refresh_input(account_id).map_err(internal)?;
        let refresh_token = refresh_token
            .ok_or_else(|| {
                TokenFailure::new(TokenFailureKind::Grant, "这个账号没有保存刷新令牌，需要重新授权")
            })?;
        self.refresh_any(&account, refresh_token, resource, verify).await
    }

    /// 记下这个账号的刷新令牌刚被确认失效。账号锁已经换了（期间 forget 过）就不记：
    /// 旧刷新的结论不能落到刚换上的新凭据头上。
    fn mark_revoked(&self, account_id: i64, lock: &Arc<tokio::sync::Mutex<()>>) {
        let locks = self.locks.lock().unwrap();
        if locks.get(&account_id).is_some_and(|current| Arc::ptr_eq(current, lock)) {
            self.revoked.lock().unwrap().insert(account_id, crate::model::now_ms());
        }
    }

    /// 从 `since`（毫秒时间戳）起，有没有一次换令牌确认这个账号的刷新令牌失效、而且之后没再换成功或重新授权。
    pub(crate) fn revoked_since(&self, account_id: i64, since: i64) -> bool {
        self.revoked.lock().unwrap().get(&account_id).is_some_and(|at| *at >= since)
    }

    /// 丢弃缓存的访问令牌。服务器拒绝了一个看似有效的令牌时调用，下次会重新刷新。
    pub fn invalidate(&self, account_id: i64, resource: Resource) {
        self.cache.lock().unwrap().remove(&(account_id, resource));
    }

    /// 账号被删除或重新登录后，清掉它的全部缓存。
    pub fn forget(&self, account_id: i64) {
        let mut locks = self.locks.lock().unwrap();
        locks.remove(&account_id);
        self.cache.lock().unwrap().retain(|(id, _), _| *id != account_id);
        self.revoked.lock().unwrap().remove(&account_id);
    }

    fn cached(&self, account_id: i64, resource: Resource) -> Option<String> {
        let cache = self.cache.lock().unwrap();
        let entry = cache.get(&(account_id, resource))?;
        (entry.expires_at > Instant::now() + EXPIRY_MARGIN).then(|| entry.access_token.clone())
    }

    fn account_lock(&self, account_id: i64) -> Arc<tokio::sync::Mutex<()>> {
        self.locks
            .lock()
            .unwrap()
            .entry(account_id)
            .or_default()
            .clone()
    }

    /// 依次尝试各端点、各权限范围，返回第一个成功的结果和它所用的端点。
    async fn refresh_any(
        &self,
        account: &Account,
        mut refresh_token: String,
        resource: Resource,
        verify: bool,
    ) -> Result<TokenSet, TokenFailure> {
        let client_id=account.oauth_client_id.as_deref().unwrap_or(BUILTIN_CLIENT_ID);
        let mut worst: Option<TokenFailure> = None;

        let scopes = if verify {
            // 检查授权只请求读信所需的权限，不探测发信、删除或默认的整套权限。
            let scope = match resource {
                Resource::Outlook => microsoft::SCOPE_IMAP,
                Resource::Graph => microsoft::SCOPE_GRAPH_MAIL_READ,
                _ => return Err(TokenFailure::new(TokenFailureKind::Other, "请选择收信资源")),
            };
            vec![Some(format!("{scope} {}", microsoft::SCOPE_OFFLINE))]
        } else {
            resource.scope_candidates()
        };
        let mut scope_failure = None;
        for endpoint in endpoint_order(account.oauth_token_endpoint.as_deref()) {
            for scope in &scopes {
                let attempt = microsoft::refresh(
                    self.http.as_ref(),
                    endpoint,
                    client_id,
                    &refresh_token,
                    scope.as_deref(),
                ).await;
                // 即使授权不足，服务端成功刷新时仍可能轮换 refresh_token。
                // 先持久化并携带新值进入下一次尝试，绝不覆盖途中人工更换的凭据。
                let attempt = match attempt {
                    Ok(tokens) => {
                        self.store.commit_refresh(account, &refresh_token, tokens.refresh_token.as_deref(), endpoint).map_err(internal)?;
                        if let Some(new) = &tokens.refresh_token { refresh_token.clone_from(new); }
                        ensure_granted(tokens,resource)
                    }
                    Err(err) => Err(err),
                };

                let failure = match attempt {
                    Ok(tokens) => return Ok(tokens),
                    Err(failure) => failure,
                };
                let kind = failure.kind;
                if verify && kind == TokenFailureKind::Scope {
                    scope_failure = Some(failure.clone());
                }
                keep_more_informative(&mut worst, failure);

                match kind {
                    // 没连上服务器，再试别的组合也没有意义
                    TokenFailureKind::Network => return Err(worst.expect("刚记录过失败")),
                    // 令牌或应用在这个端点不被认可，换权限范围无济于事，直接换端点
                    TokenFailureKind::Grant | TokenFailureKind::Client => break,
                    // 权限不对，换一个权限范围再试
                    TokenFailureKind::Scope | TokenFailureKind::Other => {}
                }
            }
        }
        // 某端点明确报告缺权限，另一个端点不认此令牌，并不表示授权已过期。
        let mut failure = scope_failure.or(worst).expect("至少尝试过一次");
        if resource == Resource::GraphWrite
            && matches!(failure.kind, TokenFailureKind::Grant | TokenFailureKind::Scope)
        {
            failure.message = format!("{}；更改服务器上的邮件需要重新授权 Mail.ReadWrite", failure.message);
        }
        Err(failure)
    }
}

/// 端点的尝试顺序：上次成功的排最前。
fn endpoint_order(remembered: Option<&str>) -> Vec<&'static str> {
    let mut order = vec![TOKEN_URL_CONSUMERS, TOKEN_URL_LIVE];
    if remembered == Some(TOKEN_URL_LIVE) {
        order.reverse();
    }
    order
}

/// 服务器在应答里说明了授予的权限时，确认它确实覆盖所需的资源。
/// 不带 scope 参数刷新时，拿回来的可能是另一个资源的令牌。
fn ensure_granted(tokens: TokenSet, resource: Resource) -> Result<TokenSet, TokenFailure> {
    match tokens.scope.as_deref() {
        Some(scope) if !scope.trim().is_empty() && !resource.is_granted_by(scope) => {
            Err(TokenFailure::new(
                TokenFailureKind::Scope,
                format!("令牌没有 {} 权限", resource.label()),
            ))
        }
        _ => Ok(tokens),
    }
}

/// 多次尝试都失败时，留下对用户最有用的那条：令牌失效 > 权限不足 > 应用不被认可 > 其他。
fn keep_more_informative(current: &mut Option<TokenFailure>, new: TokenFailure) {
    fn rank(kind: TokenFailureKind) -> u8 {
        match kind {
            TokenFailureKind::Network => 4,
            TokenFailureKind::Grant => 3,
            TokenFailureKind::Scope => 2,
            TokenFailureKind::Client => 1,
            TokenFailureKind::Other => 0,
        }
    }
    match current {
        Some(existing) if rank(existing.kind) >= rank(new.kind) => {}
        _ => *current = Some(new),
    }
}

fn internal(error: crate::Error) -> TokenFailure {
    TokenFailure::new(TokenFailureKind::Other, error.to_string())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::http::fake::{Call, FakeHttp, json};
    use crate::http::HttpResponse;
    use crate::model::{NewAccount, SecretKind};
    use crate::store::tests::memory_store;

    const OK_IMAP: &str = r#"{"access_token":"AT","refresh_token":"RT2","expires_in":3600,
        "scope":"https://outlook.office.com/IMAP.AccessAsUser.All"}"#;
    const ERR_GRANT: &str =
        r#"{"error":"invalid_grant","error_description":"AADSTS70008: expired"}"#;
    const ERR_SCOPE: &str =
        r#"{"error":"invalid_grant","error_description":"AADSTS70000: scopes unauthorized"}"#;
    const ERR_CLIENT: &str =
        r#"{"error":"unauthorized_client","error_description":"AADSTS700016: not found"}"#;

    fn setup(
        client_id: Option<&str>,
        handler: impl Fn(&Call) -> crate::Result<HttpResponse> + Send + Sync + 'static,
    ) -> (Arc<Store>, Arc<FakeHttp>, TokenManager, i64) {
        let store = Arc::new(memory_store());
        let id = store
            .insert_account(
                &NewAccount::microsoft("a@outlook.com", client_id.map(str::to_string)),
                &[(SecretKind::RefreshToken, "RT1")],
            )
            .unwrap();
        let http = Arc::new(FakeHttp::new(handler));
        let manager = TokenManager::new(store.clone(), http.clone());
        (store, http, manager, id)
    }

    #[tokio::test]
    async fn 刷新成功后保存轮换出的新令牌和端点() {
        let (store, http, manager, id) = setup(Some("imported-client"), |_| json(200, OK_IMAP));

        let token = manager.access_token(id, Resource::Outlook).await.unwrap();
        assert_eq!(token, "AT");
        assert_eq!(
            store.get_secret(id, SecretKind::RefreshToken).unwrap().as_deref(),
            Some("RT2")
        );
        assert_eq!(
            store.get_account(id).unwrap().oauth_token_endpoint.as_deref(),
            Some(TOKEN_URL_CONSUMERS)
        );

        let call = &http.calls()[0];
        assert_eq!(call.form["client_id"], "imported-client");
        assert_eq!(call.form["refresh_token"], "RT1");
        assert!(call.form["scope"].contains("IMAP.AccessAsUser.All"));
    }

    #[tokio::test]
    async fn 没有指定应用时使用内置应用() {
        let (_, http, manager, id) = setup(None, |_| json(200, OK_IMAP));
        manager.access_token(id, Resource::Outlook).await.unwrap();
        assert_eq!(http.calls()[0].form["client_id"], BUILTIN_CLIENT_ID);
    }

    #[tokio::test]
    async fn 有效期内直接用缓存不再请求() {
        let (_, http, manager, id) = setup(None, |_| json(200, OK_IMAP));
        manager.access_token(id, Resource::Outlook).await.unwrap();
        manager.access_token(id, Resource::Outlook).await.unwrap();
        assert_eq!(http.calls().len(), 1);

        manager.invalidate(id, Resource::Outlook);
        manager.access_token(id, Resource::Outlook).await.unwrap();
        assert_eq!(http.calls().len(), 2);
        // 第二次刷新用的是轮换后的新令牌
        assert_eq!(http.calls()[1].form["refresh_token"], "RT2");
    }

    #[tokio::test]
    async fn 快过期的令牌会被提前刷新() {
        let (_, http, manager, id) = setup(None, |_| {
            json(200, r#"{"access_token":"AT","expires_in":120}"#)
        });
        manager.access_token(id, Resource::Outlook).await.unwrap();
        manager.access_token(id, Resource::Outlook).await.unwrap();
        assert_eq!(http.calls().len(), 2);
    }

    #[tokio::test]
    async fn 并发请求只刷新一次() {
        let (_, http, manager, id) = setup(None, |_| json(200, OK_IMAP));
        let manager = Arc::new(manager);
        let tasks: Vec<_> = (0..8)
            .map(|_| {
                let manager = manager.clone();
                tokio::spawn(async move { manager.access_token(id, Resource::Outlook).await })
            })
            .collect();
        for task in tasks {
            assert_eq!(task.await.unwrap().unwrap(), "AT");
        }
        assert_eq!(http.calls().len(), 1);
    }

    #[tokio::test]
    async fn 发信换令牌权限不足时仍保存轮换值用于下一次尝试() {
        let (store,http,manager,id)=setup(None, |call| match &call.form["refresh_token"][..] {
            "RT1" => json(200,r#"{"access_token":"read-only","refresh_token":"RT2","scope":"Mail.Read"}"#),
            "RT2" => json(200,r#"{"access_token":"can-send","scope":"Mail.Send"}"#),
            _=>unreachable!()
        });
        assert_eq!(manager.access_token(id,Resource::GraphSend).await.unwrap(),"can-send");
        assert_eq!(store.get_secret(id,SecretKind::RefreshToken).unwrap().as_deref(),Some("RT2"));
        assert_eq!(http.calls().len(),2);
    }

    #[tokio::test]
    async fn 网络等待中重新授权不会被旧刷新覆盖也不产生缓存() {
        let store=Arc::new(memory_store());
        let id=store.insert_account(&NewAccount::microsoft("a@example.test",None),&[(SecretKind::RefreshToken,"old")]).unwrap();
        let db=store.clone();
        let http=Arc::new(FakeHttp::new(move|call| {
            if call.form["refresh_token"]=="old" {
                db.put_secret(id,SecretKind::RefreshToken,"manually-updated")?;
                return json(200,OK_IMAP);
            }
            assert_eq!(call.form["refresh_token"],"manually-updated");
            json(200,r#"{"access_token":"new","scope":"Mail.Send"}"#)
        }));
        let manager=TokenManager::new(store.clone(),http.clone());
        assert!(manager.access_token(id,Resource::GraphSend).await.is_err());
        assert_eq!(store.get_secret(id,SecretKind::RefreshToken).unwrap().as_deref(),Some("manually-updated"));
        assert_eq!(manager.access_token(id,Resource::GraphSend).await.unwrap(),"new");
        assert_eq!(http.calls().len(),2);
    }

    #[tokio::test]
    async fn 权限不足时换下一个权限范围() {
        let (_, http, manager, id) = setup(None, |call| {
            match call.form.get("scope").map(String::as_str) {
                Some(scope) if scope.contains("Mail.ReadWrite") => json(400, ERR_SCOPE),
                Some(scope) if scope.contains("Mail.Read") => json(
                    200,
                    r#"{"access_token":"GT","scope":"https://graph.microsoft.com/Mail.Read"}"#,
                ),
                _ => json(400, ERR_SCOPE),
            }
        });
        assert_eq!(manager.access_token(id, Resource::Graph).await.unwrap(), "GT");
        assert_eq!(http.calls().len(), 2);
    }

    #[tokio::test]
    async fn 只读缓存不用于移动且读写授权失败有明确提示() {
        let (_, http, manager, id) = setup(Some("test-client"), |_| {
            json(200, r#"{"access_token":"read-only","scope":"Mail.Read"}"#)
        });
        assert_eq!(manager.access_token(id, Resource::Graph).await.unwrap(), "read-only");
        let failure = manager.access_token(id, Resource::GraphWrite).await.unwrap_err();
        assert_eq!(failure.kind, TokenFailureKind::Scope);
        assert!(failure.message.contains("重新授权 Mail.ReadWrite"));
        assert!(http.calls().len() > 1);
        assert_eq!(manager.access_token(id, Resource::Graph).await.unwrap(), "read-only");
    }

    #[tokio::test]
    async fn 令牌失效时不再换权限范围而是换端点() {
        let (store, http, manager, id) = setup(None, |call| {
            if call.url == TOKEN_URL_LIVE {
                json(200, r#"{"access_token":"LIVE"}"#)
            } else {
                json(400, ERR_GRANT)
            }
        });
        assert_eq!(manager.access_token(id, Resource::Graph).await.unwrap(), "LIVE");
        let urls: Vec<_> = http.calls().iter().map(|c| c.url.clone()).collect();
        assert_eq!(urls, vec![TOKEN_URL_CONSUMERS, TOKEN_URL_LIVE]);
        assert_eq!(
            store.get_account(id).unwrap().oauth_token_endpoint.as_deref(),
            Some(TOKEN_URL_LIVE)
        );

        // 记住了能用的端点，下次直接从它开始
        manager.invalidate(id, Resource::Graph);
        manager.access_token(id, Resource::Graph).await.unwrap();
        assert_eq!(http.calls().last().unwrap().url, TOKEN_URL_LIVE);
        assert_eq!(http.calls().len(), 3);
    }

    #[tokio::test]
    async fn 全部失败时报告最有用的原因() {
        let (store, http, manager, id) = setup(None, |call| {
            if call.url == TOKEN_URL_LIVE {
                json(400, ERR_GRANT)
            } else {
                json(400, ERR_CLIENT)
            }
        });
        let failure = manager.access_token(id, Resource::Outlook).await.unwrap_err();
        assert_eq!(failure.kind, TokenFailureKind::Grant);
        assert_eq!(http.calls().len(), 2);
        // 失败时不改动已保存的令牌
        assert_eq!(
            store.get_secret(id, SecretKind::RefreshToken).unwrap().as_deref(),
            Some("RT1")
        );
    }

    #[tokio::test]
    async fn 网络故障立即返回不再尝试其他组合() {
        let (_, http, manager, id) =
            setup(None, |_| Err(crate::Error::Network("请求超时".into())));
        let failure = manager.access_token(id, Resource::Graph).await.unwrap_err();
        assert_eq!(failure.kind, TokenFailureKind::Network);
        assert_eq!(http.calls().len(), 1);
    }

    #[tokio::test]
    async fn 不带权限范围刷新时拒绝别的资源的令牌() {
        // 令牌只有 Graph 权限：带 IMAP 范围刷新被拒，不带范围刷新拿回的是 Graph 令牌
        let (_, _, manager, id) = setup(None, |call| {
            if call.form.contains_key("scope") {
                json(400, ERR_SCOPE)
            } else {
                json(
                    200,
                    r#"{"access_token":"GT","scope":"https://graph.microsoft.com/Mail.Read"}"#,
                )
            }
        });
        let failure = manager.access_token(id, Resource::Outlook).await.unwrap_err();
        assert_eq!(failure.kind, TokenFailureKind::Scope);
        assert_eq!(manager.access_token(id, Resource::Graph).await.unwrap(), "GT");
    }

    #[tokio::test]
    async fn 两个资源的令牌分开缓存() {
        let counter = Arc::new(AtomicUsize::new(0));
        let seen = counter.clone();
        let (_, _, manager, id) = setup(None, move |call| {
            seen.fetch_add(1, Ordering::SeqCst);
            if call.form["scope"].contains("outlook.office.com") {
                json(200, r#"{"access_token":"IMAP-AT","expires_in":3600}"#)
            } else {
                json(200, r#"{"access_token":"GRAPH-AT","expires_in":3600}"#)
            }
        });
        assert_eq!(manager.access_token(id, Resource::Outlook).await.unwrap(), "IMAP-AT");
        assert_eq!(manager.access_token(id, Resource::Graph).await.unwrap(), "GRAPH-AT");
        assert_eq!(manager.access_token(id, Resource::Outlook).await.unwrap(), "IMAP-AT");
        assert_eq!(counter.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn 确认刷新令牌失效时记下成功或忘掉以后清掉() {
        let mode = Arc::new(Mutex::new("grant"));
        let current = mode.clone();
        let (_, _, manager, id) = setup(None, move |_| match *current.lock().unwrap() {
            "grant" => json(400, ERR_GRANT),
            "scope" => json(400, ERR_SCOPE),
            "network" => Err(crate::Error::Network("请求超时".into())),
            _ => json(200, OK_IMAP),
        });
        let before = crate::model::now_ms();
        assert!(!manager.revoked_since(id, before), "没换过令牌时不算");
        let failure = manager.access_token(id, Resource::Outlook).await.unwrap_err();
        assert_eq!(failure.kind, TokenFailureKind::Grant);
        assert!(manager.revoked_since(id, before));
        assert!(!manager.revoked_since(id, crate::model::now_ms() + 1), "只认给定时刻以后的");
        // 重新登录、改凭据、删账号都走 forget
        manager.forget(id);
        assert!(!manager.revoked_since(id, before));

        // 再失效一次，接着换令牌成功
        assert!(manager.access_token(id, Resource::Outlook).await.is_err());
        assert!(manager.revoked_since(id, before));
        *mode.lock().unwrap() = "ok";
        manager.access_token(id, Resource::Outlook).await.unwrap();
        assert!(!manager.revoked_since(id, before), "换令牌成功以后不再算失效");

        // 缺权限、网络错误都不是凭据失效
        for kind in ["scope", "network"] {
            *mode.lock().unwrap() = kind;
            manager.invalidate(id, Resource::Outlook);
            assert!(manager.access_token(id, Resource::Outlook).await.is_err(), "{kind}");
            assert!(!manager.revoked_since(id, before), "{kind}");
        }

        // 账号没存刷新令牌：和刷新令牌被拒一样算失效
        let store = Arc::new(memory_store());
        let bare = store.insert_account(&NewAccount::microsoft("bare@example.com", None), &[]).unwrap();
        let http = Arc::new(FakeHttp::new(|_| json(200, OK_IMAP)));
        let manager = TokenManager::new(store, http.clone());
        assert!(manager.access_token(bare, Resource::Graph).await.is_err());
        assert!(manager.revoked_since(bare, before));
        assert!(http.calls().is_empty());
    }

    #[tokio::test]
    async fn 旧刷新在forget之后才失效不标记() {
        let slot: Arc<std::sync::OnceLock<Arc<TokenManager>>> = Arc::new(std::sync::OnceLock::new());
        let handle = slot.clone();
        let store = Arc::new(memory_store());
        let id = store
            .insert_account(&NewAccount::microsoft("a@example.test", None), &[(SecretKind::RefreshToken, "old")])
            .unwrap();
        let http = Arc::new(FakeHttp::new(move |_| {
            // 请求还在路上，用户重新登录了这个账号
            handle.get().expect("已经放进去了").forget(id);
            json(400, ERR_GRANT)
        }));
        let manager = Arc::new(TokenManager::new(store, http.clone()));
        assert!(slot.set(manager.clone()).is_ok());
        let before = crate::model::now_ms();
        let failure = manager.access_token(id, Resource::Outlook).await.unwrap_err();
        assert_eq!(failure.kind, TokenFailureKind::Grant);
        assert!(!http.calls().is_empty());
        assert!(!manager.revoked_since(id, before), "旧刷新的结论不能落到刚换上的新凭据头上");
    }

    #[tokio::test]
    async fn 没有刷新令牌的账号需要重新授权() {
        let store = Arc::new(memory_store());
        let id = store
            .insert_account(&NewAccount::microsoft("a@outlook.com", None), &[])
            .unwrap();
        let http = Arc::new(FakeHttp::new(|_| json(200, OK_IMAP)));
        let manager = TokenManager::new(store, http.clone());
        let failure = manager.access_token(id, Resource::Outlook).await.unwrap_err();
        assert_eq!(failure.kind, TokenFailureKind::Grant);
        assert!(http.calls().is_empty());
    }
}
