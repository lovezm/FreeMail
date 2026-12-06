use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params};

use super::Store;
use crate::model::{Account, now_ms};
use crate::receive::{
    FetchedMail, FolderKind, FolderView, LocalState, MailContent, MailLocator, MailPage, MailRow,
    MailScope, ReceiveFolders, ReceiveSettings, SyncPlan,
};
use crate::secrets::Sealed;
use crate::{Error, Result};

const SETTINGS_CONTEXT: &[u8] = b"freemail:receive-settings:1";

fn body_context(account_id: i64, folder: &str, remote_id: &str) -> Vec<u8> {
    // 长度前缀避免文件夹名与远端标识发生分隔符歧义。
    format!(
        "mail-body:{account_id}:{}:{folder}{remote_id}",
        folder.len()
    )
    .into_bytes()
}

// 与旧文本、其他账号、文件夹、远端标识及收取端点作密码学上的区分。
fn content_context(account_id: i64, folder: &str, remote: &str, source: &str) -> Vec<u8> {
    let mut ctx = format!("mail-content-v2:{}:{source}:", source.len()).into_bytes();
    ctx.extend(body_context(account_id, folder, remote));
    ctx
}

/// 一条还没写回服务器的已读修改，连同定位这封邮件所需的信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingSeen {
    pub mail_id: i64,
    pub folder: String,
    pub kind: FolderKind,
    pub remote_id: String,
    pub source_key: String,
    pub seen: bool,
}

fn parse_kind(kind: &str) -> Result<FolderKind> {
    match kind {
        "inbox" => Ok(FolderKind::Inbox),
        "junk" => Ok(FolderKind::Junk),
        "sent" => Ok(FolderKind::Sent),
        _ => Err(Error::Invalid("邮件文件夹类型无效".into())),
    }
}

/// 邮件列表一行要取的列，顺序和 `mail_row` 对应。
const MAIL_ROW_COLUMNS: &str =
    "m.id,m.account_id,a.email,m.folder,m.subject,m.sender,m.received_at,m.seen,m.kind,m.recipients";

fn mail_row(r: &rusqlite::Row) -> rusqlite::Result<MailRow> {
    Ok(MailRow {
        id: r.get(0)?,
        account_id: r.get(1)?,
        email: r.get(2)?,
        folder: r.get(3)?,
        subject: r.get(4)?,
        sender: r.get(5)?,
        received_at: r.get(6)?,
        seen: r.get(7)?,
        kind: match r.get::<_, String>(8)?.as_str() {
            "sent" => FolderKind::Sent,
            "junk" => FolderKind::Junk,
            _ => FolderKind::Inbox,
        },
        recipients: r
            .get::<_, Option<String>>(9)?
            .and_then(|json| serde_json::from_str(&json).ok()),
    })
}

// FK 可以防止删除后的写入；身份检查还防止另一个邮箱复用已删除账号的行号。
fn check_owner(conn: &Connection, account: &Account) -> Result<()> {
    let found: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM accounts WHERE id=?1 AND email=?2 AND created_at=?3)",
        params![account.id, account.email, account.created_at],
        |r| r.get(0),
    )?;
    if found { Ok(()) } else { Err(Error::NotFound) }
}

impl Store {
    pub fn receive_settings(&self) -> Result<ReceiveSettings> {
        let sealed = self
            .conn()
            .query_row(
                "SELECT nonce, ciphertext FROM receive_settings WHERE id=1",
                [],
                |r| {
                    Ok(Sealed {
                        nonce: r.get(0)?,
                        ciphertext: r.get(1)?,
                    })
                },
            )
            .optional()?;
        match sealed {
            None => Ok(ReceiveSettings::default()),
            Some(sealed) => serde_json::from_slice(&self.cipher.open(SETTINGS_CONTEXT, &sealed)?)
                .map_err(|_| Error::Invalid("收信设置格式不正确，请重新保存".into())),
        }
    }

    pub fn save_receive_settings(&self, mut settings: ReceiveSettings) -> Result<ReceiveSettings> {
        if !(1..=128).contains(&settings.concurrency) {
            return Err(Error::Invalid("收信并发数必须在 1 到 128 之间".into()));
        }
        if let Some(proxy) = &settings.proxy_url {
            let url = proxy.trim();
            if url.is_empty() {
                return Err(Error::Invalid("请填写代理地址，或关闭代理".into()));
            }
            crate::netroute::validate_proxy(url)?;
            settings.proxy_url = Some(url.to_owned());
        }
        let data = serde_json::to_vec(&settings)
            .map_err(|_| Error::Invalid("收信设置格式不正确".into()))?;
        let sealed = self.cipher.seal(SETTINGS_CONTEXT, &data)?;
        self.conn().execute(
            "INSERT INTO receive_settings(id,nonce,ciphertext) VALUES(1,?1,?2)
             ON CONFLICT(id) DO UPDATE SET nonce=excluded.nonce,ciphertext=excluded.ciphertext",
            params![sealed.nonce, sealed.ciphertext],
        )?;
        Ok(settings)
    }

