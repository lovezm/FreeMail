//! 微软授权的本地事实与用户主动的刷新验证，不读取邮箱或探测邮箱通道。
use super::*;
use crate::auth::microsoft::{Resource, TokenFailure, TokenFailureKind};
use crate::model::Channel;

/// 时间为 Unix 毫秒。没有已知期限或历史时返回 null；完全不涉及令牌明文。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenStatus {
    pub last_refreshed_at: Option<i64>,
    pub last_rotated_at: Option<i64>,
    pub access_expires_at: Option<i64>,
}

impl Core {
    /// 账号列表用：各账号当前授权在本机上次成功刷新的时刻。不联网、不解密，只是本机记录，不是到期日。
    pub fn token_refresh_times(&self) -> Result<HashMap<i64, i64>> {
        self.store.refresh_times()
    }

    /// 查看不会联网；只展示当前收信资源的短期访问令牌期限。
    pub fn account_token_status(&self, id: i64) -> Result<TokenStatus> {
        let account = self.get_account(id)?;
        require_microsoft(&account)?;
        let (last_refreshed_at, last_rotated_at) = self.store.refresh_history(id)?;
        let access_expires_at = last_refreshed_at.and_then(|_| {
            let expiry = |res| self.tokens.reported_expiry_ms(id, res);
            match account.channel {
                Some(Channel::Graph) => expiry(Resource::Graph),
                Some(Channel::Imap) => expiry(Resource::Outlook),
                None => expiry(Resource::Outlook).or_else(|| expiry(Resource::Graph)),
            }
        });
        Ok(TokenStatus {
            last_refreshed_at,
            last_rotated_at,
            access_expires_at,
        })
    }

    /// 向微软验证一个账号的刷新令牌；不使用缓存假装成功，也不因此把账号标记为已能收信。
    pub async fn account_token_refresh(&self, id: i64) -> Result<TokenStatus> {
        let account = self.get_account(id)?;
        require_microsoft(&account)?;
        let proxy = self.proxy_for(id)?;
        crate::netroute::with_proxy(proxy.as_deref(), async {
            let read = match account.channel {
                Some(Channel::Graph) => Resource::Graph,
                _ => Resource::Outlook,
            };
            match self.tokens.verify_read_grant(id, read).await {
                Err(e) if account.channel.is_none() && e.kind == TokenFailureKind::Scope => {
                    // 没有已知通道，IMAP 缺权限时再尝试 Graph 只读；不实际连接邮箱。
                    self.tokens
                        .verify_read_grant(id, Resource::Graph)
                        .await
                        .map_err(|next| {
                            if next.kind == TokenFailureKind::Grant {
                                verification_error(e)
                            } else {
                                verification_error(next)
                            }
                        })?;
                }
                result => result.map_err(verification_error)?,
            }
            let status = self.account_token_status(id)?;
            if status.last_refreshed_at.is_none() {
                return Err(Error::Protocol("账号授权已变更，请重新验证。".into()));
            }
            Ok(status)
        })
        .await
    }
}

fn require_microsoft(account: &Account) -> Result<()> {
    if account.provider != Provider::Microsoft {
        return Err(Error::Invalid("此邮箱不使用微软刷新令牌。".into()));
    }
    Ok(())
}

