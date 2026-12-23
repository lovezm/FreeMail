use std::collections::{BTreeSet, HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params};

use super::Store;
use crate::alias::AddressMatch;
use crate::model::{Account, now_ms};
use crate::receive::{
    FetchedMail, FolderKind, FolderState, FolderView, LocalState, MailContent, MailFilter, MailLocator, MailPage, MailRow,
    MailScope, ReceiveFolders, ReceiveSettings, SyncPlan, Wanted, normalize_sender_address,
};
use crate::secrets::Sealed;
use crate::verification::{self, Verification};
use crate::{Error, Result};

pub(super) const SETTINGS_CONTEXT: &[u8] = b"freemail:receive-settings:1";

pub(super) fn body_context(account_id: i64, folder: &str, remote_id: &str) -> Vec<u8> {
    // 长度前缀避免文件夹名与远端标识发生分隔符歧义。
    format!(
        "mail-body:{account_id}:{}:{folder}{remote_id}",
        folder.len()
    )
    .into_bytes()
}

// 与旧文本、其他账号、文件夹、远端标识及收取端点作密码学上的区分。
pub(super) fn content_context(account_id: i64, folder: &str, remote: &str, source: &str) -> Vec<u8> {
    let mut ctx = format!("mail-content-v2:{}:{source}:", source.len()).into_bytes();
    ctx.extend(body_context(account_id, folder, remote));
    ctx
}

