//! 把账号导出成文本。格式与导入相同，导出的内容可以原样再导入：
//! 微软账号是四段式，自定义邮局的账号是二段式。

use std::collections::HashSet;

use crate::auth::microsoft::BUILTIN_CLIENT_ID;
use crate::error::{Error, Result};
use crate::import::{self, SEPARATOR};
use crate::model::{Account, Provider};
use crate::store::Store;

/// 没能导出的账号。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    pub email: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Exported {
    /// 每行一个账号。内容是明文的密码和令牌
    pub text: String,
    pub exported: usize,
    pub skipped: Vec<Skipped>,
}

/// 按给定的顺序导出，每个账号只处理一次；只读本机数据库，不触发网络刷新。
pub fn export(store: &Store, ids: &[i64]) -> Result<Exported> {
    let mut result = Exported::default();
    let mut seen = HashSet::new();
    for &id in ids {
        if !seen.insert(id) {
            continue;
        }
        let (account, password, refresh_token) = match store.account_credentials(id) {
            Ok(snapshot) => snapshot,
            Err(error @ (Error::NotFound | Error::Crypto)) => {
                result.skipped.push(Skipped {
                    email: format!("账号 #{id}"),
                    reason: if matches!(error, Error::NotFound) {
                        "账号已不存在".into()
                    } else {
                        error.to_string()
                    },
                });
                continue;
            }
            Err(error) => return Err(error),
        };
        match export_line(&account, password.as_deref(), refresh_token.as_deref()) {
            Ok(line) => {
                result.text.push_str(&line);
                result.text.push('\n');
                result.exported += 1;
            }
            Err(reason) => result.skipped.push(Skipped {
                email: account.email,
                reason: reason.into(),
            }),
        }
    }
    Ok(result)
}

