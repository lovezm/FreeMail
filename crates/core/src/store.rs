//! 本地数据库。这是唯一直接接触 SQLite 的模块，凭据在这里加密后落盘。

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::error::{Error, Result};
use crate::model::{
    Account, AccountState, AuthKind, Channel, ImapSecurity, NewAccount, Provider, SecretKind,
    now_ms,
};
use crate::secrets::{Cipher, Sealed};

/// 按顺序执行的建表脚本。已发布的脚本不能再改，只能在末尾追加新的。
const MIGRATIONS: &[&str] = &[include_str!("../migrations/0001_init.sql")];

const ACCOUNT_COLUMNS: &str = "id, email, display_name, provider, channel, auth_kind, login_name, \
     imap_host, imap_port, imap_security, tls_accept_invalid, oauth_client_id, \
     oauth_token_endpoint, state, last_error, created_at";

pub struct Store {
    conn: Mutex<Connection>,
    cipher: Cipher,
}

impl Store {
    /// 打开（必要时创建）数据库文件，并升级到最新结构。
    pub fn open(path: &Path, cipher: Cipher) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        Self::init(conn, cipher)
    }

    /// 内存数据库，供测试使用。
    pub fn open_in_memory(cipher: Cipher) -> Result<Self> {
        Self::init(Connection::open_in_memory()?, cipher)
    }

    fn init(mut conn: Connection, cipher: Cipher) -> Result<Self> {
        conn.pragma_update(None, "foreign_keys", true)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        migrate(&mut conn, MIGRATIONS)?;
        Ok(Self {
            conn: Mutex::new(conn),
            cipher,
        })
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        // 持锁期间只做数据库操作，不会在别处再次加锁；锁中毒时继续使用连接是安全的
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    // ---------- 账号 ----------

    /// 新建一个账号并保存它的凭据，返回账号编号。邮箱已存在时报错。
    pub fn insert_account(
        &self,
        account: &NewAccount,
        secrets: &[(SecretKind, &str)],
    ) -> Result<i64> {
        let ids = self.insert_accounts(std::slice::from_ref(&(account.clone(), secrets.to_vec())))?;
        Ok(ids[0])
    }

    /// 在一个事务里批量新建账号。任何一条失败则全部不写入。
    pub fn insert_accounts(
        &self,
        items: &[(NewAccount, Vec<(SecretKind, &str)>)],
    ) -> Result<Vec<i64>> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let now = now_ms();
        let mut ids = Vec::with_capacity(items.len());
        for (account, secrets) in items {
            let inserted = tx.execute(
                "INSERT INTO accounts (email, provider, channel, auth_kind, login_name, imap_host, \
                 imap_port, imap_security, tls_accept_invalid, oauth_client_id, state, \
                 created_at, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12)",
                params![
                    account.email.trim(),
                    account.provider.as_str(),
                    account.channel.map(Channel::as_str),
                    account.auth_kind.as_str(),
                    account.login_name,
                    account.imap_host,
                    account.imap_port,
                    account.imap_security.map(ImapSecurity::as_str),
                    account.tls_accept_invalid,
                    account.oauth_client_id,
                    account.state.as_str(),
                    now,
                ],
            );
            match inserted {
                Ok(_) => {}
                Err(e) if is_unique_violation(&e) => {
                    return Err(Error::Invalid(format!("账号 {} 已存在", account.email)));
                }
                Err(e) => return Err(e.into()),
            }
            let id = tx.last_insert_rowid();
            for (kind, plaintext) in secrets {
                let sealed = self.cipher.seal(&secret_context(id, *kind), plaintext.as_bytes())?;
                write_secret(&tx, id, *kind, &sealed, now)?;
            }
            ids.push(id);
        }
        tx.commit()?;
        Ok(ids)
    }

    pub fn list_accounts(&self) -> Result<Vec<Account>> {
        let conn = self.conn();
        let mut statement = conn.prepare(&format!(
            "SELECT {ACCOUNT_COLUMNS} FROM accounts ORDER BY sort_order, id"
        ))?;
        let rows = statement.query_map([], account_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn get_account(&self, id: i64) -> Result<Account> {
        self.conn()
            .query_row(
                &format!("SELECT {ACCOUNT_COLUMNS} FROM accounts WHERE id = ?1"),
                [id],
                account_from_row,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn find_account_by_email(&self, email: &str) -> Result<Option<Account>> {
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT {ACCOUNT_COLUMNS} FROM accounts WHERE email = ?1"),
                [email.trim()],
                account_from_row,
            )
            .optional()?)
    }

    /// 库里所有邮箱地址（小写），用于导入时判重。
    pub fn existing_emails(&self) -> Result<HashSet<String>> {
        let conn = self.conn();
        let mut statement = conn.prepare("SELECT lower(email) FROM accounts")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<HashSet<_>>>()?)
    }

    /// 删除账号及其凭据，返回实际删除的数量。
    pub fn delete_accounts(&self, ids: &[i64]) -> Result<usize> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let mut deleted = 0;
        for id in ids {
            deleted += tx.execute("DELETE FROM accounts WHERE id = ?1", [id])?;
        }
        tx.commit()?;
        Ok(deleted)
    }

    /// 记录一次通道探测的结果。
    pub fn set_probe_result(
        &self,
        id: i64,
        channel: Option<Channel>,
        state: AccountState,
        last_error: Option<&str>,
    ) -> Result<()> {
        let now = now_ms();
        let updated = self.conn().execute(
            "UPDATE accounts SET channel = ?2, state = ?3, last_error = ?4, last_probe_at = ?5, \
             updated_at = ?5 WHERE id = ?1",
            params![id, channel.map(Channel::as_str), state.as_str(), last_error, now],
        )?;
        if updated == 0 {
            return Err(Error::NotFound);
        }
        Ok(())
    }

    /// 记住哪个端点能换出令牌，下次优先用它。
    pub fn set_token_endpoint(&self, id: i64, endpoint: &str) -> Result<()> {
        self.conn().execute(
            "UPDATE accounts SET oauth_token_endpoint = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, endpoint, now_ms()],
        )?;
        Ok(())
    }

    /// 更换账号使用的微软应用（重新登录时用），并清掉旧端点记录。
    pub fn set_oauth_client(&self, id: i64, client_id: Option<&str>) -> Result<()> {
        self.conn().execute(
            "UPDATE accounts SET oauth_client_id = ?2, oauth_token_endpoint = NULL, \
             updated_at = ?3 WHERE id = ?1",
            params![id, client_id, now_ms()],
        )?;
        Ok(())
    }

    // ---------- 凭据 ----------

    pub fn put_secret(&self, account_id: i64, kind: SecretKind, plaintext: &str) -> Result<()> {
        let sealed = self
            .cipher
            .seal(&secret_context(account_id, kind), plaintext.as_bytes())?;
        write_secret(&self.conn(), account_id, kind, &sealed, now_ms())
    }

    pub fn get_secret(&self, account_id: i64, kind: SecretKind) -> Result<Option<String>> {
        let sealed = self
            .conn()
            .query_row(
                "SELECT nonce, ciphertext FROM secrets WHERE account_id = ?1 AND kind = ?2",
                params![account_id, kind.as_str()],
                |row| {
                    Ok(Sealed {
                        nonce: row.get(0)?,
                        ciphertext: row.get(1)?,
                    })
                },
            )
            .optional()?;
        let Some(sealed) = sealed else {
            return Ok(None);
        };
        let plaintext = self.cipher.open(&secret_context(account_id, kind), &sealed)?;
        String::from_utf8(plaintext).map(Some).map_err(|_| Error::Crypto)
    }

    // ---------- 设置 ----------

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn()
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn().execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }
}