/// 识别结果的关联数据：和账号、文件夹、远端标识绑在一起，挪到别的邮件上解不开。
pub(super) fn verification_context(account_id: i64, folder: &str, remote_id: &str) -> Vec<u8> {
    let mut ctx = b"mail-verification:1:".to_vec();
    ctx.extend(body_context(account_id, folder, remote_id));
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

/// 邮件列表一行要取的列，顺序和 `sealed_row` 对应。
/// 搜索内容最多这么多个字；批量筛选最多这么多个收件地址。
const SEARCH_TEXT: usize = 200;
const SEARCH_ADDRESSES: usize = 5000;
/// 取码表一次最多查这么多个邮箱（和批量筛选收件地址的上限一样）。前端 src/features/mail/codeTable.ts 有一份同样的
const LATEST_ACCOUNTS: usize = 5000;
/// 取码表的起点最早只能是这么久以前：它只用来看刚到的验证码，窗口再大就要扫很多旧邮件。前端有一份同样的
const LATEST_LOOKBACK_MS: i64 = 7 * 24 * 60 * 60 * 1000;
const MAIL_ROW_COLUMNS: &str = "m.id,m.account_id,a.email,m.folder,m.subject,m.sender,m.received_at,m.seen,m.kind,m.recipients,m.remote_id,m.verification,m.attachment_count";

/// 一封还没识别过验证码的旧邮件，连同解开正文要用的东西。
struct Unscanned {
    id: i64,
    account_id: i64,
    folder: String,
    remote_id: String,
    sent: bool,
    subject: String,
    sealed: Sealed,
    source: Option<String>,
}

/// 列表里的一行，识别结果还是密文。解开它要用到远端标识。
struct SealedRow {
    row: MailRow,
    remote_id: String,
    verification: Option<String>,
}

fn sealed_row(r: &rusqlite::Row) -> rusqlite::Result<SealedRow> {
    let row = MailRow {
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
        code: None,
        link: None,
        attachment_count: r.get::<_, Option<i64>>(12)?.and_then(|n| u32::try_from(n).ok()),
    };
    Ok(SealedRow { row, remote_id: r.get(10)?, verification: r.get(11)? })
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
        if !crate::receive::AUTO_INTERVAL_MINUTES.contains(&settings.auto_interval_minutes) {
            return Err(Error::Invalid("自动收取的间隔必须在 1 分钟到 24 小时之间".into()));
        }
        if settings.history_days > crate::receive::HISTORY_DAYS_MAX {
            return Err(Error::Invalid("只收最近多少天的邮件：请填 0（不限）到 36500 之间".into()));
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
        let verifications = messages
            .iter()
            .map(|m| {
                // 自己发出去的邮件里没有要用的验证码
                let found = match m.kind {
                    FolderKind::Sent => Verification::default(),
                    _ => verification::detect(&m.subject, &m.body, m.html.as_deref()),
                };
                self.seal_verification(account.id, &m.folder, &m.remote_id, &found)
            })
            .collect::<Result<Vec<_>>>()?;
        let attachments = messages
            .iter()
            .map(|m| self.seal_attachments(account.id, &m.folder, &m.remote_id, m.attachments.as_ref()))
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
                "INSERT INTO received_mail(account_id,folder,remote_id,subject,sender,received_at,seen,body_nonce,body_ciphertext,round,kind,source_key,recipients,verification_kind,verification,attachment_count,attachments)
                 SELECT ?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17
                 WHERE NOT EXISTS (SELECT 1 FROM local_mail_deletions
                     WHERE account_id=?1 AND source_key=?12 AND folder=?2 AND remote_id=?3)
                 ON CONFLICT(account_id,folder,remote_id) DO UPDATE SET subject=excluded.subject,
                 sender=excluded.sender,received_at=excluded.received_at,
                 -- 本机改过已读、还没写回服务器时，服务器给的仍是旧状态，不能用它覆盖本机
                 seen=CASE WHEN EXISTS (SELECT 1 FROM mail_pending_ops p WHERE p.mail_id=received_mail.id)
                      THEN received_mail.seen ELSE excluded.seen END,
                 body_nonce=excluded.body_nonce,
                 body_ciphertext=excluded.body_ciphertext,round=excluded.round,kind=excluded.kind,
                 recipients=excluded.recipients,
                 verification_kind=excluded.verification_kind,verification=excluded.verification,
                 -- 这一次没取到清单（例如 Graph 列附件失败）时留着已知的。同一身份的邮件内容不会变
                 attachment_count=coalesce(excluded.attachment_count, received_mail.attachment_count),
                 attachments=CASE WHEN excluded.attachment_count IS NULL THEN received_mail.attachments ELSE excluded.attachments END")?;
            for ((((m, sealed), recipients), (found, verification)), (attachment_count, attachments)) in
                messages.iter().zip(encrypted).zip(recipients).zip(verifications).zip(attachments)
            {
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
                    found,
                    verification,
                    attachment_count,
                    attachments,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// 把识别结果变成要写进库里的两列：认出了哪几样（见升级脚本 0012），以及加密后的内容。
    fn seal_verification(
        &self,
        account_id: i64,
        folder: &str,
        remote_id: &str,
        found: &Verification,
    ) -> Result<(i64, Option<String>)> {
        let kind = i64::from(found.code.is_some()) | i64::from(found.link.is_some()) << 1;
        if kind == 0 {
            return Ok((0, None));
        }
        let plain = serde_json::to_vec(found).map_err(|_| Error::Crypto)?;
        let sealed = self.cipher.seal(&verification_context(account_id, folder, remote_id), &plain)?;
        Ok((kind, Some(sealed.to_text())))
    }

    /// 解开一行的识别结果。解不开时当作什么都没认出：列表不该因为一行坏数据打不开。
    fn reveal(&self, sealed: SealedRow) -> MailRow {
        let SealedRow { mut row, remote_id, verification } = sealed;
        let found = verification
            .as_deref()
            .and_then(Sealed::from_text)
            .and_then(|sealed| self.cipher.open(&verification_context(row.account_id, &row.folder, &remote_id), &sealed).ok())
            .and_then(|plain| serde_json::from_slice::<Verification>(&plain).ok());
        if let Some(found) = found {
            row.code = found.code;
            row.link = found.link;
        }
        row
    }

    /// 给升级前收下来的旧邮件补上识别结果，一次最多处理 `limit` 封，从新到旧。
    /// 返回这次处理了几封；返回 0 说明已经全部补完。
    pub(crate) fn scan_verifications(&self, limit: usize) -> Result<usize> {
        let pending = self.unscanned_mail(limit)?;
        // 解密和识别不占着数据库
        let found = self.detect_unscanned(&pending)?;
        self.record_scanned(&pending, found)?;
        Ok(pending.len())
    }

    /// 还没识别过的邮件，从新到旧取最多 `limit` 封。
    fn unscanned_mail(&self, limit: usize) -> Result<Vec<Unscanned>> {
        let conn = self.conn();
        let mut statement = conn.prepare_cached(
            "SELECT id,account_id,folder,remote_id,kind,subject,body_nonce,body_ciphertext,source_key
             FROM received_mail WHERE verification_kind IS NULL ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = statement.query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |r| {
            Ok(Unscanned {
                id: r.get(0)?,
                account_id: r.get(1)?,
                folder: r.get(2)?,
                remote_id: r.get(3)?,
                sent: r.get::<_, String>(4)? == "sent",
                subject: r.get(5)?,
                sealed: Sealed { nonce: r.get(6)?, ciphertext: r.get(7)? },
                source: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// 逐封解开正文、识别，给出要写回的两列。
    fn detect_unscanned(&self, pending: &[Unscanned]) -> Result<Vec<(i64, Option<String>)>> {
        pending
            .iter()
            .map(|p| {
                let found = if p.sent {
                    Verification::default()
                } else {
                    // 正文解不开的邮件也记成"没有"，否则每次启动都会重来
                    self.open_content(p.account_id, &p.folder, &p.remote_id, &p.sealed, p.source.as_deref())
                        .map(|content| verification::detect(&p.subject, &content.text, content.html.as_deref()))
                        .unwrap_or_default()
                };
                self.seal_verification(p.account_id, &p.folder, &p.remote_id, &found)
            })
            .collect()
    }

    /// 把识别结果写回去。读出来之后又被重新收下来的邮件已经带着新的结果，不去动它。
    fn record_scanned(&self, pending: &[Unscanned], found: Vec<(i64, Option<String>)>) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        {
            let mut statement = tx.prepare_cached(
                "UPDATE received_mail SET verification_kind=?2,verification=?3 WHERE id=?1 AND verification_kind IS NULL",
            )?;
            for (p, (kind, sealed)) in pending.iter().zip(found) {
                statement.execute(params![p.id, kind, sealed])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// 目前最大的邮件编号；一封都没有时是 0。
    pub fn last_mail_id(&self) -> Result<i64> {
        Ok(self.conn().query_row("SELECT coalesce(max(id),0) FROM received_mail", [], |r| r.get(0))?)
    }

    // 只有成功遍历本次指定的每个远端文件夹后才对账；限流、断线或退出均保留未遍历的旧邮件。
    /// 全量收取结束：这一轮没再出现的旧邮件说明服务器上已经没有了，删掉。
    ///
    /// 只收了 `since` 以后的邮件时，更早的那些这一轮本来就不会出现，留着不动。
    /// 服务器按天、按它自己的时区比日期，所以边界上多留两天，宁可留着也不误删。
    pub(crate) fn finish_mail_round(
        &self,
        account: &Account,
        round: &str,
        folders: ReceiveFolders,
        since: Option<i64>,
    ) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        check_owner(&tx, account)?;
        let keep_before = since.map(|since| since + 2 * 86_400_000);
        tx.execute(
            "DELETE FROM received_mail WHERE account_id=?1 AND round<>?2 AND (kind='sent')=?3
               AND (?4 IS NULL OR received_at >= ?4)",
            params![account.id, round, folders == ReceiveFolders::Sent, keep_before],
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

    /// 与 `mail_list` 相同；给出 `recipient` 时只返回邮件头里有这个收件地址（或它的加号变体，
    /// `*@域名` 是这个域名下的任何地址）的邮件：收件人、抄送或投递地址，不分大小写。旧缓存不知道收件人，不会被选中。
    pub fn mail_list_for(
        &self,
        scope: &MailScope,
        folder: FolderView,
        recipient: Option<&str>,
        offset: usize,
        limit: usize,
    ) -> Result<MailPage> {
        self.mail_search(scope, folder, &MailFilter { recipient, ..MailFilter::default() }, offset, limit)
    }

    /// 按范围、文件夹和附加条件查邮件，从新到旧。
    pub fn mail_search(
        &self,
        scope: &MailScope,
        folder: FolderView,
        filter: &MailFilter,
        offset: usize,
        limit: usize,
    ) -> Result<MailPage> {
        if !(1..=200).contains(&limit) {
            return Err(Error::Invalid("每页可查看 1 到 200 封邮件".into()));
        }
        let (scope_filter, arg) = scope_clause(scope);
        let kind_filter = kind_clause(folder);
        // 空白当作没有给出这个条件
        fn given(text: Option<&str>) -> Option<&str> {
            text.map(str::trim).filter(|text| !text.is_empty())
        }
        // 收件地址：完整地址连同它的加号变体，或者 `*@域名` 整个域名
        let rule = given(filter.recipient).and_then(AddressMatch::parse);
        let (recipient, recipient_like) = rule.as_ref().map(AddressMatch::sql_args).unwrap_or_default();
        let recipient_filter = match rule {
            // 完整地址和加号变体的开头是定的，按收件地址索引直接找到这些邮件
            Some(AddressMatch::Exact(_)) => {
                "m.id IN (SELECT mail_id FROM mail_recipients WHERE address=?2 OR address LIKE ?11 ESCAPE '\\')"
            }
            // 整个域名的 LIKE 用不上地址索引：逐封看范围内邮件自己的收件地址，不扫全库
            Some(AddressMatch::Domain(_)) => {
                "?2 IS NULL AND EXISTS (SELECT 1 FROM mail_recipients r WHERE r.mail_id=m.id AND r.address LIKE ?11 ESCAPE '\\')"
            }
            None => "?2 IS NULL AND ?11 IS NULL",
        };
        // 数据库自带的 lower 只管英文字母，要找的文字也只把英文字母转成小写，两边才对得上
        let sender = given(filter.sender).map(str::to_ascii_lowercase);
        let subject = given(filter.subject).map(str::to_ascii_lowercase);
        let has = filter.has.map(wanted_bits);
        let terms = match given(filter.text) {
            None => None,
            Some(text) => {
                if text.chars().count() > SEARCH_TEXT {
                    return Err(Error::Invalid(format!("搜索内容最多 {SEARCH_TEXT} 个字")));
                }
                let terms: BTreeSet<String> = text.split_whitespace().map(str::to_ascii_lowercase).collect();
                Some(serde_json::json!(terms).to_string())
            }
        };
        // 发件地址：看原文校验（不先去空白，和界面的判断一致），只写空白等于不筛选。报错不回显请求里的值。
        // 下面的条件（发件人整个等于这个地址，或者以「 <这个地址>」结尾）和 receive::sender_address 逐字对应，改一边要改另一边
        let sender_address = match filter.sender_address {
            Some(text) if !text.trim().is_empty() => Some(
                normalize_sender_address(text)
                    .ok_or_else(|| Error::Invalid("发件地址格式不对，要是一个完整的邮箱地址".into()))?,
            ),
            _ => None,
        };
        let addresses: BTreeSet<String> =
            filter.addresses.iter().map(|address| address.trim().to_lowercase()).filter(|address| !address.is_empty()).collect();
        if addresses.len() > SEARCH_ADDRESSES {
            return Err(Error::Invalid(format!("一次最多按 {SEARCH_ADDRESSES} 个收件地址筛选")));
        }
        let addresses = (!addresses.is_empty()).then(|| serde_json::json!(addresses).to_string());
        let unseen = filter.unseen.then_some(1);
        let base = format!(
            " FROM received_mail m JOIN accounts a ON a.id=m.account_id WHERE {scope_filter} AND {kind_filter} AND {recipient_filter}
              AND (?3 IS NULL OR instr(lower(m.sender), ?3) > 0)
              AND (?4 IS NULL OR instr(lower(m.subject), ?4) > 0)
              AND (?5 IS NULL OR m.received_at > ?5)
              AND (?6 IS NULL OR m.id > ?6)
              AND (?7 IS NULL OR (m.verification_kind & ?7) <> 0)
              AND (?8 IS NULL OR NOT EXISTS (SELECT 1 FROM json_each(?8) term
                     WHERE instr(lower(m.sender), term.value) = 0 AND instr(lower(m.subject), term.value) = 0
                       AND instr(lower(a.email), term.value) = 0
                       AND NOT EXISTS (SELECT 1 FROM mail_recipients r
                                       WHERE r.mail_id = m.id AND instr(lower(r.address), term.value) > 0)))
              AND (?9 IS NULL OR lower(a.email) IN (SELECT value FROM json_each(?9))
                     OR m.id IN (SELECT mail_id FROM mail_recipients WHERE address IN (SELECT value FROM json_each(?9))))
              AND (?10 IS NULL OR m.seen = 0)
              AND (?12 IS NULL OR lower(m.sender) = ?12
                     OR (length(m.sender) >= length(?12) + 3
                         AND substr(lower(m.sender), -(length(?12) + 3)) = ' <' || ?12 || '>')){}",
            // 条件只由布尔值决定、是写死的文字，没有注入的可能；直接写进去才用得上"有附件"的部分索引
            if filter.attachments { " AND m.attachment_count > 0" } else { "" }
        );
        let sealed: Vec<SealedRow>;
        let total: u32;
        {
            let conn = self.conn();
            total = conn.query_row(
                &format!("SELECT count(*){base}"),
                params![
                    arg,
                    recipient,
                    sender,
                    subject,
                    filter.after,
                    filter.newer_than,
                    has,
                    terms,
                    addresses,
                    unseen,
                    recipient_like,
                    sender_address
                ],
                |r| r.get(0),
            )?;
            let sql = format!(
                "SELECT {MAIL_ROW_COLUMNS}{base}
                 ORDER BY m.received_at DESC,m.id DESC LIMIT ?13 OFFSET ?14"
            );
            let mut stmt = conn.prepare_cached(&sql)?;
            sealed = stmt
                .query_map(
                    params![
                        arg,
                        recipient,
                        sender,
                        subject,
                        filter.after,
                        filter.newer_than,
                        has,
                        terms,
                        addresses,
                        unseen,
                        recipient_like,
                        sender_address,
                        limit as i64,
                        i64::try_from(offset).unwrap_or(i64::MAX)
                    ],
                    sealed_row,
                )?
                .collect::<rusqlite::Result<_>>()?;
        }
        Ok(MailPage { total: total as usize, items: sealed.into_iter().map(|row| self.reveal(row)).collect() })
    }

    /// 按编号取一封邮件的列表信息，但只在它属于 `account_id` 时才给。
    /// 给出 `recipient` 时还要求这封邮件是收进来的、寄给这个地址的（规则和 `mail_search` 一样：认加号变体和 `*@域名`），
    /// 已发送的不给：别名只管收进来的邮件。
    pub fn mail_row_for(&self, account_id: i64, recipient: Option<&str>, id: i64) -> Result<Option<MailRow>> {
        let (recipient, recipient_like) = recipient.and_then(AddressMatch::parse).map(|rule| rule.sql_args()).unwrap_or_default();
        let sealed = self
            .conn()
            .query_row(
                &format!(
                    "SELECT {MAIL_ROW_COLUMNS} FROM received_mail m JOIN accounts a ON a.id=m.account_id
                     WHERE m.id=?1 AND m.account_id=?2
                       AND ((?3 IS NULL AND ?4 IS NULL)
                            OR (m.kind <> 'sent' AND EXISTS (SELECT 1 FROM mail_recipients r
                                WHERE r.mail_id=m.id AND (r.address=?3 OR r.address LIKE ?4 ESCAPE '\\'))))"
                ),
                params![id, account_id, recipient, recipient_like],
                sealed_row,
            )
            .optional()?;
        Ok(sealed.map(|row| self.reveal(row)))
    }

    /// 取码表：这些邮箱各自最新的一封验证码（或验证链接）邮件，从新到旧。
    ///
    /// 只看收件箱和垃圾箱、邮件时间不早于 `since` 的；`want` 定要认出了验证码的、认出了验证链接的，还是有一样就行。
    /// 每个邮箱最多一行，没有符合的邮箱不返回；重复的编号只算一次，不存在的编号不算错。
    /// 每个邮箱按收件邮箱加时间的索引（received_mail_by_account_time）从新往旧找，找到第一封符合的就停，
    /// 不碰别的邮箱的邮件，也不看窗口以前的邮件。编号最多 5000 个，起点不能早于 7 天前；报错不回显传入的值
    pub fn latest_verifications(&self, ids: &[i64], since: i64, want: Wanted) -> Result<Vec<MailRow>> {
        let ids: BTreeSet<i64> = ids.iter().copied().collect();
        if ids.len() > LATEST_ACCOUNTS {
            return Err(Error::Invalid(format!("取码表一次最多查 {LATEST_ACCOUNTS} 个邮箱")));
        }
        if since < now_ms().saturating_sub(LATEST_LOOKBACK_MS) {
            return Err(Error::Invalid("取码表最多只看最近 7 天收到的邮件".into()));
        }
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let sealed: Vec<SealedRow> = {
            let conn = self.conn();
            let mut stmt = conn.prepare_cached(&latest_verifications_sql())?;
            stmt.query_map(params![serde_json::json!(ids).to_string(), since, wanted_bits(want)], sealed_row)?
                .collect::<rusqlite::Result<_>>()?
        };
        Ok(sealed.into_iter().map(|row| self.reveal(row)).collect())
    }

    pub fn mail_body(&self, id: i64) -> Result<String> {
        Ok(self.mail_content(id)?.text)
    }

    pub fn mail_content(&self, id: i64) -> Result<MailContent> {
        let (aid, folder, remote, sealed, source): (i64, String, String, _, Option<String>) = self.conn().query_row(
            "SELECT account_id, folder, remote_id, body_nonce, body_ciphertext, source_key FROM received_mail WHERE id=?1",
            [id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,Sealed { nonce:r.get(3)?,ciphertext:r.get(4)? },r.get(5)?))
        ).optional()?.ok_or(Error::NotFound)?;
        self.open_content(aid, &folder, &remote, &sealed, source.as_deref())
    }

    /// 解开一封邮件的正文。`source` 为空的是很早的版本存下的纯文本。
    fn open_content(
        &self,
        aid: i64,
        folder: &str,
        remote: &str,
        sealed: &Sealed,
        source: Option<&str>,
    ) -> Result<MailContent> {
        if let Some(source) = source {
            let payload = self
                .cipher
                .open(&content_context(aid, folder, remote, source), sealed)?;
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
                .open(&body_context(aid, folder, remote), sealed)?;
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

    /// 这个文件夹上次照常对完账时的状态，连同当时的"只收最近多少天"。
    pub(crate) fn folder_state(&self, account_id: i64, source: &str, folder: &str) -> Result<Option<(FolderState, u32)>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT uid_validity, uid_next, message_count, mod_seq, history_days FROM mail_folder_state
                 WHERE account_id=?1 AND source_key=?2 AND folder=?3",
                params![account_id, source, folder],
                |r| {
                    Ok((
                        FolderState {
                            validity: r.get(0)?,
                            uid_next: r.get(1)?,
                            exists: r.get(2)?,
                            mod_seq: r.get::<_, Option<i64>>(3)?.and_then(|v| u64::try_from(v).ok()),
                        },
                        r.get(4)?,
                    ))
                },
            )
            .optional()?)
    }

    /// 照常对完账、新邮件也下载完了：记下这时的文件夹状态。
    pub(crate) fn save_folder_state(
        &self,
        account_id: i64,
        source: &str,
        folder: &str,
        state: &FolderState,
        history_days: u32,
    ) -> Result<()> {
        // 超出范围的 HIGHESTMODSEQ 当成没有：宁可下次照常对账
        let mod_seq = state.mod_seq.and_then(|v| i64::try_from(v).ok());
        self.conn().execute(
            "INSERT INTO mail_folder_state(account_id, source_key, folder, uid_validity, uid_next, message_count, mod_seq, history_days, updated_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)
             ON CONFLICT(account_id, source_key, folder) DO UPDATE SET uid_validity=excluded.uid_validity,
               uid_next=excluded.uid_next, message_count=excluded.message_count, mod_seq=excluded.mod_seq,
               history_days=excluded.history_days, updated_at=excluded.updated_at",
            params![account_id, source, folder, state.validity, state.uid_next, state.exists, mod_seq, history_days, now_ms()],
        )?;
        Ok(())
    }

    /// 忘掉这个邮箱所有文件夹的状态，下一轮照常对账。全量收取以后用。
    pub(crate) fn clear_folder_states(&self, account_id: i64) -> Result<()> {
        self.conn().execute("DELETE FROM mail_folder_state WHERE account_id=?1", [account_id])?;
        Ok(())
    }

    /// 这个文件夹里还有没有缺内容（收件人）、等着重新下载补齐的旧缓存。
    pub(crate) fn has_stale_mail(&self, account_id: i64, source: &str, folder: &str) -> Result<bool> {
        Ok(self.conn().query_row(
            "SELECT EXISTS (SELECT 1 FROM received_mail WHERE account_id=?1 AND source_key=?2 AND folder=?3 AND recipients IS NULL)",
            params![account_id, source, folder],
            |r| r.get(0),
        )?)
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

    /// 各邮箱的新邮件数：上次点开以后才收下来、还没读的（不含已发送）。
    ///
    /// 邮件时间早于点开前一天的不算：那是补收的老邮件（比如把"只收最近"改长了），不是新到的。
    /// 留一天是因为服务器和本机的钟可能对不齐。还没收完第一次的邮箱不算。
    pub fn mail_fresh_counts(&self) -> Result<HashMap<i64, u32>> {
        let conn = self.conn();
        let mut stmt = conn.prepare_cached(
            "SELECT m.account_id, min(count(*),4294967295) FROM received_mail m JOIN accounts a ON a.id=m.account_id
             WHERE m.seen=0 AND m.kind<>'sent' AND a.viewed_mail_id IS NOT NULL
               AND m.id > a.viewed_mail_id AND m.received_at > a.viewed_at - 86400000
             GROUP BY m.account_id",
        )?;
        Ok(stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// 点开了这些邮箱：到现在为止收到的都不再算新邮件。还没收完第一次的邮箱不动。
    pub(crate) fn mark_accounts_viewed(&self, ids: &[i64]) -> Result<usize> {
        Ok(self.conn().execute(
            "UPDATE accounts SET viewed_mail_id = (SELECT coalesce(max(id), 0) FROM received_mail), viewed_at = ?2
             WHERE id IN (SELECT value FROM json_each(?1)) AND viewed_mail_id IS NOT NULL",
            params![serde_json::json!(ids).to_string(), now_ms()],
        )?)
    }

    /// 一个邮箱第一次收取成功：收下来的都是积压，从这里开始算新邮件。以后再收不动。
    pub(crate) fn start_counting_fresh(&self, account_id: i64) -> Result<()> {
        self.conn().execute(
            "UPDATE accounts SET viewed_mail_id = (SELECT coalesce(max(id), 0) FROM received_mail), viewed_at = ?2
             WHERE id = ?1 AND viewed_mail_id IS NULL",
            params![account_id, now_ms()],
        )?;
        Ok(())
    }

    /// 范围和文件夹里所有未读邮件的行号。文件夹选"全部"时不含已发送。
    pub(crate) fn unread_mail_ids(&self, scope: &MailScope, folder: FolderView) -> Result<Vec<i64>> {
        let (scope_filter, arg) = scope_clause(scope);
        let sql = format!(
            "SELECT m.id FROM received_mail m JOIN accounts a ON a.id=m.account_id
             WHERE {scope_filter} AND {} AND m.seen=0 ORDER BY m.id",
            kind_clause(folder)
        );
        let conn = self.conn();
        let mut stmt = conn.prepare(&sql)?;
        Ok(stmt.query_map([arg], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn mail_unread_counts(&self) -> Result<HashMap<i64, u32>> {
        let conn = self.conn();
        let mut stmt = conn.prepare_cached("SELECT account_id, min(count(*),4294967295) FROM received_mail WHERE seen=0 AND kind<>'sent' GROUP BY account_id")?;
        Ok(stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }
}

/// 范围的 WHERE 片段和它的参数（`?1`）。片段完全由枚举确定；账号集合通过参数一次性传递，
/// 不受 IN 占位符数量限制。`m` 是 received_mail，`a` 是它连上的 accounts。
fn scope_clause(scope: &MailScope) -> (&'static str, Option<String>) {
    match scope {
        MailScope::All => ("?1 IS NULL", None),
        MailScope::Accounts { ids } => {
            ("m.account_id IN (SELECT value FROM json_each(?1))", Some(serde_json::json!(ids).to_string()))
        }
        MailScope::Group { group_id } => ("a.group_id IS CAST(?1 AS INTEGER)", group_id.map(|id| id.to_string())),
    }
}

/// 取码表的查询：?1 是邮箱编号的 JSON 数组，?2 是起点，?3 是 `wanted_bits`。
/// 里面那层的 m 遮住外面的 m，好照搬 kind_clause；每个编号取一封（没有时是空值，IN 不认空值）
fn latest_verifications_sql() -> String {
    format!(
        "SELECT {MAIL_ROW_COLUMNS} FROM received_mail m JOIN accounts a ON a.id=m.account_id
         WHERE m.id IN (SELECT (SELECT m.id FROM received_mail m
                                WHERE m.account_id=j.value AND m.received_at>=?2 AND {}
                                  AND (m.verification_kind & ?3) <> 0
                                ORDER BY m.received_at DESC, m.id DESC LIMIT 1)
                        FROM json_each(?1) j)
         ORDER BY m.received_at DESC, m.id DESC",
        kind_clause(FolderView::All)
    )
}

/// 要哪一样换成和 `verification_kind` 按位比的数（见升级脚本 0012）：两样都有的邮件，要哪一样都算
fn wanted_bits(wanted: Wanted) -> i64 {
    match wanted {
        Wanted::Code => 1,
        Wanted::Link => 2,
        Wanted::Any => 3,
    }
}

fn kind_clause(folder: FolderView) -> &'static str {
    match folder {
        FolderView::All => "m.kind IN ('inbox','junk')",
        FolderView::Inbox => "m.kind='inbox'",
        FolderView::Junk => "m.kind='junk'",
        FolderView::Sent => "m.kind='sent'",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::NewAccount,
        receive::MailQuery,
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
            attachments: None,
        }
    }
    #[test]
    fn 新邮件只算点开以后收下来的而且不算补收的老邮件() -> Result<()> {
        let db = memory_store();
        let a = add(&db, "fresh@example.test");
        let b = add(&db, "never@example.test");
        let now = now_ms();
        let day = 86_400_000;
        // 第一次收取：积压
        db.save_mail_page(&a, "r1", "fixture", &[message(FolderKind::Inbox, "old-1", now - 30 * day), message(FolderKind::Inbox, "old-2", now - day)])?;
        assert!(db.mail_fresh_counts()?.is_empty(), "还没收完第一次不算");
        db.mark_accounts_viewed(&[a.id])?;
        assert!(db.mail_fresh_counts()?.is_empty(), "还没收完第一次时点开也不定起点");
        db.start_counting_fresh(a.id)?;
        assert!(db.mail_fresh_counts()?.is_empty(), "第一次收下来的都是积压");

        // 之后新到的两封未读、一封已读、一封已发送
        let mut read = message(FolderKind::Inbox, "new-read", now);
        read.seen = true;
        db.save_mail_page(&a, "r2", "fixture", &[
            message(FolderKind::Inbox, "new-1", now),
            message(FolderKind::Junk, "new-2", now),
            read,
            message(FolderKind::Sent, "sent", now),
            // 补收的老邮件：行号是新的，邮件时间早
            message(FolderKind::Inbox, "backfill", now - 400 * day),
        ])?;
        assert_eq!(db.mail_fresh_counts()?.get(&a.id), Some(&2));
        assert_eq!(db.mail_unread_counts()?.get(&a.id), Some(&5), "未读数照旧算全部");
        // 再收一次不会把起点挪走
        db.start_counting_fresh(a.id)?;
        assert_eq!(db.mail_fresh_counts()?.get(&a.id), Some(&2));

        // 点开以后清零，之后再到的才算
        db.mark_accounts_viewed(&[a.id, b.id])?;
        assert!(db.mail_fresh_counts()?.is_empty());
        db.save_mail_page(&a, "r3", "fixture", &[message(FolderKind::Inbox, "new-3", now)])?;
        assert_eq!(db.mail_fresh_counts()?.get(&a.id), Some(&1));
        // 另一个邮箱从没收过：点开也不会让它第一次收下来的积压算成新邮件
        db.save_mail_page(&b, "r1", "fixture", &[message(FolderKind::Inbox, "b-old", now)])?;
        assert_eq!(db.mail_fresh_counts()?.get(&b.id), None);

        // 全部标为已读要找的行号：范围和文件夹都算上，不含已发送
        let scope = MailScope::Accounts { ids: vec![a.id] };
        assert_eq!(db.unread_mail_ids(&scope, FolderView::All)?.len(), 6);
        assert_eq!(db.unread_mail_ids(&scope, FolderView::Junk)?.len(), 1);
        assert_eq!(db.unread_mail_ids(&MailScope::All, FolderView::Inbox)?.len(), 6);
        Ok(())
    }

    #[test]
    fn 从第十四版升级后已有的邮件都不算新邮件() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("freemail-v14-{:x}", getrandom::u64().unwrap()));
        std::fs::create_dir(&dir)?;
        let path = dir.join("test.db");
        let keys = MemoryKeyStore::default();
        {
            let mut old = Connection::open(&path)?;
            old.pragma_update(None, "foreign_keys", true)?;
            crate::store::migrate(&mut old, &crate::store::MIGRATIONS[..14])?;
            old.execute("INSERT INTO accounts (id,email,provider,auth_kind,state,created_at,updated_at) VALUES(1,'has@example.test','microsoft','oauth2','ok',1,1)", [])?;
            old.execute("INSERT INTO accounts (id,email,provider,auth_kind,state,created_at,updated_at) VALUES(2,'empty@example.test','microsoft','oauth2','ok',1,1)", [])?;
            // 升级前收下来的一封未读（正文是不是真的密文不要紧，这里不读）
            old.execute(
                "INSERT INTO received_mail (account_id,folder,kind,remote_id,subject,sender,received_at,seen,body_nonce,body_ciphertext,round)
                 VALUES(1,'inbox','inbox','r1','主题','a@example.test',?1,0,x'00',x'00','r')",
                [now_ms()],
            )?;
        }
        let store = Store::open(&path, Cipher::load_or_create(&keys)?)?;
        assert_eq!(store.mail_unread_counts()?.get(&1), Some(&1));
        assert!(store.mail_fresh_counts()?.is_empty(), "升级前就有的未读不算新邮件");
        let state: Vec<(Option<i64>, Option<i64>)> = store
            .conn()
            .prepare("SELECT viewed_mail_id, viewed_at FROM accounts ORDER BY id")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        assert!(state[0].0.is_some() && state[0].1.is_some_and(|at| (now_ms() - at).abs() < 5_000), "{state:?}");
        assert_eq!(state[1], (None, None), "没收过信的等第一次收完");
        // 升级以后新到的照常算
        let has = store.get_account(1)?;
        store.save_mail_page(&has, "r2", "fixture", &[message(FolderKind::Inbox, "after", now_ms())])?;
        assert_eq!(store.mail_fresh_counts()?.get(&1), Some(&1));
        Ok(())
    }

    #[test]
    fn 限了日期的全量收尾只删范围里没再出现的() -> Result<()> {
        let db = memory_store();
        let a = add(&db, "window@example.test");
        let day = 86_400_000;
        let since = 100 * day;
        db.save_mail_page(&a, "r1", "fixture", &[
            message(FolderKind::Inbox, "long-ago", 10 * day),
            // 边界上两天之内的也留着：服务器按天、按自己的时区比日期
            message(FolderKind::Inbox, "edge", since + day),
            message(FolderKind::Inbox, "gone", since + 5 * day),
            message(FolderKind::Inbox, "kept", since + 6 * day),
        ])?;
        db.save_mail_page(&a, "r2", "fixture", &[message(FolderKind::Inbox, "kept", since + 6 * day)])?;
        db.finish_mail_round(&a, "r2", ReceiveFolders::Incoming, Some(since))?;
        let scope = MailScope::Accounts { ids: vec![a.id] };
        let mut left: Vec<String> =
            db.mail_list(&scope, FolderView::All, 0, 50)?.items.into_iter().map(|m| m.subject).collect();
        left.sort();
        assert_eq!(left, ["edge", "kept", "long-ago"]);
        Ok(())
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
        db.finish_mail_round(&a, "retry", ReceiveFolders::Incoming, None)?;
        assert_eq!(db.mail_list(&only_a, FolderView::Junk, 0, 50)?.total, 0);
        assert_eq!(db.mail_list(&only_a, FolderView::Sent, 0, 50)?.total, 1);
        db.finish_mail_round(&a, "empty-sent", ReceiveFolders::Sent, None)?;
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
            db.finish_mail_round(&a, "r2", ReceiveFolders::Incoming, None)?;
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
        db.finish_mail_round(&a, "r2", ReceiveFolders::Incoming, None)?;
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
    fn 按别名筛选时认加号和整个域名() -> Result<()> {
        let db = memory_store();
        let a = add(&db, "owner@example.test");
        let messages: Vec<FetchedMail> = [
            ("1", "shop@catchall.example"),
            ("2", "bank+2fa@catchall.example"),
            ("3", "x@sub.catchall.example"),
            ("4", "x@catchall.example.evil"),
            ("5", "owner+news@example.test"),
            ("6", "owner@example.test"),
            ("7", "first_last@example.org"),
            ("8", "firstxlast@example.org"),
            ("9", "first_last+tag@example.org"),
            ("10", "firstxlast+tag@example.org"),
        ]
        .into_iter()
        .enumerate()
        .map(|(n, (uid, address))| {
            let mut mail = message(FolderKind::Inbox, uid, n as i64 + 1);
            mail.recipients = vec![to(address)];
            mail
        })
        .collect();
        db.save_mail_page(&a, "r", "src", &messages)?;
        let scope = MailScope::Accounts { ids: vec![a.id] };
        let subjects = |recipient: &str| -> Result<Vec<String>> {
            let mut found: Vec<String> =
                db.mail_list_for(&scope, FolderView::All, Some(recipient), 0, 50)?.items.into_iter().map(|row| row.subject).collect();
            found.sort();
            Ok(found)
        };
        // 整个域名：不认子域名，也不认只是开头相同的域名
        assert_eq!(subjects(" *@CatchAll.example ")?, ["1", "2"]);
        // 完整地址认加号变体
        assert_eq!(subjects("owner@example.test")?, ["5", "6"]);
        assert_eq!(subjects("owner+news@example.test")?, ["5"]);
        // 下划线不当通配符
        assert_eq!(subjects("first_last@example.org")?, ["7", "9"]);
        assert_eq!(subjects("*@example.org")?, ["10", "7", "8", "9"]);
        assert!(subjects("*@nowhere.example")?.is_empty());

        // 单封邮件按同样的规则判断
        let id_of = |subject: &str| db.mail_list(&scope, FolderView::All, 0, 50).unwrap().items.into_iter().find(|r| r.subject == subject).unwrap().id;
        assert!(db.mail_row_for(a.id, Some("*@catchall.example"), id_of("2"))?.is_some());
        assert!(db.mail_row_for(a.id, Some("*@catchall.example"), id_of("3"))?.is_none());
        assert!(db.mail_row_for(a.id, Some("owner@example.test"), id_of("5"))?.is_some());
        assert!(db.mail_row_for(a.id, Some("first_last@example.org"), id_of("8"))?.is_none());
        assert!(db.mail_row_for(a.id, Some("first_last@example.org"), id_of("10"))?.is_none());
        assert!(db.mail_row_for(a.id, Some("first_last@example.org"), id_of("9"))?.is_some());
        assert!(db.mail_row_for(a.id, None, id_of("8"))?.is_some());

        // 已发送的邮件：界面上按收件地址筛选已发送照常能找到，但按别名取单封时不给
        let mut sent = message(FolderKind::Sent, "sent", 20);
        sent.recipients = vec![to("boss@catchall.example")];
        db.save_mail_page(&a, "r", "src", &[sent])?;
        let sent_rows = db.mail_list_for(&scope, FolderView::Sent, Some("*@catchall.example"), 0, 50)?.items;
        assert_eq!(sent_rows.iter().map(|row| row.subject.as_str()).collect::<Vec<_>>(), ["sent"]);
        assert!(db.mail_row_for(a.id, Some("*@catchall.example"), sent_rows[0].id)?.is_none());
        assert!(db.mail_row_for(a.id, Some("boss@catchall.example"), sent_rows[0].id)?.is_none());
        assert!(db.mail_row_for(a.id, None, sent_rows[0].id)?.is_some());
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

    // ---------- 验证码与验证链接 ----------

    /// 一封带验证码和验证链接的邮件。验证码只写在正文里，主题里没有。
    fn code_mail(uid: &str, stamp: i64, code: &str) -> FetchedMail {
        FetchedMail {
            subject: "请验证你的邮箱".into(),
            sender: "Example 账号 <no-reply@example.test>".into(),
            body: format!("你的验证码是 {code}，10 分钟内有效。"),
            html: Some(format!(
                r#"<p>你的验证码是 <b>{code}</b></p><a href="https://example.test/verify?t=tok-{uid}">验证邮箱</a>"#
            )),
            ..message(FolderKind::Inbox, uid, stamp)
        }
    }

    fn kinds(db: &Store) -> Vec<(String, Option<i64>)> {
        let conn = db.conn();
        let mut statement =
            conn.prepare("SELECT remote_id, verification_kind FROM received_mail ORDER BY remote_id").unwrap();
        statement.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap()
    }

    #[test]
    fn 收信时认出验证码和验证链接而且不明文落盘() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("freemail-code-{:x}", getrandom::u64().unwrap()));
        std::fs::create_dir(&dir)?;
        let keys = MemoryKeyStore::default();
        let db = Store::open(&dir.join("test.db"), Cipher::load_or_create(&keys)?)?;
        let a = add(&db, "a@example.test");
        let link_only = FetchedMail {
            subject: "欢迎".into(),
            body: "点击下面的按钮完成注册".into(),
            html: Some(r#"<a href="https://example.test/activate?k=only-link">激活账号</a>"#.into()),
            ..message(FolderKind::Inbox, "link", 2)
        };
        // 自己发出去的邮件不识别
        let sent = FetchedMail { folder: "sent".into(), kind: FolderKind::Sent, ..code_mail("sent", 4, "771204") };
        db.save_mail_page(&a, "r", "fixture", &[code_mail("both", 3, "482913"), link_only, message(FolderKind::Inbox, "none", 1)])?;
        db.save_mail_page(&a, "s", "fixture", &[sent])?;

        let rows = db.mail_list(&MailScope::All, FolderView::All, 0, 10)?.items;
        let found: Vec<_> = rows.iter().map(|r| (r.subject.as_str(), r.code.as_deref(), r.link.as_deref())).collect();
        assert_eq!(
            found,
            [
                ("请验证你的邮箱", Some("482913"), Some("https://example.test/verify?t=tok-both")),
                ("欢迎", None, Some("https://example.test/activate?k=only-link")),
                ("none", None, None),
            ]
        );
        let sent_row = &db.mail_list(&MailScope::All, FolderView::Sent, 0, 10)?.items[0];
        assert_eq!((sent_row.code.as_deref(), sent_row.link.as_deref()), (None, None));
        assert_eq!(
            kinds(&db),
            [("both".into(), Some(3)), ("link".into(), Some(2)), ("none".into(), Some(0)), ("sent".into(), Some(0))]
        );
        // 单独取一行时也带着
        let row = db.mail_row_for(a.id, None, rows[0].id)?.unwrap();
        assert_eq!(row.code.as_deref(), Some("482913"));

        // 重新收下来内容变了：识别结果跟着变，没有了就清掉
        let changed = FetchedMail { remote_id: "both".into(), ..message(FolderKind::Inbox, "x", 3) };
        db.save_mail_page(&a, "r2", "fixture", &[code_mail("link", 2, "900155"), changed])?;
        let rows = db.mail_list(&MailScope::All, FolderView::All, 0, 10)?.items;
        let codes: Vec<_> = rows.iter().map(|r| (r.received_at, r.code.as_deref())).collect();
        assert_eq!(codes, [(3, None), (2, Some("900155")), (1, None)]);
        let raw: Option<String> =
            db.conn().query_row("SELECT verification FROM received_mail WHERE remote_id='both'", [], |r| r.get(0))?;
        assert_eq!(raw, None);

        // 把一封邮件的密文挪到另一封上解不开，当作什么都没认出；列表照常打开
        db.conn().execute(
            "UPDATE received_mail SET verification=(SELECT verification FROM received_mail WHERE remote_id='link') WHERE remote_id='none'",
            [],
        )?;
        let rows = db.mail_list(&MailScope::All, FolderView::All, 0, 10)?.items;
        assert_eq!(rows.len(), 3);
        assert_eq!((rows[2].code.as_deref(), rows[2].link.as_deref()), (None, None));
        db.conn().execute("UPDATE received_mail SET verification='不是密文' WHERE remote_id='none'", [])?;
        assert_eq!(db.mail_list(&MailScope::All, FolderView::All, 0, 10)?.items[2].code, None);
        drop(db);

        for entry in std::fs::read_dir(&dir)? {
            let raw = std::fs::read(entry?.path())?;
            for s in ["482913", "900155", "771204", "tok-both", "only-link"] {
                assert!(!raw.windows(s.len()).any(|v| v == s.as_bytes()), "{s} 明文出现在数据库文件里");
            }
        }
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn 按识别结果发件人主题时间和编号筛选() -> Result<()> {
        let db = memory_store();
        let a = add(&db, "a@example.test");
        let b = add(&db, "b@example.test");
        let link_only = FetchedMail {
            subject: "Welcome to Example".into(),
            sender: "Team <hello@other.test>".into(),
            body: "Confirm your address".into(),
            html: Some(r#"<a href="https://other.test/confirm?k=1">Confirm email</a>"#.into()),
            ..message(FolderKind::Inbox, "link", 30)
        };
        db.save_mail_page(&a, "r", "fixture", &[code_mail("c1", 10, "111222"), message(FolderKind::Inbox, "plain", 20), link_only])?;
        let floor = db.last_mail_id()?;
        db.save_mail_page(&a, "r", "fixture", &[code_mail("c2", 40, "333444")])?;
        db.save_mail_page(&b, "r", "fixture", &[code_mail("c3", 50, "555666")])?;

        let only_a = MailScope::Accounts { ids: vec![a.id] };
        let search = |filter: MailFilter| -> Result<Vec<String>> {
            Ok(db.mail_search(&only_a, FolderView::All, &filter, 0, 10)?.items.into_iter().map(|r| r.subject + "@" + &r.received_at.to_string()).collect())
        };
        let code = "请验证你的邮箱";
        assert_eq!(search(MailFilter::default())?.len(), 4);
        assert_eq!(search(MailFilter { has: Some(Wanted::Code), ..Default::default() })?, [format!("{code}@40"), format!("{code}@10")]);
        // 两样都有的邮件，要验证码或要链接时都算
        assert_eq!(
            search(MailFilter { has: Some(Wanted::Link), ..Default::default() })?,
            [format!("{code}@40"), "Welcome to Example@30".into(), format!("{code}@10")]
        );
        // 发件人和主题：包含即可，英文字母不分大小写，前后空白不算，空白等于没填
        assert_eq!(search(MailFilter { sender: Some(" OTHER.test "), ..Default::default() })?, ["Welcome to Example@30"]);
        assert_eq!(search(MailFilter { sender: Some("example 账号"), ..Default::default() })?.len(), 2);
        assert_eq!(search(MailFilter { subject: Some("welcome TO"), ..Default::default() })?, ["Welcome to Example@30"]);
        assert_eq!(search(MailFilter { subject: Some("验证"), has: Some(Wanted::Code), ..Default::default() })?.len(), 2);
        assert_eq!(search(MailFilter { subject: Some("  "), sender: Some(""), ..Default::default() })?.len(), 4);
        // 通配符没有特殊含义
        assert_eq!(search(MailFilter { subject: Some("%"), ..Default::default() })?.len(), 0);
        assert_eq!(search(MailFilter { subject: Some("_"), ..Default::default() })?.len(), 0);
        // 时间是"晚于"，不含等于
        assert_eq!(search(MailFilter { after: Some(30), ..Default::default() })?, [format!("{code}@40")]);
        assert_eq!(search(MailFilter { after: Some(29), has: Some(Wanted::Code), ..Default::default() })?, [format!("{code}@40")]);
        // 编号大于某个时刻的最大编号，就是之后才入库的
        assert_eq!(search(MailFilter { newer_than: Some(floor), ..Default::default() })?, [format!("{code}@40")]);
        assert_eq!(search(MailFilter { newer_than: Some(db.last_mail_id()?), ..Default::default() })?.len(), 0);
        // 总数跟着条件走，范围照旧隔离
        let page = db.mail_search(&MailScope::All, FolderView::All, &MailFilter { has: Some(Wanted::Code), ..Default::default() }, 0, 1)?;
        assert_eq!((page.total, page.items.len(), page.items[0].code.as_deref()), (3, 1, Some("555666")));
        assert_eq!(memory_store().last_mail_id()?, 0);
        Ok(())
    }

    // ---------- 取码表 ----------

    /// 只带验证码、没有验证链接的邮件
    fn code_only(uid: &str, stamp: i64, code: &str) -> FetchedMail {
        FetchedMail {
            subject: "登录验证".into(),
            sender: "Example 账号 <no-reply@example.test>".into(),
            body: format!("你的验证码是 {code}，10 分钟内有效。"),
            html: None,
            recipients: vec![to("a+shop@example.test")],
            ..message(FolderKind::Inbox, uid, stamp)
        }
    }

    /// 只带验证链接、没有验证码的邮件
    fn link_only(uid: &str, stamp: i64) -> FetchedMail {
        FetchedMail {
            subject: "欢迎".into(),
            body: "点击下面的按钮完成注册".into(),
            html: Some(format!(r#"<a href="https://example.test/activate?k={uid}">激活账号</a>"#)),
            ..message(FolderKind::Inbox, uid, stamp)
        }
    }

    #[test]
    fn 取码表每个邮箱只取窗口里最新的一封而且只认收件箱和垃圾箱() -> Result<()> {
        let db = memory_store();
        let now = now_ms();
        let ago = |minutes: i64| now - minutes * 60_000;
        let a = add(&db, "a@example.test");
        let b = add(&db, "b@example.test");
        let c = add(&db, "c@example.test");
        let d = add(&db, "d@example.test");
        // a：窗口里两封验证码，更晚有一封只带链接的和一封普通邮件；最晚的一封验证码邮件被挪成了已发送
        db.save_mail_page(&a, "r", "fixture", &[
            code_only("a-old", ago(10), "111111"),
            code_only("a-new", ago(2), "222222"),
            link_only("a-link", ago(1)),
            message(FolderKind::Inbox, "a-plain", now - 30_000),
            code_only("a-sent", now - 5_000, "999999"),
        ])?;
        db.conn().execute("UPDATE received_mail SET kind='sent', folder='sent' WHERE remote_id='a-sent'", [])?;
        // b：垃圾箱里的一封在窗口里，收件箱里更早的一封在 15 分钟以外
        let junk = FetchedMail { folder: "junk".into(), kind: FolderKind::Junk, ..code_only("b-junk", ago(3), "333333") };
        db.save_mail_page(&b, "r", "fixture", &[junk, code_only("b-old", ago(20), "444444")])?;
        // c：只有 30 分钟前的一封；d 什么都没有
        db.save_mail_page(&c, "r", "fixture", &[code_only("c-old", ago(30), "555555")])?;
        // 挪成已发送的那封仍然带着识别结果：不靠识别结果为空把它排除
        let kind: i64 = db.conn().query_row("SELECT verification_kind FROM received_mail WHERE remote_id='a-sent'", [], |r| r.get(0))?;
        assert_eq!(kind, 1);

        let all = [a.id, b.id, c.id, d.id];
        // 一行里要核对的几项：邮箱、验证码、有没有链接、邮件时间
        type Seen = (String, Option<String>, bool, i64);
        let table = |ids: &[i64], since: i64, want: Wanted| -> Result<Vec<Seen>> {
            Ok(db
                .latest_verifications(ids, since, want)?
                .into_iter()
                .map(|r| (r.email, r.code, r.link.is_some(), r.received_at))
                .collect())
        };
        let row = |email: &str, code: Option<&str>, link: bool, at: i64| (email.to_string(), code.map(String::from), link, at);
        // 只要验证码：a 取窗口里最新的那封（更晚的链接邮件、普通邮件、已发送都不算），b 取垃圾箱里的，c 在窗口外，d 没有
        assert_eq!(
            table(&all, ago(15), Wanted::Code)?,
            [row("a@example.test", Some("222222"), false, ago(2)), row("b@example.test", Some("333333"), false, ago(3))]
        );
        // 只要链接：只有 a 有
        assert_eq!(table(&all, ago(15), Wanted::Link)?, [row("a@example.test", None, true, ago(1))]);
        // 任一：a 最新的是只带链接的那封
        assert_eq!(
            table(&all, ago(15), Wanted::Any)?,
            [row("a@example.test", None, true, ago(1)), row("b@example.test", Some("333333"), false, ago(3))]
        );
        // 窗口放到一小时：c 也出来了，b 仍是更新的那封；按时间从新到旧
        assert_eq!(
            table(&all, ago(60), Wanted::Code)?,
            [
                row("a@example.test", Some("222222"), false, ago(2)),
                row("b@example.test", Some("333333"), false, ago(3)),
                row("c@example.test", Some("555555"), false, ago(30)),
            ]
        );
        // 起点正好等于邮件时间时算在里面，晚一毫秒就不算
        assert_eq!(table(&[a.id], ago(2), Wanted::Code)?, [row("a@example.test", Some("222222"), false, ago(2))]);
        assert_eq!(table(&[a.id], ago(2) + 1, Wanted::Code)?, []);
        // 重复的编号只算一次，不存在的编号不算错；没有编号时什么都不查
        assert_eq!(table(&[a.id, a.id, 987_654], ago(15), Wanted::Code)?.len(), 1);
        assert_eq!(table(&[], ago(15), Wanted::Any)?, []);
        assert_eq!(table(&[d.id], ago(60), Wanted::Any)?, []);

        // 返回的行和邮件列表里的同一封一字不差：编号、邮箱、主题、发件人、收件地址
        let got = &db.latest_verifications(&[a.id], ago(15), Wanted::Code)?[0];
        let listed = db
            .mail_search(&MailScope::Accounts { ids: vec![a.id] }, FolderView::All, &MailFilter { has: Some(Wanted::Code), ..Default::default() }, 0, 10)?
            .items
            .into_iter()
            .find(|r| r.received_at == ago(2))
            .unwrap();
        assert_eq!(
            (got.id, got.account_id, &got.email, &got.subject, &got.sender, got.kind, got.recipients.as_ref().map(|r| r[0].address.as_str())),
            (listed.id, a.id, &listed.email, &listed.subject, &listed.sender, FolderKind::Inbox, Some("a+shop@example.test"))
        );
        // 删掉邮箱以后它的邮件跟着没了
        db.delete_accounts(&[b.id])?;
        assert_eq!(table(&all, ago(15), Wanted::Code)?.len(), 1);
        Ok(())
    }

    /// 直接往库里写一封邮件，识别结果按 `bits` 现造并加密（和收信时同一种写法），返回行号。造大量数据和共用样例时用，不跑识别
    fn insert_raw(db: &Store, account: i64, kind: &str, remote: &str, at: i64, bits: i64) -> Result<i64> {
        let found = Verification {
            code: (bits & 1 != 0).then(|| format!("{:06}", at.rem_euclid(1_000_000))),
            link: (bits & 2 != 0).then(|| format!("https://example.test/verify?t={remote}")),
        };
        let (kind_bits, sealed) = db.seal_verification(account, kind, remote, &found)?;
        let recipients = serde_json::to_string(&[to("box@example.test")]).unwrap();
        let conn = db.conn();
        conn.prepare_cached(
            "INSERT INTO received_mail(account_id,folder,kind,remote_id,subject,sender,received_at,seen,body_nonce,body_ciphertext,round,source_key,recipients,verification_kind,verification,attachment_count)
             VALUES (?1,?2,?2,?3,'登录验证','Example 账号 <no-reply@example.test>',?4,0,x'00',x'00','r','fixture',?5,?6,?7,0)",
        )?
        .execute(params![account, kind, remote, at, recipients, kind_bits, sealed])?;
        Ok(conn.last_insert_rowid())
    }

    #[test]
    fn 取码表和模拟层共用的样例() -> Result<()> {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Mail { key: String, account: i64, kind: String, seconds_ago: i64, bits: i64 }
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Case {
            name: String,
            ids: Vec<i64>,
            #[serde(default)]
            pad: i64,
            since_seconds: i64,
            #[serde(default)]
            since_extra_ms: i64,
            want: String,
            expect: Option<Vec<String>>,
            error: Option<String>,
        }
        #[derive(serde::Deserialize)]
        struct Fixture { accounts: usize, mails: Vec<Mail>, cases: Vec<Case> }
        let fixture: Fixture = serde_json::from_str(include_str!("../../../../tests/fixtures/latest-code-cases.json")).unwrap();
        let db = memory_store();
        let now = now_ms();
        let accounts: Vec<i64> = (1..=fixture.accounts).map(|n| add(&db, &format!("box{n}@example.test")).id).collect();
        // 样例里的邮箱编号换成库里的；大于邮箱个数的换成库里没有的编号
        let real = |n: i64| usize::try_from(n - 1).ok().and_then(|i| accounts.get(i).copied()).unwrap_or(1_000_000 + n);
        let mut keys = HashMap::new();
        for mail in &fixture.mails {
            let id = insert_raw(&db, real(mail.account), &mail.kind, &mail.key, now - mail.seconds_ago * 1000, mail.bits)?;
            keys.insert(id, mail.key.clone());
        }
        for case in &fixture.cases {
            let mut ids: Vec<i64> = case.ids.iter().map(|&n| real(n)).collect();
            ids.extend((0..case.pad).map(|i| 2_000_001 + i));
            let since = now - case.since_seconds * 1000 + case.since_extra_ms;
            let result = Wanted::parse(&case.want).and_then(|want| db.latest_verifications(&ids, since, want));
            match (&case.expect, &case.error) {
                (Some(expect), None) => {
                    let got: Vec<&str> = result?.iter().map(|row| keys[&row.id].as_str()).collect();
                    assert_eq!(got, *expect, "{}", case.name);
                }
                (None, Some(text)) => {
                    let error = result.unwrap_err().to_string();
                    assert!(error.contains(text.as_str()), "{}：{error}", case.name);
                    // 报错不回显传入的值
                    assert!(
                        !error.contains(&since.to_string()) && !error.contains("2000001") && !error.contains(case.want.as_str()),
                        "{}：{error}",
                        case.name
                    );
                }
                _ => panic!("{}：expect 和 error 只能有一个", case.name),
            }
        }
        Ok(())
    }

    #[test]
    fn 取码表的编号上限和起点下限_报错不回显传入的值() -> Result<()> {
        let db = memory_store();
        let a = add(&db, "a@example.test");
        db.save_mail_page(&a, "r", "fixture", &[code_only("1", now_ms() - 60_000, "246810")])?;
        let now = now_ms();
        let week = 7 * 24 * 60 * 60 * 1000;
        // 5001 个不同的编号报错，报错里没有传进来的编号
        let many: Vec<i64> = (1_000_001..=1_005_001).collect();
        let error = db.latest_verifications(&many, now - 60_000, Wanted::Any).unwrap_err().to_string();
        assert!(error.contains("5000") && !error.contains("1000001") && !error.contains("1005001"), "{error}");
        // 去重以后正好 5000 个时照常查
        let mut repeated: Vec<i64> = (1_000_000..1_004_999).collect();
        repeated.extend([a.id, a.id, 1_000_000]);
        assert_eq!(db.latest_verifications(&repeated, now - 15 * 60_000, Wanted::Code)?.len(), 1);
        // 起点早于 7 天前报错，报错里没有传进来的时间；晚一分钟照常查
        let early = now - week - 60_000;
        let error = db.latest_verifications(&[a.id], early, Wanted::Code).unwrap_err().to_string();
        assert!(error.contains("7 天") && !error.contains(&early.to_string()), "{error}");
        assert_eq!(db.latest_verifications(&[a.id], now - week + 60_000, Wanted::Code)?.len(), 1);
        // 起点在将来时照常查，只是查不到
        assert!(db.latest_verifications(&[a.id], now + 60_000, Wanted::Any)?.is_empty());
        // 种类只认三种写法，大小写和空白都不放过；报错是核心库里那一句，不回显传入的写法
        assert_eq!(["code", "link", "any"].map(|text| Wanted::parse(text).ok()), [Some(Wanted::Code), Some(Wanted::Link), Some(Wanted::Any)]);
        for bad in ["Code", " any", "", "both", "code,link"] {
            let error = Wanted::parse(bad).unwrap_err();
            assert!(matches!(error, Error::Invalid(_)), "{bad}");
            let text = error.to_string();
            assert_eq!(text, "取码表只能按验证码、验证链接或任一来查");
            assert!(bad.is_empty() || !text.contains(bad), "{bad}");
        }
        Ok(())
    }

    #[test]
    fn 取码表五千个邮箱每个十封邮件时只按索引找而且结果对得上() -> Result<()> {
        const ACCOUNTS: usize = 5000;
        const PER: i64 = 10;
        let db = memory_store();
        let now = now_ms();
        let items: Vec<crate::store::NewAccountItem> =
            (0..ACCOUNTS).map(|i| (NewAccount::microsoft(format!("box{i}@example.test"), None), Vec::new())).collect();
        let ids = db.insert_accounts(&items)?;
        // 每个邮箱十封：每 6 分钟一封，第 8 封是已发送（也硬塞上识别结果），收件箱和垃圾箱交替；
        // 识别结果轮流是验证码、链接、两样都有、什么都没有。每十个邮箱有一个一封都没有
        struct Made { id: i64, account: i64, at: i64, sent: bool, bits: i64 }
        let mut made = Vec::new();
        let started = std::time::Instant::now();
        // 一个事务里写完；insert_raw 每次自己拿连接，所以事务用语句开和提交
        db.conn().execute_batch("BEGIN")?;
        for (i, &account) in ids.iter().enumerate() {
            if i % 10 == 9 {
                continue;
            }
            for k in 0..PER {
                let folder = if k == 7 { "sent" } else if k % 2 == 1 { "junk" } else { "inbox" };
                let at = now - k * 6 * 60_000 - (i as i64 % 60) * 1000;
                let bits = (i as i64 + k) % 4;
                let id = insert_raw(&db, account, folder, &format!("m{k}"), at, bits)?;
                made.push(Made { id, account, at, sent: k == 7, bits });
            }
        }
        db.conn().execute_batch("COMMIT")?;
        eprintln!("造数据：{ACCOUNTS} 个邮箱、{} 封邮件，用时 {:?}", made.len(), started.elapsed());

        // 按索引找：每个邮箱一次范围查找，不整表扫描邮件
        let plan: Vec<String> = {
            let conn = db.conn();
            let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {}", latest_verifications_sql()))?;
            stmt.query_map(params!["[1]", now, 3], |r| r.get::<_, String>(3))?.collect::<rusqlite::Result<_>>()?
        };
        eprintln!("查询计划：{plan:?}");
        // 邮箱和时间两个条件都要用上索引：时间条件用不上时会写成 (account_id=?)
        assert!(plan.iter().any(|step| step.contains("received_mail_by_account_time (account_id=? AND received_at>?)")), "{plan:?}");
        assert!(!plan.iter().any(|step| step.starts_with("SCAN m")), "{plan:?}");

        for (minutes, want) in [(5, Wanted::Link), (15, Wanted::Any), (60, Wanted::Code), (7 * 24 * 60 - 1, Wanted::Any)] {
            let since = now - minutes * 60_000;
            let bits = wanted_bits(want);
            // 照规则逐封算出来的答案：每个邮箱取符合条件里最晚的一封
            let mut best: HashMap<i64, &Made> = HashMap::new();
            for m in made.iter().filter(|m| !m.sent && m.at >= since && m.bits & bits != 0) {
                let slot = best.entry(m.account).or_insert(m);
                if (m.at, m.id) > (slot.at, slot.id) {
                    *slot = m;
                }
            }
            let mut expected: Vec<&Made> = best.into_values().collect();
            expected.sort_by_key(|m| std::cmp::Reverse((m.at, m.id)));
            let mut took = Vec::new();
            let mut rows = Vec::new();
            for _ in 0..3 {
                let started = std::time::Instant::now();
                rows = db.latest_verifications(&ids, since, want)?;
                took.push(started.elapsed());
            }
            assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), expected.iter().map(|m| m.id).collect::<Vec<_>>(), "{minutes} 分钟");
            assert!(rows.iter().all(|r| match want {
                Wanted::Code => r.code.is_some(),
                Wanted::Link => r.link.is_some(),
                Wanted::Any => r.code.is_some() || r.link.is_some(),
            }));
            eprintln!("取码表：{ACCOUNTS} 个邮箱，最近 {minutes} 分钟，{want:?}，{} 行，三次用时 {took:?}", rows.len());
            // 未优化的测试构建里也该远低于这个数；超出说明不再按索引找了
            assert!(took.iter().all(|t| t.as_secs_f64() < 3.0), "{took:?}");
        }
        // 常见的一千个邮箱
        let started = std::time::Instant::now();
        let rows = db.latest_verifications(&ids[..1000], now - 15 * 60_000, Wanted::Any)?;
        eprintln!("取码表：1000 个邮箱，最近 15 分钟，Any，{} 行，用时 {:?}", rows.len(), started.elapsed());
        assert_eq!(rows.len(), 900);
        Ok(())
    }

    #[test]
    fn 按搜索词批量收件地址和未读筛选() -> Result<()> {
        let db = memory_store();
        let a = add(&db, "Anna@example.test");
        let b = add(&db, "bob@other.test");
        let mail = |uid: &str, stamp: i64, sender: &str, subject: &str, recipients: &[&str]| FetchedMail {
            sender: sender.into(),
            subject: subject.into(),
            recipients: recipients.iter().map(|address| to(address)).collect(),
            ..message(FolderKind::Inbox, uid, stamp)
        };
        db.save_mail_page(&a, "r", "fixture", &[
            mail("1", 10, "GitHub <noreply@github.test>", "Your sign-in code", &["anna@example.test"]),
            mail("2", 20, "商店 <shop@store.test>", "订单已发货 100%", &["alias-one@icloud.test", "anna@example.test"]),
            FetchedMail { seen: true, ..mail("3", 30, "GitHub <noreply@github.test>", "Weekly digest", &["alias-two@icloud.test"]) },
            code_mail("4", 40, "482913"),
        ])?;
        db.save_mail_page(&b, "r", "fixture", &[
            mail("5", 50, "Team <team@github.test>", "Welcome, Bob", &["bob@other.test"]),
            FetchedMail { kind: FolderKind::Sent, folder: "sent".into(), ..mail("6", 60, "bob@other.test", "Re: code", &["anna@example.test"]) },
        ])?;
        // 每封邮件用它的序号指代，序号就是时间除以十
        let names = |page: MailPage| page.items.iter().map(|r| (r.received_at / 10).to_string()).collect::<Vec<_>>();
        let find = |filter: MailFilter| -> Result<Vec<String>> {
            Ok(names(db.mail_search(&MailScope::All, FolderView::All, &filter, 0, 10)?))
        };
        let text = |text| MailFilter { text: Some(text), ..Default::default() };

        // 一个词：发件人、主题、收件地址、收下它的邮箱，有一处出现就算；英文字母不分大小写
        assert_eq!(find(text("GITHUB"))?, ["5", "3", "1"]);
        assert_eq!(find(text("发货"))?, ["2"]);
        assert_eq!(find(text("alias-"))?, ["3", "2"]);
        // 第 4 封没有记收件人，靠它所在的邮箱也搜得到；别的邮箱里的不混进来
        assert_eq!(find(text("anna@"))?, ["4", "3", "2", "1"]);
        assert_eq!(find(text("bob@other"))?, ["5"]);
        // 几个词要同时满足，各自可以落在不同的地方；重复的词和多余的空白不影响
        assert_eq!(find(text("github  code"))?, ["1"]);
        assert_eq!(find(text(" github alias-two github "))?, ["3"]);
        assert_eq!(find(text("github 发货"))?, Vec::<String>::new());
        // 空白等于没填；通配符没有特殊含义
        assert_eq!(find(text("   "))?.len(), 5);
        assert_eq!(find(text("100%"))?, ["2"]);
        assert_eq!(find(text("%"))?, ["2"]);
        assert_eq!(find(text("_"))?, Vec::<String>::new());
        // 和文件夹、范围、别的条件一起用
        assert_eq!(names(db.mail_search(&MailScope::All, FolderView::Sent, &text("anna"), 0, 10)?), ["6"]);
        let only_b = MailScope::Accounts { ids: vec![b.id] };
        assert_eq!(names(db.mail_search(&only_b, FolderView::All, &text("github"), 0, 10)?), ["5"]);
        assert_eq!(find(MailFilter { text: Some("github"), unseen: true, ..Default::default() })?, ["5", "1"]);
        assert_eq!(find(MailFilter { unseen: true, after: Some(10), ..Default::default() })?, ["5", "4", "2"]);
        assert_eq!(find(MailFilter { has: Some(Wanted::Any), ..Default::default() })?, ["4"]);

        // 批量收件地址：命中其中一个就算；写的是某个邮箱本身时，这个邮箱里的邮件都算
        let list = |items: &[&str]| items.iter().map(|item| item.to_string()).collect::<Vec<_>>();
        let aliases = list(&[" Alias-One@iCloud.test ", "alias-two@icloud.test", "nobody@example.test", ""]);
        assert_eq!(find(MailFilter { addresses: &aliases, ..Default::default() })?, ["3", "2"]);
        let mailbox = list(&["BOB@other.test"]);
        assert_eq!(find(MailFilter { addresses: &mailbox, ..Default::default() })?, ["5"]);
        let mixed = list(&["bob@other.test", "alias-one@icloud.test"]);
        assert_eq!(find(MailFilter { addresses: &mixed, ..Default::default() })?, ["5", "2"]);
        assert_eq!(find(MailFilter { addresses: &mixed, text: Some("welcome"), ..Default::default() })?, ["5"]);
        // 只写了空白的清单等于没填；地址要整个相同，不是包含
        assert_eq!(find(MailFilter { addresses: &list(&["", "  "]), ..Default::default() })?.len(), 5);
        assert_eq!(find(MailFilter { addresses: &list(&["alias-one"]), ..Default::default() })?, Vec::<String>::new());
        // 总数跟着条件走
        let page = db.mail_search(&MailScope::All, FolderView::All, &text("github"), 1, 1)?;
        assert_eq!((page.total, names(page)), (3, vec!["3".to_string()]));

        // 界面传来的条件：零点整收到的也算今天的
        let query = MailQuery { since: Some(40), unread: true, ..Default::default() };
        assert_eq!(find(query.filter(None))?, ["5", "4"]);
        let query = MailQuery { text: "github".into(), verification: false, ..Default::default() };
        assert_eq!(find(query.filter(Some("alias-two@icloud.test")))?, ["3"]);
        assert_eq!(find(MailQuery { verification: true, ..Default::default() }.filter(None))?, ["4"]);
        assert_eq!(find(MailQuery::default().filter(None))?.len(), 5);
        // 界面发来的就是这个样子；字段名对不上时报错，而不是悄悄不筛选
        let sent = r#"{"text":"github","addresses":["alias-two@icloud.test"],"unread":false,"since":30,"verification":false,"from":null}"#;
        let query: MailQuery = serde_json::from_str(sent).unwrap();
        assert_eq!(find(query.filter(None))?, ["3"]);
        assert!(serde_json::from_str::<MailQuery>(r#"{"text":"github","onlyUnread":true}"#).is_err());
        assert_eq!(find(serde_json::from_str::<MailQuery>(r#"{"unread":true}"#).unwrap().filter(None))?, ["5", "4", "2", "1"]);

        // 太长、太多的条件直接拒绝，不悄悄截断
        let invalid = |filter: MailFilter| matches!(find(filter), Err(Error::Invalid(_)));
        let (fits, long) = ("字".repeat(SEARCH_TEXT), "字".repeat(SEARCH_TEXT + 1));
        assert!(invalid(text(&long)));
        assert!(!invalid(text(&fits)));
        // 词数不另外限制：一句话粘进来照常搜
        assert_eq!(find(text("your sign in code github noreply anna example test a b c d e f"))?, Vec::<String>::new());
        assert_eq!(find(text("your sign in code github noreply anna example test o e"))?, ["1"]);
        let many: Vec<String> = (0..=SEARCH_ADDRESSES).map(|n| format!("u{n}@example.test")).collect();
        assert!(invalid(MailFilter { addresses: &many, ..Default::default() }));
        assert!(!invalid(MailFilter { addresses: &many[1..], ..Default::default() }));
        Ok(())
    }

    #[test]
    fn 按发件地址精确筛选只认真实地址() -> Result<()> {
        let db = memory_store();
        let a = add(&db, "owner@example.test");
        // 主题就是 uid，用它指代每一封
        let mail = |uid: &str, stamp: i64, sender: &str| FetchedMail { sender: sender.into(), ..message(FolderKind::Inbox, uid, stamp) };
        db.save_mail_page(&a, "r", "fixture", &[
            mail("plain", 10, "a@x.test"),
            mail("upper", 20, "AA@x.test"),
            mail("named", 30, "Alice <A@X.test>"),
            // 冒充写法：名字写成 a@x.test，真实地址是 evil@phish.test
            mail("spoof", 40, "a@x.test <evil@phish.test>"),
            // 旧格式：名字为空，长度正好是地址加三
            mail("legacy", 50, " <a@x.test>"),
            mail("suffix", 60, "Name <xa@x.test>"),
            mail("other", 70, "b@x.test"),
            FetchedMail { seen: true, ..mail("seen", 80, "Alice Again <a@x.test>") },
            // 只有名字、名字本身写成「名字 <地址>」：收信时经 display_address 把尖括号换成全角，不会被当成这个地址
            mail("ambiguous", 90, &crate::receive::display_address("Support <a@x.test>", "")),
        ])?;
        let names = |page: MailPage| page.items.into_iter().map(|r| r.subject).collect::<Vec<_>>();
        let find = |filter: MailFilter| -> Result<Vec<String>> {
            Ok(names(db.mail_search(&MailScope::All, FolderView::All, &filter, 0, 20)?))
        };
        let from = |address| MailFilter { sender_address: Some(address), ..Default::default() };
        let real = ["seen", "legacy", "named", "plain"];

        // 纯地址、「名字 <地址>」、旧格式都算；aa@、xa@ 只是后缀相同，冒充写法的名字里有它也不算
        assert_eq!(find(from("a@x.test"))?, real);
        // 写法：大写和两边空白不影响
        assert_eq!(find(from("  A@X.TEST "))?, real);
        // 冒充那封按它的真实地址找得到
        assert_eq!(find(from("evil@phish.test"))?, ["spoof"]);
        assert_eq!(find(from("aa@x.test"))?, ["upper"]);
        assert_eq!(find(from("nobody@x.test"))?, Vec::<String>::new());
        // 只写空白等于不筛选
        assert_eq!(find(from("   "))?.len(), 9);
        // 包含匹配的 sender 照旧也查名字：冒充那封、xa@ 那封都混进来
        assert_eq!(find(MailFilter { sender: Some("a@x.test"), ..Default::default() })?.len(), 8);

        // 不合格的地址直接报错，不悄悄当成不筛选；报错里不带请求的值
        for wrong in ["a@b@x.test", "a\u{202e}@x.test", "a@x.test\u{85}", "name a@x.test", "<a@x.test>", "x.test", "a@"] {
            match find(from(wrong)) {
                Err(Error::Invalid(message)) => assert!(!message.contains("x.test"), "{message}"),
                other => panic!("{wrong:?} 应报参数错误：{other:?}"),
            }
        }
        let long = format!("{}@x.test", "a".repeat(crate::receive::SENDER_ADDRESS_MAX - 6));
        assert!(matches!(find(from(&long)), Err(Error::Invalid(_))));
        assert_eq!(find(from(&long[1..]))?, Vec::<String>::new());

        // 和别的条件叠加
        assert_eq!(find(MailFilter { text: Some("named"), ..from("a@x.test") })?, ["named"]);
        assert_eq!(find(MailFilter { unseen: true, ..from("a@x.test") })?, ["legacy", "named", "plain"]);
        // 分页和总数：锁住第 13、14 个参数（LIMIT、OFFSET）的编号
        let page = db.mail_search(&MailScope::All, FolderView::All, &from("a@x.test"), 1, 1)?;
        assert_eq!((page.total, names(page)), (4, vec!["legacy".to_string()]));
        let page = db.mail_search(&MailScope::All, FolderView::All, &from("a@x.test"), 2, 2)?;
        assert_eq!((page.total, names(page)), (4, vec!["named".to_string(), "plain".to_string()]));

        // 界面传来的条件：from 是 null 或者不写都是不筛选
        let query: MailQuery = serde_json::from_str(r#"{"from":"A@X.test"}"#).unwrap();
        assert_eq!(find(query.filter(None))?, real);
        let query: MailQuery = serde_json::from_str(r#"{"from":null}"#).unwrap();
        assert_eq!(find(query.filter(None))?.len(), 9);
        Ok(())
    }

    #[test]
    fn 从第十二版升级后邮箱默认不自动收取且旧设置补上缺省值() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("freemail-v12-{:x}", getrandom::u64().unwrap()));
        std::fs::create_dir(&dir)?;
        let path = dir.join("test.db");
        let keys = MemoryKeyStore::default();
        let cipher = Cipher::load_or_create(&keys)?;
        {
            let mut old = Connection::open(&path)?;
            old.pragma_update(None, "foreign_keys", true)?;
            crate::store::migrate(&mut old, &crate::store::MIGRATIONS[..12])?;
            old.execute("INSERT INTO accounts (id,email,provider,auth_kind,state,note,created_at,updated_at) VALUES(1,'old@example.test','microsoft','oauth2','ok','旧备注',1,1)", [])?;
            // 旧版保存的设置里没有自动收取那几项
            let sealed = cipher.seal(SETTINGS_CONTEXT, br#"{"concurrency":7,"proxyUrl":null,"markReadOnOpen":false}"#)?;
            old.execute("INSERT INTO receive_settings(id,nonce,ciphertext) VALUES(1,?1,?2)", params![sealed.nonce, sealed.ciphertext])?;
        }

        let store = Store::open(&path, Cipher::load_or_create(&keys)?)?;
        let version: i64 = store.conn().pragma_query_value(None, "user_version", |r| r.get(0))?;
        assert_eq!(version as usize, crate::store::MIGRATIONS.len());
        let account = store.get_account(1)?;
        assert_eq!((account.note.as_deref(), account.auto_receive), (Some("旧备注"), false));
        let settings = store.receive_settings()?;
        assert_eq!((settings.concurrency, settings.mark_read_on_open), (7, false), "原有的设置不变");
        assert!(settings.auto_receive && settings.notify_new_mail && settings.notify_show_code && !settings.keep_in_tray);
        assert_eq!(settings.auto_interval_minutes, 5);

        // 间隔只接受一分钟到一天
        for minutes in [0, 1441] {
            assert!(store.save_receive_settings(ReceiveSettings { auto_interval_minutes: minutes, ..settings.clone() }).is_err());
        }
        assert_eq!(store.receive_settings()?.auto_interval_minutes, 5, "没存成的不留下痕迹");
        assert_eq!(settings.history_days, 365, "旧设置补上只收一年");
        assert!(store.save_receive_settings(ReceiveSettings { history_days: 36_501, ..settings.clone() }).is_err());
        store.save_receive_settings(ReceiveSettings {
            auto_receive: false,
            auto_interval_minutes: 1440,
            notify_new_mail: false,
            notify_show_code: false,
            keep_in_tray: true,
            ..settings
        })?;
        assert_eq!(store.set_accounts_auto_receive(&[1, 1], true)?, 1);
        assert!(store.set_accounts_auto_receive(&[], true).is_err());
        assert!(store.set_accounts_auto_receive(&[1, 99], false).is_err(), "有不存在的账号时整批不改");
        drop(store);

        // 重启后都还在
        let store = Store::open(&path, Cipher::load_or_create(&keys)?)?;
        assert!(store.get_account(1)?.auto_receive);
        let saved = store.receive_settings()?;
        assert!(!saved.auto_receive && !saved.notify_new_mail && !saved.notify_show_code && saved.keep_in_tray);
        assert_eq!((saved.auto_interval_minutes, saved.concurrency), (1440, 7));
        drop(store);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn 从第十一版升级后旧邮件分批补上识别结果() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("freemail-v11-{:x}", getrandom::u64().unwrap()));
        std::fs::create_dir(&dir)?;
        let path = dir.join("test.db");
        let keys = MemoryKeyStore::default();
        let cipher = Cipher::load_or_create(&keys)?;
        {
            let mut old = Connection::open(&path)?;
            old.pragma_update(None, "foreign_keys", true)?;
            crate::store::migrate(&mut old, &crate::store::MIGRATIONS[..11])?;
            old.execute("INSERT INTO accounts (id,email,provider,auth_kind,state,created_at,updated_at) VALUES(1,'old@example.test','microsoft','oauth2','ok',1,1)", [])?;
            let insert = |remote: &str, kind: &str, subject: &str, stamp: i64, sealed: &Sealed, source: Option<&str>| {
                old.execute(
                    "INSERT INTO received_mail(account_id,folder,kind,remote_id,subject,sender,received_at,seen,body_nonce,body_ciphertext,round,source_key)
                     VALUES(1,?1,?1,?2,?3,'s@example.test',?4,0,?5,?6,'r',?7)",
                    params![kind, remote, subject, stamp, sealed.nonce, sealed.ciphertext, source],
                )
            };
            let content = |kind: &str, remote: &str, text: &str, html: Option<&str>| {
                cipher.seal(
                    &content_context(1, kind, remote, "fixture"),
                    &serde_json::to_vec(&(text, html, true, Vec::<crate::receive::InlineImage>::new())).unwrap(),
                )
            };
            insert("code", "inbox", "登录验证", 1, &content("inbox", "code", "验证码：604815，请勿告诉他人。", None)?, Some("fixture"))?;
            insert(
                "link",
                "junk",
                "Confirm",
                2,
                &content("junk", "link", "", Some(r#"<a href="https://example.test/confirm?k=v11">Confirm your email</a>"#))?,
                Some("fixture"),
            )?;
            insert("plain", "inbox", "周报", 3, &content("inbox", "plain", "本周没有新的事项。", None)?, Some("fixture"))?;
            insert("sent", "sent", "转发", 4, &content("sent", "sent", "验证码：990077", None)?, Some("fixture"))?;
            // 很早的版本只存了纯文本，没有来源标识
            insert("legacy", "inbox", "Your code", 5, &cipher.seal(&body_context(1, "inbox", "legacy"), "Your verification code is 250931.".as_bytes())?, None)?;
            // 正文解不开的坏数据
            insert("broken", "inbox", "验证码", 6, &content("inbox", "other", "验证码：123123", None)?, Some("fixture"))?;
        }

        let store = Store::open(&path, Cipher::load_or_create(&keys)?)?;
        let version: i64 = store.conn().pragma_query_value(None, "user_version", |r| r.get(0))?;
        assert_eq!(version as usize, crate::store::MIGRATIONS.len());
        // 升级后旧邮件都在，只是还没识别
        assert!(kinds(&store).iter().all(|(_, kind)| kind.is_none()));
        type Found = (String, Option<String>, Option<String>);
        let codes = |store: &Store| -> Result<Vec<Found>> {
            let mut rows = store.mail_list(&MailScope::All, FolderView::All, 0, 10)?.items;
            rows.extend(store.mail_list(&MailScope::All, FolderView::Sent, 0, 10)?.items);
            Ok(rows.into_iter().map(|r| (r.subject, r.code, r.link)).collect())
        };
        assert!(codes(&store)?.iter().all(|(_, code, link)| code.is_none() && link.is_none()));
        let by_code = MailFilter { has: Some(Wanted::Code), ..Default::default() };
        assert_eq!(store.mail_search(&MailScope::All, FolderView::All, &by_code, 0, 10)?.total, 0);

        // 分批补，从新到旧
        assert_eq!(store.scan_verifications(2)?, 2);
        assert_eq!(kinds(&store).iter().filter(|(_, kind)| kind.is_some()).map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["broken", "legacy"]);
        // 下一批读出来、算好了，还没写回的时候，其中一封被重新收了下来（内容也变了）：
        // 写回时不能拿按旧正文算的结果把新结果盖掉
        let pending = store.unscanned_mail(2)?;
        assert_eq!(pending.iter().map(|p| p.remote_id.as_str()).collect::<Vec<_>>(), ["sent", "plain"]);
        let found = store.detect_unscanned(&pending)?;
        let account = store.get_account(1)?;
        let fresh = FetchedMail { folder: "inbox".into(), remote_id: "plain".into(), ..code_mail("x", 3, "318642") };
        store.save_mail_page(&account, "r2", "fixture", &[fresh])?;
        store.record_scanned(&pending, found)?;
        assert_eq!(kinds(&store).iter().find(|(id, _)| id == "plain").unwrap().1, Some(3), "重新收下来的结果应当保留");
        assert_eq!(store.scan_verifications(2)?, 2);
        assert_eq!(store.scan_verifications(2)?, 0);
        assert_eq!(
            kinds(&store),
            [
                ("broken".into(), Some(0)),
                ("code".into(), Some(1)),
                ("legacy".into(), Some(1)),
                ("link".into(), Some(2)),
                ("plain".into(), Some(3)),
                ("sent".into(), Some(0)),
            ]
        );
        let expected = [
            ("验证码".to_string(), None, None),
            ("Your code".into(), Some("250931".to_string()), None),
            ("请验证你的邮箱".into(), Some("318642".into()), Some("https://example.test/verify?t=tok-x".to_string())),
            ("Confirm".into(), None, Some("https://example.test/confirm?k=v11".into())),
            ("登录验证".into(), Some("604815".into()), None),
            ("转发".into(), None, None),
        ];
        assert_eq!(codes(&store)?, expected);
        assert_eq!(store.mail_search(&MailScope::All, FolderView::All, &by_code, 0, 10)?.total, 3);
        drop(store);

        // 重启后结果还在，也不再重复补
        let store = Store::open(&path, Cipher::load_or_create(&keys)?)?;
        assert_eq!(store.scan_verifications(50)?, 0);
        assert_eq!(codes(&store)?, expected);
        drop(store);
        for entry in std::fs::read_dir(&dir)? {
            let raw = std::fs::read(entry?.path())?;
            for s in ["604815", "250931", "318642", "confirm?k=v11"] {
                assert!(!raw.windows(s.len()).any(|v| v == s.as_bytes()), "{s} 明文出现在数据库文件里");
            }
        }
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    // ---------- 附件清单 ----------

    fn manifest(names: &[&str], inline: usize) -> crate::attachment::Manifest {
        use crate::attachment::{AttachmentInfo, AttachmentKind, Manifest};
        let mut items: Vec<AttachmentInfo> = names
            .iter()
            .enumerate()
            .map(|(i, name)| AttachmentInfo {
                part: (i + 2).to_string(),
                name: (*name).into(),
                mime: "application/pdf".into(),
                size: 100,
                approx: false,
                inline: false,
                kind: AttachmentKind::File,
                cid: None,
            })
            .collect();
        for i in 0..inline {
            items.push(AttachmentInfo { inline: true, cid: Some(format!("img{i}")), mime: "image/png".into(), name: String::new(), ..items[0].clone() });
        }
        Manifest { count: names.len() as u32, items, truncated: false, small: true }
    }

    fn counts(db: &Store) -> Vec<(String, Option<u32>)> {
        let mut rows: Vec<(String, Option<u32>)> =
            db.mail_list(&MailScope::All, FolderView::All, 0, 50).unwrap().items.into_iter().map(|r| (r.subject, r.attachment_count)).collect();
        rows.sort();
        rows
    }

    #[test]
    fn 附件清单加密落盘而计数和有附件筛选照常() -> Result<()> {
        use crate::attachment::Manifest;
        use crate::store::AttachmentState;
        let dir = std::env::temp_dir().join(format!("freemail-attach-{:x}", getrandom::u64().unwrap()));
        std::fs::create_dir(&dir)?;
        let keys = MemoryKeyStore::default();
        let db = Store::open(&dir.join("test.db"), Cipher::load_or_create(&keys)?)?;
        let a = add(&db, "a@example.test");
        let with = |uid: &str, stamp: i64, m: Option<Manifest>| FetchedMail { attachments: m, ..message(FolderKind::Inbox, uid, stamp) };
        let mut read = with("read", 4, Some(manifest(&["SECRET-attach-已读.pdf"], 0)));
        read.seen = true;
        db.save_mail_page(&a, "r", "fixture", &[
            with("two", 1, Some(manifest(&["SECRET-attach-报告.pdf", "SECRET-attach-数据.xlsx"], 1))),
            with("none", 2, Some(Manifest::default())),
            with("unknown", 3, None),
            // 只有内嵌图片：不算有附件
            with("inline", 5, Some({
                let mut only_inline = manifest(&["logo.png"], 0);
                only_inline.items[0].inline = true;
                only_inline.count = 0;
                only_inline
            })),
            read,
        ])?;
        assert_eq!(
            counts(&db),
            [("inline".into(), Some(0)), ("none".into(), Some(0)), ("read".into(), Some(1)), ("two".into(), Some(2)), ("unknown".into(), None)]
        );
        let id = |uid: &str| db.conn().query_row("SELECT id FROM received_mail WHERE remote_id=?1", [uid], |r| r.get::<_, i64>(0)).unwrap();
        match db.attachment_state(id("two"))? {
            AttachmentState::Known(m) => assert_eq!((m.items.len(), m.count, m.items[0].name.as_str()), (3, 2, "SECRET-attach-报告.pdf")),
            other => panic!("{other:?}"),
        }
        assert_eq!(db.attachment_state(id("none"))?, AttachmentState::Known(Manifest::default()));
        assert_eq!(db.attachment_state(id("unknown"))?, AttachmentState::Unknown);

        // "有附件"筛选：只要个数大于 0 的，能和其他条件组合，总数跟着走
        let search = |filter: MailFilter| -> Vec<String> {
            db.mail_search(&MailScope::All, FolderView::All, &filter, 0, 10).unwrap().items.into_iter().map(|r| r.subject).collect()
        };
        assert_eq!(search(MailFilter { attachments: true, ..Default::default() }), ["read", "two"]);
        assert_eq!(search(MailFilter { attachments: true, unseen: true, ..Default::default() }), ["two"]);
        assert_eq!(search(MailFilter { attachments: true, text: Some("rea"), ..Default::default() }), ["read"]);
        let query = MailQuery { attachments: true, unread: true, ..Default::default() };
        assert_eq!(db.mail_search(&MailScope::All, FolderView::All, &query.filter(None), 0, 10)?.total, 1);

        // 再次收取时没取到清单：已知的不被冲掉
        db.save_mail_page(&a, "r2", "fixture", &[with("two", 1, None)])?;
        assert_eq!(counts(&db)[3], ("two".into(), Some(2)));
        assert!(matches!(db.attachment_state(id("two"))?, AttachmentState::Known(m) if m.items.len() == 3));
        // 取到了新的就换成新的
        db.save_mail_page(&a, "r3", "fixture", &[with("two", 1, Some(manifest(&["SECRET-attach-新.pdf"], 0)))])?;
        assert_eq!(counts(&db)[3], ("two".into(), Some(1)));

        // 给还不知道的补上；身份对不上或者已经补过的不动
        let unknown = id("unknown");
        let loc = db.mail_locator(unknown)?;
        let other = MailLocator { source_key: Some("different".into()), ..db.mail_locator(unknown)? };
        assert!(!db.record_attachments(unknown, &other, &manifest(&["x.pdf"], 0))?, "来源变了");
        assert!(db.record_attachments(unknown, &loc, &manifest(&["SECRET-attach-补.pdf"], 0))?);
        assert!(!db.record_attachments(unknown, &loc, &manifest(&["y.pdf"], 0))?, "已经补过");
        assert!(matches!(db.attachment_state(unknown)?, AttachmentState::Known(m) if m.items[0].name == "SECRET-attach-补.pdf"));

        // 清单挪到别的邮件上解不开：当作不知道，两列清空，打开时重新补
        db.conn().execute(
            "UPDATE received_mail SET attachments=(SELECT attachments FROM received_mail WHERE remote_id='read') WHERE remote_id='two'",
            [],
        )?;
        assert_eq!(db.attachment_state(id("two"))?, AttachmentState::Unknown);
        assert_eq!(counts(&db)[3], ("two".into(), None));
        // 很早版本的缓存没有服务器身份
        db.conn().execute("UPDATE received_mail SET source_key=NULL WHERE remote_id='none'", [])?;
        assert_eq!(db.attachment_state(id("none"))?, AttachmentState::Legacy);
        drop(db);

        for entry in std::fs::read_dir(&dir)? {
            let raw = std::fs::read(entry?.path())?;
            assert!(!raw.windows(14).any(|v| v == b"SECRET-attach-"), "文件名明文出现在数据库文件里");
        }
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn 从第十八版升级后旧邮件的附件清单为空且列表与筛选照常() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("freemail-v18-{:x}", getrandom::u64().unwrap()));
        std::fs::create_dir(&dir)?;
        let path = dir.join("test.db");
        let keys = MemoryKeyStore::default();
        {
            let mut old = Connection::open(&path)?;
            old.pragma_update(None, "foreign_keys", true)?;
            crate::store::migrate(&mut old, &crate::store::MIGRATIONS[..18])?;
            old.execute("INSERT INTO accounts (id,email,provider,auth_kind,state,created_at,updated_at) VALUES(1,'old@example.test','microsoft','oauth2','ok',1,1)", [])?;
            old.execute(
                "INSERT INTO received_mail (account_id,folder,kind,remote_id,subject,sender,received_at,seen,body_nonce,body_ciphertext,round,source_key)
                 VALUES(1,'inbox','inbox','r1','升级前','a@example.test',5,0,x'00',x'00','r','fixture')",
                [],
            )?;
        }
        let store = Store::open(&path, Cipher::load_or_create(&keys)?)?;
        let rows = store.mail_list(&MailScope::All, FolderView::All, 0, 10)?.items;
        assert_eq!((rows.len(), rows[0].attachment_count), (1, None), "升级前的邮件还不知道附件");
        assert_eq!(store.attachment_state(rows[0].id)?, crate::store::AttachmentState::Unknown);
        assert_eq!(store.mail_search(&MailScope::All, FolderView::All, &MailFilter { attachments: true, ..Default::default() }, 0, 10)?.total, 0);
        // 升级以后收下来的照常带清单
        let a = store.get_account(1)?;
        store.save_mail_page(&a, "r2", "fixture", &[FetchedMail { attachments: Some(manifest(&["新.pdf"], 0)), ..message(FolderKind::Inbox, "r2", 6) }])?;
        assert_eq!(store.mail_search(&MailScope::All, FolderView::All, &MailFilter { attachments: true, ..Default::default() }, 0, 10)?.total, 1);
        drop(store);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
}
