//! 把账号导出成文本。格式与导入相同，导出的内容可以原样再导入：
//! 微软账号是四段式，自定义邮局的账号是二段式。

use crate::auth::microsoft::BUILTIN_CLIENT_ID;
use crate::error::{Error, Result};
use crate::import::SEPARATOR;
use crate::model::{Provider, SecretKind};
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

/// 按给定的顺序导出账号。已经不存在的编号直接忽略。
pub fn export(store: &Store, ids: &[i64]) -> Result<Exported> {
    let mut result = Exported::default();

    for id in ids {
        let account = match store.get_account(*id) {
            Ok(account) => account,
            Err(Error::NotFound) => continue,
            Err(error) => return Err(error),
        };
        let password = store.get_secret(account.id, SecretKind::Password)?;

        let line = match account.provider {
            Provider::Microsoft => {
                // 这里取到的是最近一次刷新后保存的令牌
                let Some(refresh_token) = store.get_secret(account.id, SecretKind::RefreshToken)?
                else {
                    result.skipped.push(Skipped {
                        email: account.email,
                        reason: "没有保存刷新令牌".into(),
                    });
                    continue;
                };
                // 用内置应用登录的账号没有单独记录应用标识，导出时补上内置应用的
                let client_id = account.oauth_client_id.as_deref().unwrap_or(BUILTIN_CLIENT_ID);
                [
                    account.email.as_str(),
                    password.as_deref().unwrap_or(""),
                    client_id,
                    refresh_token.as_str(),
                ]
                .join(SEPARATOR)
            }
            Provider::Imap => {
                let Some(password) = password else {
                    result.skipped.push(Skipped {
                        email: account.email,
                        reason: "没有保存密码".into(),
                    });
                    continue;
                };
                [account.email.as_str(), password.as_str()].join(SEPARATOR)
            }
        };

        result.text.push_str(&line);
        result.text.push('\n');
        result.exported += 1;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import;
    use crate::model::{AccountState, NewAccount};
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
    fn 导出的是最新保存的令牌并按给定顺序排列() {
        let store = memory_store();
        let a = store
            .insert_account(&NewAccount::microsoft("a@outlook.com", Some(CID.into())), &[(SecretKind::RefreshToken, "OLD")])
            .unwrap();
        let b = store
            .insert_account(&NewAccount::microsoft("b@outlook.com", Some(CID.into())), &[(SecretKind::RefreshToken, "TB")])
            .unwrap();
        store.put_secret(a, SecretKind::RefreshToken, "ROTATED").unwrap();

        let exported = export(&store, &[b, 999, a]).unwrap();
        let lines: Vec<_> = exported.text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("b@outlook.com"));
        assert!(lines[1].ends_with("----ROTATED"));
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