/// 把数据库升级到最新结构。`user_version` 记录已经执行到第几个脚本。
fn migrate(conn: &mut Connection, migrations: &[&str]) -> Result<()> {
    let current: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let current = usize::try_from(current).unwrap_or(usize::MAX);
    if current > migrations.len() {
        return Err(Error::Invalid(format!(
            "数据库由更新版本的 FreeMail 创建（结构版本 {current}），当前程序只认识到版本 {}",
            migrations.len()
        )));
    }
    for (index, script) in migrations.iter().enumerate().skip(current) {
        let tx = conn.transaction()?;
        tx.execute_batch(script)?;
        tx.pragma_update(None, "user_version", (index + 1) as i64)?;
        tx.commit()?;
    }
    Ok(())
}

/// 密文绑定的上下文：账号编号加凭据种类。
fn secret_context(account_id: i64, kind: SecretKind) -> Vec<u8> {
    format!("{account_id}|{}", kind.as_str()).into_bytes()
}

fn write_secret(
    conn: &Connection,
    account_id: i64,
    kind: SecretKind,
    sealed: &Sealed,
    now: i64,
) -> Result<()> {
    conn.execute(
        "INSERT INTO secrets (account_id, kind, nonce, ciphertext, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT(account_id, kind) DO UPDATE SET \
         nonce = excluded.nonce, ciphertext = excluded.ciphertext, updated_at = excluded.updated_at",
        params![account_id, kind.as_str(), sealed.nonce, sealed.ciphertext, now],
    )?;
    Ok(())
}

fn is_unique_violation(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(e, _)
            if e.code == rusqlite::ErrorCode::ConstraintViolation
    )
}

