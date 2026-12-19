//! 整库备份在数据库这一侧的几件事：用另一条只读连接拍一致的快照、清掉快照里的邮件缓存、
//! 把加密内容整体换成另一把密钥、核对恢复来的库的结构，以及拿住唯一的连接整库替换。
//!
//! 备份时把快照里的加密列从本机主密钥换成列密钥（由备份密码派生），恢复时再换成恢复那台机器的
//! 本机主密钥。本机主密钥从不进备份，恢复也不写钥匙串。

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use rusqlite::backup::{Backup, StepResult};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, params};
use zeroize::Zeroizing;

use super::forward::TARGET_CONTEXT;
use super::attachment::attachments_context;
use super::key_check::write_key_check;
use super::mail::{SETTINGS_CONTEXT, body_context, content_context, verification_context};
use super::proxy::PROXY_CONTEXT;
use super::{MIGRATIONS, Store, migrate, sealed_setting_context, secret_context};
use crate::backup::{BackupControl, BackupEstimate, BackupPhase};
use crate::model::SecretKind;
use crate::receive::{FolderKind, MailRow};
use crate::secrets::{Cipher, Sealed};
use crate::verification::Verification;
use crate::{Error, Result};

/// 邮件缓存相关的表。估算邮件占多大、"不含邮件"时清空，共用这份清单。
pub(crate) const MAIL_CACHE_TABLES: [&str; 5] =
    ["received_mail", "mail_recipients", "mail_pending_ops", "mail_folder_state", "forward_deliveries"];

/// 换钥清单最后一次复核时的数据库版本。以后加了升级脚本，测试会失败，提醒先复核
/// `REKEYED_COLUMNS` 和 `rekey`（新表里有没有新的密文列、摘要列），再改这个数。
#[cfg(test)]
const REKEY_REVIEWED_AT: usize = 21;

/// `rekey` 会重新加密或重新计算的列（表, 列）。`settings.value` 里"随机数.密文"写法的那些行另算。
/// 测试拿它和数据库结构核对，改了 `rekey` 要同步改这里。
#[cfg(test)]
const REKEYED_COLUMNS: [(&str, &str); 13] = [
    ("secrets", "nonce"),
    ("secrets", "ciphertext"),
    ("receive_settings", "nonce"),
    ("receive_settings", "ciphertext"),
    ("received_mail", "body_nonce"),
    ("received_mail", "body_ciphertext"),
    ("received_mail", "verification"),
    ("received_mail", "attachments"),
    ("proxies", "nonce"),
    ("proxies", "ciphertext"),
    ("forward_rules", "target_nonce"),
    ("forward_rules", "target_ciphertext"),
    ("forward_deliveries", "fingerprint"),
];

/// 记"上次备份"时间（Unix 毫秒）的明文设置项。
pub(crate) const LAST_BACKUP_SETTING: &str = "backup.last-created-at";

/// 快照里空闲页超过这个比例（多半是清掉了邮件）时再压实一次。
const COMPACT_FREE_RATIO: f64 = 0.25;
/// 换钥时一批处理多少封邮件，批与批之间看一次取消。
const MAIL_BATCH: i64 = 256;
const READER_TIMEOUT: Duration = Duration::from_secs(5);
/// 拍快照时多久看一次进度和取消。
const WATCH_EVERY: Duration = Duration::from_millis(100);

/// 换钥时对加密设置明文的额外处理：恢复时用它把本地 API 关掉，备份时原样返回。
pub(crate) type AdjustSetting<'a> = dyn Fn(&str, Vec<u8>) -> Result<Vec<u8>> + 'a;

/// 快照里各类数据的条数，写进备份的概要。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub accounts: u64,
    pub groups: u64,
    pub servers: u64,
    pub proxies: u64,
    pub aliases: u64,
    pub forward_rules: u64,
    pub mails: u64,
}

/// 拍好、换过钥的快照。`unreadable` 是本机已经解不开、原样搬过去的值的个数。
pub(crate) struct Snapshot {
    pub path: PathBuf,
    pub len: u64,
    pub counts: Counts,
    pub unreadable: u64,
}

/// 准备好的暂存库。`unreadable` 是备份里就已经解不开的值的个数。
pub(crate) struct Prepared {
    pub unreadable: u64,
}

pub(super) fn path_text(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(|| Error::Invalid("数据目录的路径里有无法识别的字符".into()))
}

fn used_bytes(conn: &Connection) -> Result<u64> {
    let page: i64 = conn.pragma_query_value(None, "page_size", |r| r.get(0))?;
    let pages: i64 = conn.pragma_query_value(None, "page_count", |r| r.get(0))?;
    let free: i64 = conn.pragma_query_value(None, "freelist_count", |r| r.get(0))?;
    Ok(u64::try_from((pages - free).max(0) * page).unwrap_or(0))
}

/// 打开工作目录里的库（快照、暂存库）：不信任结构里的函数调用，用回滚日志，删除的内容清零。
fn open_work_db(path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    conn.pragma_update(None, "trusted_schema", false)?;
    conn.pragma_update(None, "journal_mode", "DELETE")?;
    conn.pragma_update(None, "secure_delete", true)?;
    conn.busy_timeout(READER_TIMEOUT)?;
    Ok(conn)
}

/// 在另一个线程里对 `conn` 执行 `VACUUM INTO target`，调用线程报进度、看取消。
/// 连接不能跨线程共享，所以按值交出去、做完再按值拿回来。路径作参数传，不拼进 SQL。
fn vacuum_into_watched(
    conn: Connection,
    target: &Path,
    expected: u64,
    phase: BackupPhase,
    ctl: &mut BackupControl,
) -> Result<Connection> {
    let target_text = path_text(target)?.to_owned();
    let interrupt = conn.get_interrupt_handle();
    std::thread::scope(|scope| {
        let (done_tx, done_rx) = mpsc::channel();
        let worker = scope.spawn(move || {
            let result = conn.execute("VACUUM INTO ?1", [&target_text]).map(|_| ());
            let _ = done_tx.send(());
            (conn, result)
        });
        let mut cancelled = false;
        loop {
            let written = std::fs::metadata(target).map(|m| m.len()).unwrap_or(0);
            ctl.report(phase, written.min(expected), expected);
            if !cancelled && ctl.check().is_err() {
                interrupt.interrupt();
                cancelled = true;
            }
            match done_rx.recv_timeout(WATCH_EVERY) {
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                _ => break,
            }
        }
        let (conn, result) = worker.join().map_err(|_| Error::Invalid("拍数据库快照的线程意外退出".into()))?;
        match result {
            Err(_) if cancelled => Err(Error::Cancelled),
            Err(error) => Err(error.into()),
            Ok(()) => {
                ctl.report(phase, expected, expected);
                ctl.check()?;
                Ok(conn)
            }
        }
    })
}

/// 清掉快照里的邮件缓存（只在快照上执行）。邮箱都标成没收过：恢复后第一次收取算作积压，
/// 不算新邮件、不转发、不弹通知；文件夹状态一并清掉，否则会以为文件夹没变而不下载。
/// "本机删过的邮件"是用户的决定，和忽略的别名一起保留；`sqlite_sequence` 也保留，行号继续不复用。
fn clear_mail_cache(conn: &Connection) -> Result<()> {
    let mut sql = String::from("BEGIN;");
    for table in MAIL_CACHE_TABLES {
        sql.push_str(&format!("DELETE FROM {table};"));
    }
    sql.push_str("UPDATE accounts SET viewed_mail_id = NULL, viewed_at = NULL, forward_mark = NULL; COMMIT;");
    conn.execute_batch(&sql)?;
    Ok(())
}

/// 恢复时作废暂存库里进行到一半的转发（只在暂存库上执行），含不含邮件都做。
///
/// 快照在备份一开始就拍好了，之后旧机照常收取、转发，换电脑时多半还开着一阵：快照里等着发的投递、
/// 收取起点、新邮件的起点到了这边都已经过时，照着做就是两台机器各发一遍。所以：
/// 等着发的和正在发的记为不再发送（行留着，换钥时照样重算指纹，同一封邮件同一条规则仍然只发一次）；
/// 邮箱都标成没收过，恢复后第一次收取收下来的算作积压，只记指纹不转发，从那以后才照常转发和计数。
/// 宁可少发，不重发。代价是恢复前算作新邮件的那些不再显示成新的。
fn settle_outbound(conn: &Connection, now: i64) -> Result<()> {
    conn.execute("UPDATE accounts SET viewed_mail_id = NULL, viewed_at = NULL, forward_mark = NULL", [])?;
    conn.execute(
        "UPDATE forward_deliveries SET state = 'dropped', finished_at = ?1 WHERE state IN ('pending', 'sending')",
        [now],
    )?;
    Ok(())
}

