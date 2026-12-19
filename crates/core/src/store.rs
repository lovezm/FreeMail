//! 本地数据库。这是唯一直接接触 SQLite 的模块，凭据在这里加密后落盘。

mod mail;
mod alias;
mod attachment;
pub(crate) mod backup;
mod claim;
pub(crate) mod forward;
mod key_check;
mod proxy;
pub(crate) mod upgrade;

pub(crate) use attachment::AttachmentState;
#[cfg(test)]
pub(crate) use key_check::KEY_CHECK_SETTING;
pub(crate) use key_check::{KeyCheck, check_key_before_open};
pub use claim::{Claim, Claimed};
pub use upgrade::{UpgradeCopyInfo, rollback_copies};

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

use crate::error::{Error, Result};
use crate::model::{
    Account, AccountState, AccountUpdate, AuthKind, Channel, Group, ImapSecurity, MailServer,
    MailServerInput, NewAccount, Provider, SecretKind, SmtpEndpoint, clean_server_host, now_ms,
};
use crate::secrets::{Cipher, Sealed};

/// 按顺序执行的结构脚本。已经随程序发出去的脚本不能再改，只能在末尾追加新的。
const MIGRATIONS: &[Migration] = &[
    Migration::Schema(include_str!("../migrations/0001_init.sql")),
    Migration::Schema(include_str!("../migrations/0002_groups_servers.sql")),
    Migration::SchemaAndProviders(include_str!("../migrations/0003_server_smtp.sql")),
    Migration::SchemaAndProviders(include_str!("../migrations/0004_hotmail_outlook.sql")),
    Migration::Schema(include_str!("../migrations/0005_receive.sql")),
    Migration::Schema(include_str!("../migrations/0006_apple_aliases.sql")),
    Migration::Schema(include_str!("../migrations/0007_mail_content.sql")),
    Migration::Schema(include_str!("../migrations/0008_local_mail_deletions.sql")),
    Migration::Schema(include_str!("../migrations/0009_refresh_history.sql")),
    Migration::Schema(include_str!("../migrations/0010_pending_seen.sql")),
    Migration::Schema(include_str!("../migrations/0011_mail_recipients.sql")),
    Migration::Schema(include_str!("../migrations/0012_mail_verification.sql")),
    Migration::Schema(include_str!("../migrations/0013_auto_receive.sql")),
    Migration::Schema(include_str!("../migrations/0014_proxies.sql")),
    Migration::Schema(include_str!("../migrations/0015_viewed_mail.sql")),
    Migration::Schema(include_str!("../migrations/0016_folder_state.sql")),
    Migration::Schema(include_str!("../migrations/0017_forward_rules.sql")),
    Migration::Schema(include_str!("../migrations/0018_mail_aliases.sql")),
    Migration::Schema(include_str!("../migrations/0019_mail_attachments.sql")),
    Migration::Schema(include_str!("../migrations/0020_receive_result.sql")),
    Migration::Schema(include_str!("../migrations/0021_account_used.sql")),
];

#[derive(Clone, Copy)]
enum Migration {
    Schema(&'static str),
    SchemaAndProviders(&'static str),
}

/// 当前程序认识的数据库结构版本，即升级脚本的个数。备份文件里记的就是它。
pub fn schema_version() -> usize {
    MIGRATIONS.len()
}

const PROVIDERS_JSON: &str = include_str!("../../../shared/mail-providers.json");

const ACCOUNT_COLUMNS: &str = "id, email, display_name, provider, channel, auth_kind, login_name, \
     server_id, group_id, note, oauth_client_id, oauth_token_endpoint, state, last_error, \
     created_at, auto_receive, proxy_mode, proxy_id, last_probe_at, last_receive_at, last_receive_ok_at, \
     last_receive_error, used_at";

const GROUP_COLUMNS: &str = "id, name, proxy_mode, proxy_id";

const SERVER_COLUMNS: &str = "id, name, imap_host, imap_port, imap_security, tls_accept_invalid, \
     smtp_host, smtp_port, smtp_security";

/// 分组名和邮局名的长度上限（按字符计）。
const NAME_MAX_CHARS: usize = 40;
const ACCOUNT_NOTE_MAX_CHARS: usize = 128;

pub struct Store {
    conn: Mutex<Connection>,
    cipher: Cipher,
}

/// 新建一个账号要写的内容：账号本身和它的凭据明文。
pub type NewAccountItem<'a> = (NewAccount, Vec<(SecretKind, &'a str)>);

/// 批量导入时更新已有账号的凭据。为 `None` 的项保持原样。
/// 里面有明文凭据，故意不实现 `Debug`，免得被打进日志。
pub(crate) struct CredentialUpdate<'a> {
    pub id: i64,
    /// 预检时看到的邮箱和类型，写库前再核对一次
    pub email: &'a str,
    pub provider: Provider,
    pub password: Option<&'a str>,
    pub refresh_token: Option<&'a str>,
    /// 仅微软账号：换成这个应用标识
    pub client_id: Option<&'a str>,
    /// 参与登录的凭据有变化：状态改回未检测、清掉上次的错误，等重新探测。
    /// 为假时只换了微软账号的存档密码，状态不动
    pub reauth: bool,
}