fn account_from_row(row: &Row<'_>) -> rusqlite::Result<Account> {
    Ok(Account {
        id: row.get(0)?,
        email: row.get(1)?,
        display_name: row.get(2)?,
        provider: parse_column(row, 3, Provider::parse)?,
        channel: parse_optional_column(row, 4, Channel::parse)?,
        auth_kind: parse_column(row, 5, AuthKind::parse)?,
        login_name: row.get(6)?,
        imap_host: row.get(7)?,
        imap_port: row.get(8)?,
        imap_security: parse_optional_column(row, 9, ImapSecurity::parse)?,
        tls_accept_invalid: row.get(10)?,
        oauth_client_id: row.get(11)?,
        oauth_token_endpoint: row.get(12)?,
        state: parse_column(row, 13, AccountState::parse)?,
        last_error: row.get(14)?,
        created_at: row.get(15)?,
    })
}

fn parse_column<T>(row: &Row<'_>, index: usize, parse: fn(&str) -> Result<T>) -> rusqlite::Result<T> {
    let text: String = row.get(index)?;
    parse(&text).map_err(|e| conversion_error(index, e))
}

fn parse_optional_column<T>(
    row: &Row<'_>,
    index: usize,
    parse: fn(&str) -> Result<T>,
) -> rusqlite::Result<Option<T>> {
    let text: Option<String> = row.get(index)?;
    text.map(|t| parse(&t).map_err(|e| conversion_error(index, e)))
        .transpose()
}

