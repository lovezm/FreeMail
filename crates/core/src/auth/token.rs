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
use crate::model::SecretKind;
use crate::store::Store;

/// 访问令牌剩余有效期少于这个值就提前刷新。
const EXPIRY_MARGIN: Duration = Duration::from_secs(300);

struct Cached {
    access_token: String,
    expires_at: Instant,
}

pub struct TokenManager {
    store: Arc<Store>,
    http: Arc<dyn HttpClient>,
    cache: Mutex<HashMap<(i64, Resource), Cached>>,
    /// 每个账号一把锁：同一账号的两次刷新不能并发，否则会互相覆盖轮换后的刷新令牌
    locks: Mutex<HashMap<i64, Arc<tokio::sync::Mutex<()>>>>,
}

impl TokenManager {
    pub fn new(store: Arc<Store>, http: Arc<dyn HttpClient>) -> Self {
        Self {
            store,
            http,
            cache: Mutex::new(HashMap::new()),
            locks: Mutex::new(HashMap::new()),
        }
    }

    /// 取得某个账号面向某个资源的访问令牌，必要时刷新。
    pub async fn access_token(
        &self,
        account_id: i64,
        resource: Resource,
    ) -> Result<String, TokenFailure> {
        if let Some(token) = self.cached(account_id, resource) {
            return Ok(token);
        }

        let lock = self.account_lock(account_id);
        let _guard = lock.lock().await;
        // 等锁期间可能已经有别的任务刷新好了
        if let Some(token) = self.cached(account_id, resource) {
            return Ok(token);
        }

        let account = self.store.get_account(account_id).map_err(internal)?;
        let refresh_token = self
            .store
            .get_secret(account_id, SecretKind::RefreshToken)
            .map_err(internal)?
            .ok_or_else(|| {
                TokenFailure::new(TokenFailureKind::Grant, "这个账号没有保存刷新令牌，需要重新授权")
            })?;
        let client_id = account.oauth_client_id.as_deref().unwrap_or(BUILTIN_CLIENT_ID);

        let (tokens, endpoint) = self
            .refresh_any(
                client_id,
                &refresh_token,
                resource,
                account.oauth_token_endpoint.as_deref(),
            )
            .await?;

        // 先把轮换出来的新刷新令牌存好，再把访问令牌交出去。
        // 顺序反过来的话，一旦中途崩溃，手里就只剩一个可能已被作废的旧令牌。
        if let Some(rotated) = tokens.refresh_token.as_deref()
            && rotated != refresh_token
        {
            self.store
                .put_secret(account_id, SecretKind::RefreshToken, rotated)
                .map_err(internal)?;
        }
        if account.oauth_token_endpoint.as_deref() != Some(endpoint) {
            self.store
                .set_token_endpoint(account_id, endpoint)
                .map_err(internal)?;
        }

        self.cache.lock().unwrap().insert(
            (account_id, resource),
            Cached {
                access_token: tokens.access_token.clone(),
                expires_at: tokens.expires_at,
            },
        );
        Ok(tokens.access_token)
    }

    /// 丢弃缓存的访问令牌。服务器拒绝了一个看似有效的令牌时调用，下次会重新刷新。
    pub fn invalidate(&self, account_id: i64, resource: Resource) {
        self.cache.lock().unwrap().remove(&(account_id, resource));
    }

    /// 账号被删除或重新登录后，清掉它的全部缓存。
    pub fn forget(&self, account_id: i64) {
        self.cache.lock().unwrap().retain(|(id, _), _| *id != account_id);
        self.locks.lock().unwrap().remove(&account_id);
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
        client_id: &str,
        refresh_token: &str,
        resource: Resource,
        remembered_endpoint: Option<&str>,
    ) -> Result<(TokenSet, &'static str), TokenFailure> {
        let mut worst: Option<TokenFailure> = None;

        for endpoint in endpoint_order(remembered_endpoint) {
            for scope in resource.scope_candidates() {
                let attempt = microsoft::refresh(
                    self.http.as_ref(),
                    endpoint,
                    client_id,
                    refresh_token,
                    scope.as_deref(),
                )
                .await
                .and_then(|tokens| ensure_granted(tokens, resource));

                let failure = match attempt {
                    Ok(tokens) => return Ok((tokens, endpoint)),
                    Err(failure) => failure,
                };
                let kind = failure.kind;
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
        Err(worst.expect("至少尝试过一次"))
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
    use crate::model::NewAccount;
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
