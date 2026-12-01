use super::Store;
use crate::imap::presets;
use crate::model::{AppleMailAlias, domain_of};
use crate::{Error, Result};
use rusqlite::{OptionalExtension, params};

fn normalize_alias(address: &str) -> Result<String> {
    let address = address.trim();
    let valid = address.is_ascii()
        && address.len() <= 254
        && address.parse::<lettre::Address>().is_ok()
        && address.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty()
                && local.len() <= 64
                && !local.starts_with('.')
                && !local.ends_with('.')
                && !local.contains("..")
                && local
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._+-".contains(&c))
                && (domain.eq_ignore_ascii_case("icloud.com")
                    || presets::apple_relay_hint(domain).is_some())
        });
    if !valid {
        return Err(Error::Invalid("请填写有效的 Apple 隐藏邮件地址".into()));
    }
    Ok(address.to_ascii_lowercase())
}

impl Store {
    pub fn list_apple_aliases(&self) -> Result<Vec<AppleMailAlias>> {
        let conn = self.conn();
        let mut stmt =
            conn.prepare("SELECT address,account_id FROM apple_mail_aliases ORDER BY address")?;
        Ok(stmt
            .query_map([], |r| {
                Ok(AppleMailAlias {
                    address: r.get(0)?,
                    account_id: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn is_saved_apple_alias(&self, address: &str) -> Result<bool> {
        Ok(self.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM apple_mail_aliases WHERE address=?1)",
            [address.trim()],
            |r| r.get(0),
        )?)
    }

    pub fn save_apple_alias(&self, address: &str, account_id: i64) -> Result<()> {
        let address = normalize_alias(address)?;
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let target: String = tx
            .query_row(
                "SELECT email FROM accounts WHERE id=?1",
                [account_id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| Error::Invalid("实际收件账号已不存在，请重新选择".into()))?;
        if target.eq_ignore_ascii_case(&address) {
            return Err(Error::Invalid("隐藏地址与实际收件邮箱必须不同".into()));
        }
        if domain_of(&target).is_some_and(|domain| presets::apple_relay_hint(&domain).is_some()) {
            return Err(Error::Invalid(
                "请选择实际收件邮箱，而不是另一个 Apple 隐私转发地址".into(),
            ));
        }
        if tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM accounts WHERE email=?1)",
            [&address],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(Error::Invalid(
                "这个地址已经是登录账号，不能再登记为隐藏地址".into(),
            ));
        }
        let existing = tx
            .query_row(
                "SELECT account_id FROM apple_mail_aliases WHERE address=?1",
                [&address],
                |r| r.get::<_, i64>(0),
            )
            .optional()?;
        match existing {
            Some(id) if id != account_id => {
                return Err(Error::Invalid(
                    "隐藏地址已经关联其他收件账号，请先移除原关联".into(),
                ));
            }
            Some(_) => {}
            None => {
                tx.execute(
                    "INSERT INTO apple_mail_aliases(address,account_id) VALUES(?1,?2)",
                    params![address, account_id],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn remove_apple_alias(&self, address: &str) -> Result<()> {
        let address = normalize_alias(address)?;
        self.conn()
            .execute("DELETE FROM apple_mail_aliases WHERE address=?1", [address])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{NewAccount, SecretKind},
        secrets::{Cipher, MemoryKeyStore},
        store::tests::memory_store,
    };

    #[test]
    fn 隐藏地址与登录账号互斥且要求真实目标和正确的苹果域名() -> Result<()> {
        let db = memory_store();
        let a = db.insert_account(&NewAccount::microsoft("actual@icloud.com", None), &[])?;
        let b = db.insert_account(&NewAccount::microsoft("b@example.test", None), &[])?;
        for bad in [
            "a@example.com",
            "a@private.icloud.com.example",
            "a@icloud.com@icloud.com",
            "a..b@icloud.com",
            "bad\nuser@icloud.com",
            "name <a@icloud.com>",
            "@icloud.com",
        ] {
            assert!(db.save_apple_alias(bad, a).is_err());
        }
        assert!(db.save_apple_alias("actual@icloud.com", a).is_err());
        assert!(db.save_apple_alias("Actual@iCloud.com", b).is_err());
        assert!(db.save_apple_alias("x@icloud.com", -1).is_err());
        assert!(db.list_apple_aliases()?.is_empty());
        db.save_apple_alias(" ALIAS@icloud.COM ", a)?;
        db.save_apple_alias("alias@icloud.com", a)?;
        assert!(db.save_apple_alias("Alias@iCloud.com", b).is_err());
        assert!(matches!(
            db.insert_account(&NewAccount::microsoft("Alias@iCloud.com", None), &[]),
            Err(Error::Invalid(_))
        ));
        assert_eq!(
            db.list_apple_aliases()?,
            [AppleMailAlias {
                address: "alias@icloud.com".into(),
                account_id: a
            }]
        );
        db.remove_apple_alias("alias@iCloud.com")?;
        db.save_apple_alias("alias@iCloud.com", b)?;
        assert_eq!(db.list_apple_aliases()?[0].account_id, b);
        assert_eq!(db.list_accounts()?.len(), 2);
        Ok(())
    }

    #[test]
    fn 隐藏地址在升级重启后保留且随目标删除不留孤儿() -> Result<()> {
        let dir =
            std::env::temp_dir().join(format!("freemail-alias-{:x}", getrandom::u64().unwrap()));
        std::fs::create_dir(&dir)?;
        let path = dir.join("test.db");
        let key = MemoryKeyStore::default();
        let open = || Store::open(&path, Cipher::load_or_create(&key)?);
        {
            let mut old = rusqlite::Connection::open(&path)?;
            crate::store::migrate(&mut old, &crate::store::MIGRATIONS[..5])?;
            old.execute("INSERT INTO accounts(email,provider,auth_kind,state,created_at,updated_at) VALUES('inbox@example.test','imap','password','ok',1,1)",[])?;
        }
        let target = {
            let db = open()?;
            let id = db.list_accounts()?[0].id;
            db.put_secret(id, SecretKind::Password, "target-fixture")?;
            for address in [
                "a@icloud.com",
                "b@private.icloud.com",
                "c@privaterelay.appleid.com",
            ] {
                db.save_apple_alias(address, id)?;
            }
            id
        };
        {
            let db = open()?;
            assert_eq!(db.list_apple_aliases()?.len(), 3);
            assert!(
                db.list_apple_aliases()?
                    .iter()
                    .all(|r| r.account_id == target)
            );
            assert_eq!(
                db.get_secret(target, SecretKind::Password)?.as_deref(),
                Some("target-fixture")
            );
            assert_eq!(db.list_accounts()?.len(), 1);
            db.delete_accounts(&[target])?;
        }
        assert!(open()?.list_apple_aliases()?.is_empty());
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
}