// 不把服务端回显的字符串、请求参数或代理凭据交给界面。
fn verification_error(e: TokenFailure) -> Error {
    match e.kind {
        TokenFailureKind::Grant => {
            Error::Auth("当前刷新凭据未获接受，请重新登录微软账号或导入有效凭据。".into())
        }
        TokenFailureKind::Scope => {
            Error::Invalid("没有取得所需的读信权限，请核对授权；这不表示令牌已过期。".into())
        }
        TokenFailureKind::Client => {
            Error::Invalid("微软未认可此客户端，请核对客户端 ID 是否与刷新令牌匹配。".into())
        }
        TokenFailureKind::Network => {
            Error::Network("未能联系微软，请检查网络或代理后重试；本次未确认令牌是否有效。".into())
        }
        TokenFailureKind::Other => Error::Protocol(
            "本次验证未完成，请检查本机凭据或稍后重试；不能据此判定令牌过期。".into(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::fake::{FakeHttp, json};
    use crate::model::now_ms;
    use crate::probe::tests::FakeTester;
    use crate::receive::ReceiveSettings;
    use crate::store::tests::{memory_store, server_input};

    #[tokio::test]
    async fn 图形通道主动验证遵守代理且只请求读取权限() -> Result<()> {
        let store = Arc::new(memory_store());
        let id = store.insert_account(
            &NewAccount::microsoft("account@example.invalid", None),
            &[(SecretKind::RefreshToken, "test-start")],
        )?;
        store.set_probe_result(id, Some(Channel::Graph), AccountState::Ok, None)?;
        store.save_receive_settings(ReceiveSettings {
            proxy_url: Some("http://127.0.0.1:1080".into()),
            ..Default::default()
        })?;
        let http = Arc::new(FakeHttp::new(|c| {
            assert!(crate::netroute::proxy_enabled());
            assert_eq!(c.form["grant_type"], "refresh_token");
            assert_eq!(
                c.form["scope"],
                format!("{} offline_access", microsoft::SCOPE_GRAPH_MAIL_READ)
            );
            assert!(c.bearer.is_none());
            match c.form["refresh_token"].as_str() {
                "test-start" => json(
                    200,
                    r#"{"access_token":"test-a","refresh_token":"test-next","expires_in":"3600","scope":"Mail.Read"}"#,
                ),
                "test-next" => json(200, r#"{"access_token":"test-b","scope":"Mail.Read"}"#),
                _ => unreachable!(),
            }
        }));
        let core = Core::with_parts(store, http.clone(), Arc::new(FakeTester::default()));
        let before = now_ms();
        let status = core.account_token_status(id)?;
        assert!(status.last_refreshed_at.is_none() && status.access_expires_at.is_none());
        assert!(http.calls().is_empty());
        let first = core.account_token_refresh(id).await?;
        let after = now_ms();
        assert!(
            first
                .access_expires_at
                .is_some_and(|t| t >= before + 3_600_000 && t <= after + 3_600_000)
        );
        assert!(
            first.last_refreshed_at.is_some() && first.last_rotated_at == first.last_refreshed_at
        );
        core.tokens.access_token(id, Resource::Graph).await?;
        assert_eq!(http.calls().len(), 1);
        assert_eq!(core.account_token_status(id)?, first);
        let second = core.account_token_refresh(id).await?;
        assert_eq!(http.calls().len(), 2);
        assert_eq!(second.last_rotated_at, first.last_rotated_at);
        assert_eq!(second.access_expires_at, None); // 缺失的 expires_in 不等于一小时
        assert!(core.account_secrets(id)?.refresh_token.as_deref() == Some("test-next"));
        Ok(())
    }

    #[tokio::test]
    async fn 失败不会造出新记录也不回显远端错误或误判权限() -> Result<()> {
        let store = Arc::new(memory_store());
        let id = store.insert_account(
            &NewAccount::microsoft("account@example.invalid", None),
            &[(SecretKind::RefreshToken, "fixture")],
        )?;
        let http = Arc::new(FakeHttp::new(|c| {
            if c.url == microsoft::TOKEN_URL_CONSUMERS && c.form["scope"].contains("IMAP.") {
                return json(
                    400,
                    r#"{"error":"invalid_scope","error_description":"do-not-show-body"}"#,
                );
            }
            json(
                400,
                r#"{"error":"invalid_grant","error_description":"do-not-show-body"}"#,
            )
        }));
        let core = Core::with_parts(store.clone(), http.clone(), Arc::new(FakeTester::default()));
        let error = core.account_token_refresh(id).await.unwrap_err();
        assert_eq!(error.code(), "invalid"); // 并非两个读取资源均确认凭据失效
        assert!(!error.to_string().contains("do-not-show-body"));
        assert!(
            http.calls()
                .iter()
                .any(|c| c.form["scope"].contains(microsoft::SCOPE_GRAPH_MAIL_READ))
        );
        assert_eq!(store.refresh_history(id)?, (None, None));

        let server = store.save_server(&server_input("test", "mail.example.invalid", &[]))?;
        let ordinary = store.insert_account(
            &NewAccount::password("other@example.invalid", server.id, AccountState::Ok),
            &[],
        )?;
        let count = http.calls().len();
        assert_eq!(
            core.account_token_refresh(ordinary)
                .await
                .unwrap_err()
                .code(),
            "invalid"
        );
        assert_eq!(count, http.calls().len());

        let network = Core::with_parts(
            store,
            Arc::new(FakeHttp::new(|_| {
                Err(Error::Network("do-not-show-body".into()))
            })),
            Arc::new(FakeTester::default()),
        );
        let error = network.account_token_refresh(id).await.unwrap_err();
        assert_eq!(error.code(), "network");
        assert!(!error.to_string().contains("do-not-show-body"));
        assert!(
            network
                .account_token_status(id)?
                .last_refreshed_at
                .is_none()
        );
        Ok(())
    }
}