fn export_line(
    account: &Account,
    password: Option<&str>,
    refresh_token: Option<&str>,
) -> std::result::Result<String, &'static str> {
    let email = account.email.as_str();
    let password = password.unwrap_or("");
    let client = account.oauth_client_id.as_deref().unwrap_or(BUILTIN_CLIENT_ID);
    let token = refresh_token.unwrap_or("");
    let fields: &[&str] = match account.provider {
        Provider::Microsoft if token.is_empty() => return Err("没有保存刷新令牌"),
        Provider::Microsoft => &[email, password, client, token],
        Provider::Imap if password.is_empty() => return Err("没有保存密码"),
        Provider::Imap => &[email, password],
    };
    if fields.iter().any(|field| field.contains(['\r', '\n'])) {
        return Err("字段含有换行，不能导出为单行凭据");
    }
    if fields.iter().any(|field| field.contains('\0')) {
        return Err("字段含有空字符，不能导出为可复制文本");
    }

    let line = fields.join(SEPARATOR);
    // 导入器能识别部分包含分隔符的微软密码，但可能裁剪空白、误认密码中的 GUID
    // 或把二段式误分段。复用实际解析规则，只输出可按原值再导入的行。
    let parsed = import::parse(&line);
    let reversible = match account.provider {
        Provider::Microsoft => parsed.microsoft.first().is_some_and(|entry|
            entry.email == email && entry.password == password
                && entry.client_id.eq_ignore_ascii_case(client) && entry.refresh_token == token),
        Provider::Imap => parsed.password.first().is_some_and(|entry|
            entry.email == email && entry.password == password),
    };
    if reversible {
        Ok(line)
    } else {
        Err("字段不符合可还原的导入格式，请检查分隔符、空白和应用标识")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AccountState, NewAccount, SecretKind};
    use crate::store::tests::{memory_store, server_input};

    const CID: &str = "9e5f94bc-e8a4-4e73-b8be-63364c29d753";

    #[test]
    fn 导出的文本可以原样再导入() {
        let store = memory_store();
        let server = store.save_server(&server_input("公司", "mail.corp.com", &[])).unwrap();
        let ids = store
            .insert_accounts(&[
                (
                    NewAccount::microsoft("a@outlook.com", Some(CID.into())),
                    vec![(SecretKind::RefreshToken, "M.C1_BAY.-token*one!"), (SecretKind::Password, "pw-a")],
                ),
                (
                    NewAccount::password("me@corp.com", server.id, AccountState::Ok),
                    vec![(SecretKind::Password, "pw me")],
                ),
                // 没有密码的微软账号：密码那一段留空
                (
                    NewAccount::microsoft("b@hotmail.com", Some(CID.into())),
                    vec![(SecretKind::RefreshToken, "TOKEN-B")],
                ),
            ])
            .unwrap();

        let exported = export(&store, &ids).unwrap();
        assert_eq!(exported.exported, 3);
        assert!(exported.skipped.is_empty());
        assert_eq!(
            exported.text,
            format!(
                "a@outlook.com----pw-a----{CID}----M.C1_BAY.-token*one!\n\
                 me@corp.com----pw me\n\
                 b@hotmail.com--------{CID}----TOKEN-B\n"
            )
        );

        // 再解析回来，得到和原来一样的账号
        let parsed = import::parse(&exported.text);
        assert!(parsed.invalid.is_empty(), "{:?}", parsed.invalid);
        assert_eq!(parsed.microsoft.len(), 2);
        assert_eq!(parsed.microsoft[0].email, "a@outlook.com");
        assert_eq!(parsed.microsoft[0].password, "pw-a");
        assert_eq!(parsed.microsoft[0].client_id, CID);
        assert_eq!(parsed.microsoft[0].refresh_token, "M.C1_BAY.-token*one!");
        assert_eq!(parsed.microsoft[1].password, "");
        assert_eq!(parsed.password.len(), 1);
        assert_eq!((parsed.password[0].email.as_str(), parsed.password[0].password.as_str()), ("me@corp.com", "pw me"));
    }

    #[test]
    fn 只按选择顺序导出并去重和提示已删除账号() {
        let store = memory_store();
        let a = store
            .insert_account(&NewAccount::microsoft("a@outlook.com", Some(CID.into())), &[(SecretKind::RefreshToken, "OLD")])
            .unwrap();
        let b = store
            .insert_account(&NewAccount::microsoft("b@outlook.com", Some(CID.into())), &[(SecretKind::RefreshToken, "TB")])
            .unwrap();
        store.put_secret(a, SecretKind::RefreshToken, "ROTATED").unwrap();

        let removed = store.insert_account(&NewAccount::microsoft("removed@hotmail.com", None), &[]).unwrap();
        store.delete_accounts(&[removed]).unwrap();
        store.insert_account(&NewAccount::microsoft("unselected@hotmail.com", None), &[]).unwrap();
        let exported = export(&store, &[b, removed, a, removed, b]).unwrap();
        assert_eq!(exported.exported, 2);
        assert_eq!(exported.skipped, vec![Skipped { email: format!("账号 #{removed}"), reason: "账号已不存在".into() }]);
        assert_eq!(export(&store, &[]).unwrap(), Exported::default());
        let lines: Vec<_> = exported.text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("b@outlook.com"));
        assert!(lines[1].ends_with("----ROTATED"));
    }

    #[test]
    fn 单行必须能无损还原且错误原因不泄露密码() {
        let store = memory_store();
        let server = store.save_server(&server_input("公司", "mail.corp.com", &[])).unwrap();
        let imap = store.insert_account(
            &NewAccount::password("one@corp.com", server.id, AccountState::Ok),
            &[(SecretKind::Password, "sensitive----part")],
        ).unwrap();
        let ms = store.insert_account(
            &NewAccount::microsoft("two@hotmail.com", Some(CID.into())),
            &[(SecretKind::Password, "ordinary----part"), (SecretKind::RefreshToken, "RT")],
        ).unwrap();
        let exported = export(&store, &[imap, ms]).unwrap();
        assert_eq!(exported.exported, 1);
        assert_eq!(exported.skipped.len(), 1);
        assert!(!exported.skipped[0].reason.contains("sensitive"));
        assert_eq!(import::parse(&exported.text).microsoft[0].password, "ordinary----part");

        for password in ["a\rb", "a\nb", "a\0b", " trimmed ", &format!("x----{CID}----x")] {
            store.put_secret(ms, SecretKind::Password, password).unwrap();
            let exported = export(&store, &[ms]).unwrap();
            assert!(exported.text.is_empty());
            assert_eq!(exported.skipped.len(), 1);
            assert!(!exported.skipped[0].reason.contains(password));
        }
    }

    #[tokio::test]
    async fn 导出只读本地最近持久化的令牌不发出刷新请求() {
        use std::sync::Arc;
        use crate::auth::{microsoft::Resource, token::TokenManager};
        use crate::http::fake::{FakeHttp, json};
        let store = Arc::new(memory_store());
        let id = store.insert_account(
            &NewAccount::microsoft("cache@hotmail.com", None),
            &[(SecretKind::RefreshToken, "before")],
        ).unwrap();
        let http = Arc::new(FakeHttp::new(|call| match call.form["refresh_token"].as_str() {
            "before" => json(200, r#"{"access_token":"access1","refresh_token":"after","expires_in":3600}"#),
            "after" => json(200, r#"{"access_token":"access2","expires_in":3600}"#),
            _ => panic!("使用了意外的模拟令牌"),
        }));
        let tokens = TokenManager::new(store.clone(), http.clone());
        let exported = || import::parse(&export(&store, &[id]).unwrap().text).microsoft.remove(0);

        assert_eq!(exported().refresh_token, "before");
        assert!(http.calls().is_empty());
        tokens.access_token(id, Resource::Outlook).await.unwrap();
        assert_eq!(exported().refresh_token, "after");
        tokens.access_token(id, Resource::Outlook).await.unwrap();
        assert_eq!(http.calls().len(), 1, "有效缓存和导出均不应请求刷新");

        tokens.invalidate(id, Resource::Outlook);
        tokens.access_token(id, Resource::Outlook).await.unwrap();
        assert_eq!(exported().refresh_token, "after", "响应未附带新刷新令牌时应保留旧值");
        assert_eq!(http.calls().len(), 2);
    }

    #[test]
    fn 用内置应用登录的账号导出内置应用的标识() {
        let store = memory_store();
        let id = store
            .insert_account(&NewAccount::microsoft("a@outlook.com", None), &[(SecretKind::RefreshToken, "T")])
            .unwrap();
        let exported = export(&store, &[id]).unwrap();
        assert_eq!(exported.text, format!("a@outlook.com--------{BUILTIN_CLIENT_ID}----T\n"));
    }

    #[test]
    fn 缺少凭据的账号被跳过并说明原因() {
        let store = memory_store();
        let server = store.save_server(&server_input("公司", "mail.corp.com", &[])).unwrap();
        let no_token = store.insert_account(&NewAccount::microsoft("a@outlook.com", None), &[]).unwrap();
        let no_password = store
            .insert_account(&NewAccount::password("me@corp.com", server.id, AccountState::Ok), &[])
            .unwrap();

        let exported = export(&store, &[no_token, no_password]).unwrap();
        assert_eq!(exported.exported, 0);
        assert_eq!(exported.text, "");
        assert_eq!(
            exported.skipped,
            vec![
                Skipped { email: "a@outlook.com".into(), reason: "没有保存刷新令牌".into() },
                Skipped { email: "me@corp.com".into(), reason: "没有保存密码".into() },
            ]
        );
    }
}