fn count(conn: &Connection) -> Result<Counts> {
    let mut counts = Counts::default();
    let targets: [(&mut u64, &str); 7] = [
        (&mut counts.accounts, "accounts"),
        (&mut counts.groups, "groups"),
        (&mut counts.servers, "mail_servers"),
        (&mut counts.proxies, "proxies"),
        (&mut counts.aliases, "mail_aliases"),
        (&mut counts.forward_rules, "forward_rules"),
        (&mut counts.mails, "received_mail"),
    ];
    for (slot, table) in targets {
        let n: i64 = conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?;
        *slot = u64::try_from(n).unwrap_or(0);
    }
    Ok(counts)
}

/// 换钥的进行中状态：规则是"能用旧密钥解开就用新密钥重新加密，同一个上下文；解不开就原样留着并计数"。
struct Rekeyer<'a> {
    from: &'a Cipher,
    to: &'a Cipher,
    rows: u64,
    unreadable: u64,
    total: u64,
}

impl Rekeyer<'_> {
    fn reseal(&mut self, context: &[u8], sealed: &Sealed) -> Result<Option<Sealed>> {
        match self.from.open(context, sealed) {
            Ok(plain) => Ok(Some(self.to.seal(context, &Zeroizing::new(plain))?)),
            Err(_) => {
                self.unreadable += 1;
                Ok(None)
            }
        }
    }

    fn advance(&mut self, rows: u64, ctl: &mut BackupControl) {
        self.rows += rows;
        ctl.report(BackupPhase::Prepare, self.rows.min(self.total), self.total);
    }

    fn secrets(&mut self, tx: &Transaction, ctl: &mut BackupControl) -> Result<()> {
        type Row = (i64, String, Vec<u8>, Vec<u8>, Option<i64>, Option<i64>);
        let rows: Vec<Row> = tx
            .prepare("SELECT account_id, kind, nonce, ciphertext, last_refreshed_at, last_rotated_at FROM secrets")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (account, kind, nonce, ciphertext, refreshed, rotated) in rows {
            let resealed = match SecretKind::parse(&kind) {
                Ok(parsed) => self.reseal(&secret_context(account, parsed), &Sealed { nonce, ciphertext })?,
                Err(_) => {
                    self.unreadable += 1;
                    None
                }
            };
            if let Some(sealed) = resealed {
                tx.execute(
                    "UPDATE secrets SET nonce = ?3, ciphertext = ?4 WHERE account_id = ?1 AND kind = ?2",
                    params![account, kind, sealed.nonce, sealed.ciphertext],
                )?;
                // 0009 的触发器在密文变了时清掉刷新记录。换钥不是换令牌，写回去
                tx.execute(
                    "UPDATE secrets SET last_refreshed_at = ?3, last_rotated_at = ?4 WHERE account_id = ?1 AND kind = ?2",
                    params![account, kind, refreshed, rotated],
                )?;
            }
            self.advance(1, ctl);
        }
        Ok(())
    }

    /// `settings` 表里"随机数.密文"写法、随机数 24 字节的那些行是加密设置；其余是明文，原样保留。
    fn settings(&mut self, tx: &Transaction, adjust: &AdjustSetting, ctl: &mut BackupControl) -> Result<()> {
        let rows: Vec<(String, String)> = tx
            .prepare("SELECT key, value FROM settings")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (key, value) in rows {
            self.advance(1, ctl);
            let Some(sealed) = Sealed::from_text(&value).filter(|s| s.nonce.len() == 24) else { continue };
            let context = sealed_setting_context(&key);
            let Ok(plain) = self.from.open(&context, &sealed) else {
                self.unreadable += 1;
                continue;
            };
            let plain = Zeroizing::new(adjust(&key, plain)?);
            let resealed = self.to.seal(&context, &plain)?;
            tx.execute("UPDATE settings SET value = ?2 WHERE key = ?1", params![key, resealed.to_text()])?;
        }
        Ok(())
    }

    /// 整行一个密文、上下文固定的表：收发设置、代理、转发规则的目标地址。
    fn plain_table(
        &mut self,
        tx: &Transaction,
        table: &str,
        columns: (&str, &str),
        context: &[u8],
        ctl: &mut BackupControl,
    ) -> Result<()> {
        let (nonce_col, cipher_col) = columns;
        let rows: Vec<(i64, Vec<u8>, Vec<u8>)> = tx
            .prepare(&format!("SELECT id, {nonce_col}, {cipher_col} FROM {table}"))?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (id, nonce, ciphertext) in rows {
            if let Some(sealed) = self.reseal(context, &Sealed { nonce, ciphertext })? {
                tx.execute(
                    &format!("UPDATE {table} SET {nonce_col} = ?2, {cipher_col} = ?3 WHERE id = ?1"),
                    params![id, sealed.nonce, sealed.ciphertext],
                )?;
            }
            self.advance(1, ctl);
        }
        Ok(())
    }

    /// 邮件正文、识别结果和附件清单，按行号分批。识别结果是从正文算出来的：解不开就置空，恢复后由后台补识别重算；
    /// 附件清单解不开时连同个数一起置空，下次打开这封邮件时联网补。
    fn mails(&mut self, tx: &Transaction, ctl: &mut BackupControl) -> Result<()> {
        struct Mail {
            id: i64,
            account: i64,
            folder: String,
            remote: String,
            source: Option<String>,
            body: Sealed,
            verification: Option<String>,
            attachments: Option<String>,
        }
        let mut after = i64::MIN;
        loop {
            ctl.check()?;
            let batch: Vec<Mail> = tx
                .prepare_cached(
                    "SELECT id, account_id, folder, remote_id, source_key, body_nonce, body_ciphertext, verification, attachments
                     FROM received_mail WHERE id > ?1 ORDER BY id LIMIT ?2",
                )?
                .query_map(params![after, MAIL_BATCH], |r| {
                    Ok(Mail {
                        id: r.get(0)?,
                        account: r.get(1)?,
                        folder: r.get(2)?,
                        remote: r.get(3)?,
                        source: r.get(4)?,
                        body: Sealed { nonce: r.get(5)?, ciphertext: r.get(6)? },
                        verification: r.get(7)?,
                        attachments: r.get(8)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            let Some(last) = batch.last() else { break };
            after = last.id;
            let mut update = tx.prepare_cached(
                "UPDATE received_mail SET body_nonce = ?2, body_ciphertext = ?3, verification = ?4,
                   verification_kind = CASE WHEN ?5 THEN NULL ELSE verification_kind END,
                   attachments = ?6, attachment_count = CASE WHEN ?7 THEN NULL ELSE attachment_count END WHERE id = ?1",
            )?;
            for mail in &batch {
                let body_ctx = match &mail.source {
                    Some(source) => content_context(mail.account, &mail.folder, &mail.remote, source),
                    None => body_context(mail.account, &mail.folder, &mail.remote),
                };
                let body = self.reseal(&body_ctx, &mail.body)?.unwrap_or_else(|| mail.body.clone());
                let (verification, clear) = match mail.verification.as_deref() {
                    None => (None, false),
                    Some(text) => {
                        let context = verification_context(mail.account, &mail.folder, &mail.remote);
                        match Sealed::from_text(text).and_then(|sealed| self.from.open(&context, &sealed).ok()) {
                            Some(plain) => (Some(self.to.seal(&context, &Zeroizing::new(plain))?.to_text()), false),
                            None => (None, true),
                        }
                    }
                };
                let (attachments, forget) = match mail.attachments.as_deref() {
                    None => (None, false),
                    Some(text) => {
                        let context = attachments_context(mail.account, &mail.folder, &mail.remote);
                        match Sealed::from_text(text).and_then(|sealed| self.from.open(&context, &sealed).ok()) {
                            Some(plain) => (Some(self.to.seal(&context, &Zeroizing::new(plain))?.to_text()), false),
                            None => (None, true),
                        }
                    }
                };
                update.execute(params![mail.id, body.nonce, body.ciphertext, verification, clear, attachments, forget])?;
            }
            self.advance(batch.len() as u64, ctl);
        }
        Ok(())
    }

    /// 投递记录的指纹是用主密钥派生的子密钥算的摘要，只能按新密钥重算。邮件已经删掉的记录无从重算，删掉。
    /// 这一步在邮件换钥之后，识别结果用新密钥解。
    fn deliveries(&mut self, tx: &Transaction, ctl: &mut BackupControl) -> Result<()> {
        let orphans = tx.execute("DELETE FROM forward_deliveries WHERE mail_id IS NULL", [])?;
        self.advance(orphans as u64, ctl);
        type Row = (i64, String, MailRow, String, Option<String>);
        let rows: Vec<Row> = tx
            .prepare(
                "SELECT d.rule_id, d.fingerprint, m.id, m.account_id, m.folder, m.remote_id, m.received_at,
                        m.sender, m.subject, m.verification
                 FROM forward_deliveries d JOIN received_mail m ON m.id = d.mail_id",
            )?
            .query_map([], |r| {
                let row = MailRow {
                    id: r.get(2)?,
                    account_id: r.get(3)?,
                    email: String::new(),
                    folder: r.get(4)?,
                    kind: FolderKind::Inbox,
                    subject: r.get(8)?,
                    sender: r.get(7)?,
                    recipients: None,
                    received_at: r.get(6)?,
                    seen: false,
                    code: None,
                    link: None,
                    attachment_count: None,
                };
                Ok((r.get(0)?, r.get(1)?, row, r.get(5)?, r.get(9)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        for (rule, old, mut row, remote, verification) in rows {
            let context = verification_context(row.account_id, &row.folder, &remote);
            let found = verification
                .as_deref()
                .and_then(Sealed::from_text)
                .and_then(|sealed| self.to.open(&context, &sealed).ok())
                .and_then(|plain| serde_json::from_slice::<Verification>(&Zeroizing::new(plain)).ok())
                .unwrap_or_default();
            row.code = found.code;
            row.link = found.link;
            let new = crate::forward::fingerprint(self.to, &row);
            if new != old {
                // 同一规则下新指纹已有一行（以前换过主密钥留下的重复记录）时，删掉这一行
                let moved = tx.execute(
                    "UPDATE OR IGNORE forward_deliveries SET fingerprint = ?3 WHERE rule_id = ?1 AND fingerprint = ?2",
                    params![rule, old, new],
                )?;
                if moved == 0 {
                    tx.execute("DELETE FROM forward_deliveries WHERE rule_id = ?1 AND fingerprint = ?2", params![rule, old])?;
                }
            }
            self.advance(1, ctl);
        }
        Ok(())
    }
}

/// 把库里所有加密内容从 `from` 换成 `to`，在一个事务里完成，出错或取消时整个回滚。
/// 返回解不开、原样留着的值的个数。换钥清单见 `REKEYED_COLUMNS`。
fn rekey(conn: &mut Connection, from: &Cipher, to: &Cipher, adjust: &AdjustSetting, ctl: &mut BackupControl) -> Result<u64> {
    let tx = conn.transaction()?;
    let total: i64 = tx.query_row(
        "SELECT (SELECT count(*) FROM secrets) + (SELECT count(*) FROM settings) + (SELECT count(*) FROM receive_settings)
              + (SELECT count(*) FROM proxies) + (SELECT count(*) FROM forward_rules) + (SELECT count(*) FROM received_mail)
              + (SELECT count(*) FROM forward_deliveries)",
        [],
        |r| r.get(0),
    )?;
    let mut work = Rekeyer { from, to, rows: 0, unreadable: 0, total: u64::try_from(total).unwrap_or(0) };
    ctl.report(BackupPhase::Prepare, 0, work.total);
    work.secrets(&tx, ctl)?;
    work.settings(&tx, adjust, ctl)?;
    work.plain_table(&tx, "receive_settings", ("nonce", "ciphertext"), SETTINGS_CONTEXT, ctl)?;
    work.plain_table(&tx, "proxies", ("nonce", "ciphertext"), PROXY_CONTEXT, ctl)?;
    work.plain_table(&tx, "forward_rules", ("target_nonce", "target_ciphertext"), TARGET_CONTEXT, ctl)?;
    ctl.check()?;
    work.mails(&tx, ctl)?;
    work.deliveries(&tx, ctl)?;
    ctl.check()?;
    tx.commit()?;
    Ok(work.unreadable)
}

/// 结构的样子：`sqlite_schema` 里每一项的（类型, 名字, 所属表, 建立语句），建立语句里连续的空白压成一个空格。
/// 列和它的类型、缺省值、生成列，UNIQUE、CHECK、外键和它的动作，排序规则，索引的列，触发器和视图的内容，
/// 都只能从建立语句里看全（`pragma_table_info` 不列生成列，也不报 CHECK）。
///
/// 备份可能是别的版本的 FreeMail 做的，语句文本出自那个版本自带的 SQLite 执行同样的升级脚本。
/// 文本只受升级脚本里两种改写影响：ADD COLUMN 把新列的原文接在最后一列后面，DROP COLUMN 截掉那一列的原文，
/// 这两种做法在 SQLite 里多年没变；升级脚本里没有 RENAME。测试 `各版本建出来的结构文本固定不变` 盯着这一点，
/// 换了 SQLite 版本以后文本变了会失败。
fn schema_shape(conn: &Connection) -> Result<Vec<String>> {
    let mut shape: Vec<String> = conn
        .prepare("SELECT type, name, tbl_name, sql FROM sqlite_schema")?
        .query_map([], |r| {
            let sql = r.get::<_, Option<String>>(3)?.unwrap_or_default();
            Ok(format!(
                "{}|{}|{}|{}",
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                sql.split_whitespace().collect::<Vec<_>>().join(" ")
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    shape.sort();
    Ok(shape)
}

/// 核对暂存库的结构和按同样的升级脚本建出来的完全一致。挡住别人做的备份里夹带的
/// 额外触发器、视图，以及改过缺省值、约束、索引的表：这些改动用户在界面上看不出来，恢复后却会一直起作用。
fn check_schema(conn: &Connection, version: usize) -> Result<()> {
    let mut reference = Connection::open_in_memory()?;
    migrate(&mut reference, &MIGRATIONS[..version])?;
    if schema_shape(conn).map_err(|_| Error::BackupCorrupt)? != schema_shape(&reference)? {
        return Err(Error::BackupCorrupt);
    }
    Ok(())
}

pub(super) fn quick_check_ok(conn: &Connection) -> bool {
    conn.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)).is_ok_and(|text| text == "ok")
}

impl Store {
    fn db_path(&self) -> Result<PathBuf> {
        match self.conn().path() {
            Some(path) if !path.is_empty() => Ok(PathBuf::from(path)),
            _ => Err(Error::Invalid("内存数据库不能备份".into())),
        }
    }

    /// 数据库文件所在的目录。
    pub(crate) fn data_dir(&self) -> Result<PathBuf> {
        let path = self.db_path()?;
        path.parent().map(Path::to_path_buf).ok_or_else(|| Error::Invalid("找不到数据目录".into()))
    }

    /// 另开一条只读连接，不占主连接：WAL 模式下读和写互不阻塞，后台收取照常进行。
    fn open_reader(&self) -> Result<Connection> {
        let conn = Connection::open_with_flags(
            self.db_path()?,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(READER_TIMEOUT)?;
        Ok(conn)
    }

    /// 估算备份的大小。总量是实际占用的页（不算空闲页）；邮件部分是邮件缓存各表及其索引占的页。
    pub(crate) fn backup_estimate(&self) -> Result<BackupEstimate> {
        let conn = self.open_reader()?;
        let tx = conn.unchecked_transaction()?;
        let total_bytes = used_bytes(&tx)?;
        let names: Vec<String> = tx
            .prepare("SELECT name FROM sqlite_schema WHERE tbl_name IN (SELECT value FROM json_each(?1)) AND rootpage > 0")?
            .query_map([serde_json::json!(MAIL_CACHE_TABLES).to_string()], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut mail_bytes = 0u64;
        let mut size = tx.prepare("SELECT coalesce(sum(pgsize), 0) FROM dbstat WHERE name = ?1 AND aggregate = TRUE")?;
        for name in &names {
            let bytes: i64 = size.query_row([name], |r| r.get(0))?;
            mail_bytes += u64::try_from(bytes).unwrap_or(0);
        }
        drop(size);
        let accounts: i64 = tx.query_row("SELECT count(*) FROM accounts", [], |r| r.get(0))?;
        let mails: i64 = tx.query_row("SELECT count(*) FROM received_mail", [], |r| r.get(0))?;
        let last: Option<String> = tx
            .query_row("SELECT value FROM settings WHERE key = ?1", [LAST_BACKUP_SETTING], |r| r.get(0))
            .optional()?;
        Ok(BackupEstimate {
            accounts: u32::try_from(accounts).unwrap_or(u32::MAX),
            mails: u64::try_from(mails).unwrap_or(0),
            total_bytes,
            mail_bytes: mail_bytes.min(total_bytes),
            last_backup_at: last.and_then(|text| text.parse().ok()),
        })
    }

    /// 拍一份换好钥的快照，放在 `work` 目录里：
    /// 只读连接 `VACUUM INTO` 得到一致快照；不含邮件时清掉邮件缓存；写入这份备份自己的创建时间
    /// （恢复后显示的"上次备份"就是恢复自哪份备份）；把加密内容从本机主密钥换成列密钥；
    /// 空闲页太多时再压实一次，免得清掉的内容留在空闲页里。
    pub(crate) fn backup_snapshot(
        &self,
        work: &Path,
        include_mail: bool,
        columns: &Cipher,
        created_at: i64,
        ctl: &mut BackupControl,
    ) -> Result<Snapshot> {
        let reader = self.open_reader()?;
        let expected = used_bytes(&reader)?;
        let snapshot = work.join("snapshot.db");
        drop(vacuum_into_watched(reader, &snapshot, expected, BackupPhase::Snapshot, ctl)?);

        let mut conn = open_work_db(&snapshot)?;
        conn.pragma_update(None, "foreign_keys", true)?;
        if !include_mail {
            clear_mail_cache(&conn)?;
        }
        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![LAST_BACKUP_SETTING, created_at.to_string()],
        )?;
        let unreadable = rekey(&mut conn, &self.cipher, columns, &|_, plain| Ok(plain), ctl)?;
        let counts = count(&conn)?;
        let pages: i64 = conn.pragma_query_value(None, "page_count", |r| r.get(0))?;
        let free: i64 = conn.pragma_query_value(None, "freelist_count", |r| r.get(0))?;
        let path = if pages > 0 && free as f64 / pages as f64 > COMPACT_FREE_RATIO {
            let compact = work.join("payload.db");
            let used = used_bytes(&conn)?;
            drop(vacuum_into_watched(conn, &compact, used, BackupPhase::Compact, ctl)?);
            std::fs::remove_file(&snapshot)?;
            compact
        } else {
            drop(conn);
            snapshot
        };
        let len = std::fs::metadata(&path)?.len();
        Ok(Snapshot { path, len, counts, unreadable })
    }

    /// 恢复前在暂存库上做完一切准备：完整性检查、核对版本和结构、升级旧版本、作废进行到一半的转发
    /// （见 `settle_outbound`）、把加密内容从列密钥换成本机主密钥、外键和快速检查，
    /// 最后让页大小和当前库一致（在线备份往 WAL 库里拷要求页大小相同）。
    /// 先升级再换钥：升级脚本只动 SQL，不碰密文，换钥只需要认识最新的结构。
    pub(crate) fn prepare_staged(
        &self,
        staged: &Path,
        expect_version: usize,
        from: &Cipher,
        adjust: &AdjustSetting,
        ctl: &mut BackupControl,
    ) -> Result<Prepared> {
        let mut conn = open_work_db(staged).map_err(|_| Error::BackupCorrupt)?;
        ctl.report(BackupPhase::Check, 0, 1);
        let integrity: String =
            conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).map_err(|_| Error::BackupCorrupt)?;
        if integrity != "ok" {
            return Err(Error::BackupCorrupt);
        }
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let version = usize::try_from(version).map_err(|_| Error::BackupCorrupt)?;
        let supported = MIGRATIONS.len();
        if version > supported {
            return Err(Error::Invalid(format!(
                "这份备份来自更新版本的 FreeMail（数据库第 {version} 版），当前程序只支持到第 {supported} 版，请先升级程序再恢复"
            )));
        }
        if version == 0 || version != expect_version {
            return Err(Error::BackupCorrupt);
        }
        check_schema(&conn, version)?;
        ctl.check()?;

        conn.pragma_update(None, "foreign_keys", true)?;
        // 和当前程序同版本时没有要升级的，不报这个阶段，免得界面上闪一下"正在升级"
        let steps = (supported - version) as u64;
        if steps > 0 {
            ctl.report(BackupPhase::Upgrade, 0, steps);
            migrate(&mut conn, MIGRATIONS)?;
            ctl.report(BackupPhase::Upgrade, steps, steps);
        }
        settle_outbound(&conn, crate::model::now_ms())?;

        let unreadable = rekey(&mut conn, from, &self.cipher, adjust, ctl)?;
        // 密钥校验行上面已经随加密设置换过钥，这里再用本机主密钥覆盖写一次：恢复后的库从此属于这台电脑的主密钥。
        // 备份来自还没有校验行的旧版本，或者备份里的值本来就全解不开时，下次启动也不会被抽查拦下
        write_key_check(&conn, &self.cipher)?;

        ctl.report(BackupPhase::Check, 0, 1);
        if conn.prepare("PRAGMA foreign_key_check")?.exists([])? || !quick_check_ok(&conn) {
            return Err(Error::BackupCorrupt);
        }
        let page: i64 = conn.pragma_query_value(None, "page_size", |r| r.get(0))?;
        let current: i64 = self.conn().pragma_query_value(None, "page_size", |r| r.get(0))?;
        if page != current {
            conn.pragma_update(None, "page_size", current)?;
            conn.execute_batch("VACUUM")?;
        }
        ctl.report(BackupPhase::Check, 1, 1);
        Ok(Prepared { unreadable })
    }

    /// 拿住唯一的那条连接，用暂存库整库替换当前库：
    /// 先把当前库另存到 `keep`（核对过能用才继续），再用 SQLite 在线备份一步拷完，要么全换、要么不换；
    /// 随后这条连接改成只读，直到重启：残留的后台写入一律失败，不会把旧数据写进恢复后的库。
    /// 整个过程不改名、不删数据库文件，Windows 上也不会碰到文件被占用。
    pub(crate) fn replace_with(&self, staged: &Path, keep: &Path) -> Result<()> {
        let source =
            Connection::open_with_flags(staged, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        let keep_text = path_text(keep)?;
        // 从这里起，进程里其他的读写都在等这把锁
        let mut conn = self.conn();
        // 当前库的一致副本，WAL 里已提交的内容也在里面
        conn.execute("VACUUM INTO ?1", [keep_text])?;
        let copy = Connection::open_with_flags(keep, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        if !quick_check_ok(&copy) {
            return Err(Error::Invalid("恢复前另存当前数据没有成功，恢复没有执行，原数据没有改动".into()));
        }
        drop(copy);
        // 在线备份在完成那一步才提交目标库的事务：中途失败、进程崩溃都会回滚，原库保持不变
        let backup = Backup::new(&source, &mut conn)?;
        match backup.step(-1)? {
            StepResult::Done => {}
            _ => return Err(Error::Invalid("数据库正忙，恢复没有执行，原数据没有改动".into())),
        }
        drop(backup);
        // 把 WAL 里的内容写回主文件，重启前断电也不丢；做不成不影响结果
        let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
        // 库已经换了，这里不再报错：设不上只读的话，外壳那边另外挡着后台任务
        let _ = conn.pragma_update(None, "query_only", true);
        Ok(())
    }
}

#[cfg(test)]
impl Store {
    /// 测试里读写主连接：看只读状态、页大小这类正常接口拿不到的东西。
    pub(crate) fn with_conn_for_test<T>(&self, run: impl FnOnce(&Connection) -> T) -> T {
        run(&self.conn())
    }
}

/// 测试用：在 `path` 建一个第 `version` 版的库（只执行前 `version` 个升级脚本）。
#[cfg(test)]
pub(crate) fn create_db_at(path: &Path, version: usize) -> Result<Connection> {
    let mut conn = Connection::open(path)?;
    conn.pragma_update(None, "foreign_keys", true)?;
    migrate(&mut conn, &MIGRATIONS[..version])?;
    Ok(conn)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::backup::tests::quiet;
    use crate::local_api::{LocalApiAuth, LocalApiSettings};
    use crate::model::{AccountState, NewAccount};
    use crate::receive::{FetchedMail, ReceiveSettings};
    use crate::store::forward::{Queued, QueuedForward};
    use crate::store::key_check::KEY_CHECK_SETTING;
    use crate::store::tests::server_input;

    pub(crate) const TOKEN_PLAIN: &str = "rt-SECRET-token-0001";
    pub(crate) const MS_PASSWORD_PLAIN: &str = "ms-SECRET-password-0001";
    pub(crate) const PASSWORD_PLAIN: &str = "pw-SECRET-imap-0001";
    pub(crate) const PROXY_PLAIN: &str = "socks5://proxyuser:SECRET-proxy-pass@127.0.0.1:1080";
    pub(crate) const RECEIVE_PROXY_PLAIN: &str = "http://recvuser:SECRET-recv-pass@127.0.0.1:8080";
    pub(crate) const TARGET_PLAIN: &str = "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=SECRET-hook-key-0001";
    pub(crate) const API_KEY_PLAIN: &str = "SECRET-local-api-key-0001";
    pub(crate) const BODY_PLAIN: &str = "SECRET-body-text 你的验证码是 482913，10 分钟内有效。";
    pub(crate) const ATTACHMENT_PLAIN: &str = "SECRET-attachment-报告.pdf";
    /// 上面这些明文共有的记号，扫文件字节时找它
    pub(crate) const MARK: &str = "SECRET-";

    /// 邮件缓存的表，测试里单独写一份：不跟着 `MAIL_CACHE_TABLES` 走，那份清单漏了表时测试才发现得了
    pub(crate) const CACHE_TABLES: [&str; 5] =
        ["received_mail", "mail_recipients", "mail_pending_ops", "mail_folder_state", "forward_deliveries"];

    pub(crate) fn key(n: u8) -> Cipher {
        Cipher::from_key(&[n; 32]).unwrap()
    }

    /// 各类加密内容各写一份后的编号。
    pub(crate) struct Sample {
        pub ms: i64,
        pub imap: i64,
        pub proxy: i64,
        pub rule: i64,
        pub mail: i64,
    }

    /// 每一类加密内容都写一份：两种凭据（带刷新记录）、本地 API 设置、收发设置里带密码的代理、
    /// 代理池、转发目标、带验证码的邮件、投递记录、待写回的已读、本机删除记录。
    pub(crate) fn populate(store: &Store) -> Sample {
        let ms = store
            .insert_account(
                &NewAccount::microsoft("ms@example.com", None),
                &[(SecretKind::RefreshToken, TOKEN_PLAIN), (SecretKind::Password, MS_PASSWORD_PLAIN)],
            )
            .unwrap();
        store
            .execute_for_test(&format!(
                "UPDATE secrets SET last_refreshed_at = 111, last_rotated_at = 222 WHERE account_id = {ms} AND kind = 'refresh_token'"
            ))
            .unwrap();
        let server = store.save_server(&server_input("示例邮局", "imap.example.com", &["example.org"])).unwrap();
        let imap = store
            .insert_account(
                &NewAccount::password("box@example.org", server.id, AccountState::Ok),
                &[(SecretKind::Password, PASSWORD_PLAIN)],
            )
            .unwrap();
        let api = LocalApiSettings {
            enabled: true,
            host: "127.0.0.1".into(),
            port: 18765,
            auth: LocalApiAuth::Token,
            key: API_KEY_PLAIN.into(),
            allow_claim: true,
        };
        store.save_sealed_setting("local-api", &api).unwrap();
        store
            .save_receive_settings(ReceiveSettings {
                concurrency: 7,
                proxy_url: Some(RECEIVE_PROXY_PLAIN.into()),
                ..Default::default()
            })
            .unwrap();
        store.add_proxies(&[PROXY_PLAIN.into()], true).unwrap();
        let proxy = store.list_proxies(true).unwrap()[0].id;
        let rule = store
            .save_forward_rule(
                None,
                &crate::store::forward::tests::input("规则", crate::forward::ForwardScope::All, Some(TARGET_PLAIN)),
            )
            .unwrap();
        let account = store.get_account(imap).unwrap();
        let message = FetchedMail {
            folder: "INBOX".into(),
            kind: FolderKind::Inbox,
            remote_id: "uid-1".into(),
            subject: "登录验证".into(),
            sender: "sender@example.com".into(),
            recipients: vec![crate::receive::Recipient {
                name: String::new(),
                address: "box@example.org".into(),
                kind: crate::receive::RecipientKind::To,
            }],
            received_at: crate::model::now_ms(),
            seen: false,
            body: BODY_PLAIN.into(),
            html: None,
            complete: true,
            inline_images: vec![],
            attachments: Some(crate::attachment::Manifest {
                items: vec![crate::attachment::AttachmentInfo {
                    part: "2".into(),
                    name: ATTACHMENT_PLAIN.into(),
                    mime: "application/pdf".into(),
                    size: 10,
                    approx: false,
                    inline: false,
                    kind: crate::attachment::AttachmentKind::File,
                    cid: None,
                }],
                count: 1,
                truncated: false,
                small: true,
            }),
        };
        store.save_mail_page(&account, "r1", "fixture-source", &[message]).unwrap();
        let mail = store.last_mail_id().unwrap();
        let row = store.mail_row_for(imap, None, mail).unwrap().unwrap();
        assert_eq!(row.code.as_deref(), Some("482913"), "样例邮件应认出验证码");
        store
            .queue_forward(&[QueuedForward {
                rule_id: rule,
                fingerprint: store.forward_fingerprint(&row),
                account_id: imap,
                mail_id: mail,
                mail_at: row.received_at,
                state: Queued::Pending,
            }])
            .unwrap();
        store.queue_seen(&[mail], true).unwrap();
        store
            .execute_for_test(&format!(
                "INSERT INTO local_mail_deletions (account_id, source_key, folder, remote_id) VALUES ({imap}, 'fixture-source', 'INBOX', 'uid-0')"
            ))
            .unwrap();
        // 程序打开库时会写入的密钥校验行（见 `store/key_check.rs`），换钥时要跟着换
        store.verify_key().unwrap();
        Sample { ms, imap, proxy, rule, mail }
    }

    fn file_store(dir: &Path, cipher: Cipher) -> Store {
        Store::open(&dir.join("freemail.db"), cipher).unwrap()
    }

    fn rekey_file(path: &Path, from: &Cipher, to: &Cipher) -> u64 {
        let mut conn = open_work_db(path).unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        quiet(|ctl| rekey(&mut conn, from, to, &|_, plain| Ok(plain), ctl)).unwrap()
    }

    fn fingerprints(conn: &Connection) -> Vec<(i64, String, Option<i64>)> {
        conn.prepare("SELECT rule_id, fingerprint, mail_id FROM forward_deliveries ORDER BY mail_id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[test]
    fn 换钥后每类加密内容新密钥能解开旧密钥解不开且刷新记录保留() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("freemail.db");
        let store = file_store(dir.path(), key(1));
        let s = populate(&store);
        drop(store);

        assert_eq!(rekey_file(&path, &key(1), &key(2)), 0, "都解得开");

        let store = file_store(dir.path(), key(2));
        assert_eq!(store.get_secret(s.ms, SecretKind::RefreshToken).unwrap().as_deref(), Some(TOKEN_PLAIN));
        assert_eq!(store.get_secret(s.ms, SecretKind::Password).unwrap().as_deref(), Some(MS_PASSWORD_PLAIN));
        assert_eq!(store.get_secret(s.imap, SecretKind::Password).unwrap().as_deref(), Some(PASSWORD_PLAIN));
        assert_eq!(store.refresh_history(s.ms).unwrap(), (Some(111), Some(222)), "刷新记录保留");
        let api: LocalApiSettings = store.sealed_setting("local-api").unwrap().unwrap();
        assert_eq!(api.key, API_KEY_PLAIN);
        assert!(api.enabled, "备份方向不改设置");
        assert!(store.sealed_setting::<String>(KEY_CHECK_SETTING).unwrap().is_some(), "密钥校验行跟着换钥");
        let receive = store.receive_settings().unwrap();
        assert_eq!((receive.proxy_url.as_deref(), receive.concurrency), (Some(RECEIVE_PROXY_PLAIN), 7));
        assert_eq!(store.proxy_url(s.proxy).unwrap(), PROXY_PLAIN);
        assert_eq!(store.forward_target(s.rule).unwrap().unwrap().url, TARGET_PLAIN);
        assert_eq!(store.mail_content(s.mail).unwrap().text, BODY_PLAIN);
        assert_eq!(store.mail_row_for(s.imap, None, s.mail).unwrap().unwrap().code.as_deref(), Some("482913"));
        match store.attachment_state(s.mail).unwrap() {
            crate::store::AttachmentState::Known(m) => assert_eq!(m.items[0].name, ATTACHMENT_PLAIN, "附件清单换钥后照样能读"),
            other => panic!("{other:?}"),
        }
        drop(store);

        let old = file_store(dir.path(), key(1));
        assert!(matches!(old.get_secret(s.ms, SecretKind::RefreshToken), Err(Error::Crypto)));
        assert!(matches!(old.get_secret(s.imap, SecretKind::Password), Err(Error::Crypto)));
        assert!(matches!(old.sealed_setting::<LocalApiSettings>("local-api"), Err(Error::Crypto)));
        assert!(matches!(old.sealed_setting::<String>(KEY_CHECK_SETTING), Err(Error::Crypto)));
        assert!(matches!(old.verify_key(), Err(Error::KeyMismatch)), "换钥后旧密钥对不上这份库");
        assert!(old.receive_settings().is_err());
        assert!(matches!(old.proxy_url(s.proxy), Err(Error::Crypto)));
        assert!(old.forward_target(s.rule).is_err());
        assert!(matches!(old.mail_content(s.mail), Err(Error::Crypto)));
        assert_eq!(old.mail_row_for(s.imap, None, s.mail).unwrap().unwrap().code, None);
    }

    #[test]
    fn 本机解不开的值原样保留并计数识别结果解不开时置空待补() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("freemail.db");
        let store = file_store(dir.path(), key(1));
        let s = populate(&store);
        drop(store);
        // 用另一把（很久以前换掉的）主密钥写的值：本机已经解不开
        let stale = key(3).seal(&secret_context(s.imap, SecretKind::Password), b"stale-password").unwrap();
        let stale_proxy = key(3).seal(PROXY_CONTEXT, b"socks5://127.0.0.1:9").unwrap();
        let stale_mark = key(3).seal(&verification_context(s.imap, "INBOX", "uid-1"), br#"{"code":"1","link":null}"#).unwrap();
        let stale_list = key(3).seal(&attachments_context(s.imap, "INBOX", "uid-1"), br#"{"items":[],"count":0}"#).unwrap();
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute(
                "UPDATE secrets SET nonce = ?2, ciphertext = ?3 WHERE account_id = ?1 AND kind = 'password'",
                params![s.imap, stale.nonce, stale.ciphertext],
            )
            .unwrap();
            conn.execute("UPDATE proxies SET nonce = ?2, ciphertext = ?3 WHERE id = ?1", params![s.proxy, stale_proxy.nonce, stale_proxy.ciphertext])
                .unwrap();
            conn.execute("UPDATE received_mail SET verification = ?2 WHERE id = ?1", params![s.mail, stale_mark.to_text()]).unwrap();
            conn.execute("UPDATE received_mail SET attachments = ?2 WHERE id = ?1", params![s.mail, stale_list.to_text()]).unwrap();
        }

        assert_eq!(rekey_file(&path, &key(1), &key(2)), 2, "凭据和代理各一项");

        let conn = Connection::open(&path).unwrap();
        let (nonce, ciphertext): (Vec<u8>, Vec<u8>) = conn
            .query_row("SELECT nonce, ciphertext FROM secrets WHERE account_id = ?1 AND kind = 'password'", [s.imap], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!((nonce, ciphertext), (stale.nonce.clone(), stale.ciphertext.clone()), "解不开的值原样保留");
        let (kind, mark): (Option<i64>, Option<String>) = conn
            .query_row("SELECT verification_kind, verification FROM received_mail WHERE id = ?1", [s.mail], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!((kind, mark), (None, None), "识别结果置空，等后台补识别");
        let (count, list): (Option<i64>, Option<String>) = conn
            .query_row("SELECT attachment_count, attachments FROM received_mail WHERE id = ?1", [s.mail], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!((count, list), (None, None), "附件清单解不开时两列都置空，打开时再补");
        drop(conn);
        // 原样保留的值，用当初那把密钥仍然解得开；其余的已经换成新密钥
        let ancient = file_store(dir.path(), key(3));
        assert_eq!(ancient.get_secret(s.imap, SecretKind::Password).unwrap().as_deref(), Some("stale-password"));
        drop(ancient);
        let store = file_store(dir.path(), key(2));
        assert_eq!(store.get_secret(s.ms, SecretKind::RefreshToken).unwrap().as_deref(), Some(TOKEN_PLAIN));
        assert_eq!(store.scan_verifications(10).unwrap(), 1, "置空的识别结果由补识别重算");
        assert_eq!(store.mail_row_for(s.imap, None, s.mail).unwrap().unwrap().code.as_deref(), Some("482913"));
    }

    #[test]
    fn 投递指纹按新密钥重算邮件已删的投递记录删掉() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("freemail.db");
        let store = file_store(dir.path(), key(1));
        let s = populate(&store);
        store
            .execute_for_test(&format!(
                "INSERT INTO forward_deliveries (rule_id, fingerprint, account_id, mail_id, mail_at, state, created_at)
                 VALUES ({}, 'orphan', {}, NULL, 0, 'sent', 0)",
                s.rule, s.imap
            ))
            .unwrap();
        drop(store);
        let before = fingerprints(&Connection::open(&path).unwrap());
        assert_eq!(before.len(), 2);

        rekey_file(&path, &key(1), &key(2));
        let store = file_store(dir.path(), key(2));
        let expected = store.forward_fingerprint(&store.mail_row_for(s.imap, None, s.mail).unwrap().unwrap());
        let after = store.with_conn_for_test(fingerprints);
        assert_eq!(after, vec![(s.rule, expected.clone(), Some(s.mail))], "按新密钥重算，邮件已删的那条删掉");
        assert!(before.iter().all(|(_, old, _)| *old != expected), "新旧指纹不同");
    }

    #[test]
    fn 清掉邮件后邮件相关表为空邮箱标为未收过本机删除记录保留() {
        let dir = tempfile::tempdir().unwrap();
        let store = file_store(dir.path(), key(1));
        let s = populate(&store);
        store.start_counting_fresh(s.imap).unwrap();
        store.forward_watch_begin(s.imap).unwrap();
        store
            .execute_for_test(&format!(
                "INSERT INTO alias_dismissals (account_id, address, created_at) VALUES ({}, 'skip@example.org', 0)",
                s.imap
            ))
            .unwrap();
        store
            .execute_for_test(&format!(
                "INSERT INTO mail_folder_state (account_id, source_key, folder, uid_validity, history_days, updated_at)
                 VALUES ({}, 'fixture-source', 'INBOX', 1, 365, 0)",
                s.imap
            ))
            .unwrap();
        store.with_conn_for_test(|conn| {
            for table in CACHE_TABLES {
                let n: i64 = conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap();
                assert!(n > 0, "清之前 {table} 应有数据");
            }
            let marked: i64 = conn
                .query_row("SELECT count(*) FROM accounts WHERE viewed_mail_id IS NOT NULL AND forward_mark IS NOT NULL", [], |r| r.get(0))
                .unwrap();
            assert_eq!(marked, 1);
            clear_mail_cache(conn).unwrap();
            for table in CACHE_TABLES {
                let n: i64 = conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap();
                assert_eq!(n, 0, "{table}");
            }
            let marked: i64 = conn
                .query_row(
                    "SELECT count(*) FROM accounts WHERE viewed_mail_id IS NOT NULL OR viewed_at IS NOT NULL OR forward_mark IS NOT NULL",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(marked, 0, "邮箱都标成没收过");
            for table in ["local_mail_deletions", "alias_dismissals", "accounts", "secrets", "forward_rules"] {
                let n: i64 = conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap();
                assert!(n > 0, "{table} 应保留");
            }
            let sequence: i64 = conn.query_row("SELECT seq FROM sqlite_sequence WHERE name = 'received_mail'", [], |r| r.get(0)).unwrap();
            assert_eq!(sequence, s.mail, "行号的高水位保留，不复用");
        });
    }

    #[test]
    fn 换钥清单随数据库版本复核() {
        assert_eq!(
            REKEY_REVIEWED_AT,
            MIGRATIONS.len(),
            "加了升级脚本：复核 REKEYED_COLUMNS 和 rekey 是否覆盖新的密文列、摘要列，再改 REKEY_REVIEWED_AT"
        );
        let store = crate::store::tests::memory_store();
        let found: std::collections::BTreeSet<(String, String)> = store.with_conn_for_test(|conn| {
            let tables: Vec<String> = conn
                .prepare("SELECT name FROM sqlite_schema WHERE type = 'table'")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            let mut found = std::collections::BTreeSet::new();
            for table in tables {
                let columns: Vec<String> = conn
                    .prepare("SELECT name FROM pragma_table_info(?1)")
                    .unwrap()
                    .query_map([&table], |r| r.get(0))
                    .unwrap()
                    .collect::<rusqlite::Result<_>>()
                    .unwrap();
                for column in columns {
                    let suspicious = column.contains("nonce")
                        || column.contains("cipher")
                        || column.contains("secret")
                        || column == "verification"
                        || column == "attachments"
                        || column.contains("fingerprint");
                    if suspicious {
                        found.insert((table.clone(), column));
                    }
                }
            }
            found
        });
        let listed: std::collections::BTreeSet<(String, String)> =
            REKEYED_COLUMNS.iter().map(|(t, c)| (t.to_string(), c.to_string())).collect();
        assert_eq!(found, listed, "结构里的密文列、摘要列要和换钥清单一致");
    }

    fn staged_db(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        let conn = create_db_at(&path, MIGRATIONS.len()).unwrap();
        conn.pragma_update(None, "journal_mode", "DELETE").unwrap();
        path
    }

    fn prepare(store: &Store, staged: &Path) -> Result<Prepared> {
        quiet(|ctl| store.prepare_staged(staged, MIGRATIONS.len(), &key(9), &|_, plain| Ok(plain), ctl))
    }

    /// 把参照库 `sqlite_schema` 里的建立语句按原先的顺序重放一遍，每条先过一遍 `edit`，最后再执行 `extra`：
    /// 造出结构文本和参照库只差一处的暂存库。自动建的索引和 `sqlite_sequence` 由 SQLite 自己建。
    fn crafted(dir: &Path, name: &str, edit: &dyn Fn(&str) -> String, extra: &str) -> PathBuf {
        let mut reference = Connection::open_in_memory().unwrap();
        migrate(&mut reference, MIGRATIONS).unwrap();
        let statements: Vec<String> = reference
            .prepare("SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL AND name <> 'sqlite_sequence' ORDER BY rowid")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let path = dir.join(name);
        let conn = Connection::open(&path).unwrap();
        for sql in statements {
            let edited = edit(&sql);
            conn.execute_batch(&edited).unwrap_or_else(|e| panic!("{name}：{e}\n{edited}"));
        }
        conn.execute_batch(extra).unwrap();
        conn.pragma_update(None, "user_version", MIGRATIONS.len() as i64).unwrap();
        path
    }

    /// 只改某张表的建立语句里的一处。
    fn in_table<'a>(table: &'a str, from: &'a str, to: &'a str) -> impl Fn(&str) -> String + 'a {
        move |sql: &str| {
            if sql.starts_with(&format!("CREATE TABLE {table} ")) {
                assert!(sql.contains(from), "{table} 的建立语句里找不到 {from}");
                sql.replacen(from, to, 1)
            } else {
                sql.to_owned()
            }
        }
    }

    #[test]
    fn 结构多出触发器或少列的暂存库被拒绝() {
        let dir = tempfile::tempdir().unwrap();
        let store = file_store(dir.path(), key(1));
        let good = staged_db(dir.path(), "good.db");
        assert!(prepare(&store, &good).is_ok(), "按升级脚本建出来的库能通过");
        let replayed = crafted(dir.path(), "replayed.db", &|sql| sql.to_owned(), "");
        assert!(prepare(&store, &replayed).is_ok(), "原样重放建立语句的库能通过");
        // 结构文本只差一处：数目、列名都对得上，完整性和外键检查也都通过
        let unique = in_table("received_mail", "UNIQUE(account_id, folder, remote_id)", "UNIQUE(account_id, remote_id)");
        let nocase = in_table("accounts", "email TEXT NOT NULL COLLATE NOCASE UNIQUE", "email TEXT NOT NULL UNIQUE");
        let check = in_table("received_mail", "CHECK (seen IN (0, 1))", "CHECK (0)");
        let default = in_table("accounts", "DEFAULT 'inherit'", "DEFAULT 'direct'");
        let on_delete = in_table(
            "accounts",
            "group_id INTEGER REFERENCES groups(id) ON DELETE SET NULL",
            "group_id INTEGER REFERENCES groups(id) ON DELETE CASCADE",
        );
        let index = |sql: &str| sql.replace("ON received_mail(received_at DESC, id DESC)", "ON received_mail(subject)");
        let same = |sql: &str| sql.to_owned();
        type Edit<'a> = (&'a str, &'a dyn Fn(&str) -> String, &'a str);
        let edits: [Edit; 7] = [
            ("唯一约束换了列", &unique, ""),
            ("去掉排序规则", &nocase, ""),
            ("CHECK 换了内容", &check, ""),
            ("新邮箱的代理缺省值改成直连", &default, ""),
            ("外键的删除动作改了", &on_delete, ""),
            ("同名索引换了列", &index, ""),
            ("多一个生成列", &same, "ALTER TABLE accounts ADD COLUMN sneaky TEXT GENERATED ALWAYS AS (upper(email)) VIRTUAL;"),
        ];
        for (index, (what, edit, extra)) in edits.iter().enumerate() {
            let path = crafted(dir.path(), &format!("crafted-{index}.db"), edit, extra);
            assert!(matches!(prepare(&store, &path), Err(Error::BackupCorrupt)), "{what}");
        }
        // 用 writable_schema 直接改结构文本：在线改过缺省值的库，完整性检查照样通过
        let path = staged_db(dir.path(), "writable.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "PRAGMA writable_schema = ON;
                 UPDATE sqlite_schema SET sql = replace(sql, 'DEFAULT ''inherit''', 'DEFAULT ''direct''') WHERE name = 'accounts';",
            )
            .unwrap();
        assert!(matches!(prepare(&store, &path), Err(Error::BackupCorrupt)), "在线改过缺省值");
        let cases = [
            ("多出触发器", "CREATE TRIGGER sneaky AFTER INSERT ON accounts BEGIN DELETE FROM secrets; END"),
            ("多出视图", "CREATE VIEW extra AS SELECT * FROM secrets"),
            ("多出表", "CREATE TABLE extra (x)"),
            ("多出索引", "CREATE INDEX extra ON accounts(note)"),
            ("少一列", "ALTER TABLE accounts DROP COLUMN note"),
            ("多一列", "ALTER TABLE accounts ADD COLUMN extra TEXT"),
            (
                "同名触发器换了内容",
                "DROP TRIGGER reject_account_for_mail_alias;
                 CREATE TRIGGER reject_account_for_mail_alias BEFORE INSERT ON accounts BEGIN DELETE FROM secrets; END",
            ),
        ];
        for (index, (what, sql)) in cases.iter().enumerate() {
            let path = staged_db(dir.path(), &format!("bad-{index}.db"));
            Connection::open(&path).unwrap().execute_batch(sql).unwrap();
            assert!(matches!(prepare(&store, &path), Err(Error::BackupCorrupt)), "{what}");
        }
        // 头里写的版本和库里的不一致
        let path = staged_db(dir.path(), "version.db");
        let wrong = quiet(|ctl| store.prepare_staged(&path, MIGRATIONS.len() - 1, &key(9), &|_, plain| Ok(plain), ctl));
        assert!(matches!(wrong, Err(Error::BackupCorrupt)));
        // 库里的版本比当前程序新：提示升级
        let newer = staged_db(dir.path(), "newer.db");
        Connection::open(&newer).unwrap().pragma_update(None, "user_version", MIGRATIONS.len() as i64 + 1).unwrap();
        match prepare(&store, &newer) {
            Err(Error::Invalid(message)) => assert!(message.contains("升级"), "{message}"),
            other => panic!("{:?}", other.map(|_| ())),
        }
        // 不是数据库
        let junk = dir.path().join("junk.db");
        std::fs::write(&junk, b"definitely not a sqlite database, just some bytes to fill the header area").unwrap();
        assert!(matches!(prepare(&store, &junk), Err(Error::BackupCorrupt)));
    }

    /// 结构核对比的是建立语句的文本，而备份可能是别的版本的 FreeMail 做的（见 `schema_shape`）。
    /// 第 1 到 20 版建出来的结构文本永远不该变：升级脚本只能追加，不改已有的。
    #[test]
    fn 各版本建出来的结构文本固定不变() {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        for version in 1..=20 {
            let mut conn = Connection::open_in_memory().unwrap();
            migrate(&mut conn, &MIGRATIONS[..version]).unwrap();
            for line in schema_shape(&conn).unwrap() {
                hasher.update(line.as_bytes());
                hasher.update(b"\n");
            }
        }
        let digest: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            digest, "fca531dfa3876a2b5f253714aab33f176b929c46bae4e8a56a7a61f4c552b315",
            "结构文本变了：要么改了已有的升级脚本（不允许），要么换了 SQLite 版本以后 ALTER 改写语句文本的做法变了，\
             那样旧版本做的备份会过不了结构核对，要先改 schema_shape 的比法"
        );
    }

    #[test]
    fn 完整性检查不过的暂存库被拒绝() {
        let dir = tempfile::tempdir().unwrap();
        let store = file_store(dir.path(), key(1));
        let path = staged_db(dir.path(), "broken.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "INSERT INTO accounts (id, email, provider, auth_kind, created_at, updated_at) VALUES
                   (1, 'a@example.com', 'microsoft', 'oauth2', 1, 1), (2, 'b@example.com', 'microsoft', 'oauth2', 2, 2);
                 INSERT INTO received_mail (account_id, folder, kind, remote_id, subject, sender, received_at, seen, body_nonce, body_ciphertext, round)
                   VALUES (1, 'INBOX', 'inbox', 'u1', 's', 'f', 100, 0, x'00', x'00', 'r'),
                          (2, 'INBOX', 'inbox', 'u2', 's', 'f', 200, 0, x'00', x'00', 'r');
                 PRAGMA writable_schema = ON;
                 UPDATE sqlite_schema SET sql = 'CREATE INDEX received_mail_by_time ON received_mail(received_at ASC, id ASC)'
                   WHERE name = 'received_mail_by_time';",
            )
            .unwrap();
        }
        let reopened = Connection::open(&path).unwrap();
        let check: String = reopened.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
        assert_ne!(check, "ok", "造出来的库应过不了完整性检查");
        drop(reopened);
        assert!(matches!(prepare(&store, &path), Err(Error::BackupCorrupt)));
    }

    #[test]
    fn 外键对不上的暂存库被拒绝() {
        let dir = tempfile::tempdir().unwrap();
        let store = file_store(dir.path(), key(1));
        let path = staged_db(dir.path(), "dangling.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "PRAGMA foreign_keys = OFF;
                 INSERT INTO secrets (account_id, kind, nonce, ciphertext, updated_at) VALUES (42, 'password', x'00', x'00', 0);",
            )
            .unwrap();
        assert!(matches!(prepare(&store, &path), Err(Error::BackupCorrupt)));
    }

    /// 在 `dir` 下另建一个库当暂存库，里面只有一个账号。
    fn staged_with_account(dir: &Path, email: &str, cipher: Cipher) -> PathBuf {
        let sub = dir.join(email);
        std::fs::create_dir_all(&sub).unwrap();
        let staged = file_store(&sub, cipher);
        staged.insert_account(&NewAccount::microsoft(email, None), &[(SecretKind::RefreshToken, "rt")]).unwrap();
        drop(staged);
        let path = sub.join("freemail.db");
        Connection::open(&path).unwrap().pragma_update(None, "journal_mode", "DELETE").unwrap();
        path
    }

    fn emails(store: &Store) -> Vec<String> {
        store.list_accounts().unwrap().into_iter().map(|a| a.email).collect()
    }

    #[test]
    fn 替换后数据换成暂存库且连接变为只读() {
        let dir = tempfile::tempdir().unwrap();
        let store = file_store(dir.path(), key(1));
        store.insert_account(&NewAccount::microsoft("before@example.com", None), &[]).unwrap();
        let staged = staged_with_account(dir.path(), "after@example.com", key(1));
        let keep = dir.path().join("keep.db");

        store.replace_with(&staged, &keep).unwrap();
        assert_eq!(emails(&store), ["after@example.com"]);
        assert_eq!(store.get_secret(store.list_accounts().unwrap()[0].id, SecretKind::RefreshToken).unwrap().as_deref(), Some("rt"));
        assert!(store.set_setting("k", "v").is_err(), "替换后到重启为止只读");
        assert!(store.with_conn_for_test(|conn| conn.pragma_query_value(None, "query_only", |r| r.get::<_, bool>(0)).unwrap()));
        // 另存的副本就是替换前的库
        let kept = Store::open(&keep, key(1)).unwrap();
        assert_eq!(emails(&kept), ["before@example.com"]);
        drop(store);
        // 重新打开（模拟重启）是替换后的库，可以写
        let reopened = file_store(dir.path(), key(1));
        assert_eq!(emails(&reopened), ["after@example.com"]);
        reopened.set_setting("k", "v").unwrap();
    }

    #[test]
    fn 另存副本失败时不替换且原库不变() {
        let dir = tempfile::tempdir().unwrap();
        let store = file_store(dir.path(), key(1));
        store.insert_account(&NewAccount::microsoft("before@example.com", None), &[]).unwrap();
        let staged = staged_with_account(dir.path(), "after@example.com", key(1));
        let keep = dir.path().join("keep.db");
        std::fs::write(&keep, b"already here").unwrap();

        assert!(store.replace_with(&staged, &keep).is_err());
        assert_eq!(emails(&store), ["before@example.com"]);
        store.set_setting("k", "v").unwrap();
        assert_eq!(std::fs::read(&keep).unwrap(), b"already here", "已有的文件不被覆盖");
    }

    #[test]
    fn 页大小不同的暂存库先对齐再替换() {
        let dir = tempfile::tempdir().unwrap();
        let store = file_store(dir.path(), key(1));
        let current: i64 = store.with_conn_for_test(|conn| conn.pragma_query_value(None, "page_size", |r| r.get(0)).unwrap());
        let other = if current == 8192 { 4096 } else { 8192 };
        let path = dir.path().join("wide.db");
        {
            let mut conn = Connection::open(&path).unwrap();
            conn.pragma_update(None, "page_size", other).unwrap();
            conn.pragma_update(None, "foreign_keys", true).unwrap();
            migrate(&mut conn, MIGRATIONS).unwrap();
            conn.execute("INSERT INTO groups (name, created_at) VALUES ('宽页分组', 0)", []).unwrap();
            let size: i64 = conn.pragma_query_value(None, "page_size", |r| r.get(0)).unwrap();
            assert_eq!(size, other);
        }
        prepare(&store, &path).unwrap();
        let size: i64 = Connection::open(&path).unwrap().pragma_query_value(None, "page_size", |r| r.get(0)).unwrap();
        assert_eq!(size, current, "准备时对齐到当前库的页大小");
        store.replace_with(&path, &dir.path().join("keep.db")).unwrap();
        assert_eq!(store.list_groups().unwrap().into_iter().map(|g| g.name).collect::<Vec<_>>(), ["宽页分组"]);
    }

    #[test]
    fn 估算体积分出邮件部分且内存库不能备份() {
        let dir = tempfile::tempdir().unwrap();
        let store = file_store(dir.path(), key(1));
        populate(&store);
        store.set_setting(LAST_BACKUP_SETTING, "1765400000000").unwrap();
        let estimate = store.backup_estimate().unwrap();
        assert_eq!((estimate.accounts, estimate.mails, estimate.last_backup_at), (2, 1, Some(1_765_400_000_000)));
        assert!(estimate.mail_bytes > 0 && estimate.mail_bytes < estimate.total_bytes, "{estimate:?}");
        assert!(matches!(crate::store::tests::memory_store().backup_estimate(), Err(Error::Invalid(_))));
        assert!(matches!(crate::store::tests::memory_store().data_dir(), Err(Error::Invalid(_))));
    }
}
