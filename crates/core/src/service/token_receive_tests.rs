//! 用收信的实际服务入口验证轮换和重启，而非只单测令牌解析。远端响应均为内存样本。
use super::*;
use crate::http::fake::{FakeHttp, json};
use crate::model::Channel;
use crate::receive::ReceiveFolders;
use crate::secrets::MemoryKeyStore;

#[tokio::test]
async fn 收信按需续期并跨重启使用新令牌() -> Result<()> {
    let dir = std::env::temp_dir().join(format!(
        "freemail-token-receive-{:x}",
        getrandom::u64().unwrap()
    ));
    std::fs::create_dir(&dir)?;
    let key = MemoryKeyStore::default();
    let http = Arc::new(FakeHttp::new(|c| {
        if c.bearer.is_some() {
            assert!(
                c.url
                    .starts_with("https://graph.microsoft.com/v1.0/me/mailFolders/")
            );
            return json(200, r#"{"value":[]}"#);
        }
        assert!(matches!(
            c.url.as_str(),
            microsoft::TOKEN_URL_CONSUMERS | microsoft::TOKEN_URL_LIVE
        ));
        assert_eq!(c.form["grant_type"], "refresh_token");
        let round = match c.form["refresh_token"].as_str() {
            "sample-0" => 1,
            "sample-1" => 2,
            "sample-2" => 3,
            "sample-3" => {
                return json(
                    400,
                    r#"{"error":"invalid_grant","error_description":"revoked"}"#,
                );
            }
            _ => panic!("未使用最近一次轮换返回的令牌"),
        };
        json(200, &serde_json::json!({
            "access_token":format!("access-{round}"), "refresh_token": format!("sample-{round}"),
            "expires_in": 3600, "scope":"Mail.Read"
        }).to_string())
    }));
    let open = || -> Result<Core> {
        let db = Store::open(&dir.join("test.db"), Cipher::load_or_create(&key)?)?;
        Ok(Core::with_parts(
            Arc::new(db),
            http.clone(),
            Arc::new(LiveTester::new(http.clone())),
        ))
    };
    let count_grants = || {
        http.calls()
            .iter()
            .filter(|call| call.form.contains_key("grant_type"))
            .count()
    };
    let (id, saved) = {
        let core = open()?;
        let mut account = NewAccount::microsoft("inbox@example.invalid", None);
        account.channel = Some(Channel::Graph);
        account.state = AccountState::Ok;
        let id = core
            .store
            .insert_account(&account, &[(SecretKind::RefreshToken, "sample-0")])?;
        let a = core.get_account(id)?;
        assert!(core.account_token_status(id)?.last_refreshed_at.is_none());
        assert!(http.calls().is_empty());

        core.receive_account(&a, ReceiveFolders::Incoming, None, |_| {})
            .await?;
        let first = core.account_token_status(id)?;
        assert!(first.last_refreshed_at.is_some() && first.last_rotated_at.is_some());
        assert!(first.access_expires_at > first.last_refreshed_at);
        assert_eq!(count_grants(), 1);
        core.receive_account(&a, ReceiveFolders::Incoming, None, |_| {})
            .await?;
        assert_eq!(core.account_token_status(id)?, first);
        assert_eq!(count_grants(), 1, "短期重复收信不强制续期");

        let before = http.calls().len();
        let fresh = core.account_token_refresh(id).await?;
        assert_eq!(count_grants(), 2, "主动验证必须绕过未过期的访问令牌");
        assert_eq!(http.calls().len(), before + 1, "验证不应访问邮箱");
        assert!(
            core.export(Some(&[id]))?
                .text
                .trim_end()
                .ends_with("----sample-2")
        );
        (id, fresh)
    };
    {
        let core = open()?;
        let after_restart = core.account_token_status(id)?;
        assert_eq!(after_restart.last_refreshed_at, saved.last_refreshed_at);
        assert_eq!(after_restart.last_rotated_at, saved.last_rotated_at);
        assert!(
            after_restart.access_expires_at.is_none(),
            "重启后没有内存访问令牌"
        );
        assert_eq!(count_grants(), 2);
        core.receive_account(
            &core.get_account(id)?,
            ReceiveFolders::Incoming,
            None,
            |_| {},
        )
        .await?;
        assert_eq!(count_grants(), 3);
        let previous = core.account_token_status(id)?;
        assert_eq!(
            core.account_token_refresh(id).await.unwrap_err().code(),
            "auth"
        );
        let rejected = core.account_token_status(id)?;
        assert_eq!(rejected.last_refreshed_at, previous.last_refreshed_at);
        assert_eq!(rejected.last_rotated_at, previous.last_rotated_at);
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