    pub(crate) fn save_mail_page(
        &self,
        account: &Account,
        round: &str,
        source: &str,
        messages: &[FetchedMail],
    ) -> Result<()> {
        let encrypted = messages
            .iter()
            .map(|m| {
                let payload = serde_json::to_vec(&(&m.body, &m.html, m.complete, &m.inline_images))
                    .map_err(|_| Error::Crypto)?;
                self.cipher.seal(
                    &content_context(account.id, &m.folder, &m.remote_id, source),
                    &payload,
                )
            })
            .collect::<Result<Vec<_>>>()?;
        let recipients = messages
            .iter()
            .map(|m| serde_json::to_string(&m.recipients).map_err(|_| Error::Invalid("收件人格式不正确".into())))
            .collect::<Result<Vec<_>>>()?;
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        check_owner(&tx, account)?;
        {
            // 改过邮箱登录名或服务器时，即使碰巧有同一个 UID，也不可复用旧行号。
            let mut replace_identity = tx.prepare_cached(
                "DELETE FROM received_mail WHERE account_id=?1 AND folder=?2 AND remote_id=?3 AND source_key IS NOT ?4"
            )?;
            let mut statement = tx.prepare_cached(
                "INSERT INTO received_mail(account_id,folder,remote_id,subject,sender,received_at,seen,body_nonce,body_ciphertext,round,kind,source_key,recipients)
                 SELECT ?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13
                 WHERE NOT EXISTS (SELECT 1 FROM local_mail_deletions
                     WHERE account_id=?1 AND source_key=?12 AND folder=?2 AND remote_id=?3)
                 ON CONFLICT(account_id,folder,remote_id) DO UPDATE SET subject=excluded.subject,
                 sender=excluded.sender,received_at=excluded.received_at,
                 -- 本机改过已读、还没写回服务器时，服务器给的仍是旧状态，不能用它覆盖本机
                 seen=CASE WHEN EXISTS (SELECT 1 FROM mail_pending_ops p WHERE p.mail_id=received_mail.id)
                      THEN received_mail.seen ELSE excluded.seen END,
                 body_nonce=excluded.body_nonce,
                 body_ciphertext=excluded.body_ciphertext,round=excluded.round,kind=excluded.kind,
                 recipients=excluded.recipients")?;
            for ((m, sealed), recipients) in messages.iter().zip(encrypted).zip(recipients) {
                replace_identity.execute(params![account.id, m.folder, m.remote_id, source])?;
                statement.execute(params![
                    account.id,
                    m.folder,
                    m.remote_id,
                    m.subject,
                    m.sender,
                    m.received_at,
                    m.seen,
                    sealed.nonce,
                    sealed.ciphertext,
                    round,
                    m.kind.as_str(),
                    source,
                    recipients,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    // 只有成功遍历本次指定的每个远端文件夹后才对账；限流、断线或退出均保留未遍历的旧邮件。
    pub(crate) fn finish_mail_round(
        &self,
        account: &Account,
        round: &str,
        folders: ReceiveFolders,
    ) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        check_owner(&tx, account)?;
        tx.execute(
            "DELETE FROM received_mail WHERE account_id=?1 AND round<>?2 AND (kind='sent')=?3",
            params![account.id, round, folders == ReceiveFolders::Sent],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn mail_list(
        &self,
        scope: &MailScope,
        folder: FolderView,
        offset: usize,
        limit: usize,
    ) -> Result<MailPage> {
        self.mail_list_for(scope, folder, None, offset, limit)
    }

    /// 与 `mail_list` 相同；给出 `recipient` 时只返回邮件头里有这个收件地址的邮件
    /// （收件人、抄送或投递地址，不分大小写）。旧缓存不知道收件人，不会被选中。
    pub fn mail_list_for(
        &self,
        scope: &MailScope,
        folder: FolderView,
        recipient: Option<&str>,
        offset: usize,
        limit: usize,
    ) -> Result<MailPage> {
        if !(1..=200).contains(&limit) {
            return Err(Error::Invalid("每页可查看 1 到 200 封邮件".into()));
        }
        // WHERE 片段完全由枚举确定；账号集合通过参数一次性传递，不受 IN 占位符数量限制。
        let (filter, arg): (&str, Option<String>) = match scope {
            MailScope::All => ("?1 IS NULL", None),
            MailScope::Accounts { ids } => (
                "m.account_id IN (SELECT value FROM json_each(?1))",
                Some(serde_json::json!(ids).to_string()),
            ),
            MailScope::Group { group_id } => (
                "a.group_id IS CAST(?1 AS INTEGER)",
                group_id.map(|id| id.to_string()),
            ),
        };
        let kind_filter = match folder {
            FolderView::All => "m.kind IN ('inbox','junk')",
            FolderView::Inbox => "m.kind='inbox'",
            FolderView::Junk => "m.kind='junk'",
            FolderView::Sent => "m.kind='sent'",
        };
        // 空白当作没有给出收件地址
        let recipient = recipient
            .map(|address| address.trim().to_lowercase())
            .filter(|address| !address.is_empty());
        let recipient_filter = match recipient {
            Some(_) => "m.id IN (SELECT mail_id FROM mail_recipients WHERE address=?2)",
            None => "?2 IS NULL",
        };
        let base = format!(
            " FROM received_mail m JOIN accounts a ON a.id=m.account_id WHERE {filter} AND {kind_filter} AND {recipient_filter}"
        );
        let conn = self.conn();
        let total: u32 = conn.query_row(
            &format!("SELECT count(*){base}"),
            params![arg, recipient],
            |r| r.get(0),
        )?;
        let sql = format!("SELECT {MAIL_ROW_COLUMNS}{base}
                           ORDER BY m.received_at DESC,m.id DESC LIMIT ?3 OFFSET ?4");
        let mut stmt = conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(
            params![arg, recipient, limit as i64, i64::try_from(offset).unwrap_or(i64::MAX)],
            mail_row,
        )?;
        Ok(MailPage {
            total: total as usize,
            items: rows.collect::<rusqlite::Result<_>>()?,
        })
    }

    /// 按编号取一封邮件的列表信息，但只在它属于 `account_id` 时才给。
    /// 给出 `recipient` 时还要求这封邮件是寄给这个地址的。
    pub fn mail_row_for(&self, account_id: i64, recipient: Option<&str>, id: i64) -> Result<Option<MailRow>> {
        let recipient = recipient.map(|address| address.trim().to_lowercase());
        Ok(self
            .conn()
            .query_row(
                &format!(
                    "SELECT {MAIL_ROW_COLUMNS} FROM received_mail m JOIN accounts a ON a.id=m.account_id
                     WHERE m.id=?1 AND m.account_id=?2
                       AND (?3 IS NULL OR m.id IN (SELECT mail_id FROM mail_recipients WHERE address=?3))"
                ),
                params![id, account_id, recipient],
                mail_row,
            )
            .optional()?)
    }

    pub fn mail_body(&self, id: i64) -> Result<String> {
        Ok(self.mail_content(id)?.text)
    }

    pub fn mail_content(&self, id: i64) -> Result<MailContent> {
        let (aid, folder, remote, sealed, source): (i64, String, String, _, Option<String>) = self.conn().query_row(
            "SELECT account_id, folder, remote_id, body_nonce, body_ciphertext, source_key FROM received_mail WHERE id=?1",
            [id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,Sealed { nonce:r.get(3)?,ciphertext:r.get(4)? },r.get(5)?))
        ).optional()?.ok_or(Error::NotFound)?;
        if let Some(source) = source {
            let payload = self
                .cipher
                .open(&content_context(aid, &folder, &remote, &source), &sealed)?;
            // v7 最初的三项密文依然可离线读取，新增图片项缺省为空。
            #[derive(serde::Deserialize)]
            struct Contents(
                String,
                Option<String>,
                bool,
                #[serde(default)] Vec<crate::receive::InlineImage>,
            );
            let Contents(text, html, complete, inline_images) =
                serde_json::from_slice(&payload).map_err(|_| Error::Crypto)?;
            Ok(MailContent {
                text,
                html,
                complete,
                legacy: false,
                inline_images,
            })
        } else {
            let bytes = self
                .cipher
                .open(&body_context(aid, &folder, &remote), &sealed)?;
            let text = String::from_utf8(bytes).map_err(|_| Error::Crypto)?;
            Ok(MailContent {
                text,
                html: None,
                complete: false,
                legacy: true,
                inline_images: vec![],
            })
        }
    }

    pub(crate) fn mail_locator(&self, id: i64) -> Result<MailLocator> {
        let (account_id, folder, kind, remote_id, source_key): (_,_,String,_,_) = self.conn().query_row(
            "SELECT account_id, folder, kind, remote_id, source_key FROM received_mail WHERE id=?1",
            [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        ).optional()?.ok_or(Error::NotFound)?;
        let kind = parse_kind(&kind)?;
        Ok(MailLocator {
            account_id,
            folder,
            kind,
            remote_id,
            source_key,
        })
    }

    // 行号永久不复用。事务内直接从当前行复制身份，不接受前端传来的账号、服务器或远端编号。
    pub(crate) fn delete_mail_local(&self, id: i64) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO local_mail_deletions(account_id,source_key,folder,remote_id)
             SELECT account_id,source_key,folder,remote_id FROM received_mail WHERE id=?1 AND source_key IS NOT NULL",
            [id],
        )?;
        if tx.execute("DELETE FROM received_mail WHERE id=?1", [id])? != 1 {
            return Err(Error::NotFound);
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn forget_removed(&self, id: i64, loc: &MailLocator) -> Result<()> {
        // 远端确认后才执行；若账号同时被移除，本地已无此行，同样达到清理目的。
        self.conn().execute(
            "DELETE FROM received_mail WHERE id=?1 AND account_id=?2 AND folder=?3 AND kind=?4 AND remote_id=?5 AND source_key=?6",
            params![id, loc.account_id, loc.folder, loc.kind.as_str(), loc.remote_id, loc.source_key]
        )?;
        Ok(())
    }

    // ---------- 增量同步 ----------

    /// 某个账号、某个收取来源、某个文件夹在本地缓存里的全部邮件状态。
    pub(crate) fn mail_states(
        &self,
        account_id: i64,
        source: &str,
        folder: &str,
    ) -> Result<Vec<LocalState>> {
        let conn = self.conn();
        let mut stmt = conn.prepare_cached(
            "SELECT m.id, m.remote_id, m.seen,
                    EXISTS (SELECT 1 FROM mail_pending_ops p WHERE p.mail_id=m.id),
                    m.recipients IS NULL
             FROM received_mail m WHERE m.account_id=?1 AND m.source_key=?2 AND m.folder=?3",
        )?;
        let rows = stmt.query_map(params![account_id, source, folder], |r| {
            Ok(LocalState {
                id: r.get(0)?,
                remote_id: r.get(1)?,
                seen: r.get(2)?,
                pending: r.get(3)?,
                stale: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// 用户"仅从本机删除"过的邮件标识。增量同步不会把它们再下载回来。
    pub(crate) fn hidden_mail(
        &self,
        account_id: i64,
        source: &str,
        folder: &str,
    ) -> Result<HashSet<String>> {
        let conn = self.conn();
        let mut stmt = conn.prepare_cached(
            "SELECT remote_id FROM local_mail_deletions
             WHERE account_id=?1 AND source_key=?2 AND folder=?3",
        )?;
        let rows = stmt.query_map(params![account_id, source, folder], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// 这个账号在某个来源下、某一类文件夹里是否已经有缓存。
    pub(crate) fn has_cached_mail(
        &self,
        account_id: i64,
        source: &str,
        folders: ReceiveFolders,
    ) -> Result<bool> {
        Ok(self.conn().query_row(
            "SELECT EXISTS (SELECT 1 FROM received_mail
             WHERE account_id=?1 AND source_key=?2 AND (kind='sent')=?3)",
            params![account_id, source, folders == ReceiveFolders::Sent],
            |r| r.get(0),
        )?)
    }

    /// 测试用：把缓存变回开始保存收件人之前的样子。
    #[cfg(test)]
    pub(crate) fn forget_recipients(&self) {
        self.conn()
            .execute("UPDATE received_mail SET recipients=NULL", [])
            .unwrap();
    }

    /// 应用对账结论里的"删除"和"改已读"两部分，要么全部生效，要么都不生效。
    pub(crate) fn apply_sync(&self, account: &Account, plan: &SyncPlan) -> Result<()> {
        if plan.remove.is_empty() && plan.seen.is_empty() {
            return Ok(());
        }
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        check_owner(&tx, account)?;
        {
            let mut remove =
                tx.prepare_cached("DELETE FROM received_mail WHERE id=?1 AND account_id=?2")?;
            for id in &plan.remove {
                remove.execute(params![id, account.id])?;
            }
            // 对账和落库之间用户可能又标了一次已读，所以这里再确认一次没有待回写
            let mut mark = tx.prepare_cached(
                "UPDATE received_mail SET seen=?2 WHERE id=?1 AND account_id=?3
                 AND NOT EXISTS (SELECT 1 FROM mail_pending_ops p WHERE p.mail_id=?1)",
            )?;
            for (id, seen) in &plan.seen {
                mark.execute(params![id, seen, account.id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// 清掉服务器上已经不存在的文件夹在本地的缓存。`present` 是这次在服务器上看到的文件夹。
    pub(crate) fn drop_missing_folders(
        &self,
        account: &Account,
        source: &str,
        folders: ReceiveFolders,
        present: &[String],
    ) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        check_owner(&tx, account)?;
        tx.execute(
            "DELETE FROM received_mail WHERE account_id=?1 AND source_key=?2 AND (kind='sent')=?3
             AND folder NOT IN (SELECT value FROM json_each(?4))",
            params![
                account.id,
                source,
                folders == ReceiveFolders::Sent,
                serde_json::json!(present).to_string()
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    // ---------- 已读回写 ----------

    /// 把一批邮件在本机标为已读或未读，并登记"待回写"。返回需要去写服务器的账号。
    ///
    /// 状态本来就一致的邮件不动。旧版缓存（没有服务器身份）只改本机，不登记回写。
    /// 已经不存在的编号直接忽略。
    pub(crate) fn queue_seen(&self, ids: &[i64], seen: bool) -> Result<Vec<i64>> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let mut accounts = Vec::new();
        {
            let mut find = tx.prepare_cached(
                "SELECT account_id, source_key IS NOT NULL FROM received_mail WHERE id=?1 AND seen<>?2",
            )?;
            let mut mark = tx.prepare_cached("UPDATE received_mail SET seen=?2 WHERE id=?1")?;
            let mut queue = tx.prepare_cached(
                "INSERT INTO mail_pending_ops(mail_id, seen, created_at) VALUES(?1, ?2, ?3)
                 ON CONFLICT(mail_id) DO UPDATE SET seen=excluded.seen, attempts=0, last_error=NULL",
            )?;
            let now = now_ms();
            for id in ids {
                let Some((account_id, remote)) = find
                    .query_row(params![id, seen], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?)))
                    .optional()?
                else {
                    continue;
                };
                mark.execute(params![id, seen])?;
                if remote {
                    queue.execute(params![id, seen, now])?;
                    if !accounts.contains(&account_id) {
                        accounts.push(account_id);
                    }
                }
            }
        }
        tx.commit()?;
        Ok(accounts)
    }

    /// 某个账号全部还没写回的已读修改，同一文件夹的排在一起。
    pub(crate) fn pending_seen(&self, account_id: i64) -> Result<Vec<PendingSeen>> {
        let conn = self.conn();
        let mut stmt = conn.prepare_cached(
            "SELECT p.mail_id, m.folder, m.kind, m.remote_id, m.source_key, p.seen
             FROM mail_pending_ops p JOIN received_mail m ON m.id=p.mail_id
             WHERE m.account_id=?1 AND m.source_key IS NOT NULL
             ORDER BY m.folder, p.mail_id",
        )?;
        let rows = stmt.query_map([account_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, bool>(5)?,
            ))
        })?;
        rows.map(|row| {
            let (mail_id, folder, kind, remote_id, source_key, seen) = row?;
            Ok(PendingSeen {
                mail_id,
                folder,
                kind: parse_kind(&kind)?,
                remote_id,
                source_key,
                seen,
            })
        })
        .collect()
    }

    /// 服务器已经确认，清掉"待回写"。回写期间用户又改了一次的（目标状态已不同）保留，下次再写。
    pub(crate) fn settle_seen(&self, done: &[(i64, bool)]) -> Result<()> {
        let conn = self.conn();
        let mut stmt =
            conn.prepare_cached("DELETE FROM mail_pending_ops WHERE mail_id=?1 AND seen=?2")?;
        for (mail_id, seen) in done {
            stmt.execute(params![mail_id, seen])?;
        }
        Ok(())
    }

    /// 放弃回写：服务器上已经找不到这封邮件，再试也没有意义。
    pub(crate) fn abandon_seen(&self, mail_ids: &[i64]) -> Result<()> {
        let conn = self.conn();
        let mut stmt = conn.prepare_cached("DELETE FROM mail_pending_ops WHERE mail_id=?1")?;
        for mail_id in mail_ids {
            stmt.execute([mail_id])?;
        }
        Ok(())
    }

    /// 回写失败：记下次数和原因，留待下次收取时重试。
    pub(crate) fn fail_seen(&self, mail_ids: &[i64], error: &str) -> Result<()> {
        let conn = self.conn();
        let mut stmt = conn.prepare_cached(
            "UPDATE mail_pending_ops SET attempts=attempts+1, last_error=?2 WHERE mail_id=?1",
        )?;
        for mail_id in mail_ids {
            stmt.execute(params![mail_id, error])?;
        }
        Ok(())
    }

    pub fn mail_unread_counts(&self) -> Result<HashMap<i64, u32>> {
        let conn = self.conn();
        let mut stmt = conn.prepare_cached("SELECT account_id, min(count(*),4294967295) FROM received_mail WHERE seen=0 AND kind<>'sent' GROUP BY account_id")?;
        Ok(stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::NewAccount,
        secrets::{Cipher, MemoryKeyStore},
        store::tests::memory_store,
    };
    fn add(store: &Store, email: &str) -> Account {
        let id = store
            .insert_account(&NewAccount::microsoft(email, None), &[])
            .unwrap();
        store.get_account(id).unwrap()
    }
    fn message(kind: FolderKind, uid: &str, stamp: i64) -> FetchedMail {
        FetchedMail {
            folder: kind.as_str().to_string(),
            kind,
            remote_id: uid.into(),
            subject: uid.into(),
            sender: "sender@example.test".into(),
            recipients: vec![],
            received_at: stamp,
            seen: false,
            body: format!("confidential-message-{uid}"),
            html: Some(format!("<b>confidential-html-{uid}</b>")),
            complete: true,
            inline_images: vec![],
        }
    }
    #[test]
    fn 删除后新账号编号不复用且旧作业不能留下邮件() -> Result<()> {
        let db = memory_store();
        let a = add(&db, "same@example.test");
        db.delete_accounts(&[a.id])?;
        let b = add(&db, "same@example.test");
        assert!(b.id > a.id);
        assert!(
            db.save_mail_page(
                &a,
                "late",
                "fixture",
                &[message(FolderKind::Inbox, "old", 1)]
            )
            .is_err()
        );
        assert_eq!(
            db.mail_list(&MailScope::All, FolderView::All, 0, 10)?.total,
            0
        );
        Ok(())
    }

    #[test]
    fn 四种视图及账号分组分页均隔离且重复收取保留编号() -> Result<()> {
        let db = memory_store();
        let a = add(&db, "a@example.test");
        let b = add(&db, "b@example.test");
        let g = db.create_group("甲组")?;
        db.set_accounts_group(&[a.id], Some(g.id))?;
        let a1 = message(FolderKind::Inbox, "v:1", 1);
        db.save_mail_page(
            &a,
            "first",
            "fixture",
            &[a1.clone(), message(FolderKind::Junk, "v:1", 2)],
        )?;
        db.save_mail_page(&a, "s1", "fixture", &[message(FolderKind::Sent, "v:1", 3)])?;
        db.save_mail_page(
            &b,
            "first",
            "fixture",
            &[message(FolderKind::Inbox, "v:1", 1)],
        )?;
        let all = MailScope::All;
        let allpage = db.mail_list(&all, FolderView::All, 0, 50)?;
        assert_eq!(allpage.total, 3);
        assert_eq!(allpage.items[0].kind, FolderKind::Junk);
        assert_eq!(
            db.mail_list(&all, FolderView::All, 1, 1)?.items[0].id,
            allpage.items[1].id
        );
        assert_eq!(
            db.mail_list(
                &MailScope::Group {
                    group_id: Some(g.id)
                },
                FolderView::All,
                0,
                50
            )?
            .total,
            2
        );
        assert_eq!(
            db.mail_list(&MailScope::Group { group_id: None }, FolderView::All, 0, 50)?
                .total,
            1
        );
        assert_eq!(
            db.mail_list(&MailScope::Accounts { ids: vec![] }, FolderView::All, 0, 50)?
                .total,
            0
        );
        let only_a = MailScope::Accounts {
            ids: vec![a.id, a.id],
        };
        let id = db.mail_list(&only_a, FolderView::Inbox, 0, 50)?.items[0].id;
        assert_eq!(db.mail_body(id)?, a1.body);
        assert_eq!(db.mail_unread_counts()?[&a.id], 2);
        let mut changed = a1;
        changed.seen = true;
        changed.body = "updated".into();
        db.save_mail_page(&a, "retry", "fixture", &[changed])?;
        // 模拟失败：已写的更新可见，未读到的旧垃圾邮件不被清空。
        assert_eq!(db.mail_list(&only_a, FolderView::Junk, 0, 50)?.total, 1);
        assert_eq!(db.mail_body(id)?, "updated");
        db.finish_mail_round(&a, "retry", ReceiveFolders::Incoming)?;
        assert_eq!(db.mail_list(&only_a, FolderView::Junk, 0, 50)?.total, 0);
        assert_eq!(db.mail_list(&only_a, FolderView::Sent, 0, 50)?.total, 1);
        db.finish_mail_round(&a, "empty-sent", ReceiveFolders::Sent)?;
        assert_eq!(db.mail_list(&only_a, FolderView::Sent, 0, 50)?.total, 0);
        assert_eq!(
            db.mail_list(&only_a, FolderView::Inbox, 0, 50)?.items[0].id,
            id
        );
        assert!(!db.mail_unread_counts()?.contains_key(&a.id));
        db.delete_accounts(&[a.id])?;
        assert!(matches!(db.mail_body(id), Err(Error::NotFound)));
        assert!(db.save_mail_page(&a, "late", "fixture", &[]).is_err());
        assert_eq!(db.mail_list(&all, FolderView::All, 0, 50)?.total, 1);
        Ok(())
    }

    #[test]
    fn 删除标记重启后仍有效且不影响重复编号的其他来源文件夹或账号() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("freemail-local-delete-{:x}", getrandom::u64().unwrap()));
        std::fs::create_dir(&dir)?;
        let path = dir.join("test.db");
        let keys = MemoryKeyStore::default();
        let open = || Store::open(&path, Cipher::load_or_create(&keys)?);
        let a;
        let b;
        let inbox = message(FolderKind::Inbox, "v1:42", 1);
        let junk = message(FolderKind::Junk, "v1:42", 1);
        {
            let db = open()?;
            a = add(&db, "a@example.invalid");
            b = add(&db, "b@example.invalid");
            db.save_mail_page(&a, "r1", "srv1", std::slice::from_ref(&inbox))?;
            let id = db.mail_list(&MailScope::All, FolderView::Inbox, 0, 1)?.items[0].id;
            db.delete_mail_local(id)?;
            assert!(matches!(db.mail_content(id), Err(Error::NotFound)));
            assert!(db.mail_unread_counts()?.is_empty());
            assert!(matches!(db.delete_mail_local(id), Err(Error::NotFound)));
        }
        {
            let db = open()?;
            db.save_mail_page(&a, "r2", "srv1", &[inbox.clone(), junk.clone(), message(FolderKind::Inbox, "v2:42", 1)])?;
            db.save_mail_page(&b, "r2", "srv1", std::slice::from_ref(&inbox))?;
            db.finish_mail_round(&a, "r2", ReceiveFolders::Incoming)?;
            let scope = MailScope::Accounts {ids: vec![a.id]};
            let items = db.mail_list(&scope, FolderView::All, 0, 10)?.items;
            assert_eq!(items.len(), 2);
            assert!(items.iter().any(|r| r.subject == "v2:42"));
            assert!(items.iter().any(|r| r.kind == FolderKind::Junk && r.subject == "v1:42"));
            assert_eq!(db.mail_unread_counts()?[&b.id], 1);
            db.save_mail_page(&a, "new", "srv2", std::slice::from_ref(&inbox))?;
            assert_eq!(db.mail_list(&scope, FolderView::Inbox, 0, 10)?.total, 2);
            db.delete_accounts(&[a.id])?;
            assert_eq!(db.conn().query_row("SELECT count(*) FROM local_mail_deletions", [], |r| r.get::<_,i64>(0))?, 0);
        }
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[test]
    fn v6旧正文离线可读_重收有独立身份且可区分截断和纯文本() -> Result<()> {
        let cipher = Cipher::from_key(&[17; 32])?;
        let mut conn = Connection::open_in_memory()?;
        crate::store::migrate(&mut conn, &crate::store::MIGRATIONS[..6])?;
        conn.execute(
            "INSERT INTO accounts(id,email,provider,auth_kind,state,created_at,updated_at)
                      VALUES(1,'old@example.invalid','microsoft','oauth2','ok',1,1)",
            [],
        )?;
        let old = cipher.seal(&body_context(1, "inbox", "old-id"), b"legacy plain")?;
        conn.execute("INSERT INTO received_mail(id,account_id,folder,kind,remote_id,subject,sender,received_at,seen,body_nonce,body_ciphertext,round)
                      VALUES(1,1,'inbox','inbox','old-id','','',1,0,?1,?2,'before')", params![old.nonce, old.ciphertext])?;
        let db = Store::init(conn, cipher)?;
        assert_eq!(
            db.mail_content(1)?,
            MailContent {
                text: "legacy plain".into(),
                html: None,
                legacy: true,
                complete: false,
                inline_images: vec![],
            }
        );
        assert!(db.mail_locator(1)?.source_key.is_none());
        let a = db.get_account(1)?;
        let mut m = message(FolderKind::Inbox, "old-id", 1);
        let first_id = || -> Result<i64> {
            Ok(db
                .mail_list(&MailScope::All, FolderView::Inbox, 0, 1)?
                .items[0]
                .id)
        };
        m.complete = false;
        db.save_mail_page(&a, "refresh", "server-a", &[m.clone()])?;
        let id = first_id()?;
        assert!(id > 1 && matches!(db.mail_locator(1), Err(Error::NotFound)));
        assert_eq!(
            db.mail_content(id)?,
            MailContent {
                text: m.body.clone(),
                html: m.html.clone(),
                legacy: false,
                complete: false,
                inline_images: vec![],
            }
        );
        m.complete = true;
        m.html = None;
        db.save_mail_page(&a, "again", "server-a", &[m.clone()])?;
        assert_eq!(first_id()?, id);
        assert_eq!(
            db.mail_content(id)?,
            MailContent {
                text: m.body.clone(),
                html: None,
                legacy: false,
                complete: true,
                inline_images: vec![],
            }
        );
        let old_loc = db.mail_locator(id)?;
        db.save_mail_page(&a, "other", "different-server", &[m])?;
        let replaced = first_id()?;
        assert!(replaced > id);
        db.forget_removed(replaced, &old_loc)?;
        assert!(db.mail_content(replaced).is_ok());
        // 换了来源，即使加密数据仍在原行，也必须拒绝解密。
        db.conn().execute(
            "UPDATE received_mail SET source_key='other' WHERE id=?1",
            [replaced],
        )?;
        assert!(matches!(db.mail_content(replaced), Err(Error::Crypto)));
        Ok(())
    }

    #[test]
    fn 内嵌位图随正文加密并兼容尚无图片项的旧三段缓存() -> Result<()> {
        let db = memory_store();
        let acc = add(&db, "fixture@example.invalid");
        let mut m = message(FolderKind::Inbox, "old-id", 1);
        m.inline_images.push(crate::receive::InlineImage {
            cid: "logo@fixture".into(),
            data_url: "data:image/png;base64,fixture".into(),
        });
        db.save_mail_page(&acc, "round", "source", &[m.clone()])?;
        let id = db.mail_list(&MailScope::All, FolderView::All, 0, 1)?.items[0].id;
        assert_eq!(db.mail_content(id)?.inline_images, m.inline_images);
        let ctx = content_context(acc.id, &m.folder, &m.remote_id, "source");
        let old = db.cipher.seal(&ctx, br#"["v7 text","<p>v7</p>",true]"#)?;
        db.conn().execute(
            "UPDATE received_mail SET body_nonce=?2, body_ciphertext=?3 WHERE id=?1",
            params![id, old.nonce, old.ciphertext],
        )?;
        let result = db.mail_content(id)?;
        assert_eq!(result.text, "v7 text");
        assert!(result.inline_images.is_empty() && result.complete && !result.legacy);
        Ok(())
    }

    #[test]
    fn 升级后设置和邮件在重启后保留且敏感值不明文落盘() -> Result<()> {
        let dir =
            std::env::temp_dir().join(format!("freemail-sync-{:x}", getrandom::u64().unwrap()));
        std::fs::create_dir(&dir)?;
        let path = dir.join("test.db");
        let keys = MemoryKeyStore::default();
        let open = || Store::open(&path, Cipher::load_or_create(&keys)?);
        let (a, id) = {
            let mut old = Connection::open(&path)?;
            crate::store::migrate(&mut old, &crate::store::MIGRATIONS[..4])?;
            old.execute("INSERT INTO accounts (email,provider,auth_kind,state,created_at,updated_at) VALUES('old@example.test','microsoft','oauth2','new',1,1)",[])?;
            drop(old);
            let store = open()?;
            let a = store.list_accounts()?.pop().unwrap();
            assert_eq!(store.receive_settings()?.concurrency, 40);
            assert!(store.receive_settings()?.proxy_url.is_none());
            let proxy = "socks5://fixture:secret-proxy-password@127.0.0.1:5000";
            for (limit, url) in [(0, None), (129, None), (5, Some("file:///a"))] {
                assert!(
                    store
                        .save_receive_settings(ReceiveSettings {
                            concurrency: limit,
                            proxy_url: url.map(String::from),
                            ..Default::default()
                        })
                        .is_err()
                );
            }
            store.save_receive_settings(ReceiveSettings {
                concurrency: 2,
                proxy_url: Some(proxy.into()),
                ..Default::default()
            })?;
            store.save_mail_page(
                &a,
                "initial",
                "fixture",
                &[message(FolderKind::Inbox, "disk-body", 42)],
            )?;
            let id = store
                .mail_list(&MailScope::All, FolderView::All, 0, 1)?
                .items[0]
                .id;
            (a, id)
        };
        for entry in std::fs::read_dir(&dir)? {
            let raw = std::fs::read(entry?.path())?;
            for s in [
                "secret-proxy-password",
                "confidential-message-disk-body",
                "confidential-html-disk-body",
            ] {
                assert!(!raw.windows(s.len()).any(|v| v == s.as_bytes()));
            }
        }
        {
            let store = open()?;
            assert_eq!(store.get_account(a.id)?.email, a.email);
            assert_eq!(store.mail_body(id)?, "confidential-message-disk-body");
            let content = store.mail_content(id)?;
            assert_eq!(
                content.html.as_deref(),
                Some("<b>confidential-html-disk-body</b>")
            );
            assert!(content.complete && !content.legacy);
            let opts = store.receive_settings()?;
            assert_eq!(opts.concurrency, 2);
            assert!(opts.proxy_url.unwrap().contains("secret-proxy-password"));
            store.save_receive_settings(ReceiveSettings::default())?;
        }
        assert!(open()?.receive_settings()?.proxy_url.is_none());
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    // ---------- 增量同步与已读回写 ----------

    /// 所有邮件的 (远端标识, 是否已读)，按远端标识排序。
    fn seen_map(db: &Store) -> Vec<(String, bool)> {
        let conn = db.conn();
        let mut stmt = conn
            .prepare("SELECT remote_id, seen FROM received_mail ORDER BY remote_id")
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }
    fn mail_id(db: &Store, remote: &str) -> i64 {
        db.conn()
            .query_row("SELECT id FROM received_mail WHERE remote_id=?1", [remote], |r| r.get(0))
            .unwrap()
    }
    fn pending_count(db: &Store) -> i64 {
        db.conn()
            .query_row("SELECT count(*) FROM mail_pending_ops", [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn 本机标了已读还没写回时_再次收取不会冲回未读() -> Result<()> {
        let db = memory_store();
        let a = add(&db, "a@example.test");
        let page = [message(FolderKind::Inbox, "m1", 1), message(FolderKind::Inbox, "m2", 2)];
        db.save_mail_page(&a, "r1", "fixture", &page)?;

        assert_eq!(db.queue_seen(&[mail_id(&db, "m1")], true)?, vec![a.id]);
        // 服务器给的仍是未读：全量收取再写一遍
        db.save_mail_page(&a, "r2", "fixture", &page)?;
        db.finish_mail_round(&a, "r2", ReceiveFolders::Incoming)?;
        assert_eq!(seen_map(&db), vec![("m1".into(), true), ("m2".into(), false)]);
        assert_eq!(db.mail_unread_counts()?.get(&a.id), Some(&1));

        // 写回成功之后，本地重新以服务器为准
        db.settle_seen(&[(mail_id(&db, "m1"), true)])?;
        db.save_mail_page(&a, "r3", "fixture", &page)?;
        assert_eq!(seen_map(&db), vec![("m1".into(), false), ("m2".into(), false)]);
        Ok(())
    }

    #[test]
    fn 登记待回写的各种情况() -> Result<()> {
        let db = memory_store();
        let a = add(&db, "a@example.test");
        let b = add(&db, "b@example.test");
        db.save_mail_page(&a, "r", "fixture", &[message(FolderKind::Inbox, "a1", 1), message(FolderKind::Junk, "a2", 2)])?;
        db.save_mail_page(&b, "r", "fixture", &[message(FolderKind::Inbox, "b1", 3)])?;
        let (a1, a2, b1) = (mail_id(&db, "a1"), mail_id(&db, "a2"), mail_id(&db, "b1"));

        // 状态本来就一致的不登记；不存在的编号被忽略
        assert!(db.queue_seen(&[a1, 9999], false)?.is_empty());
        assert_eq!(pending_count(&db), 0);

        // 一次标多封：返回需要去写服务器的账号，不重复
        assert_eq!(db.queue_seen(&[a1, a2, b1], true)?, vec![a.id, b.id]);
        assert_eq!(pending_count(&db), 3);
        let pending = db.pending_seen(a.id)?;
        assert_eq!(pending.len(), 2);
        assert_eq!(
            pending[0],
            PendingSeen {
                mail_id: a1,
                folder: "inbox".into(),
                kind: FolderKind::Inbox,
                remote_id: "a1".into(),
                source_key: "fixture".into(),
                seen: true,
            }
        );
        assert_eq!(db.pending_seen(b.id)?.len(), 1);

        // 又改回未读：同一封只保留最新的目标状态，失败记录清零
        db.fail_seen(&[a1], "网络错误")?;
        db.queue_seen(&[a1], false)?;
        let a1_pending = db.pending_seen(a.id)?.into_iter().find(|p| p.mail_id == a1).unwrap();
        assert!(!a1_pending.seen);
        let (attempts, error): (i64, Option<String>) = db.conn().query_row(
            "SELECT attempts, last_error FROM mail_pending_ops WHERE mail_id=?1", [a1], |r| Ok((r.get(0)?, r.get(1)?)))?;
        assert_eq!((attempts, error), (0, None));
        Ok(())
    }

    #[test]
    fn 写回的确认失败与放弃() -> Result<()> {
        let db = memory_store();
        let a = add(&db, "a@example.test");
        db.save_mail_page(&a, "r", "fixture", &[message(FolderKind::Inbox, "m1", 1), message(FolderKind::Inbox, "m2", 2)])?;
        let (m1, m2) = (mail_id(&db, "m1"), mail_id(&db, "m2"));
        db.queue_seen(&[m1, m2], true)?;

        db.fail_seen(&[m1, m2], "连接超时")?;
        db.fail_seen(&[m1], "连接超时")?;
        let attempts: i64 = db.conn().query_row(
            "SELECT attempts FROM mail_pending_ops WHERE mail_id=?1", [m1], |r| r.get(0))?;
        assert_eq!(attempts, 2);
        assert_eq!(pending_count(&db), 2);

        // 写回期间用户又把 m1 改回未读：服务器确认的是旧目标，待回写要保留
        db.queue_seen(&[m1], false)?;
        db.settle_seen(&[(m1, true), (m2, true)])?;
        let left = db.pending_seen(a.id)?;
        assert_eq!(left.len(), 1);
        assert_eq!((left[0].mail_id, left[0].seen), (m1, false));

        db.abandon_seen(&[m1])?;
        assert_eq!(pending_count(&db), 0);
        // 放弃回写不改本机状态
        assert_eq!(seen_map(&db), vec![("m1".into(), false), ("m2".into(), true)]);
        Ok(())
    }

    #[test]
    fn 邮件或账号被删除时待回写随之清理() -> Result<()> {
        let db = memory_store();
        let a = add(&db, "a@example.test");
        let b = add(&db, "b@example.test");
        db.save_mail_page(&a, "r", "fixture", &[message(FolderKind::Inbox, "m1", 1), message(FolderKind::Inbox, "m2", 2)])?;
        db.save_mail_page(&b, "r", "fixture", &[message(FolderKind::Inbox, "m3", 3)])?;
        db.queue_seen(&[mail_id(&db, "m1"), mail_id(&db, "m2"), mail_id(&db, "m3")], true)?;

        db.delete_mail_local(mail_id(&db, "m1"))?;
        assert_eq!(pending_count(&db), 2);
        // 换了收取来源，旧行被替换，它的待回写也不再有意义
        db.save_mail_page(&a, "r2", "other-source", &[message(FolderKind::Inbox, "m2", 2)])?;
        assert_eq!(pending_count(&db), 1);
        db.delete_accounts(&[b.id])?;
        assert_eq!(pending_count(&db), 0);
        Ok(())
    }

    #[test]
    fn 旧版缓存只改本机不登记回写() -> Result<()> {
        let db = memory_store();
        let a = add(&db, "a@example.test");
        db.save_mail_page(&a, "r", "fixture", &[message(FolderKind::Inbox, "old", 1)])?;
        db.conn().execute("UPDATE received_mail SET source_key=NULL", [])?;

        assert!(db.queue_seen(&[mail_id(&db, "old")], true)?.is_empty());
        assert_eq!(seen_map(&db), vec![("old".into(), true)]);
        assert_eq!(pending_count(&db), 0);
        Ok(())
    }

    #[test]
    fn 本地清单只含指定账号来源和文件夹() -> Result<()> {
        let db = memory_store();
        let a = add(&db, "a@example.test");
        let b = add(&db, "b@example.test");
        db.save_mail_page(&a, "r", "src", &[message(FolderKind::Inbox, "i1", 1), message(FolderKind::Junk, "j1", 2)])?;
        db.save_mail_page(&a, "r", "other", &[message(FolderKind::Sent, "s1", 3)])?;
        db.save_mail_page(&b, "r", "src", &[message(FolderKind::Inbox, "b1", 4)])?;
        db.queue_seen(&[mail_id(&db, "i1")], true)?;

        let states = db.mail_states(a.id, "src", "inbox")?;
        assert_eq!(states.len(), 1);
        assert_eq!((states[0].remote_id.as_str(), states[0].seen, states[0].pending), ("i1", true, true));
        assert!(!db.mail_states(a.id, "src", "junk")?[0].pending);
        assert!(db.mail_states(a.id, "src", "sent")?.is_empty());

        assert!(db.has_cached_mail(a.id, "src", ReceiveFolders::Incoming)?);
        assert!(!db.has_cached_mail(a.id, "src", ReceiveFolders::Sent)?);
        assert!(db.has_cached_mail(a.id, "other", ReceiveFolders::Sent)?);
        assert!(!db.has_cached_mail(a.id, "missing", ReceiveFolders::Incoming)?);

        db.delete_mail_local(mail_id(&db, "j1"))?;
        assert_eq!(db.hidden_mail(a.id, "src", "junk")?, HashSet::from(["j1".to_string()]));
        assert!(db.hidden_mail(a.id, "src", "inbox")?.is_empty());
        assert!(db.hidden_mail(b.id, "src", "junk")?.is_empty());
        Ok(())
    }

    #[test]
    fn 应用对账结论() -> Result<()> {
        let db = memory_store();
        let a = add(&db, "a@example.test");
        let b = add(&db, "b@example.test");
        db.save_mail_page(&a, "r", "src", &[
            message(FolderKind::Inbox, "keep", 1),
            message(FolderKind::Inbox, "gone", 2),
            message(FolderKind::Inbox, "read-elsewhere", 3),
            message(FolderKind::Inbox, "read-here", 4),
        ])?;
        db.save_mail_page(&b, "r", "src", &[message(FolderKind::Inbox, "other-account", 5)])?;
        db.queue_seen(&[mail_id(&db, "read-here")], true)?;

        let plan = SyncPlan {
            fetch: vec![],
            // 别的账号的行号混进来也不会被删
            remove: vec![mail_id(&db, "gone"), mail_id(&db, "other-account")],
            // 对账之后用户才标的已读：落库时再确认一次，不覆盖
            seen: vec![(mail_id(&db, "read-elsewhere"), true), (mail_id(&db, "read-here"), false)],
        };
        db.apply_sync(&a, &plan)?;
        assert_eq!(
            seen_map(&db),
            vec![
                ("keep".into(), false),
                ("other-account".into(), false),
                ("read-elsewhere".into(), true),
                ("read-here".into(), true),
            ]
        );

        // 账号已被删除重建：整批不生效
        db.delete_accounts(&[b.id])?;
        assert!(db.apply_sync(&b, &SyncPlan { remove: vec![1], ..Default::default() }).is_err());
        // 空结论不需要账号还在
        db.apply_sync(&b, &SyncPlan::default())?;
        Ok(())
    }

    #[test]
    fn 服务器上消失的文件夹连同缓存一起清掉() -> Result<()> {
        let db = memory_store();
        let a = add(&db, "a@example.test");
        let mut renamed = message(FolderKind::Junk, "j1", 2);
        renamed.folder = "旧垃圾箱".into();
        db.save_mail_page(&a, "r", "src", &[message(FolderKind::Inbox, "i1", 1), renamed, message(FolderKind::Sent, "s1", 3)])?;
        db.save_mail_page(&a, "r", "other", &[message(FolderKind::Junk, "j9", 4)])?;

        // 这次收件类文件夹里只看到了 inbox
        db.drop_missing_folders(&a, "src", ReceiveFolders::Incoming, &["inbox".to_string()])?;
        // 已发送不属于这次的范围；别的来源也不受影响
        assert_eq!(
            seen_map(&db).into_iter().map(|(id, _)| id).collect::<Vec<_>>(),
            vec!["i1", "j9", "s1"]
        );
        Ok(())
    }

    #[test]
    fn 从第九版升级后邮件和设置保留且可以登记回写() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("freemail-v9-{:x}", getrandom::u64().unwrap()));
        std::fs::create_dir(&dir)?;
        let path = dir.join("test.db");
        let keys = MemoryKeyStore::default();
        let cipher = Cipher::load_or_create(&keys)?;
        {
            // 第九版的库：一个账号、一封邮件、一份不含新开关的设置
            let mut old = Connection::open(&path)?;
            old.pragma_update(None, "foreign_keys", true)?;
            crate::store::migrate(&mut old, &crate::store::MIGRATIONS[..9])?;
            old.execute("INSERT INTO accounts (id,email,provider,auth_kind,state,created_at,updated_at) VALUES(1,'old@example.test','microsoft','oauth2','ok',1,1)", [])?;
            let body = cipher.seal(
                &content_context(1, "INBOX", "imap:7:42", "fixture"),
                &serde_json::to_vec(&("正文", None::<String>, true, Vec::<crate::receive::InlineImage>::new())).unwrap(),
            )?;
            old.execute(
                "INSERT INTO received_mail(account_id,folder,kind,remote_id,subject,sender,received_at,seen,body_nonce,body_ciphertext,round,source_key)
                 VALUES(1,'INBOX','inbox','imap:7:42','主题','s@example.test',5,0,?1,?2,'r','fixture')",
                params![body.nonce, body.ciphertext],
            )?;
            let settings = cipher.seal(SETTINGS_CONTEXT, br#"{"concurrency":7,"proxyUrl":null}"#)?;
            old.execute("INSERT INTO receive_settings(id,nonce,ciphertext) VALUES(1,?1,?2)", params![settings.nonce, settings.ciphertext])?;
        }

        let store = Store::open(&path, Cipher::load_or_create(&keys)?)?;
        let version: i64 = store.conn().pragma_query_value(None, "user_version", |r| r.get(0))?;
        assert_eq!(version as usize, crate::store::MIGRATIONS.len());

        let id = mail_id(&store, "imap:7:42");
        assert_eq!(store.mail_body(id)?, "正文");
        let settings = store.receive_settings()?;
        assert_eq!(settings.concurrency, 7);
        // 旧设置里没有这个开关，升级后缺省为开
        assert!(settings.mark_read_on_open);

        assert_eq!(store.queue_seen(&[id], true)?, vec![1]);
        assert_eq!(store.pending_seen(1)?.len(), 1);
        drop(store);
        // 重启后待回写还在
        let store = Store::open(&path, Cipher::load_or_create(&keys)?)?;
        assert_eq!(store.pending_seen(1)?[0].remote_id, "imap:7:42");
        drop(store);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    fn to(address: &str) -> crate::receive::Recipient {
        crate::receive::Recipient {
            name: String::new(),
            address: address.into(),
            kind: crate::receive::RecipientKind::To,
        }
    }

    #[test]
    fn 按收件地址只列出寄给它的邮件() -> Result<()> {
        let db = memory_store();
        let a = add(&db, "a@example.test");
        let b = add(&db, "b@example.test");
        let mut for_alias = message(FolderKind::Inbox, "1", 3);
        for_alias.recipients = vec![to("alias@icloud.com"), to("a@example.test")];
        let mut for_self = message(FolderKind::Inbox, "2", 2);
        for_self.recipients = vec![to("a@example.test")];
        let nobody = message(FolderKind::Junk, "3", 1);
        db.save_mail_page(&a, "r", "src", &[for_alias, for_self, nobody])?;
        let mut other = message(FolderKind::Inbox, "1", 9);
        other.recipients = vec![to("alias@icloud.com")];
        db.save_mail_page(&b, "r", "src", &[other])?;

        let only_a = MailScope::Accounts { ids: vec![a.id] };
        // 不分大小写，前后空白不影响
        let page = db.mail_list_for(&only_a, FolderView::All, Some(" Alias@iCloud.com "), 0, 50)?;
        assert_eq!(page.total, 1);
        assert_eq!(page.items[0].subject, "1");
        assert_eq!(page.items[0].recipients.as_ref().unwrap().len(), 2);
        // 限定了账号就不会串到别的账号；不限定时两个账号里寄给它的都能找到
        let everywhere = db.mail_list_for(&MailScope::All, FolderView::All, Some("alias@icloud.com"), 0, 50)?;
        assert_eq!(everywhere.total, 2);
        let nothing = db.mail_list_for(&only_a, FolderView::All, Some("nobody@example.test"), 0, 50)?;
        assert_eq!(nothing.total, 0);
        // 文件夹条件照常生效
        assert_eq!(db.mail_list_for(&only_a, FolderView::Junk, Some("alias@icloud.com"), 0, 50)?.total, 0);
        // 不给收件地址时与原来的列表一致
        assert_eq!(db.mail_list_for(&only_a, FolderView::All, None, 0, 50)?.total, 3);
        // 邮件头里没有收件人时保存为空列表，而不是"未知"
        let junk = &db.mail_list(&only_a, FolderView::Junk, 0, 50)?.items[0];
        assert_eq!(junk.recipients.as_deref(), Some(&[][..]));
        assert!(!db.mail_states(a.id, "src", "junk")?[0].stale);
        Ok(())
    }

    #[test]
    fn 重新收取后收件地址索引跟着更新并随邮件删除() -> Result<()> {
        let db = memory_store();
        let a = add(&db, "a@example.test");
        let mut mail = message(FolderKind::Inbox, "1", 1);
        mail.recipients = vec![to("old@icloud.com"), to("kept@icloud.com")];
        db.save_mail_page(&a, "r1", "src", &[mail.clone()])?;
        mail.recipients = vec![to("new@icloud.com"), to("kept@icloud.com")];
        db.save_mail_page(&a, "r2", "src", &[mail])?;

        let count = |address: &str| {
            db.mail_list_for(&MailScope::All, FolderView::All, Some(address), 0, 10)
                .map(|page| page.total)
        };
        assert_eq!(count("old@icloud.com")?, 0);
        assert_eq!(count("new@icloud.com")?, 1);
        assert_eq!(count("kept@icloud.com")?, 1);

        // 空白的收件地址当作没有筛选
        assert_eq!(db.mail_list_for(&MailScope::All, FolderView::All, Some("  "), 0, 10)?.total, 1);

        db.conn().execute("DELETE FROM received_mail", [])?;
        let left: i64 = db.conn().query_row("SELECT count(*) FROM mail_recipients", [], |r| r.get(0))?;
        assert_eq!(left, 0);
        Ok(())
    }

    #[test]
    fn 同一封邮件里只差大小写的收件地址不会让保存失败() -> Result<()> {
        // 正常流程里地址已经统一小写、去过重；这里绕过它直接写，确认索引表自己也扛得住。
        // 重新保存走的是"冲突后更新"那一支，触发器里的写法在这一支上必须照样生效。
        let db = memory_store();
        let a = add(&db, "a@example.test");
        let mut mail = message(FolderKind::Inbox, "1", 1);
        mail.recipients = vec![to("Alias@iCloud.com"), to("alias@icloud.com"), to("other@example.test")];
        db.save_mail_page(&a, "r1", "src", &[mail.clone()])?;
        db.save_mail_page(&a, "r2", "src", &[mail.clone()])?;
        mail.recipients.reverse();
        db.save_mail_page(&a, "r3", "src", &[mail])?;

        let indexed: i64 = db.conn().query_row("SELECT count(*) FROM mail_recipients", [], |r| r.get(0))?;
        assert_eq!(indexed, 2);
        assert_eq!(db.mail_list_for(&MailScope::All, FolderView::All, Some("ALIAS@icloud.com"), 0, 10)?.total, 1);
        Ok(())
    }

    #[test]
    fn 从第十版升级后旧邮件保留并等待补齐收件人() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("freemail-v10-{:x}", getrandom::u64().unwrap()));
        std::fs::create_dir(&dir)?;
        let path = dir.join("test.db");
        let keys = MemoryKeyStore::default();
        let cipher = Cipher::load_or_create(&keys)?;
        {
            // 第十版的库：一个账号、一封没有收件人信息的邮件
            let mut old = Connection::open(&path)?;
            old.pragma_update(None, "foreign_keys", true)?;
            crate::store::migrate(&mut old, &crate::store::MIGRATIONS[..10])?;
            old.execute("INSERT INTO accounts (id,email,provider,auth_kind,state,created_at,updated_at) VALUES(1,'old@example.test','microsoft','oauth2','ok',1,1)", [])?;
            let body = cipher.seal(
                &content_context(1, "INBOX", "imap:7:42", "fixture"),
                &serde_json::to_vec(&("旧正文", None::<String>, true, Vec::<crate::receive::InlineImage>::new())).unwrap(),
            )?;
            old.execute(
                "INSERT INTO received_mail(account_id,folder,kind,remote_id,subject,sender,received_at,seen,body_nonce,body_ciphertext,round,source_key)
                 VALUES(1,'INBOX','inbox','imap:7:42','主题','s@example.test',5,0,?1,?2,'r','fixture')",
                params![body.nonce, body.ciphertext],
            )?;
        }

        let store = Store::open(&path, Cipher::load_or_create(&keys)?)?;
        let version: i64 = store.conn().pragma_query_value(None, "user_version", |r| r.get(0))?;
        assert_eq!(version as usize, crate::store::MIGRATIONS.len());

        // 旧邮件还在、还能读，只是不知道收件人，按收件地址查不到它
        let id = mail_id(&store, "imap:7:42");
        assert_eq!(store.mail_body(id)?, "旧正文");
        let row = &store.mail_list(&MailScope::All, FolderView::All, 0, 10)?.items[0];
        assert!(row.recipients.is_none());
        assert!(store.mail_states(1, "fixture", "INBOX")?[0].stale);
        let by_alias = |store: &Store| {
            store
                .mail_list_for(&MailScope::All, FolderView::All, Some("alias@icloud.com"), 0, 10)
                .map(|page| page.total)
        };
        assert_eq!(by_alias(&store)?, 0);

        // 增量同步把它重新下载一次之后：行号不变，收件人补上，不再需要补
        store.queue_seen(&[id], true)?;
        let account = store.get_account(1)?;
        let refreshed = FetchedMail {
            folder: "INBOX".into(),
            remote_id: "imap:7:42".into(),
            recipients: vec![to("alias@icloud.com")],
            ..message(FolderKind::Inbox, "x", 5)
        };
        store.save_mail_page(&account, "r2", "fixture", &[refreshed])?;
        assert_eq!(mail_id(&store, "imap:7:42"), id);
        assert_eq!(by_alias(&store)?, 1);
        let state = &store.mail_states(1, "fixture", "INBOX")?[0];
        assert!(!state.stale);
        // 补齐时服务器给的仍是未读，但本机没写回的已读不被冲掉
        assert!(state.seen && state.pending);
        drop(store);

        // 重启后仍然查得到
        let store = Store::open(&path, Cipher::load_or_create(&keys)?)?;
        assert_eq!(by_alias(&store)?, 1);
        drop(store);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
}