/// 一次收取的结果，记到账号上时用（见 `Store::record_receive_result`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReceiveResult<'a> {
    /// 收完了
    Ok,
    /// 确认登录凭据本身失效：IMAP 密码账号登录被拒或没存密码；微软账号换令牌时确认刷新令牌失效
    Revoked(&'a str),
    /// 其他失败（网络、代理、协议、权限不够、XOAUTH2 被拒、Graph 401/403、本机数据库或密钥出错）：只记原因
    Failed(&'a str),
}

impl Store {
    /// 打开（必要时创建）数据库文件，并升级到最新结构。升级前不留副本，正式启动用 `open_for_app`。
    pub fn open(path: &Path, cipher: Cipher) -> Result<Self> {
        Self::init(open_file(path)?, cipher)
    }

    /// 内存数据库，供测试使用。
    pub fn open_in_memory(cipher: Cipher) -> Result<Self> {
        Self::init(Connection::open_in_memory()?, cipher)
    }

    fn init(mut conn: Connection, cipher: Cipher) -> Result<Self> {
        prepare(&conn)?;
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
    pub fn insert_accounts(&self, items: &[NewAccountItem<'_>]) -> Result<Vec<i64>> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let ids = self.write_accounts(&tx, items)?;
        tx.commit()?;
        Ok(ids)
    }

    /// 登录验证需要等网络。保存时必须在同一事务中核对验证过的端点，防止账号绑到
    /// 这期间被改动的邮局。手动选目录中的邮局，只绑定当前账号，不认领额外域名。
    pub(crate) fn insert_verified_imap(
        &self,
        account: &NewAccount,
        password: &str,
        tested: &crate::imap::conn::ImapEndpoint,
        domain_to_bind: Option<&str>,
    ) -> Result<i64> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let current: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM mail_servers WHERE id=?1
             AND rtrim(imap_host,'.')=rtrim(?2,'.') COLLATE NOCASE AND imap_port=?3
             AND imap_security=?4 AND tls_accept_invalid=?5)",
            params![account.server_id, tested.host, tested.port, tested.security.as_str(), tested.accept_invalid_certs],
            |r| r.get(0),
        )?;
        if !current {
            return Err(Error::Invalid("验证期间邮局已删除或连接配置已变更，请重新选择邮局后再保存".into()));
        }
        let ids = self.write_accounts(
            &tx, &[(account.clone(), vec![(SecretKind::Password, password)])],
        )?;
        if let Some(domain) = domain_to_bind {
            tx.execute("INSERT OR IGNORE INTO mail_server_domains(domain,server_id) VALUES(?1,?2)",
                params![domain, account.server_id])?;
        }
        tx.commit()?;
        Ok(ids[0])
    }

    fn write_accounts(&self, tx: &rusqlite::Transaction<'_>, items: &[NewAccountItem<'_>]) -> Result<Vec<i64>> {
        let now = now_ms();
        if items.is_empty() { return Ok(Vec::new()); }
        // 同事务预留编号，不让已删除账号的在途网络操作落到后来添加的账号上。
        let mut last_id: i64 = tx.query_row(
            "SELECT max(coalesce((SELECT max(id) FROM accounts),0),coalesce((SELECT cast(value AS integer)
             FROM settings WHERE key='internal.account-id-highwater'),0))", [], |r|r.get(0))?;
        let mut ids = Vec::with_capacity(items.len());
        for (account, secrets) in items {
            last_id=last_id.checked_add(1).ok_or_else(|| Error::Invalid("账号编号已达上限".into()))?;
            let note = clean_account_note(account.note.as_deref())?;
            let inserted = tx.execute(
                "INSERT INTO accounts (email, provider, channel, auth_kind, login_name, server_id, \
                 group_id, oauth_client_id, state, created_at, updated_at, id, note) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, ?11, ?12)",
                params![
                    account.email.trim(),
                    account.provider.as_str(),
                    account.channel.map(Channel::as_str),
                    account.auth_kind.as_str(),
                    account.login_name,
                    account.server_id,
                    account.group_id,
                    account.oauth_client_id,
                    account.state.as_str(),
                    now,
                    last_id,
                    note,
                ],
            );
            match inserted {
                Ok(_) => {}
                Err(rusqlite::Error::SqliteFailure(_, Some(message))) if message == "apple_mail_alias_is_not_an_account" => {
                    return Err(Error::Invalid(crate::imap::presets::apple_hidden_hint().into()));
                }
                Err(rusqlite::Error::SqliteFailure(_, Some(message))) if message == "mail_alias_is_not_an_account" => {
                    return Err(Error::Invalid(crate::alias::ALIAS_LOGIN_HINT.into()));
                }
                Err(e) if is_unique_violation(&e) => {
                    return Err(Error::Invalid(format!("账号 {} 已存在", account.email)));
                }
                Err(e) if is_foreign_key_violation(&e) => {
                    return Err(Error::Invalid("所选的邮局或分组不存在，可能已被删除".into()));
                }
                Err(e) => return Err(e.into()),
            }
            let id = tx.last_insert_rowid();
            for (kind, plaintext) in secrets {
                let sealed = self.cipher.seal(&secret_context(id, *kind), plaintext.as_bytes())?;
                write_secret(tx, id, *kind, &sealed, now)?;
            }
            ids.push(id);
        }
        tx.execute("INSERT OR REPLACE INTO settings(key,value) VALUES('internal.account-id-highwater',?1)", [last_id])?;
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

    /// 自动收取的名单：开着自动收取的邮箱，按侧栏顺序。需要重新授权的放慢：上次收取或检测（取晚的那个）
    /// 以后不满 `retry_ms`、其间又没换过凭据的，这一轮跳过。两个时刻都没有、比 `now` 还晚（系统时间往回拨过）、
    /// 或者之后换过凭据（同一毫秒算之后）的照常收。
    pub fn auto_receive_accounts(&self, now: i64, retry_ms: i64) -> Result<Vec<Account>> {
        // 上次尝试的时刻；两个都没有时是 0，换凭据的时刻不会早于它，所以照常收
        const LAST_TRY: &str = "MAX(COALESCE(last_receive_at, 0), COALESCE(last_probe_at, 0))";
        let conn = self.conn();
        let mut statement = conn.prepare(&format!(
            "SELECT {ACCOUNT_COLUMNS} FROM accounts WHERE auto_receive = 1 AND NOT (\
             state = 'auth_required' AND {LAST_TRY} > ?1 - ?2 AND {LAST_TRY} <= ?1 \
             AND COALESCE(credentials_changed_at, 0) < {LAST_TRY}) ORDER BY sort_order, id"
        ))?;
        let rows = statement.query_map(params![now, retry_ms], account_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn get_account(&self, id: i64) -> Result<Account> {
        read_account(&self.conn(), id)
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

    /// 库里所有账号：键是邮箱（英文字母转小写，和库里邮箱不分大小写的规则一致），值是编号和类型。
    pub(crate) fn existing_accounts(&self) -> Result<HashMap<String, (i64, Provider)>> {
        let conn = self.conn();
        let mut statement = conn.prepare("SELECT email, id, provider FROM accounts")?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?.to_ascii_lowercase(),
                (row.get::<_, i64>(1)?, parse_column(row, 2, Provider::parse)?),
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<HashMap<_, _>>>()?)
    }

    /// 批量导入：在一个事务里新建账号、更新已有账号的凭据。任何一条失败则全部不写入。
    /// 更新前核对账号还在、邮箱和类型没变；换了登录凭据的账号标为未检测，等重新探测。
    pub(crate) fn apply_import(
        &self,
        inserts: &[NewAccountItem<'_>],
        updates: &[CredentialUpdate<'_>],
    ) -> Result<Vec<i64>> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let ids = self.write_accounts(&tx, inserts)?;
        let now = now_ms();
        for update in updates {
            let current: Option<(String, String)> = tx
                .query_row("SELECT email, provider FROM accounts WHERE id = ?1", [update.id], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })
                .optional()?;
            let unchanged = current.is_some_and(|(email, provider)| {
                email.eq_ignore_ascii_case(update.email.trim()) && provider == update.provider.as_str()
            });
            if !unchanged {
                return Err(Error::Invalid(format!("账号 {} 在导入期间被删除或修改，请重新预检", update.email)));
            }
            // 换了应用标识时，原先记住的令牌端点不再可信
            if let Some(client_id) = update.client_id {
                tx.execute(
                    "UPDATE accounts SET oauth_token_endpoint = CASE WHEN oauth_client_id IS ?2 \
                     THEN oauth_token_endpoint ELSE NULL END, oauth_client_id = ?2 WHERE id = ?1",
                    params![update.id, client_id],
                )?;
            }
            // 换了刷新令牌时，刷新记录由 0009 的触发器清掉
            for (kind, value) in [
                (SecretKind::Password, update.password),
                (SecretKind::RefreshToken, update.refresh_token),
            ] {
                let Some(value) = value else { continue };
                let sealed = self.cipher.seal(&secret_context(update.id, kind), value.as_bytes())?;
                write_secret(&tx, update.id, kind, &sealed, now)?;
            }
            if update.reauth {
                // 记下换凭据的时刻：开始得更早的收取用的是旧凭据，不能再改状态（见 record_receive_result）
                tx.execute(
                    "UPDATE accounts SET state = ?2, last_error = NULL, credentials_changed_at = ?3, updated_at = ?3 \
                     WHERE id = ?1",
                    params![update.id, AccountState::New.as_str(), now],
                )?;
            } else {
                tx.execute("UPDATE accounts SET updated_at = ?2 WHERE id = ?1", params![update.id, now])?;
            }
        }
        tx.commit()?;
        Ok(ids)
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

    /// 编辑账号：整体替换登录名、邮局、分组、备注和应用标识。
    /// 应用标识变了的话，原先记住的令牌端点不再可信，一并清掉。
    pub fn update_account(&self, id: i64, update: &AccountUpdate) -> Result<()> {
        self.update_account_with_secrets(id, update, None, None, false)
    }

    /// 一个账号编辑在同一事务中生效，避免后台刷新或网络探测看到只保存了一半的凭据。
    /// None 不更改该项；空密码清除本机存档，由服务层限制适用的账号类型。
    /// `reauth` 表示这次改了参与登录的凭据或设置，要记下换凭据的时刻（见 record_receive_result）。
    pub(crate) fn update_account_with_secrets(
        &self,
        id: i64,
        update: &AccountUpdate,
        password: Option<&str>,
        refresh_token: Option<&str>,
        reauth: bool,
    ) -> Result<()> {
        let note = clean_account_note(update.note.as_deref())?;
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let now = now_ms();
        let updated = tx.execute(
            "UPDATE accounts SET login_name = ?2, server_id = ?3, group_id = ?4, note = ?5, \
             oauth_token_endpoint = CASE WHEN oauth_client_id IS ?6 THEN oauth_token_endpoint ELSE NULL END, \
             oauth_client_id = ?6, updated_at = ?7, \
             credentials_changed_at = CASE WHEN ?8 THEN ?7 ELSE credentials_changed_at END WHERE id = ?1",
            params![
                id,
                update.login_name,
                update.server_id,
                update.group_id,
                note,
                update.oauth_client_id,
                now,
                reauth,
            ],
        );
        match updated {
            Ok(0) => return Err(Error::NotFound),
            Ok(_) => {}
            Err(e) if is_foreign_key_violation(&e) => {
                return Err(Error::Invalid("所选的邮局或分组不存在，可能已被删除".into()));
            }
            Err(e) => return Err(e.into()),
        }
        for (kind, value) in [
            (SecretKind::Password, password),
            (SecretKind::RefreshToken, refresh_token),
        ] {
            let Some(value) = value else { continue };
            if kind == SecretKind::Password && value.is_empty() {
                tx.execute(
                    "DELETE FROM secrets WHERE account_id=?1 AND kind=?2",
                    params![id, kind.as_str()],
                )?;
            } else {
                let sealed = self.cipher.seal(&secret_context(id, kind), value.as_bytes())?;
                write_secret(&tx, id, kind, &sealed, now)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// 只改备注。返回去重后成功处理的账号数；选择中有已删除账号时整批回滚。
    pub fn set_accounts_note(&self, ids: &[i64], note: Option<&str>) -> Result<usize> {
        if ids.is_empty() {
            return Err(Error::Invalid("请先选择要修改备注的账号".into()));
        }
        let note = clean_account_note(note)?;
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let now = now_ms();
        let mut processed = HashSet::with_capacity(ids.len());
        {
            let mut update = tx.prepare_cached(
                "UPDATE accounts SET note = ?2, updated_at = ?3 WHERE id = ?1",
            )?;
            for &id in ids {
                if processed.insert(id) && update.execute(params![id, note, now])? != 1 {
                    return Err(Error::Invalid("所选账号已发生变化，请重新选择后再修改备注".into()));
                }
            }
        }
        tx.commit()?;
        Ok(processed.len())
    }

    /// 给一批邮箱打开或关掉后台自动收取。返回去重后处理的账号数；选择中有已删除账号时整批回滚。
    pub fn set_accounts_auto_receive(&self, ids: &[i64], on: bool) -> Result<usize> {
        if ids.is_empty() {
            return Err(Error::Invalid("请先选择要设置自动收取的邮箱".into()));
        }
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let now = now_ms();
        let mut processed = HashSet::with_capacity(ids.len());
        {
            let mut update = tx.prepare_cached(
                "UPDATE accounts SET auto_receive = ?2, updated_at = ?3 WHERE id = ?1",
            )?;
            for &id in ids {
                if processed.insert(id) && update.execute(params![id, on, now])? != 1 {
                    return Err(Error::Invalid("所选账号已发生变化，请重新选择后再设置自动收取".into()));
                }
            }
        }
        tx.commit()?;
        Ok(processed.len())
    }

    /// 把一批邮箱标为已用或取消已用。标为已用时保留第一次的时刻，取消时清空。
    /// 返回去重后处理的账号数；选择中有已删除账号时整批回滚。
    pub fn set_accounts_used(&self, ids: &[i64], used: bool) -> Result<usize> {
        if ids.is_empty() {
            return Err(Error::Invalid("请先选择要标记的邮箱".into()));
        }
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let now = now_ms();
        let mut processed = HashSet::with_capacity(ids.len());
        {
            let mut update = tx.prepare_cached(
                "UPDATE accounts SET used_at = CASE WHEN ?2 THEN coalesce(used_at, ?3) ELSE NULL END, \
                 updated_at = ?3 WHERE id = ?1",
            )?;
            for &id in ids {
                if processed.insert(id) && update.execute(params![id, used, now])? != 1 {
                    return Err(Error::Invalid("所选邮箱已发生变化，请重新选择后再标记".into()));
                }
            }
        }
        tx.commit()?;
        Ok(processed.len())
    }

    /// 把一批账号移到某个分组；`group_id` 为空表示移出分组。返回实际改动的账号数。
    pub fn set_accounts_group(&self, ids: &[i64], group_id: Option<i64>) -> Result<usize> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let now = now_ms();
        let mut changed = 0;
        for id in ids {
            let result = tx.execute(
                "UPDATE accounts SET group_id = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, group_id, now],
            );
            changed += match result {
                Ok(n) => n,
                Err(e) if is_foreign_key_violation(&e) => {
                    return Err(Error::Invalid("这个分组不存在，可能已被删除".into()));
                }
                Err(e) => return Err(e.into()),
            };
        }
        tx.commit()?;
        Ok(changed)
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

    /// 记下一次收取的结果，返回有没有对上这个账号。
    /// 编号和 created_at 都要对得上：账号删掉以后编号可能给了新账号。
    /// 收取结果三列一般都写，只有收取开始以后换过凭据、这次又失败了时不写（旧凭据的失败原因已经过时）；
    /// 状态和 last_error 只在收取开始以后既没检测过、也没换过凭据时才改
    /// （last_probe_at、credentials_changed_at 都为空或早于 started_at）。检测过的以检测为准；
    /// 换过凭据的，这次收取用的是旧凭据，结论已经过时。换凭据以后不一定跟着检测：导入时可以不测，
    /// 检测也可以叫停，这时导入标成的未检测保持不动，等下次检测或启动补测。探测的写库不动，不比时间。
    pub(crate) fn record_receive_result(
        &self,
        id: i64,
        created_at: i64,
        started_at: i64,
        finished_at: i64,
        result: ReceiveResult<'_>,
    ) -> Result<bool> {
        let error = match result {
            ReceiveResult::Ok => None,
            ReceiveResult::Revoked(message) | ReceiveResult::Failed(message) => Some(message),
        };
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let changed_at: Option<Option<i64>> = tx
            .query_row(
                "SELECT credentials_changed_at FROM accounts WHERE id = ?1 AND created_at = ?2",
                params![id, created_at],
                |row| row.get(0),
            )
            .optional()?;
        let Some(changed_at) = changed_at else {
            return Ok(false);
        };
        // 收取开始以后换过凭据又失败了：说的是旧凭据的事，不记。不然刚改好密码、检测也通过了，
        // 侧栏和横幅却冒出旧密码的「登录被拒绝」。成功照记（邮件确实收到了），状态下面照样不动
        if error.is_some() && changed_at.is_some_and(|at| at >= started_at) {
            return Ok(true);
        }
        tx.execute(
            "UPDATE accounts SET last_receive_at = ?3, \
             last_receive_ok_at = CASE WHEN ?4 IS NULL THEN ?3 ELSE last_receive_ok_at END, \
             last_receive_error = ?4 WHERE id = ?1 AND created_at = ?2",
            params![id, created_at, finished_at, error],
        )?;
        // 收取开始以后探测写过（以探测为准）或者换过凭据（这次用的是旧凭据）：状态不动
        const UNCHANGED_SINCE: &str = "id = ?1 AND (last_probe_at IS NULL OR last_probe_at < ?2) \
             AND (credentials_changed_at IS NULL OR credentials_changed_at < ?2)";
        match result {
            ReceiveResult::Ok => {
                tx.execute(
                    &format!("UPDATE accounts SET state = 'ok', last_error = NULL WHERE {UNCHANGED_SINCE}"),
                    params![id, started_at],
                )?;
            }
            ReceiveResult::Revoked(message) => {
                tx.execute(
                    &format!("UPDATE accounts SET state = 'auth_required', last_error = ?3 WHERE {UNCHANGED_SINCE}"),
                    params![id, started_at, message],
                )?;
            }
            ReceiveResult::Failed(_) => {}
        }
        tx.commit()?;
        Ok(true)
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
        self.replace_oauth_credentials(id, client_id, None)
    }

    pub(crate) fn replace_oauth_credentials(
        &self,
        id: i64,
        client_id: Option<&str>,
        refresh_token: Option<&str>,
    ) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let now = now_ms();
        // 换了应用或刷新令牌也算换凭据
        if tx.execute(
            "UPDATE accounts SET oauth_client_id = ?2, oauth_token_endpoint = NULL, \
             credentials_changed_at = ?3, updated_at = ?3 WHERE id = ?1 AND provider='microsoft'",
            params![id, client_id, now],
        )? == 0 {
            return Err(Error::NotFound);
        }
        if let Some(token) = refresh_token {
            let kind = SecretKind::RefreshToken;
            let sealed = self.cipher.seal(&secret_context(id, kind), token.as_bytes())?;
            write_secret(&tx, id, kind, &sealed, now)?;
        }
        tx.commit()?;
        Ok(())
    }

    // ---------- 分组 ----------

    pub fn list_groups(&self) -> Result<Vec<Group>> {
        let conn = self.conn();
        let mut statement = conn.prepare(&format!("SELECT {GROUP_COLUMNS} FROM groups ORDER BY sort_order, id"))?;
        let rows = statement.query_map([], group_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn create_group(&self, name: &str) -> Result<Group> {
        let name = clean_name(name, "分组")?;
        let conn = self.conn();
        match conn.execute(
            "INSERT INTO groups (name, created_at) VALUES (?1, ?2)",
            params![name, now_ms()],
        ) {
            Ok(_) => Ok(Group {
                id: conn.last_insert_rowid(),
                name,
                proxy: Default::default(),
            }),
            Err(e) if is_unique_violation(&e) => {
                Err(Error::Invalid(format!("分组\u{201c}{name}\u{201d}已存在")))
            }
            Err(e) => Err(e.into()),
        }
    }

    pub fn rename_group(&self, id: i64, name: &str) -> Result<Group> {
        let name = clean_name(name, "分组")?;
        let conn = self.conn();
        match conn.execute("UPDATE groups SET name = ?2 WHERE id = ?1", params![id, name]) {
            Ok(0) => Err(Error::NotFound),
            Ok(_) => read_group(&conn, id),
            Err(e) if is_unique_violation(&e) => {
                Err(Error::Invalid(format!("分组\u{201c}{name}\u{201d}已存在")))
            }
            Err(e) => Err(e.into()),
        }
    }

    /// 删除分组。组里的账号不会被删除，只是回到"未分组"。
    pub fn delete_group(&self, id: i64) -> Result<()> {
        match self.conn().execute("DELETE FROM groups WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    // ---------- 邮局 ----------

    pub fn list_servers(&self) -> Result<Vec<MailServer>> {
        let conn = self.conn();
        let mut domains: HashMap<i64, Vec<String>> = HashMap::new();
        {
            let mut statement =
                conn.prepare("SELECT server_id, domain FROM mail_server_domains ORDER BY domain")?;
            let rows = statement.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))?;
            for row in rows {
                let (server_id, domain) = row?;
                domains.entry(server_id).or_default().push(domain);
            }
        }
        let mut statement =
            conn.prepare(&format!("SELECT {SERVER_COLUMNS} FROM mail_servers ORDER BY name"))?;
        let rows = statement.query_map([], server_from_row)?;
        let mut servers = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        for server in &mut servers {
            server.domains = domains.remove(&server.id).unwrap_or_default();
        }
        Ok(servers)
    }

    pub fn get_server(&self, id: i64) -> Result<MailServer> {
        let conn = self.conn();
        load_server(&conn, "id = ?1", params![id])?.ok_or(Error::NotFound)
    }

    /// 按域名找邮局。
    pub fn find_server_by_domain(&self, domain: &str) -> Result<Option<MailServer>> {
        let conn = self.conn();
        load_server(
            &conn,
            "id = (SELECT server_id FROM mail_server_domains WHERE domain = ?1)",
            params![domain.trim()],
        )
    }

    /// 找连接参数完全相同的邮局，用来避免重复保存同一个服务器。
    pub fn find_server_by_endpoint(
        &self,
        host: &str,
        port: u16,
        security: ImapSecurity,
        accept_invalid_certs: bool,
    ) -> Result<Option<MailServer>> {
        let conn = self.conn();
        load_server(
            &conn,
            "rtrim(imap_host, '.') = rtrim(?1, '.') COLLATE NOCASE AND imap_port = ?2 AND imap_security = ?3 \
             AND tls_accept_invalid = ?4 ORDER BY id LIMIT 1",
            params![host.trim(), port, security.as_str(), accept_invalid_certs],
        )
    }

    /// 使用某个邮局的全部账号编号。
    pub fn accounts_by_server(&self, server_id: i64) -> Result<Vec<i64>> {
        let conn = self.conn();
        let mut statement = conn.prepare("SELECT id FROM accounts WHERE server_id = ?1 ORDER BY id")?;
        let rows = statement.query_map([server_id], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// 每个邮局被多少个账号使用。没有账号使用的邮局不在结果里。
    pub fn server_usage(&self) -> Result<HashMap<i64, usize>> {
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT server_id, count(*) FROM accounts WHERE server_id IS NOT NULL GROUP BY server_id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)? as usize))
        })?;
        Ok(rows.collect::<rusqlite::Result<HashMap<_, _>>>()?)
    }

    /// 新建或修改邮局，连同它的域名列表一起保存。
    ///
    /// 域名列表是整体替换的。某个域名已经归属别的邮局时拒绝保存，
    /// 因为一个域名只能自动匹配到一个邮局。
    pub fn save_server(&self, input: &MailServerInput) -> Result<MailServer> {
        let name = clean_name(&input.name, "邮局")?;
        let host = clean_server_host(&input.host)?;
        let smtp = input.smtp.as_ref().map(|endpoint| -> Result<SmtpEndpoint> {
            if endpoint.port == 0 {
                return Err(Error::Invalid("发信端口号应在 1 到 65535 之间".into()));
            }
            Ok(SmtpEndpoint {
                host: clean_server_host(&endpoint.host)?, port: endpoint.port, security: endpoint.security,
            })
        }).transpose()?;
        let smtp_host = smtp.as_ref().map(|s| s.host.as_str());
        let smtp_port = smtp.as_ref().map(|s| s.port);
        let smtp_security = smtp.as_ref().map(|s| s.security.as_str());
        if input.port == 0 {
            return Err(Error::Invalid("端口号应在 1 到 65535 之间".into()));
        }
        let domains = clean_domains(&input.domains)?;

        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let now = now_ms();

        let id = match input.id {
            Some(id) => {
                let updated = tx.execute(
                    "UPDATE mail_servers SET name = ?2, imap_host = ?3, imap_port = ?4, \
                     imap_security = ?5, tls_accept_invalid = ?6, updated_at = ?7, \
                     smtp_host = ?8, smtp_port = ?9, smtp_security = ?10 WHERE id = ?1",
                    params![id, name, host, input.port, input.security.as_str(), input.accept_invalid_certs, now, smtp_host, smtp_port, smtp_security],
                );
                match updated {
                    Ok(0) => return Err(Error::NotFound),
                    Ok(_) => id,
                    Err(e) if is_unique_violation(&e) => {
                        return Err(Error::Invalid(format!("邮局\u{201c}{name}\u{201d}已存在")));
                    }
                    Err(e) => return Err(e.into()),
                }
            }
            None => {
                let inserted = tx.execute(
                    "INSERT INTO mail_servers (name, imap_host, imap_port, imap_security, \
                     tls_accept_invalid, created_at, updated_at, smtp_host, smtp_port, smtp_security) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7, ?8, ?9)",
                    params![name, host, input.port, input.security.as_str(), input.accept_invalid_certs, now, smtp_host, smtp_port, smtp_security],
                );
                match inserted {
                    Ok(_) => tx.last_insert_rowid(),
                    Err(e) if is_unique_violation(&e) => {
                        return Err(Error::Invalid(format!("邮局\u{201c}{name}\u{201d}已存在")));
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        };

        for domain in &domains {
            let owner: Option<(i64, String)> = tx
                .query_row(
                    "SELECT s.id, s.name FROM mail_server_domains d \
                     JOIN mail_servers s ON s.id = d.server_id WHERE d.domain = ?1",
                    [domain],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if let Some((owner_id, owner_name)) = owner
                && owner_id != id
            {
                return Err(Error::Invalid(format!(
                    "域名 {domain} 已经归属邮局\u{201c}{owner_name}\u{201d}，一个域名只能归属一个邮局"
                )));
            }
        }
        tx.execute("DELETE FROM mail_server_domains WHERE server_id = ?1", [id])?;
        for domain in &domains {
            tx.execute(
                "INSERT INTO mail_server_domains (domain, server_id) VALUES (?1, ?2)",
                params![domain, id],
            )?;
        }
        tx.commit()?;

        Ok(MailServer {
            id,
            name,
            host,
            port: input.port,
            security: input.security,
            accept_invalid_certs: input.accept_invalid_certs,
            smtp,
            domains,
        })
    }

    /// 把一个域名归到某个邮局名下。域名已经有归属时什么都不做，返回 `false`。
    pub fn bind_domain_if_free(&self, server_id: i64, domain: &str) -> Result<bool> {
        let domain = domain.trim().to_ascii_lowercase();
        let inserted = self.conn().execute(
            "INSERT OR IGNORE INTO mail_server_domains (domain, server_id) VALUES (?1, ?2)",
            params![domain, server_id],
        )?;
        Ok(inserted > 0)
    }

    /// 删除邮局。还有账号在用时拒绝。
    pub fn delete_server(&self, id: i64) -> Result<()> {
        let conn = self.conn();
        let in_use: i64 = conn.query_row(
            "SELECT count(*) FROM accounts WHERE server_id = ?1",
            [id],
            |row| row.get(0),
        )?;
        if in_use > 0 {
            return Err(Error::Invalid(format!(
                "还有 {in_use} 个账号在使用这个邮局，不能删除。请先把这些账号改到别的邮局或删除它们"
            )));
        }
        match conn.execute("DELETE FROM mail_servers WHERE id = ?1", [id])? {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    // ---------- 凭据 ----------

    pub fn put_secret(&self, account_id: i64, kind: SecretKind, plaintext: &str) -> Result<()> {
        let sealed = self
            .cipher
            .seal(&secret_context(account_id, kind), plaintext.as_bytes())?;
        write_secret(&self.conn(), account_id, kind, &sealed, now_ms())
    }

    pub fn get_secret(&self, account_id: i64, kind: SecretKind) -> Result<Option<String>> {
        self.read_secret(&self.conn(), account_id, kind)
    }

    /// 兑换时从同一事务读出账号的客户端标识和刷新令牌，不读取邮箱密码。
    pub(crate) fn refresh_input(&self, id: i64) -> Result<(Account, Option<String>)> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let account = read_account(&tx, id)?;
        if account.provider != Provider::Microsoft {
            return Err(Error::Invalid("此账号不使用微软授权".into()));
        }
        let token = self.read_secret(&tx, id, SecretKind::RefreshToken)?;
        tx.commit()?;
        Ok((account, token))
    }

    /// 编辑窗一次读取同一快照里的账号、密码及刷新令牌，不把并发授权前后的值拼在一起。
    pub(crate) fn account_credentials(
        &self,
        id: i64,
    ) -> Result<(Account, Option<String>, Option<String>)> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let account = read_account(&tx, id)?;
        let password = self.read_secret(&tx, id, SecretKind::Password)?;
        let refresh_token = if account.provider == Provider::Microsoft {
            self.read_secret(&tx, id, SecretKind::RefreshToken)?
        } else {
            None
        };
        tx.commit()?;
        Ok((account, password, refresh_token))
    }

    fn read_secret(
        &self,
        conn: &Connection,
        account_id: i64,
        kind: SecretKind,
    ) -> Result<Option<String>> {
        let sealed = conn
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

    /// 当前授权在本机实际成功兑换、保存轮换令牌的时间（Unix 毫秒）。不解密凭据。
    pub fn refresh_history(&self, id: i64) -> Result<(Option<i64>, Option<i64>)> {
        self.conn()
            .query_row(
                "SELECT s.last_refreshed_at, s.last_rotated_at FROM accounts a
                 LEFT JOIN secrets s ON s.account_id = a.id AND s.kind = 'refresh_token'
                 WHERE a.id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    /// 各账号当前刷新令牌在本机上次成功兑换的时刻（Unix 毫秒），给账号列表用。只读时间列，不解密凭据；
    /// 没有刷新令牌、或者有令牌但还没有成功兑换记录（含换过令牌、换过客户端 ID）的账号不在结果里。
    pub fn refresh_times(&self) -> Result<HashMap<i64, i64>> {
        let conn = self.conn();
        let mut stmt = conn.prepare_cached(
            "SELECT account_id, last_refreshed_at FROM secrets
             WHERE kind = 'refresh_token' AND last_refreshed_at IS NOT NULL",
        )?;
        Ok(stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// 只记录真正成功的刷新应答。网络往返期间账号可能被删除或重新授权；
    /// 确认还是同一份凭据后，在同一事务中保存轮换、新端点与时间。
    pub(crate) fn commit_refresh(
        &self, account: &Account, expected: &str, rotated: Option<&str>, endpoint: &str,
    ) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let kind = SecretKind::RefreshToken;
        let sealed = tx.query_row(
            "SELECT s.nonce, s.ciphertext FROM secrets s JOIN accounts a ON a.id = s.account_id
             WHERE a.id = ?1 AND a.email = ?2 AND a.oauth_client_id IS ?3 AND s.kind = ?4",
            params![account.id, account.email, account.oauth_client_id, kind.as_str()],
            |r| Ok(Sealed { nonce: r.get(0)?, ciphertext: r.get(1)? }),
        ).optional()?.ok_or(Error::NotFound)?;
        let context = secret_context(account.id, kind);
        if self.cipher.open(&context, &sealed)? != expected.as_bytes() {
            return Err(Error::Auth("账号凭据已变更，请重新操作".into()));
        }

        let now = now_ms();
        let new_token = rotated.filter(|s| *s != expected);
        if let Some(token) = new_token {
            write_secret(&tx, account.id, kind, &self.cipher.seal(&context, token.as_bytes())?, now)?;
        }
        tx.execute(
            "UPDATE secrets SET last_refreshed_at = ?2,
             last_rotated_at = CASE WHEN ?3 THEN ?2 ELSE last_rotated_at END
             WHERE account_id = ?1 AND kind = 'refresh_token'",
            params![account.id, now, new_token.is_some()],
        )?;
        tx.execute(
            "UPDATE accounts SET oauth_token_endpoint = ?2, updated_at = ?3
             WHERE id = ?1 AND oauth_token_endpoint IS NOT ?2",
            params![account.id, endpoint, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn delete_secret(&self, account_id: i64, kind: SecretKind) -> Result<()> {
        self.conn().execute(
            "DELETE FROM secrets WHERE account_id = ?1 AND kind = ?2",
            params![account_id, kind.as_str()],
        )?;
        Ok(())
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

    /// 读一项加密保存的设置。没保存过时返回 `None`。
    pub(crate) fn sealed_setting<T: serde::de::DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let Some(text) = self.get_setting(key)? else {
            return Ok(None);
        };
        let sealed = Sealed::from_text(&text).ok_or(Error::Crypto)?;
        let plain = self.cipher.open(&sealed_setting_context(key), &sealed)?;
        serde_json::from_slice(&plain).map(Some).map_err(|_| Error::Crypto)
    }

    /// 用本机主密钥加密后保存一项设置。内容里有密钥、令牌这类不该明文落盘的东西时用它。
    /// 存进 `settings` 表的是"随机数.密文"两段十六进制。
    pub(crate) fn save_sealed_setting<T: serde::Serialize>(&self, key: &str, value: &T) -> Result<()> {
        let plain = serde_json::to_vec(value).map_err(|_| Error::Invalid("设置内容无法保存".into()))?;
        let sealed = self.cipher.seal(&sealed_setting_context(key), &plain)?;
        self.set_setting(key, &sealed.to_text())
    }

    /// 这项设置还没有时才保存，返回库里最终的那一份：几处同时初始化时，大家拿到的是同一份。
    pub(crate) fn init_sealed_setting<T>(&self, key: &str, value: &T) -> Result<T>
    where
        T: serde::Serialize + serde::de::DeserializeOwned,
    {
        let plain = serde_json::to_vec(value).map_err(|_| Error::Invalid("设置内容无法保存".into()))?;
        let sealed = self.cipher.seal(&sealed_setting_context(key), &plain)?;
        self.conn().execute(
            "INSERT INTO settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO NOTHING",
            params![key, sealed.to_text()],
        )?;
        self.sealed_setting(key)?.ok_or(Error::NotFound)
    }
}

/// 加密设置的关联数据：密文和设置名绑在一起，挪到别的设置名下解不开。
fn sealed_setting_context(key: &str) -> Vec<u8> {
    format!("freemail:setting:{key}:1").into_bytes()
}

/// 打开（必要时创建）数据库文件：建好所在目录，用 WAL 日志。
fn open_file(path: &Path) -> Result<Connection> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let conn = Connection::open(path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    Ok(conn)
}

/// 文件的字节数；文件不在时为空。看不到文件（没有权限之类）时报错，不当成文件不在。
fn file_len(path: &Path) -> Result<Option<u64>> {
    match std::fs::metadata(path) {
        Ok(meta) => Ok(Some(meta.len())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// 另开一条只读连接：不建文件、不升级、不写入；还在 -wal 里没写回主文件的数据也看得到。
/// 文件不在或者是空文件时为空，不去打开：SQLite 打开空的主文件时会删掉旁边的 -wal。
fn open_read_only(path: &Path) -> Result<Option<Connection>> {
    if file_len(path)?.unwrap_or(0) == 0 {
        return Ok(None);
    }
    let conn = Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    Ok(Some(conn))
}

/// 数据库文件里有没有用主密钥加密的数据，规则见 `sealed_data_exists`。取不到主密钥时据此决定能不能生成新密钥
/// （见 `Core::open`）。用只读连接查（见 `open_read_only`）。文件不在或者是空文件时当作没有数据；
/// 主文件是空的、旁边的 -wal 却有内容时按有数据算：这只会来自拷贝出错，先让用户查原因，不生成新密钥。
pub fn has_sealed_data(path: &Path) -> Result<bool> {
    if file_len(path)? == Some(0) {
        let mut wal = path.as_os_str().to_owned();
        wal.push("-wal");
        return Ok(file_len(Path::new(&wal))?.unwrap_or(0) > 0);
    }
    match open_read_only(path)? {
        Some(conn) => sealed_data_exists(&conn),
        None => Ok(false),
    }
}

/// 用主密钥加密、而且丢了就找不回来的数据所在的表：凭据、收发设置、代理、转发目标、邮件正文。
/// 第二项是额外的条件。`settings` 表不算：本地 API 那一行读不出来时会自己换一份新的，
/// 每个打开过一次的库都有它；密钥校验行（见 `store/key_check.rs`）也不是用户数据。
const SEALED_TABLES: [(&str, &str); 5] = [
    ("secrets", "1"),
    ("receive_settings", "1"),
    ("proxies", "1"),
    ("forward_rules", "1"),
    ("received_mail", "length(body_ciphertext) > 0"),
];

/// 库里有没有用主密钥加密的数据（见 `SEALED_TABLES`）。老版本的库可能还没有某张表，先查表在不在。
fn sealed_data_exists(conn: &Connection) -> Result<bool> {
    for (table, condition) in SEALED_TABLES {
        let present: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1)",
            [table],
            |r| r.get(0),
        )?;
        if present
            && conn.query_row(&format!("SELECT EXISTS (SELECT 1 FROM {table} WHERE {condition})"), [], |r| r.get(0))?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 每条主连接打开后先做的设置：外键检查、遇到锁时等一会儿。
fn prepare(conn: &Connection) -> Result<()> {
    conn.pragma_update(None, "foreign_keys", true)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    Ok(())
}

/// 库里记的结构版本（`user_version`）。负数说明不是本程序写的，当成比哪个版本都新。
fn stored_version(conn: &Connection) -> Result<usize> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    Ok(usize::try_from(version).unwrap_or(usize::MAX))
}

/// 把数据库升级到最新结构。`user_version` 记录已经执行到第几个脚本。
/// 这一次要执行的脚本放在同一个事务里：任何一个出错都整体撤回，库停在原来的版本，
/// 不会停在半路的中间版本。先拿写锁再读一次版本，两个进程同时打开时不会把脚本执行两遍。
fn migrate(conn: &mut Connection, migrations: &[Migration]) -> Result<()> {
    let newer = |found: usize| Error::SchemaNewer { found, supported: migrations.len() };
    let current = stored_version(conn)?;
    if current > migrations.len() {
        return Err(newer(current));
    }
    // 已经是最新的不拿写锁
    if current == migrations.len() {
        return Ok(());
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let current = stored_version(&tx)?;
    if current > migrations.len() {
        return Err(newer(current));
    }
    for (index, script) in migrations.iter().enumerate().skip(current) {
        match script {
            Migration::Schema(sql) => tx.execute_batch(sql)?,
            Migration::SchemaAndProviders(sql) => {
                tx.execute_batch(sql)?;
                insert_default_providers(&tx, index + 1)?;
            }
        }
    }
    tx.pragma_update(None, "user_version", migrations.len() as i64)?;
    tx.commit()?;
    Ok(())
}

#[derive(serde::Deserialize)]
struct ProviderPreset {
    /// 未标注的预设属于第一次引入收发目录的 v3 迁移。
    since: Option<usize>,
    name: String,
    domains: Vec<String>,
    host: String,
    port: u16,
    security: ImapSecurity,
    smtp: SmtpEndpoint,
}

fn default_providers() -> Result<&'static [ProviderPreset]> {
    static CATALOG: std::sync::LazyLock<serde_json::Result<Vec<ProviderPreset>>> =
        std::sync::LazyLock::new(|| serde_json::from_str(PROVIDERS_JSON));
    CATALOG.as_ref().map(Vec::as_slice).map_err(|_| Error::Invalid("内置邮局配置格式错误".into()))
}

pub(crate) fn is_catalog_domain(domain: &str) -> Result<bool> {
    Ok(default_providers()?.iter().any(|p| p.domains.iter().any(|d| d.eq_ignore_ascii_case(domain))))
}

/// 只作为迁移的一部分运行。任一域名、名称或主机已有归属时，整项留给原配置；
/// 不合并凭据策略，不填旧记录的 SMTP，也不会在用户删除后重新生成。
fn insert_default_providers(tx: &rusqlite::Transaction<'_>, version: usize) -> Result<()> {
    let now = now_ms();
    for p in default_providers()?.iter().filter(|p| p.since.unwrap_or(3) == version) {
        let clash: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM mail_servers WHERE name = ?1 OR rtrim(imap_host, '.') = ?2 COLLATE NOCASE) \
             OR EXISTS (SELECT 1 FROM mail_server_domains WHERE domain IN (SELECT value FROM json_each(?3)))",
            params![p.name, p.host, serde_json::json!(p.domains).to_string()],
            |row| row.get(0),
        )?;
        if clash {
            continue;
        }
        tx.execute(
            "INSERT INTO mail_servers (name, imap_host, imap_port, imap_security, created_at, updated_at, \
             smtp_host, smtp_port, smtp_security) VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7, ?8)",
            params![p.name, p.host, p.port, p.security.as_str(), now, p.smtp.host, p.smtp.port, p.smtp.security.as_str()],
        )?;
        let id = tx.last_insert_rowid();
        for domain in &p.domains {
            tx.execute("INSERT INTO mail_server_domains (server_id, domain) VALUES (?1, ?2)", params![id, domain])?;
        }
    }
    Ok(())
}

fn read_account(conn: &Connection, id: i64) -> Result<Account> {
    conn.query_row(
        &format!("SELECT {ACCOUNT_COLUMNS} FROM accounts WHERE id = ?1"),
        [id],
        account_from_row,
    )
    .optional()?
    .ok_or(Error::NotFound)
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

/// 整理分组名或邮局名：去掉首尾空白，检查非空和长度。
fn clean_name(name: &str, what: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Error::Invalid(format!("请填写{what}名称")));
    }
    if name.chars().count() > NAME_MAX_CHARS {
        return Err(Error::Invalid(format!("{what}名称不能超过 {NAME_MAX_CHARS} 个字")));
    }
    Ok(name.to_string())
}

/// 单个编辑与批量设置使用同样的空值与 Unicode 长度规则。
fn clean_account_note(note: Option<&str>) -> Result<Option<&str>> {
    let note = note.map(str::trim).filter(|text| !text.is_empty());
    if note.is_some_and(|text| text.chars().count() > ACCOUNT_NOTE_MAX_CHARS) {
        return Err(Error::Invalid(format!("账号备注最多 {ACCOUNT_NOTE_MAX_CHARS} 个字符")));
    }
    Ok(note)
}

/// 整理域名列表：转小写、去掉开头的 @、去重，并检查格式。
fn clean_domains(domains: &[String]) -> Result<Vec<String>> {
    let mut cleaned = Vec::new();
    for raw in domains {
        let domain = raw.trim().trim_start_matches('@').to_ascii_lowercase();
        if domain.is_empty() {
            continue;
        }
        let valid = domain.contains('.')
            && !domain.starts_with('.')
            && !domain.ends_with('.')
            && !domain.contains(|c: char| c.is_whitespace() || c == '@' || c == '/');
        if !valid {
            return Err(Error::Invalid(format!(
                "\u{201c}{}\u{201d}不是合法的域名，应形如 example.com",
                raw.trim()
            )));
        }
        if !cleaned.contains(&domain) {
            cleaned.push(domain);
        }
    }
    Ok(cleaned)
}

fn load_server(
    conn: &Connection,
    condition: &str,
    params: impl rusqlite::Params,
) -> Result<Option<MailServer>> {
    let server = conn
        .query_row(
            &format!("SELECT {SERVER_COLUMNS} FROM mail_servers WHERE {condition}"),
            params,
            server_from_row,
        )
        .optional()?;
    let Some(mut server) = server else {
        return Ok(None);
    };
    let mut statement =
        conn.prepare("SELECT domain FROM mail_server_domains WHERE server_id = ?1 ORDER BY domain")?;
    server.domains = statement
        .query_map([server.id], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    Ok(Some(server))
}

fn is_unique_violation(error: &rusqlite::Error) -> bool {
    use rusqlite::ffi;
    matches!(
        error,
        rusqlite::Error::SqliteFailure(e, _)
            if e.extended_code == ffi::SQLITE_CONSTRAINT_UNIQUE
                || e.extended_code == ffi::SQLITE_CONSTRAINT_PRIMARYKEY
    )
}

fn is_foreign_key_violation(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(e, _)
            if e.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY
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
        server_id: row.get(7)?,
        group_id: row.get(8)?,
        note: row.get(9)?,
        oauth_client_id: row.get(10)?,
        oauth_token_endpoint: row.get(11)?,
        state: parse_column(row, 12, AccountState::parse)?,
        last_error: row.get(13)?,
        created_at: row.get(14)?,
        auto_receive: row.get(15)?,
        proxy: proxy_route_from_row(row, 16)?,
        last_probe_at: row.get(18)?,
        last_receive_at: row.get(19)?,
        last_receive_ok_at: row.get(20)?,
        last_receive_error: row.get(21)?,
        used_at: row.get(22)?,
    })
}

/// 读"方式、指定的代理"相邻的两列。
fn proxy_route_from_row(row: &Row<'_>, index: usize) -> rusqlite::Result<crate::proxy::ProxyRoute> {
    let mode: String = row.get(index)?;
    crate::proxy::ProxyRoute::from_columns(&mode, row.get(index + 1)?).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            format!("无法识别的代理方式：{mode}").into(),
        )
    })
}

fn group_from_row(row: &Row<'_>) -> rusqlite::Result<Group> {
    Ok(Group {
        id: row.get(0)?,
        name: row.get(1)?,
        proxy: proxy_route_from_row(row, 2)?,
    })
}

fn read_group(conn: &Connection, id: i64) -> Result<Group> {
    conn.query_row(&format!("SELECT {GROUP_COLUMNS} FROM groups WHERE id = ?1"), [id], group_from_row)
        .optional()?
        .ok_or(Error::NotFound)
}

fn server_from_row(row: &Row<'_>) -> rusqlite::Result<MailServer> {
    Ok(MailServer {
        id: row.get(0)?,
        name: row.get(1)?,
        host: row.get(2)?,
        port: row.get(3)?,
        security: parse_column(row, 4, ImapSecurity::parse)?,
        accept_invalid_certs: row.get(5)?,
        smtp: match row.get::<_, Option<String>>(6)? {
            Some(host) => Some(SmtpEndpoint {
                host,
                port: row.get(7)?,
                security: parse_column(row, 8, ImapSecurity::parse)?,
            }),
            None => None,
        },
        domains: Vec::new(),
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
impl Store {
    /// 测试里直接改库，造出正常操作到不了的状态。
    pub(crate) fn execute_for_test(&self, sql: &str) -> Result<usize> {
        Ok(self.conn().execute(sql, [])?)
    }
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

    /// 供各模块测试使用：新建一个邮局。
    pub(crate) fn server_input(name: &str, host: &str, domains: &[&str]) -> MailServerInput {
        MailServerInput {
            smtp: None,
            id: None,
            name: name.into(),
            host: host.into(),
            port: 993,
            security: ImapSecurity::Tls,
            accept_invalid_certs: false,
            domains: domains.iter().map(|d| d.to_string()).collect(),
        }
    }

    fn password_account(store: &Store, email: &str) -> (i64, i64) {
        let server = match store
            .find_server_by_endpoint("imap.example.com", 993, ImapSecurity::Tls, false)
            .unwrap()
        {
            Some(server) => server,
            None => store.save_server(&server_input("示例邮局", "imap.example.com", &[])).unwrap(),
        };
        let id = store
            .insert_account(
                &NewAccount::password(email, server.id, AccountState::Ok),
                &[(SecretKind::Password, "pw")],
            )
            .unwrap();
        (id, server.id)
    }

    // ---------- 账号 ----------

    #[test]
    fn 编辑器写凭据中途失败会回滚备注客户端标识及密码() -> Result<()> {
        let db = memory_store();
        let id = db.insert_account(
            &NewAccount::microsoft("one@example.invalid", None),
            &[(SecretKind::Password, "fixture-before"), (SecretKind::RefreshToken, "fixture-rt")],
        )?;
        db.conn().execute_batch(
            "CREATE TEMP TRIGGER fail_fixture BEFORE UPDATE ON secrets
             WHEN NEW.kind='refresh_token' BEGIN SELECT RAISE(ABORT, 'fixture write failure'); END",
        )?;
        let edited = AccountUpdate {
            note: Some("不应保存".into()),
            oauth_client_id: Some("新的客户端".into()),
            ..Default::default()
        };
        assert!(db.update_account_with_secrets(id, &edited, Some("new-password"), Some("new-token"), true).is_err());
        let (a, password, token) = db.account_credentials(id)?;
        assert!(a.note.is_none() && a.oauth_client_id.is_none());
        assert_eq!(password.as_deref(), Some("fixture-before"));
        assert_eq!(token.as_deref(), Some("fixture-rt"));
        // 同时走浏览器重新授权时，客户端和令牌也只允许成对切换。
        assert!(db.replace_oauth_credentials(id, Some("new-client"), Some("new-token")).is_err());
        let (a, _, token) = db.account_credentials(id)?;
        assert!(a.oauth_client_id.is_none());
        assert_eq!(token.as_deref(), Some("fixture-rt"));
        Ok(())
    }

    #[test]
    fn 新建后能原样读出() {
        let store = memory_store();
        let (id, server_id) = password_account(&store, "a@example.com");

        let account = store.get_account(id).unwrap();
        assert_eq!(account.email, "a@example.com");
        assert_eq!(account.provider, Provider::Imap);
        assert_eq!(account.channel, Some(Channel::Imap));
        assert_eq!(account.auth_kind, AuthKind::Password);
        assert_eq!(account.server_id, Some(server_id));
        assert_eq!((account.group_id, account.note.clone()), (None, None));
        assert_eq!(account.state, AccountState::Ok);
        assert_eq!(store.get_secret(id, SecretKind::Password).unwrap().as_deref(), Some("pw"));
        assert_eq!(store.get_secret(id, SecretKind::RefreshToken).unwrap(), None);
        assert_eq!(store.list_accounts().unwrap(), vec![account]);
    }

    #[test]
    fn 邮箱不区分大小写且不能重复() {
        let store = memory_store();
        store.insert_account(&NewAccount::microsoft("A@Example.com", None), &[]).unwrap();

        let error = store
            .insert_account(&NewAccount::microsoft("a@example.COM", None), &[])
            .unwrap_err();
        assert!(matches!(error, Error::Invalid(m) if m.contains("已存在")));
        assert!(store.find_account_by_email("a@EXAMPLE.com").unwrap().is_some());
        assert!(store.existing_emails().unwrap().contains("a@example.com"));
    }

    #[test]
    fn 批量导入在一个事务里写新账号和更新凭据() {
        let store = memory_store();
        let (kept, _) = password_account(&store, "keep@example.com");
        let gone = store
            .insert_account(&NewAccount::microsoft("gone@example.com", None), &[(SecretKind::RefreshToken, "T")])
            .unwrap();
        store.delete_accounts(&[gone]).unwrap();
        let ms = store
            .insert_account(&NewAccount::microsoft("ms@example.com", None), &[(SecretKind::RefreshToken, "T-OLD")])
            .unwrap();
        let inserts = || {
            vec![(
                NewAccount::microsoft("new@example.com", None).with_note(Some("  新号  ".into())),
                vec![(SecretKind::RefreshToken, "T-NEW")],
            )]
        };
        let keep = || CredentialUpdate {
            id: kept,
            email: "KEEP@example.com",
            provider: Provider::Imap,
            password: Some("pw2"),
            refresh_token: None,
            client_id: None,
            reauth: true,
        };
        let bad_updates = [
            // 账号在预检之后被删了
            CredentialUpdate { id: gone, email: "gone@example.com", provider: Provider::Microsoft, password: None, refresh_token: Some("x"), client_id: None, reauth: true },
            // 编号对得上，但邮箱或类型变了
            CredentialUpdate { id: ms, email: "other@example.com", provider: Provider::Microsoft, password: None, refresh_token: Some("x"), client_id: None, reauth: true },
            CredentialUpdate { id: ms, email: "ms@example.com", provider: Provider::Imap, password: Some("x"), refresh_token: None, client_id: None, reauth: true },
        ];
        for bad in bad_updates {
            let error = store.apply_import(&inserts(), &[keep(), bad]).unwrap_err();
            assert!(matches!(&error, Error::Invalid(m) if m.contains("重新预检")), "{error}");
            // 整批回滚：新账号没写，前面那条更新也没生效
            assert!(store.find_account_by_email("new@example.com").unwrap().is_none());
            assert_eq!(store.get_secret(kept, SecretKind::Password).unwrap().as_deref(), Some("pw"));
            assert_eq!(store.get_secret(ms, SecretKind::RefreshToken).unwrap().as_deref(), Some("T-OLD"));
        }

        let switch = CredentialUpdate {
            id: ms,
            email: "ms@example.com",
            provider: Provider::Microsoft,
            password: None,
            refresh_token: Some("T-NEW"),
            client_id: Some("11111111-2222-3333-4444-555555555555"),
            reauth: true,
        };
        let ids = store.apply_import(&inserts(), &[keep(), switch]).unwrap();
        let created = store.get_account(ids[0]).unwrap();
        assert_eq!((created.email.as_str(), created.note.as_deref()), ("new@example.com", Some("新号")));
        let kept = store.get_account(kept).unwrap();
        assert_eq!(kept.state, AccountState::New);
        assert_eq!(store.get_secret(kept.id, SecretKind::Password).unwrap().as_deref(), Some("pw2"));
        let ms = store.get_account(ms).unwrap();
        assert_eq!(ms.oauth_client_id.as_deref(), Some("11111111-2222-3333-4444-555555555555"));
        assert_eq!(store.get_secret(ms.id, SecretKind::RefreshToken).unwrap().as_deref(), Some("T-NEW"));
        // 微软账号没给密码：不写空密码
        assert_eq!(store.get_secret(ms.id, SecretKind::Password).unwrap(), None);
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
    fn 引用不存在的邮局或分组时拒绝() {
        let store = memory_store();
        let error = store
            .insert_account(&NewAccount::password("a@example.com", 999, AccountState::New), &[])
            .unwrap_err();
        assert!(matches!(error, Error::Invalid(m) if m.contains("不存在")));

        let error = store
            .insert_account(&NewAccount::microsoft("a@example.com", None).in_group(Some(999)), &[])
            .unwrap_err();
        assert!(matches!(error, Error::Invalid(m) if m.contains("不存在")));
    }

    #[test]
    fn 凭据落盘的是密文且可以覆盖和删除() {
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

        store.delete_secret(id, SecretKind::RefreshToken).unwrap();
        assert_eq!(store.get_secret(id, SecretKind::RefreshToken).unwrap(), None);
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
        let (id, _) = password_account(&store, "a@example.com");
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
        assert_eq!(store.get_account(id).unwrap().last_probe_at, None, "新建的账号还没检测过");

        store.set_probe_result(id, Some(Channel::Graph), AccountState::Ok, None).unwrap();
        let account = store.get_account(id).unwrap();
        assert_eq!((account.channel, account.state), (Some(Channel::Graph), AccountState::Ok));
        assert!(account.last_probe_at.is_some(), "探测记下结束的时刻");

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

    /// 直接改库造出某个状态：状态、检测写的原因、上次检测的时刻。
    fn force_state(store: &Store, id: i64, state: AccountState, error: Option<&str>, probed_at: Option<i64>) {
        store
            .conn()
            .execute(
                "UPDATE accounts SET state = ?2, last_error = ?3, last_probe_at = ?4 WHERE id = ?1",
                params![id, state.as_str(), error, probed_at],
            )
            .unwrap();
    }

    fn receive_columns(account: &Account) -> (Option<i64>, Option<i64>, Option<&str>) {
        (account.last_receive_at, account.last_receive_ok_at, account.last_receive_error.as_deref())
    }

    #[test]
    fn 收取成功写三列并把异常状态改回可用() {
        let store = memory_store();
        for (n, state) in [AccountState::AuthRequired, AccountState::Error, AccountState::New].into_iter().enumerate() {
            let (id, _) = password_account(&store, &format!("box{n}@example.com"));
            force_state(&store, id, state, Some("上次检测的错误"), Some(100));
            let created = store.get_account(id).unwrap().created_at;
            assert!(store.record_receive_result(id, created, 200, 300, ReceiveResult::Ok).unwrap());
            let account = store.get_account(id).unwrap();
            assert_eq!((account.state, account.last_error.as_deref()), (AccountState::Ok, None), "{state:?}");
            assert_eq!(receive_columns(&account), (Some(300), Some(300), None), "{state:?}");
            assert_eq!(account.last_probe_at, Some(100), "检测时刻不动");
        }
        // 原来就可用的照旧可用
        let (id, _) = password_account(&store, "fine@example.com");
        let created = store.get_account(id).unwrap().created_at;
        assert!(store.record_receive_result(id, created, 1, 2, ReceiveResult::Ok).unwrap());
        assert_eq!(store.get_account(id).unwrap().state, AccountState::Ok);
    }

    #[test]
    fn 确认凭据失效改为需要重新授权并同步错误() {
        let store = memory_store();
        let (id, _) = password_account(&store, "a@example.com");
        let created = store.get_account(id).unwrap().created_at;
        store.record_receive_result(id, created, 10, 20, ReceiveResult::Ok).unwrap();
        assert!(store.record_receive_result(id, created, 30, 40, ReceiveResult::Revoked("登录被拒绝")).unwrap());
        let account = store.get_account(id).unwrap();
        assert_eq!((account.state, account.last_error.as_deref()), (AccountState::AuthRequired, Some("登录被拒绝")));
        assert_eq!(receive_columns(&account), (Some(40), Some(20), Some("登录被拒绝")), "上次成功的时刻保留");
    }

    #[test]
    fn 其他失败只记收取结果不改状态() {
        let store = memory_store();
        let (ok, _) = password_account(&store, "ok@example.com");
        let (bad, _) = password_account(&store, "bad@example.com");
        let created = |id| store.get_account(id).unwrap().created_at;
        for id in [ok, bad] {
            store.record_receive_result(id, created(id), 1, 5, ReceiveResult::Ok).unwrap();
        }
        // 之后检测出错；收取开始得更晚，可以改状态，但普通失败不改
        force_state(&store, bad, AccountState::Error, Some("检测：连接超时"), Some(6));
        for id in [ok, bad] {
            assert!(store.record_receive_result(id, created(id), 7, 9, ReceiveResult::Failed("网络错误：连接超时")).unwrap());
        }
        let account = store.get_account(ok).unwrap();
        assert_eq!((account.state, account.last_error.as_deref()), (AccountState::Ok, None));
        assert_eq!(receive_columns(&account), (Some(9), Some(5), Some("网络错误：连接超时")));
        let account = store.get_account(bad).unwrap();
        assert_eq!((account.state, account.last_error.as_deref()), (AccountState::Error, Some("检测：连接超时")));
        assert_eq!(receive_columns(&account), (Some(9), Some(5), Some("网络错误：连接超时")));
    }

    #[test]
    fn 收取开始以后探测写过时收取不改状态() {
        let store = memory_store();
        let (id, _) = password_account(&store, "a@example.com");
        let created = store.get_account(id).unwrap().created_at;
        store.set_probe_result(id, Some(Channel::Imap), AccountState::Error, Some("检测：连接超时")).unwrap();
        let probed = store.get_account(id).unwrap().last_probe_at.expect("探测记下了时刻");
        // 收取开始得比探测早，或者同一毫秒：以探测为准，只写三列
        for started in [probed - 1, probed] {
            assert!(store.record_receive_result(id, created, started, probed + 5, ReceiveResult::Ok).unwrap());
            let account = store.get_account(id).unwrap();
            assert_eq!((account.state, account.last_error.as_deref()), (AccountState::Error, Some("检测：连接超时")), "{started}");
            assert_eq!(receive_columns(&account), (Some(probed + 5), Some(probed + 5), None));
            assert!(store.record_receive_result(id, created, started, probed + 6, ReceiveResult::Revoked("登录被拒绝")).unwrap());
            let account = store.get_account(id).unwrap();
            assert_eq!((account.state, account.last_error.as_deref()), (AccountState::Error, Some("检测：连接超时")), "{started}");
            assert_eq!(receive_columns(&account), (Some(probed + 6), Some(probed + 5), Some("登录被拒绝")));
        }
        // 收取在探测以后才开始：以收取为准
        store.record_receive_result(id, created, probed + 1, probed + 7, ReceiveResult::Revoked("登录被拒绝")).unwrap();
        let account = store.get_account(id).unwrap();
        assert_eq!((account.state, account.last_error.as_deref()), (AccountState::AuthRequired, Some("登录被拒绝")));
        store.record_receive_result(id, created, probed + 1, probed + 8, ReceiveResult::Ok).unwrap();
        let account = store.get_account(id).unwrap();
        assert_eq!((account.state, account.last_error.as_deref()), (AccountState::Ok, None));
        assert_eq!(account.last_probe_at, Some(probed), "收取不写检测时刻");
    }

    #[test]
    fn 收取开始以后换过凭据时收取不改状态() {
        let store = memory_store();
        // 收取在 200 开始、读到旧凭据；之后才换凭据（现在的时刻远大于 200），换完没检测
        let (imported, _) = password_account(&store, "imported@example.com");
        let (edited, server) = password_account(&store, "edited@example.com");
        let (noted, _) = password_account(&store, "noted@example.com");
        let ms = store.insert_account(&NewAccount::microsoft("ms@example.com", None), &[(SecretKind::RefreshToken, "T")]).unwrap();
        for id in [imported, edited, noted, ms] {
            force_state(&store, id, AccountState::AuthRequired, Some("上次检测的错误"), Some(100));
        }
        let created = |id| store.get_account(id).unwrap().created_at;
        // 导入换凭据：标成未检测
        let update = CredentialUpdate {
            id: imported,
            email: "imported@example.com",
            provider: Provider::Imap,
            password: Some("pw2"),
            refresh_token: None,
            client_id: None,
            reauth: true,
        };
        store.apply_import(&[], &[update]).unwrap();
        // 编辑里改了密码；另一个只改备注
        let edit = AccountUpdate { server_id: Some(server), ..Default::default() };
        store.update_account_with_secrets(edited, &edit, Some("pw2"), None, true).unwrap();
        store.update_account_with_secrets(noted, &AccountUpdate { server_id: Some(server), note: Some("备注".into()), ..Default::default() }, None, None, false).unwrap();
        // 微软账号重新登录
        store.replace_oauth_credentials(ms, None, Some("T-NEW")).unwrap();

        let before = |id| store.get_account(id).unwrap();
        let expected = [(imported, AccountState::New, None), (edited, AccountState::AuthRequired, Some("上次检测的错误")),
            (ms, AccountState::AuthRequired, Some("上次检测的错误"))];
        for (id, state, error) in expected {
            assert_eq!((before(id).state, before(id).last_error.as_deref()), (state, error), "{id}");
            // 旧凭据收取成功、旧凭据登录被拒、旧凭据收取断网：状态都不动；成功照记，失败不记
            assert!(store.record_receive_result(id, created(id), 200, 300, ReceiveResult::Ok).unwrap());
            assert!(store.record_receive_result(id, created(id), 200, 310, ReceiveResult::Revoked("登录被拒绝")).unwrap());
            assert!(store.record_receive_result(id, created(id), 200, 320, ReceiveResult::Failed("网络错误")).unwrap());
            let account = store.get_account(id).unwrap();
            assert_eq!((account.state, account.last_error.as_deref()), (state, error), "{id}");
            assert_eq!(receive_columns(&account), (Some(300), Some(300), None), "{id}");
        }
        // 只改备注不算换凭据：旧收取照样改状态
        assert!(store.record_receive_result(noted, created(noted), 200, 300, ReceiveResult::Ok).unwrap());
        assert_eq!(store.get_account(noted).unwrap().state, AccountState::Ok);
        // 换凭据以后才开始的收取用的是新凭据：照常改
        let later = now_ms() + 60_000;
        for id in [imported, edited, ms] {
            assert!(store.record_receive_result(id, created(id), later, later + 5, ReceiveResult::Ok).unwrap());
            let account = store.get_account(id).unwrap();
            assert_eq!((account.state, account.last_error.as_deref()), (AccountState::Ok, None), "{id}");
        }
    }

    #[test]
    fn 自动收取名单里需要重新授权的按上次收取或检测放慢() {
        let store = memory_store();
        const H: i64 = 6 * 3_600_000;
        // （状态, 检测, 收取, 换凭据, 开着自动收取）
        let set = |id: i64, state: AccountState, probed: Option<i64>, received: Option<i64>, changed: Option<i64>, auto: bool| {
            store.conn().execute(
                "UPDATE accounts SET state = ?2, last_probe_at = ?3, last_receive_at = ?4, credentials_changed_at = ?5, \
                 auto_receive = ?6 WHERE id = ?1",
                params![id, state.as_str(), probed, received, changed, auto],
            ).unwrap();
        };
        let mut ids = Vec::new();
        for name in ["a", "b", "c", "d", "e", "f", "g"] {
            ids.push(password_account(&store, &format!("{name}@example.com")).0);
        }
        let [a, b, c, d, e, f, g] = ids[..] else { unreachable!() };
        use AccountState as S;
        set(a, S::Ok, Some(1_000), None, None, true);
        // 收取比检测晚，按收取算
        set(b, S::AuthRequired, Some(1_000), Some(5_000), None, true);
        set(c, S::AuthRequired, None, None, None, true);
        set(d, S::AuthRequired, None, None, None, false);
        // 检测以后换过凭据；同一毫秒也算之后
        set(e, S::AuthRequired, Some(1_000), None, Some(3_000), true);
        set(f, S::AuthRequired, Some(1_000), None, Some(1_000), true);
        // 出错的不放慢
        set(g, S::Error, Some(5_000 + H - 2), None, None, true);
        let listed = |now: i64| -> Vec<i64> {
            store.auto_receive_accounts(now, H).unwrap().into_iter().map(|account| account.id).collect()
        };
        assert_eq!(listed(5_000 + H - 1), [a, c, e, f, g], "B 上次尝试以后不满 6 小时");
        assert_eq!(listed(5_000 + H), [a, b, c, e, f, g], "正好满 6 小时就回来");
        assert_eq!(listed(4_999), [a, b, c, e, f, g], "时刻比现在还晚：系统时间往回拨过，照常收");
        assert!(!listed(1_000_000_000).contains(&d), "没开自动收取的始终不在");
    }

    #[test]
    fn 创建时间对不上时不写() {
        let store = memory_store();
        let (id, _) = password_account(&store, "a@example.com");
        let before = store.get_account(id).unwrap();
        // 账号删掉以后编号给了新账号：编号对上、创建时间对不上
        assert!(!store.record_receive_result(id, before.created_at + 1, 1, 2, ReceiveResult::Revoked("登录被拒绝")).unwrap());
        assert!(!store.record_receive_result(id, before.created_at + 1, 1, 2, ReceiveResult::Ok).unwrap());
        assert!(!store.record_receive_result(999, before.created_at, 1, 2, ReceiveResult::Failed("网络错误")).unwrap());
        assert_eq!(store.get_account(id).unwrap(), before, "什么都没改");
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
    fn 编辑账号替换可编辑的字段() {
        let store = memory_store();
        let (id, server_id) = password_account(&store, "a@example.com");
        let group = store.create_group("工作").unwrap();

        store
            .update_account(
                id,
                &AccountUpdate {
                    login_name: Some("alice".into()),
                    server_id: Some(server_id),
                    group_id: Some(group.id),
                    note: Some("备用号".into()),
                    oauth_client_id: None,
                },
            )
            .unwrap();
        let account = store.get_account(id).unwrap();
        assert_eq!(account.login_name.as_deref(), Some("alice"));
        assert_eq!(account.group_id, Some(group.id));
        assert_eq!(account.note.as_deref(), Some("备用号"));

        // 再次编辑时传空值就是清空
        store
            .update_account(id, &AccountUpdate { server_id: Some(server_id), ..Default::default() })
            .unwrap();
        let account = store.get_account(id).unwrap();
        assert_eq!((account.login_name, account.group_id, account.note), (None, None, None));

        assert!(matches!(
            store.update_account(999, &AccountUpdate::default()),
            Err(Error::NotFound)
        ));
        let error = store
            .update_account(id, &AccountUpdate { server_id: Some(999), ..Default::default() })
            .unwrap_err();
        assert!(matches!(error, Error::Invalid(m) if m.contains("不存在")));
    }

    #[test]
    fn 编辑时只有应用标识变了才清掉端点记录() {
        let store = memory_store();
        let id = store
            .insert_account(&NewAccount::microsoft("a@outlook.com", Some("cid-1".into())), &[])
            .unwrap();
        store.set_token_endpoint(id, "https://example.com/token").unwrap();

        let same_client = AccountUpdate {
            oauth_client_id: Some("cid-1".into()),
            note: Some("改了备注".into()),
            ..Default::default()
        };
        store.update_account(id, &same_client).unwrap();
        assert!(store.get_account(id).unwrap().oauth_token_endpoint.is_some());

        let new_client = AccountUpdate { oauth_client_id: Some("cid-2".into()), ..Default::default() };
        store.update_account(id, &new_client).unwrap();
        let account = store.get_account(id).unwrap();
        assert_eq!(account.oauth_client_id.as_deref(), Some("cid-2"));
        assert_eq!(account.oauth_token_endpoint, None);
    }

    // ---------- 分组 ----------

    #[test]
    fn 分组的新建改名与重名() {
        let store = memory_store();
        let work = store.create_group("  工作  ").unwrap();
        assert_eq!(work.name, "工作");
        store.create_group("测试").unwrap();

        let error = store.create_group("工作").unwrap_err();
        assert!(matches!(error, Error::Invalid(m) if m.contains("已存在")));
        assert!(matches!(store.create_group("   "), Err(Error::Invalid(_))));
        assert!(matches!(store.create_group(&"长".repeat(41)), Err(Error::Invalid(_))));

        let renamed = store.rename_group(work.id, "公司").unwrap();
        assert_eq!(renamed.name, "公司");
        let error = store.rename_group(work.id, "测试").unwrap_err();
        assert!(matches!(error, Error::Invalid(m) if m.contains("已存在")));
        assert!(matches!(store.rename_group(999, "x"), Err(Error::NotFound)));

        let names: Vec<_> = store.list_groups().unwrap().into_iter().map(|g| g.name).collect();
        assert_eq!(names, vec!["公司", "测试"]);
    }

    #[test]
    fn 移动账号到分组以及删除分组后账号回到未分组() {
        let store = memory_store();
        let a = store.insert_account(&NewAccount::microsoft("a@outlook.com", None), &[]).unwrap();
        let b = store.insert_account(&NewAccount::microsoft("b@outlook.com", None), &[]).unwrap();
        let group = store.create_group("一组").unwrap();

        assert_eq!(store.set_accounts_group(&[a, b, 999], Some(group.id)).unwrap(), 2);
        assert_eq!(store.get_account(a).unwrap().group_id, Some(group.id));

        assert_eq!(store.set_accounts_group(&[a], None).unwrap(), 1);
        assert_eq!(store.get_account(a).unwrap().group_id, None);

        let error = store.set_accounts_group(&[a], Some(999)).unwrap_err();
        assert!(matches!(error, Error::Invalid(m) if m.contains("不存在")));

        store.delete_group(group.id).unwrap();
        // 账号还在，只是不再属于任何分组
        assert_eq!(store.get_account(b).unwrap().group_id, None);
        assert_eq!(store.list_accounts().unwrap().len(), 2);
        assert!(matches!(store.delete_group(group.id), Err(Error::NotFound)));
    }

    // ---------- 邮局 ----------

    #[test]
    fn 邮局保存后可按域名和地址找到() {
        let store = memory_store();
        let saved = store
            .save_server(&MailServerInput {
                smtp: None,
                id: None,
                name: " 公司邮局 ".into(),
                host: " Mail.Example.COM ".into(),
                port: 143,
                security: ImapSecurity::StartTls,
                accept_invalid_certs: true,
                domains: vec![" @Example.com ".into(), "example.cn".into(), "EXAMPLE.com".into(), "".into()],
            })
            .unwrap();
        assert_eq!(saved.name, "公司邮局");
        assert_eq!(saved.host, "mail.example.com");
        // 域名转小写、去掉 @、去重
        assert_eq!(saved.domains, vec!["example.com", "example.cn"]);

        let by_domain = store.find_server_by_domain("Example.CN").unwrap().unwrap();
        assert_eq!(by_domain.id, saved.id);
        assert_eq!(by_domain.port, 143);
        assert_eq!(by_domain.security, ImapSecurity::StartTls);
        assert!(by_domain.accept_invalid_certs);
        assert_eq!(by_domain.domains, vec!["example.cn", "example.com"]);
        assert_eq!(store.find_server_by_domain("other.com").unwrap(), None);

        let by_endpoint = store
            .find_server_by_endpoint("MAIL.example.com", 143, ImapSecurity::StartTls, true)
            .unwrap()
            .unwrap();
        assert_eq!(by_endpoint.id, saved.id);
        // 端口、加密方式、证书策略有一项不同就不算同一个
        assert_eq!(
            store.find_server_by_endpoint("mail.example.com", 993, ImapSecurity::Tls, true).unwrap(),
            None
        );
        assert_eq!(
            store.find_server_by_endpoint("mail.example.com", 143, ImapSecurity::StartTls, false).unwrap(),
            None
        );
        assert_eq!(store.get_server(saved.id).unwrap().id, saved.id);
        assert_eq!(store.list_servers().unwrap().len(), default_providers().unwrap().len() + 1);
    }

    #[test]
    fn 修改邮局时整体替换域名列表() {
        let store = memory_store();
        let saved = store.save_server(&server_input("甲", "a.example.com", &["one.com", "two.com"])).unwrap();

        let mut edit = server_input("甲改", "b.example.com", &["two.com", "three.com"]);
        edit.id = Some(saved.id);
        let updated = store.save_server(&edit).unwrap();
        assert_eq!((updated.id, updated.name.as_str(), updated.host.as_str()), (saved.id, "甲改", "b.example.com"));

        assert_eq!(store.find_server_by_domain("one.com").unwrap(), None);
        assert!(store.find_server_by_domain("three.com").unwrap().is_some());
        assert_eq!(store.get_server(saved.id).unwrap().domains, vec!["three.com", "two.com"]);

        let mut missing = server_input("不存在", "x.example.com", &[]);
        missing.id = Some(999);
        assert!(matches!(store.save_server(&missing), Err(Error::NotFound)));
    }

    #[test]
    fn 一个域名只能归属一个邮局() {
        let store = memory_store();
        store.save_server(&server_input("甲", "a.example.com", &["shared.com"])).unwrap();

        let error = store
            .save_server(&server_input("乙", "b.example.com", &["other.com", "Shared.com"]))
            .unwrap_err();
        assert!(matches!(&error, Error::Invalid(m) if m.contains("shared.com") && m.contains("甲")), "{error}");
        // 整个保存被撤销，乙没有被创建
        assert_eq!(store.list_servers().unwrap().len(), default_providers().unwrap().len() + 1);
        assert_eq!(store.find_server_by_domain("other.com").unwrap(), None);
    }

    #[test]
    fn 邮局的各种不合规输入() {
        let store = memory_store();
        store.save_server(&server_input("甲", "a.example.com", &[])).unwrap();

        let cases: [(&str, fn(&mut MailServerInput)); 6] = [
            ("已存在", |i| i.name = "甲".into()),
            ("名称", |i| i.name = "  ".into()),
            ("服务器地址", |i| i.host = "".into()),
            ("服务器地址", |i| i.host = "https://a.example.com/".into()),
            ("端口号", |i| i.port = 0),
            ("不是合法的域名", |i| i.domains = vec!["nodot".into()]),
        ];
        for (expected, change) in cases {
            let mut input = server_input("乙", "b.example.com", &[]);
            change(&mut input);
            let error = store.save_server(&input).unwrap_err();
            assert!(
                matches!(&error, Error::Invalid(m) if m.contains(expected)),
                "期望提到“{expected}”，实际：{error}"
            );
        }
        assert_eq!(store.list_servers().unwrap().len(), default_providers().unwrap().len() + 1);
    }

    #[test]
    fn 域名已有归属时不会被顺手改掉() {
        let store = memory_store();
        let a = store.save_server(&server_input("甲", "a.example.com", &["taken.com"])).unwrap();
        let b = store.save_server(&server_input("乙", "b.example.com", &[])).unwrap();

        assert!(!store.bind_domain_if_free(b.id, "Taken.com").unwrap());
        assert_eq!(store.find_server_by_domain("taken.com").unwrap().unwrap().id, a.id);

        assert!(store.bind_domain_if_free(b.id, "Free.com").unwrap());
        assert_eq!(store.find_server_by_domain("free.com").unwrap().unwrap().id, b.id);
    }

    #[test]
    fn 在用的邮局不能删除() {
        let store = memory_store();
        let (id, server_id) = password_account(&store, "a@example.com");
        password_account(&store, "b@example.com");
        assert_eq!(store.server_usage().unwrap().get(&server_id), Some(&2));
        assert_eq!(store.accounts_by_server(server_id).unwrap().len(), 2);

        let error = store.delete_server(server_id).unwrap_err();
        assert!(matches!(&error, Error::Invalid(m) if m.contains("2 个账号")), "{error}");

        store.delete_accounts(&[id]).unwrap();
        assert!(store.delete_server(server_id).is_err());
        let rest: Vec<i64> = store.list_accounts().unwrap().iter().map(|a| a.id).collect();
        store.delete_accounts(&rest).unwrap();

        store.bind_domain_if_free(server_id, "example.com").unwrap();
        store.delete_server(server_id).unwrap();
        // 邮局名下的域名一并删除
        assert_eq!(store.find_server_by_domain("example.com").unwrap(), None);
        assert!(store.server_usage().unwrap().is_empty());
        assert!(matches!(store.delete_server(server_id), Err(Error::NotFound)));
    }

    #[test]
    fn 刷新记录只来自已提交的兑换且区分相同令牌与实际轮换() -> Result<()> {
        let db = memory_store();
        let id = db.insert_account(
            &NewAccount::microsoft("refresh@example.invalid", None),
            &[(SecretKind::RefreshToken, "test-initial")],
        )?;
        let a = db.get_account(id)?;
        let endpoint = "https://fixture.invalid/oauth";
        assert_eq!(db.refresh_history(id)?, (None, None));

        db.commit_refresh(&a, "test-initial", None, endpoint)?;
        let (first, rotated) = db.refresh_history(id)?;
        assert!(first.is_some_and(|t| t > 0));
        assert!(rotated.is_none());
        db.commit_refresh(&a, "test-initial", Some("test-initial"), endpoint)?;
        assert!(db.refresh_history(id)?.1.is_none());

        db.commit_refresh(&a, "test-initial", Some("test-rotated"), endpoint)?;
        let (refreshed, rotated) = db.refresh_history(id)?;
        assert!(rotated.is_some() && refreshed == rotated);
        // 设置确定性的旧观测时间，避免靠 sleep 跨毫秒判断是否有覆盖。
        db.conn().execute("UPDATE secrets SET last_refreshed_at = 20, last_rotated_at = 10
                           WHERE account_id = ?1 AND kind = 'refresh_token'", [id])?;
        assert!(db.commit_refresh(&a, "test-initial", Some("stale"), endpoint).is_err());
        assert_eq!(db.refresh_history(id)?, (Some(20), Some(10)));
        db.commit_refresh(&a, "test-rotated", None, endpoint)?;
        let (refreshed, rotated) = db.refresh_history(id)?;
        assert!(refreshed.is_some_and(|t| t > 20));
        assert_eq!(rotated, Some(10));
        Ok(())
    }

    #[test]
    fn 刷新记录在编辑非授权字段后保留而更换授权后重置() -> Result<()> {
        let db = memory_store();
        let id = db.insert_account(
            &NewAccount::microsoft("refresh@example.invalid", None),
            &[(SecretKind::RefreshToken, "test-initial")],
        )?;
        let confirm = |token, rotated| db.commit_refresh(&db.get_account(id)?, token, rotated, "https://fixture.invalid/oauth");
        confirm("test-initial", Some("test-rotated"))?;
        let history = db.refresh_history(id)?;
        let edit = AccountUpdate { note: Some("只改备注".into()), ..Default::default() };
        db.update_account_with_secrets(id, &edit, Some("fixture-archive-password"), None, false)?;
        assert_eq!(db.refresh_history(id)?, history);

        db.update_account_with_secrets(id, &edit, None, Some("new-test-grant"), true)?;
        assert_eq!(db.refresh_history(id)?, (None, None));
        confirm("new-test-grant", None)?;
        let changed_client = AccountUpdate { oauth_client_id: Some("other-client".into()), ..edit };
        db.update_account(id, &changed_client)?;
        assert_eq!(db.refresh_history(id)?, (None, None));
        confirm("new-test-grant", None)?;
        db.replace_oauth_credentials(id, Some("other-client"), Some("relogin-grant"))?;
        assert_eq!(db.refresh_history(id)?, (None, None));
        confirm("relogin-grant", None)?;
        db.delete_secret(id, SecretKind::RefreshToken)?;
        assert_eq!(db.refresh_history(id)?, (None, None));
        db.delete_accounts(&[id])?;
        assert!(matches!(db.refresh_history(id), Err(Error::NotFound)));
        Ok(())
    }

    #[test]
    fn 刷新时间清单只带出有记录的刷新令牌且换令牌后消失() -> Result<()> {
        let db = memory_store();
        let ms = |email: &str, token: Option<&str>| {
            let secrets: Vec<_> = token.map(|t| (SecretKind::RefreshToken, t)).into_iter().collect();
            db.insert_account(&NewAccount::microsoft(email, None), &secrets)
        };
        let a = ms("a@example.invalid", Some("test-a"))?;
        let b = ms("b@example.invalid", Some("test-b"))?;
        let c = ms("c@example.invalid", None)?;
        let server = db.save_server(&server_input("示例邮局", "imap.example.invalid", &[]))?;
        let d = db.insert_account(
            &NewAccount::password("d@example.invalid", server.id, AccountState::Ok),
            &[(SecretKind::Password, "fixture-pw")],
        )?;
        assert!(db.refresh_times()?.is_empty());

        db.commit_refresh(&db.get_account(a)?, "test-a", None, "https://fixture.invalid/oauth")?;
        let times = db.refresh_times()?;
        assert_eq!(times.len(), 1);
        assert_eq!(times.get(&a).copied(), db.refresh_history(a)?.0);
        assert!([b, c, d].iter().all(|id| !times.contains_key(id)));

        // 换令牌由 0009 的触发器清空记录，清单跟着变空
        let edit = AccountUpdate::default();
        db.update_account_with_secrets(a, &edit, None, Some("test-a2"), true)?;
        assert!(db.refresh_times()?.is_empty());
        // 新令牌兑换成功后重新出现；账号删了，记录随凭据一起消失
        db.commit_refresh(&db.get_account(a)?, "test-a2", None, "https://fixture.invalid/oauth")?;
        assert_eq!(db.refresh_times()?.keys().copied().collect::<Vec<_>>(), vec![a]);
        db.delete_accounts(&[a])?;
        assert!(db.refresh_times()?.is_empty());
        Ok(())
    }

    #[test]
    fn 刷新及轮换记录随新令牌落盘并在重启后可读() -> Result<()> {
        let path = std::env::temp_dir().join(format!("freemail-refresh-history-{}-{}.db", std::process::id(), now_ms()));
        let key_store = MemoryKeyStore::default();
        let open = || Store::open(&path, Cipher::load_or_create(&key_store)?);
        let (id, history) = {
            let db = open()?;
            let id = db.insert_account(
                &NewAccount::microsoft("refresh@example.invalid", None),
                &[(SecretKind::RefreshToken, "test-initial")],
            )?;
            let a = db.get_account(id)?;
            db.commit_refresh(&a, "test-initial", Some("rotated"), "https://fixture.invalid/oauth")?;
            let history = db.refresh_history(id)?;
            // 模拟最终更新时间失败：即使此前已更新密文，也必须回滚。
            db.conn().execute_batch("CREATE TEMP TRIGGER fail_evidence BEFORE UPDATE OF last_refreshed_at ON secrets
                 WHEN NEW.last_refreshed_at IS NOT NULL BEGIN SELECT RAISE(ABORT, 'fixture'); END")?;
            assert!(db.commit_refresh(&a, "rotated", Some("not-committed"), "https://fixture.invalid/other").is_err());
            (id, history)
        };
        {
            let db = open()?;
            assert!(history.0.is_some() && history.0 == history.1);
            assert_eq!(db.refresh_history(id)?, history);
            assert!(db.get_secret(id, SecretKind::RefreshToken)?.as_deref() == Some("rotated"));
            assert_eq!(db.get_account(id)?.oauth_token_endpoint.as_deref(), Some("https://fixture.invalid/oauth"));
        }
        std::fs::remove_file(path)?;
        Ok(())
    }

    // ---------- 设置与结构升级 ----------

    #[test]
    fn 设置可以写入和覆盖() {
        let store = memory_store();
        assert_eq!(store.get_setting("k").unwrap(), None);
        store.set_setting("k", "1").unwrap();
        store.set_setting("k", "2").unwrap();
        assert_eq!(store.get_setting("k").unwrap().as_deref(), Some("2"));
    }

    #[test]
    fn 加密保存的设置读得回来而库里没有明文() {
        let store = memory_store();
        assert_eq!(store.sealed_setting::<Vec<String>>("secret").unwrap(), None);
        store.save_sealed_setting("secret", &vec!["top-secret-value".to_string()]).unwrap();
        assert_eq!(store.sealed_setting::<Vec<String>>("secret").unwrap().unwrap(), ["top-secret-value"]);
        let raw = store.get_setting("secret").unwrap().unwrap();
        assert!(!raw.contains("top-secret-value"));

        // 密文和设置名绑定：挪到别的名字下、或者被改坏了，都读不出来
        store.set_setting("other", &raw).unwrap();
        assert!(matches!(store.sealed_setting::<Vec<String>>("other"), Err(Error::Crypto)));
        store.set_setting("secret", "not-a-sealed-value").unwrap();
        assert!(matches!(store.sealed_setting::<Vec<String>>("secret"), Err(Error::Crypto)));
    }

    #[test]
    fn 迁移可以重复执行且只补缺的部分() {
        use Migration::Schema;
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn, &[Schema("CREATE TABLE a (x)")]).unwrap();
        // 再次执行同一批脚本不会重复建表
        migrate(&mut conn, &[Schema("CREATE TABLE a (x)")]).unwrap();
        migrate(&mut conn, &[Schema("CREATE TABLE a (x)"), Schema("CREATE TABLE b (y)")]).unwrap();
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(version, 2);
        conn.execute("INSERT INTO b (y) VALUES (1)", []).unwrap();
    }

    #[test]
    fn 拒绝打开更新版本创建的数据库() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "user_version", 99).unwrap();
        let error = migrate(&mut conn, MIGRATIONS).unwrap_err();
        assert!(
            matches!(error, Error::SchemaNewer { found: 99, supported } if supported == MIGRATIONS.len()),
            "{error:?}"
        );
        // 说明文字和以前报 Invalid 时一样
        assert_eq!(
            error.to_string(),
            format!("数据库由更新版本的 FreeMail 创建（结构版本 99），当前程序只认识到版本 {}", MIGRATIONS.len())
        );
    }

    fn test_cipher() -> Cipher {
        Cipher::load_or_create(&MemoryKeyStore::default()).unwrap()
    }

    fn file_version(path: &Path) -> i64 {
        Connection::open(path).unwrap().pragma_query_value(None, "user_version", |r| r.get(0)).unwrap()
    }

    #[test]
    fn 库比程序新时打开报更新版本() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("freemail.db");
        Connection::open(&path).unwrap().pragma_update(None, "user_version", 99).unwrap();
        let error = Store::open(&path, test_cipher()).err().unwrap();
        assert!(matches!(error, Error::SchemaNewer { found: 99, .. }), "{error:?}");
        assert_eq!(error.startup_kind(), "schema_newer");
        assert_eq!(file_version(&path), 99, "库没有被改动");
    }

    #[test]
    fn 打开不是数据库的文件归为损坏() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("freemail.db");
        std::fs::write(&path, b"this is not a sqlite database, just some bytes to fill the header page").unwrap();
        let error = Store::open(&path, test_cipher()).err().unwrap();
        assert_eq!(error.startup_kind(), "db_corrupt", "{error:?}");
    }

    /// 读 accounts 表有哪些列。
    fn account_columns(conn: &Connection) -> Vec<String> {
        conn.prepare("SELECT name FROM pragma_table_info('accounts')")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[test]
    fn 一次启动的脚本任一出错整体撤回() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("freemail.db");
        let mut conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        migrate(&mut conn, &MIGRATIONS[..19]).unwrap();
        let mut broken = MIGRATIONS[..21].to_vec();
        broken.push(Migration::Schema("INSERT INTO no_such_table VALUES (1)"));
        assert!(migrate(&mut conn, &broken).is_err());
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(version, 19, "版本停在原来的第 19 版，不停在中间版本");
        let columns = account_columns(&conn);
        assert!(!columns.iter().any(|c| c == "used_at"), "0021 加的列跟着撤回：{columns:?}");
        assert!(!columns.iter().any(|c| c == "last_receive_at"), "0020 加的列也撤回：{columns:?}");
        drop(conn);
        assert_eq!(file_version(&path), 19);
    }

    /// 两条连接同时打开第 20 版的库：连接 B 先拿到写锁，把库改成 `finish` 写的样子后提交；
    /// 连接 A 在 B 拿着锁时开始升级，第一次读到的是 20，要等 B 提交后才拿到写锁。返回 A 的升级结果和 A 本身。
    fn migrate_while_other_holds_lock(finish: fn(&rusqlite::Transaction<'_>)) -> (Result<()>, Connection, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("freemail.db");
        let mut other = backup::create_db_at(&path, 20).unwrap();
        other.pragma_update(None, "journal_mode", "WAL").unwrap();
        let mut conn = Connection::open(&path).unwrap();
        prepare(&conn).unwrap();
        let (locked, wait) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let tx = other.transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
            locked.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(500));
            finish(&tx);
            tx.commit().unwrap();
        });
        wait.recv().unwrap();
        let result = migrate(&mut conn, MIGRATIONS);
        holder.join().unwrap();
        (result, conn, dir)
    }

    #[test]
    fn 拿到写锁后再读版本且别人先升完时不再执行脚本() {
        let (result, conn, _dir) = migrate_while_other_holds_lock(|tx| {
            let Migration::Schema(sql) = MIGRATIONS[20] else { panic!("第 21 个脚本只改结构") };
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", 21).unwrap();
        });
        result.expect("别人已经升到第 21 版，不再执行第 21 个脚本");
        assert_eq!(account_columns(&conn).iter().filter(|c| *c == "used_at").count(), 1);
        assert_eq!(stored_version(&conn).unwrap(), 21);
    }

    #[test]
    fn 拿到写锁后再读版本且别人先升到更新版本时报库比程序新() {
        let (result, conn, _dir) = migrate_while_other_holds_lock(|tx| tx.pragma_update(None, "user_version", 99).unwrap());
        let error = result.unwrap_err();
        assert!(matches!(error, Error::SchemaNewer { found: 99, .. }), "{error:?}");
        assert_eq!(stored_version(&conn).unwrap(), 99, "没有把版本改回去");
        assert!(!account_columns(&conn).iter().any(|c| c == "used_at"), "没有执行第 21 个脚本");
    }

    #[test]
    fn 脚本出错时整个脚本回滚且版本号不前进() {
        let mut conn = Connection::open_in_memory().unwrap();
        let broken = "CREATE TABLE ok_table (x); CREATE TABLE ok_table (x);";
        assert!(migrate(&mut conn, &[Migration::Schema(broken)]).is_err());
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(version, 0);
        let tables: i64 = conn
            .query_row("SELECT count(*) FROM sqlite_master WHERE name = 'ok_table'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(tables, 0);
    }

    /// 第一版结构的数据库升级到当前结构：原有账号和凭据都要保留，
    /// 内嵌的服务器配置要变成邮局。
    #[test]
    fn 从第一版升级时保留数据并把服务器配置整理成邮局() {
        let key_store = MemoryKeyStore::default();
        let cipher = Cipher::load_or_create(&key_store).unwrap();

        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        migrate(&mut conn, &MIGRATIONS[..1]).unwrap();

        // 第一版的数据：一个微软账号，三个自定义账号（其中两个共用一台服务器）
        conn.execute_batch(
            "INSERT INTO accounts (id, email, provider, channel, auth_kind, oauth_client_id, oauth_token_endpoint, state, created_at, updated_at)
               VALUES (1, 'ms@outlook.com', 'microsoft', 'imap', 'oauth2', 'cid', 'https://example.com/token', 'ok', 10, 10);
             INSERT INTO accounts (id, email, provider, channel, auth_kind, login_name, imap_host, imap_port, imap_security, tls_accept_invalid, state, last_error, created_at, updated_at)
               VALUES (2, 'a@Corp.com', 'imap', 'imap', 'password', 'alice', 'Mail.Corp.com', 993, 'tls', 1, 'ok', NULL, 20, 20),
                      (3, 'b@corp.com', 'imap', 'imap', 'password', NULL, 'mail.corp.com', 993, 'tls', 0, 'error', '连接超时', 30, 30),
                      (4, 'c@other.net', 'imap', 'imap', 'password', NULL, 'imap.other.net', 143, 'starttls', 0, 'ok', NULL, 40, 40);",
        )
        .unwrap();
        for (account_id, kind, plaintext) in [
            (1, SecretKind::RefreshToken, "RT"),
            (1, SecretKind::Password, "ms-pw"),
            (2, SecretKind::Password, "pw-a"),
        ] {
            let sealed = cipher.seal(&secret_context(account_id, kind), plaintext.as_bytes()).unwrap();
            write_secret(&conn, account_id, kind, &sealed, 1).unwrap();
        }

        // 升级
        migrate(&mut conn, MIGRATIONS).unwrap();
        let store = Store {
            conn: Mutex::new(conn),
            cipher: Cipher::load_or_create(&key_store).unwrap(),
        };

        // 账号一个不少，原有字段原样保留
        let accounts = store.list_accounts().unwrap();
        assert_eq!(accounts.len(), 4);
        let ms = &accounts[0];
        assert_eq!((ms.email.as_str(), ms.provider, ms.channel), ("ms@outlook.com", Provider::Microsoft, Some(Channel::Imap)));
        assert_eq!(ms.oauth_client_id.as_deref(), Some("cid"));
        assert_eq!(ms.oauth_token_endpoint.as_deref(), Some("https://example.com/token"));
        assert_eq!((ms.server_id, ms.group_id, ms.created_at), (None, None, 10));
        assert_eq!(accounts[1].login_name.as_deref(), Some("alice"));
        assert_eq!(accounts[2].state, AccountState::Error);
        assert_eq!(accounts[2].last_error.as_deref(), Some("连接超时"));

        // 旧库的创建、探测和凭据写入时间都不能当作刷新成功的证据。
        assert_eq!(store.refresh_history(1).unwrap(), (None, None));

        // 凭据没有因为改表而丢失，仍然能解开
        assert_eq!(store.get_secret(1, SecretKind::RefreshToken).unwrap().as_deref(), Some("RT"));
        assert_eq!(store.get_secret(1, SecretKind::Password).unwrap().as_deref(), Some("ms-pw"));
        assert_eq!(store.get_secret(2, SecretKind::Password).unwrap().as_deref(), Some("pw-a"));

        // 两台服务器整理成两个邮局；共用服务器的两个账号指向同一个
        let servers = store.list_servers().unwrap();
        assert_eq!(servers.len(), default_providers().unwrap().len() + 2);
        let corp = servers.iter().find(|s| s.host == "mail.corp.com").unwrap();
        assert_eq!((corp.name.as_str(), corp.port, corp.security), ("mail.corp.com", 993, ImapSecurity::Tls));
        // 其中一个账号接受自签名证书，合并后保留这个设置，否则它会连不上
        assert!(corp.accept_invalid_certs);
        assert_eq!(corp.domains, vec!["corp.com"]);
        let other = servers.iter().find(|s| s.host == "imap.other.net").unwrap();
        assert_eq!((other.name.as_str(), other.port, other.security), ("imap.other.net:143", 143, ImapSecurity::StartTls));
        assert_eq!(other.domains, vec!["other.net"]);

        assert_eq!(accounts[1].server_id, Some(corp.id));
        assert_eq!(accounts[2].server_id, Some(corp.id));
        assert_eq!(accounts[3].server_id, Some(other.id));

        // 升级后的库可以正常继续使用
        let group = store.create_group("新分组").unwrap();
        store.set_accounts_group(&[1, 2], Some(group.id)).unwrap();
        store.insert_account(&NewAccount::password("d@corp.com", corp.id, AccountState::New), &[]).unwrap();
    }

    #[test]
    fn 从第十九版升级后收取记录列为空且带出上次检测() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        migrate(&mut conn, &MIGRATIONS[..19]).unwrap();
        conn.execute_batch(
            "INSERT INTO accounts (id, email, provider, channel, auth_kind, state, last_error, last_probe_at, created_at, updated_at)
               VALUES (5, 'old@example.com', 'microsoft', 'graph', 'oauth2', 'auth_required', '令牌失效', 1234, 10, 10);",
        )
        .unwrap();
        migrate(&mut conn, MIGRATIONS).unwrap();
        let store = Store { conn: Mutex::new(conn), cipher: Cipher::load_or_create(&MemoryKeyStore::default()).unwrap() };
        let account = store.get_account(5).unwrap();
        assert_eq!(
            (account.state, account.last_error.as_deref(), account.last_probe_at),
            (AccountState::AuthRequired, Some("令牌失效"), Some(1234))
        );
        assert_eq!(receive_columns(&account), (None, None, None));
    }

    #[test]
    fn 已用标记保留第一次的时刻且可以取消() {
        let store = memory_store();
        let (a, _) = password_account(&store, "a@example.com");
        let (b, _) = password_account(&store, "b@example.com");
        let (c, _) = password_account(&store, "c@example.com");
        store.execute_for_test(&format!("UPDATE accounts SET used_at = 123 WHERE id = {a}")).unwrap();
        let used = |id| store.get_account(id).unwrap().used_at;
        // 重复的编号只算一次；已经标过的不覆盖第一次的时刻
        assert_eq!(store.set_accounts_used(&[a, b, a], true).unwrap(), 2);
        assert_eq!(used(a), Some(123));
        let stamped = used(b).expect("新标的要有时刻");
        assert!(stamped > 123);
        assert_eq!(used(c), None, "没选的不动");
        // 再标一次也不改时刻
        assert_eq!(store.set_accounts_used(&[b], true).unwrap(), 1);
        assert_eq!(used(b), Some(stamped));
        // 取消只清所选的
        assert_eq!(store.set_accounts_used(&[a], false).unwrap(), 1);
        assert_eq!((used(a), used(b)), (None, Some(stamped)));
        // 取消没标过的也算处理了
        assert_eq!(store.set_accounts_used(&[c], false).unwrap(), 1);
        assert_eq!(used(c), None);
        // 列表里也读得出来
        let listed: Vec<_> = store.list_accounts().unwrap().iter().map(|x| (x.id, x.used_at)).collect();
        assert_eq!(listed, [(a, None), (b, Some(stamped)), (c, None)]);
    }

    #[test]
    fn 已用标记空列表报错且有不存在的编号整批回滚() {
        let store = memory_store();
        let (a, _) = password_account(&store, "a@example.com");
        assert!(matches!(store.set_accounts_used(&[], true), Err(Error::Invalid(_))));
        let error = store.set_accounts_used(&[a, 999_999], true).unwrap_err();
        let Error::Invalid(message) = error else { panic!("应当是输入错误：{error:?}") };
        // 报错里不带编号
        assert!(!message.contains("999999") && !message.contains(&a.to_string()), "{message}");
        assert_eq!(store.get_account(a).unwrap().used_at, None, "整批回滚");
        // 取消时同样整批回滚
        store.set_accounts_used(&[a], true).unwrap();
        assert!(store.set_accounts_used(&[a, 999_999], false).is_err());
        assert!(store.get_account(a).unwrap().used_at.is_some());
    }

    #[test]
    fn 批量导入更新已有账号不动已用标记() {
        let store = memory_store();
        let (a, _) = password_account(&store, "a@example.com");
        store.execute_for_test(&format!("UPDATE accounts SET used_at = 456 WHERE id = {a}")).unwrap();
        let update = CredentialUpdate {
            id: a,
            email: "a@example.com",
            provider: Provider::Imap,
            password: Some("pw2"),
            refresh_token: None,
            client_id: None,
            reauth: true,
        };
        store.apply_import(&[], &[update]).unwrap();
        let account = store.get_account(a).unwrap();
        assert_eq!(account.state, AccountState::New, "换凭据照常生效");
        assert_eq!(account.used_at, Some(456));
        // 编辑账号也不动
        let server = account.server_id;
        store.update_account(a, &AccountUpdate { server_id: server, note: Some("备注".into()), ..Default::default() }).unwrap();
        assert_eq!(store.get_account(a).unwrap().used_at, Some(456));
    }

    #[test]
    fn 从第二十版升级后已用列为空且只认正的时刻() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        migrate(&mut conn, &MIGRATIONS[..20]).unwrap();
        conn.execute_batch(
            "INSERT INTO accounts (id, email, provider, channel, auth_kind, state, created_at, updated_at)
               VALUES (5, 'old@example.com', 'microsoft', 'graph', 'oauth2', 'ok', 10, 10);",
        )
        .unwrap();
        migrate(&mut conn, MIGRATIONS).unwrap();
        for bad in [0, -1] {
            let result = conn.execute(&format!("UPDATE accounts SET used_at = {bad} WHERE id = 5"), []);
            assert!(result.is_err(), "used_at = {bad} 应当被拒绝");
        }
        let store = Store { conn: Mutex::new(conn), cipher: Cipher::load_or_create(&MemoryKeyStore::default()).unwrap() };
        assert_eq!(store.get_account(5).unwrap().used_at, None);
        store.set_accounts_used(&[5], true).unwrap();
        assert!(store.get_account(5).unwrap().used_at.is_some_and(|t| t > 0));
    }

    #[test]
    fn 默认邮局按所有别名解析且同时具备加密收发配置() {
        let store = memory_store();
        for p in default_providers().unwrap() {
            assert!(!p.domains.is_empty());
            for domain in &p.domains {
                let server = store.find_server_by_domain(domain).unwrap().unwrap();
                assert_eq!(server.name, p.name);
                assert_eq!((server.host.as_str(), server.port, server.security), (p.host.as_str(), p.port, p.security));
                assert_eq!(server.smtp.as_ref(), Some(&p.smtp));
                assert_ne!(server.security, ImapSecurity::None);
                assert_ne!(p.smtp.security, ImapSecurity::None);
                assert!(!server.accept_invalid_certs);
            }
        }
    }

    #[test]
    fn 第二版升级不会占用已有邮局的名称主机或域名() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn, &MIGRATIONS[..2]).unwrap();
        conn.execute_batch(
            "INSERT INTO mail_servers (id, name, imap_host, imap_port, imap_security, tls_accept_invalid, created_at, updated_at)
             VALUES (40, '我的邮局', 'Imap.QQ.com.', 1143, 'starttls', 1, 1, 2),
                    (41, 'GMAIL', 'private.test', 993, 'tls', 0, 1, 2);
             INSERT INTO mail_server_domains VALUES ('163.com', 40), ('corp.test', 41);",
        ).unwrap();
        let store = Store::init(conn, Cipher::load_or_create(&MemoryKeyStore::default()).unwrap()).unwrap();

        // QQ 主机、Gmail 名称、网易域名各有冲突，三份模板均跳过；其他模板正常装入。
        let old = store.find_server_by_domain("163.com").unwrap().unwrap();
        assert_eq!((old.id, &*old.host, old.port, old.security), (40, "Imap.QQ.com.", 1143, ImapSecurity::StartTls));
        assert!(old.accept_invalid_certs);
        assert_eq!(old.smtp, None);
        assert_eq!(store.get_server(41).unwrap().domains, ["corp.test"]);
        assert!(store.find_server_by_domain("qq.com").unwrap().is_none());
        assert!(store.find_server_by_domain("gmail.com").unwrap().is_none());
        assert!(store.find_server_by_domain("icloud.com").unwrap().unwrap().smtp.is_some());
        assert_eq!(store.list_servers().unwrap().len(), default_providers().unwrap().len() - 3 + 2);
    }

    fn store_at_v3() -> Store {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        migrate(&mut conn, &MIGRATIONS[..3]).unwrap();
        Store { conn: Mutex::new(conn), cipher: Cipher::load_or_create(&MemoryKeyStore::default()).unwrap() }
    }

    #[test]
    fn 第四版只补微软预设且不恢复用户删除的邮局() {
        let store = store_at_v3();
        assert_eq!(store.list_servers().unwrap().len(), 7);
        assert!(store.find_server_by_domain("hotmail.com").unwrap().is_none());
        let qq = store.find_server_by_domain("qq.com").unwrap().unwrap();
        store.delete_server(qq.id).unwrap();

        migrate(&mut store.conn(), MIGRATIONS).unwrap();
        assert!(store.find_server_by_domain("qq.com").unwrap().is_none());
        let ms = store.find_server_by_domain("Hotmail.COM").unwrap().unwrap();
        assert_eq!(ms.host, "outlook.office365.com");
        assert_eq!(store.find_server_by_domain("outlook.com").unwrap().unwrap().id, ms.id);
        assert_eq!(store.list_servers().unwrap().len(), 7);

        store.delete_server(ms.id).unwrap();
        migrate(&mut store.conn(), MIGRATIONS).unwrap();
        assert!(store.find_server_by_domain("hotmail.com").unwrap().is_none());
    }

    #[test]
    fn 第四版保留已绑定微软域名的自定义邮局及其账号() {
        let store = store_at_v3();
        let custom = store.save_server(&server_input("自定义路由", "mail.example.test", &["hotmail.com"])).unwrap();
        let account = store.insert_account(
            &NewAccount::password("a@example.test", custom.id, AccountState::Ok),
            &[(SecretKind::Password, "test-only")],
        ).unwrap();

        migrate(&mut store.conn(), MIGRATIONS).unwrap();
        assert_eq!(store.find_server_by_domain("hotmail.com").unwrap(), Some(custom.clone()));
        assert!(store.find_server_by_domain("outlook.com").unwrap().is_none());
        assert_eq!(store.get_account(account).unwrap().server_id, Some(custom.id));
        assert_eq!(store.get_secret(account, SecretKind::Password).unwrap().as_deref(), Some("test-only"));
    }

    #[test]
    fn 邮局发信配置和手动删除的预设在磁盘上保留() {
        let dir = std::env::temp_dir().join(format!("freemail-smtp-{:016x}", getrandom::u64().unwrap()));
        let keys = MemoryKeyStore::default();
        let open = || Store::open(&dir.join("freemail.db"), Cipher::load_or_create(&keys).unwrap()).unwrap();
        let mut input = server_input("自建", "imap.example.test", &["example.test"]);
        input.smtp = Some(SmtpEndpoint {
            host: " SMTP.Example.Test ".into(), port: 587, security: ImapSecurity::StartTls,
        });
        let saved = {
            let store = open();
            store.delete_server(store.find_server_by_domain("icloud.com").unwrap().unwrap().id).unwrap();
            store.save_server(&input).unwrap()
        };
        {
            let store = open();
            assert!(store.find_server_by_domain("icloud.com").unwrap().is_none());
            let actual = store.find_server_by_domain("example.test").unwrap().unwrap();
            assert_eq!(actual, saved);
            assert_eq!(actual.smtp.unwrap(), SmtpEndpoint {
                host: "smtp.example.test".into(), port: 587, security: ImapSecurity::StartTls,
            });
            input.id = Some(actual.id);
            input.smtp = None;
            store.save_server(&input).unwrap();
        }
        assert_eq!(open().get_server(saved.id).unwrap().smtp, None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn 发信配置不完整或含网址时拒绝且不会留下半条记录() {
        let store = memory_store();
        let mut input = server_input("自建", "localhost", &["example.test"]);
        for (host, port) in [("", 465), ("smtp.example.test", 0), ("smtp://host", 587),
            ("host:465", 465), ("smtp.example.test/path", 465), ("bad\r\nhost", 465)] {
            input.smtp = Some(SmtpEndpoint { host: host.into(), port, security: ImapSecurity::Tls });
            assert!(matches!(store.save_server(&input), Err(Error::Invalid(_))), "{host}:{port}");
            assert!(store.find_server_by_domain("example.test").unwrap().is_none());
        }
        let row = store.find_server_by_domain("gmail.com").unwrap().unwrap();
        assert!(store.conn().execute("UPDATE mail_servers SET smtp_port = NULL WHERE id = ?1", [row.id]).is_err());
        assert!(row.smtp.is_some());
    }

    #[test]
    fn 数据库文件可以关闭后重新打开() {
        let dir = std::env::temp_dir().join(format!("freemail-db-test-{}", std::process::id()));
        let path = dir.join("freemail.db");
        let key_store = MemoryKeyStore::default();

        let id = {
            let store = Store::open(&path, Cipher::load_or_create(&key_store).unwrap()).unwrap();
            password_account(&store, "a@example.com").0
        };
        let store = Store::open(&path, Cipher::load_or_create(&key_store).unwrap()).unwrap();
        assert_eq!(store.get_secret(id, SecretKind::Password).unwrap().as_deref(), Some("pw"));
        assert_eq!(store.list_servers().unwrap().len(), default_providers().unwrap().len() + 1);
        drop(store);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