fn conversion_error(index: usize, error: Error) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        index,
        rusqlite::types::Type::Text,
        Box::new(std::io::Error::other(error.to_string())),
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::secrets::MemoryKeyStore;

    /// 供各模块测试使用的内存数据库。
    pub(crate) fn memory_store() -> Store {
        let cipher = Cipher::load_or_create(&MemoryKeyStore::default()).unwrap();
        Store::open_in_memory(cipher).unwrap()
    }

    fn imap_account(email: &str) -> NewAccount {
        NewAccount {
            email: email.into(),
            provider: Provider::Imap,
            channel: Some(Channel::Imap),
            auth_kind: AuthKind::Password,
            login_name: Some("login".into()),
            imap_host: Some("imap.example.com".into()),
            imap_port: Some(993),
            imap_security: Some(ImapSecurity::Tls),
            tls_accept_invalid: true,
            oauth_client_id: None,
            state: AccountState::Ok,
        }
    }

    #[test]
    fn 新建后能原样读出() {
        let store = memory_store();
        let id = store
            .insert_account(&imap_account("a@example.com"), &[(SecretKind::Password, "pw")])
            .unwrap();

        let account = store.get_account(id).unwrap();
        assert_eq!(account.email, "a@example.com");
        assert_eq!(account.provider, Provider::Imap);
        assert_eq!(account.channel, Some(Channel::Imap));
        assert_eq!(account.imap_port, Some(993));
        assert_eq!(account.imap_security, Some(ImapSecurity::Tls));
        assert!(account.tls_accept_invalid);
        assert_eq!(account.state, AccountState::Ok);
        assert_eq!(store.get_secret(id, SecretKind::Password).unwrap().as_deref(), Some("pw"));
        assert_eq!(store.get_secret(id, SecretKind::RefreshToken).unwrap(), None);
        assert_eq!(store.list_accounts().unwrap(), vec![account]);
    }

    #[test]
    fn 邮箱不区分大小写且不能重复() {
        let store = memory_store();
        store.insert_account(&imap_account("A@Example.com"), &[]).unwrap();

        let error = store.insert_account(&imap_account("a@example.COM"), &[]).unwrap_err();
        assert!(matches!(error, Error::Invalid(m) if m.contains("已存在")));
        assert!(store.find_account_by_email("a@EXAMPLE.com").unwrap().is_some());
        assert!(store.existing_emails().unwrap().contains("a@example.com"));
    }

    #[test]
    fn 批量新建中有一条失败则全部不写入() {
        let store = memory_store();
        let items = vec![
            (NewAccount::microsoft("a@example.com", None), vec![(SecretKind::RefreshToken, "t1")]),
            (NewAccount::microsoft("b@example.com", None), vec![]),
            (NewAccount::microsoft("A@example.com", None), vec![]),
        ];
        assert!(store.insert_accounts(&items).is_err());
        assert!(store.list_accounts().unwrap().is_empty());
    }

    #[test]
    fn 凭据落盘的是密文且可以覆盖() {
        let store = memory_store();
        let id = store
            .insert_account(
                &NewAccount::microsoft("a@example.com", Some("client".into())),
                &[(SecretKind::RefreshToken, "token-one")],
            )
            .unwrap();

        let raw: Vec<u8> = store
            .conn()
            .query_row("SELECT ciphertext FROM secrets WHERE account_id = ?1", [id], |r| r.get(0))
            .unwrap();
        assert!(!raw.windows(9).any(|w| w == b"token-one"));

        store.put_secret(id, SecretKind::RefreshToken, "token-two").unwrap();
        assert_eq!(
            store.get_secret(id, SecretKind::RefreshToken).unwrap().as_deref(),
            Some("token-two")
        );
    }

    #[test]
    fn 密文不能挪给别的账号使用() {
        let store = memory_store();
        let a = store
            .insert_account(&NewAccount::microsoft("a@example.com", None), &[(SecretKind::RefreshToken, "ta")])
            .unwrap();
        let b = store
            .insert_account(&NewAccount::microsoft("b@example.com", None), &[(SecretKind::RefreshToken, "tb")])
            .unwrap();
        store
            .conn()
            .execute(
                "UPDATE secrets SET nonce = (SELECT nonce FROM secrets WHERE account_id = ?1), \
                 ciphertext = (SELECT ciphertext FROM secrets WHERE account_id = ?1) WHERE account_id = ?2",
                params![a, b],
            )
            .unwrap();
        assert!(matches!(store.get_secret(b, SecretKind::RefreshToken), Err(Error::Crypto)));
    }

    #[test]
    fn 删除账号时连带删除凭据() {
        let store = memory_store();
        let id = store
            .insert_account(&imap_account("a@example.com"), &[(SecretKind::Password, "pw")])
            .unwrap();
        assert_eq!(store.delete_accounts(&[id, 999]).unwrap(), 1);
        assert!(matches!(store.get_account(id), Err(Error::NotFound)));
        let left: i64 = store
            .conn()
            .query_row("SELECT count(*) FROM secrets", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn 探测结果会更新通道状态和错误() {
        let store = memory_store();
        let id = store.insert_account(&NewAccount::microsoft("a@example.com", None), &[]).unwrap();

        store.set_probe_result(id, Some(Channel::Graph), AccountState::Ok, None).unwrap();
        let account = store.get_account(id).unwrap();
        assert_eq!((account.channel, account.state), (Some(Channel::Graph), AccountState::Ok));

        store
            .set_probe_result(id, None, AccountState::AuthRequired, Some("令牌失效"))
            .unwrap();
        let account = store.get_account(id).unwrap();
        assert_eq!(account.channel, None);
        assert_eq!(account.last_error.as_deref(), Some("令牌失效"));

        assert!(matches!(
            store.set_probe_result(999, None, AccountState::Error, None),
            Err(Error::NotFound)
        ));
    }

    #[test]
    fn 更换应用时清掉旧端点() {
        let store = memory_store();
        let id = store
            .insert_account(&NewAccount::microsoft("a@example.com", Some("old".into())), &[])
            .unwrap();
        store.set_token_endpoint(id, "https://example.com/token").unwrap();
        store.set_oauth_client(id, None).unwrap();
        let account = store.get_account(id).unwrap();
        assert_eq!(account.oauth_client_id, None);
        assert_eq!(account.oauth_token_endpoint, None);
    }

    #[test]
    fn 设置可以写入和覆盖() {
        let store = memory_store();
        assert_eq!(store.get_setting("k").unwrap(), None);
        store.set_setting("k", "1").unwrap();
        store.set_setting("k", "2").unwrap();
        assert_eq!(store.get_setting("k").unwrap().as_deref(), Some("2"));
    }

    #[test]
    fn 迁移可以重复执行且只补缺的部分() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn, &["CREATE TABLE a (x)"]).unwrap();
        // 再次执行同一批脚本不会重复建表
        migrate(&mut conn, &["CREATE TABLE a (x)"]).unwrap();
        migrate(&mut conn, &["CREATE TABLE a (x)", "CREATE TABLE b (y)"]).unwrap();
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(version, 2);
        conn.execute("INSERT INTO b (y) VALUES (1)", []).unwrap();
    }

    #[test]
    fn 拒绝打开更新版本创建的数据库() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "user_version", 99).unwrap();
        assert!(matches!(migrate(&mut conn, MIGRATIONS), Err(Error::Invalid(_))));
    }

    #[test]
    fn 数据库文件可以关闭后重新打开() {
        let dir = std::env::temp_dir().join(format!("freemail-db-test-{}", std::process::id()));
        let path = dir.join("freemail.db");
        let key_store = MemoryKeyStore::default();

        let id = {
            let store = Store::open(&path, Cipher::load_or_create(&key_store).unwrap()).unwrap();
            store
                .insert_account(&imap_account("a@example.com"), &[(SecretKind::Password, "pw")])
                .unwrap()
        };
        let store = Store::open(&path, Cipher::load_or_create(&key_store).unwrap()).unwrap();
        assert_eq!(store.get_secret(id, SecretKind::Password).unwrap().as_deref(), Some("pw"));
        drop(store);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
