//! 转发规则的存取和投递记录。目标地址整条加密保存，给界面的只有遮过的写法。

use std::collections::{BTreeSet, HashMap};

use rusqlite::{Connection, OptionalExtension, Row, params};

use super::{Store, conversion_error, now_ms};
use crate::forward::{
    CONDITION_MAX_CHARS, CONDITION_MAX_TERMS, ForwardConditions, ForwardFormat, ForwardResult, ForwardRule,
    ForwardRuleInput, ForwardScope, MAX_RULES, NAME_MAX_CHARS, fingerprint, mask_target, terms, validate_target,
};
use crate::receive::MailRow;
use crate::secrets::Sealed;
use crate::{Error, Result};

pub(super) const TARGET_CONTEXT: &[u8] = b"freemail:forward-target:1";
/// 等着发的超过这么久就不发了：程序关着、网络一直不通的时候，过时的验证码发出去也没用。
pub(crate) const PENDING_TTL_MS: i64 = 60 * 60 * 1000;
/// 结束了的投递记录留这么久。它只用来去重，而一天以前的邮件本来就不会再被选中。
const KEEP_MS: i64 = 7 * 86_400_000;
const DAY_MS: i64 = 86_400_000;
/// 地址解不开（换了本机主密钥）时列表上显示的话。
const UNREADABLE: &str = "无法读取，请重新填写";
/// 程序在发送途中退出，重启后给规则记的结果。
const INTERRUPTED: &str = "程序退出时正在发送，结果未知，不再重发";

/// 一条投递结束时的状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Delivery {
    Sent,
    Failed,
    /// 等了一小时以上还没发出去：列表上按条数提示
    Expired,
    /// 不再符合规则：规则停用、删除或改了范围和条件，邮件已删。用户自己改的，不提示
    Dropped,
}

impl Delivery {
    fn as_str(self) -> &'static str {
        match self {
            Self::Sent => "sent",
            Self::Failed => "failed",
            Self::Expired => "expired",
            Self::Dropped => "dropped",
        }
    }
}

/// 写进投递表时的状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Queued {
    /// 等着发
    Pending,
    /// 超过每轮上限，记下来不发
    Skipped,
    /// 第一次收取的积压：只记下指纹，以后挪了文件夹重新入库也不发
    Dropped,
}

impl Queued {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Skipped => "skipped",
            Self::Dropped => "dropped",
        }
    }
}

/// 收取后入队时要用的一条规则：启用着、范围覆盖这个邮箱。
#[derive(Debug, Clone)]
pub(crate) struct RuleForMatch {
    pub id: i64,
    pub conditions: ForwardConditions,
    pub created_at: i64,
}

/// 要写进投递表的一条。`mail_at` 是邮件时间：同一轮入队的按它从旧到新发。
#[derive(Debug, Clone)]
pub(crate) struct QueuedForward {
    pub rule_id: i64,
    pub fingerprint: String,
    pub account_id: i64,
    pub mail_id: i64,
    pub mail_at: i64,
    pub state: Queued,
}

/// 一条等着发的投递。邮件已经被删掉时 `mail_id` 为空。`created_at` 是入队的时刻。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingForward {
    pub rule_id: i64,
    pub fingerprint: String,
    pub account_id: i64,
    pub mail_id: Option<i64>,
    pub created_at: i64,
}

/// 发送要用的：解开的地址只在这里出现。
pub(crate) struct ForwardTarget {
    pub name: String,
    pub format: ForwardFormat,
    pub url: String,
    pub proxy_id: Option<i64>,
}

/// 库里的一行规则，地址还是密文。
struct StoredRule {
    id: i64,
    name: String,
    enabled: bool,
    scope: String,
    conditions: ForwardConditions,
    format: ForwardFormat,
    sealed: Sealed,
    proxy_id: Option<i64>,
    last: Option<ForwardResult>,
    skipped_recent: usize,
    expired_recent: usize,
    created_at: i64,
}

const RULE_COLUMNS: &str = "r.id, r.name, r.enabled, r.scope, r.sender_contains, r.subject_contains, r.recipient_contains, \
     r.verification_only, r.format, r.target_nonce, r.target_ciphertext, r.proxy_id, r.last_status, r.last_http, \
     r.last_detail, r.last_test, r.last_at, r.last_attempts, r.created_at";

fn format_column(row: &Row<'_>, index: usize) -> rusqlite::Result<ForwardFormat> {
    let text: String = row.get(index)?;
    ForwardFormat::parse(&text).ok_or_else(|| conversion_error(index, Error::Invalid("转发格式无效".into())))
}

fn stored_rule(row: &Row<'_>) -> rusqlite::Result<StoredRule> {
    let last = match row.get::<_, Option<String>>(12)? {
        None => None,
        Some(status) => Some(ForwardResult {
            ok: status == "ok",
            http: row.get::<_, Option<i64>>(13)?.and_then(|code| u16::try_from(code).ok()),
            detail: row.get(14)?,
            test: row.get(15)?,
            at: row.get::<_, Option<i64>>(16)?.unwrap_or_default(),
            attempts: row.get::<_, Option<i64>>(17)?.and_then(|n| u8::try_from(n).ok()).unwrap_or_default(),
        }),
    };
    Ok(StoredRule {
        id: row.get(0)?,
        name: row.get(1)?,
        enabled: row.get(2)?,
        scope: row.get(3)?,
        conditions: ForwardConditions {
            sender: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
            subject: row.get::<_, Option<String>>(5)?.unwrap_or_default(),
            recipient: row.get::<_, Option<String>>(6)?.unwrap_or_default(),
            verification_only: row.get(7)?,
        },
        format: format_column(row, 8)?,
        sealed: Sealed { nonce: row.get(9)?, ciphertext: row.get(10)? },
        proxy_id: row.get(11)?,
        last,
        skipped_recent: row.get::<_, Option<i64>>(19)?.unwrap_or_default() as usize,
        expired_recent: row.get::<_, Option<i64>>(20)?.unwrap_or_default() as usize,
        created_at: row.get(18)?,
    })
}

/// 每条规则指定的邮箱或分组。`sql` 选出（规则编号，成员编号）。
fn members(conn: &Connection, sql: &str) -> Result<HashMap<i64, Vec<i64>>> {
    let mut map: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut statement = conn.prepare(sql)?;
    let rows = statement.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))?;
    for row in rows {
        let (rule, member) = row?;
        map.entry(rule).or_default().push(member);
    }
    Ok(map)
}

/// 整理一个条件框：去掉首尾空白，查字数和词数。只有分隔符的当作没填。
fn clean_condition(text: &str) -> Result<Option<String>> {
    let text = text.trim();
    if text.chars().count() > CONDITION_MAX_CHARS {
        return Err(Error::Invalid(format!("每个条件最多 {CONDITION_MAX_CHARS} 个字")));
    }
    let count = terms(text).len();
    if count > CONDITION_MAX_TERMS {
        return Err(Error::Invalid(format!("每个条件最多写 {CONDITION_MAX_TERMS} 个词")));
    }
    Ok((count > 0).then(|| text.to_owned()))
}

fn host_of(url: &str) -> String {
    url::Url::parse(url).ok().and_then(|url| url.host_str().map(str::to_owned)).unwrap_or_default()
}

impl Store {
    fn open_target(&self, sealed: &Sealed) -> Result<String> {
        String::from_utf8(self.cipher.open(TARGET_CONTEXT, sealed)?).map_err(|_| Error::Crypto)
    }

    /// 全部规则。地址解不开的那条照样列出来，只是提示重新填写，不让整个列表打不开。
    pub(crate) fn list_forward_rules(&self) -> Result<Vec<ForwardRule>> {
        let conn = self.conn();
        let accounts = members(&conn, "SELECT rule_id, account_id FROM forward_rule_accounts ORDER BY rule_id, account_id")?;
        let groups = members(&conn, "SELECT rule_id, group_id FROM forward_rule_groups ORDER BY rule_id, group_id")?;
        let mut statement = conn.prepare(&format!(
            "SELECT {RULE_COLUMNS},
               (SELECT count(*) FROM forward_deliveries d WHERE d.rule_id = r.id AND d.state = 'skipped' AND d.created_at > ?1),
               (SELECT count(*) FROM forward_deliveries d WHERE d.rule_id = r.id AND d.state = 'expired' AND d.finished_at > ?1)
             FROM forward_rules r ORDER BY r.id"
        ))?;
        let stored = statement.query_map([now_ms() - DAY_MS], stored_rule)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(stored
            .into_iter()
            .map(|rule| {
                let (target_masked, target_host) = match self.open_target(&rule.sealed) {
                    Ok(url) => (mask_target(rule.format, &url), host_of(&url)),
                    Err(_) => (UNREADABLE.to_owned(), String::new()),
                };
                let ids = |map: &HashMap<i64, Vec<i64>>| map.get(&rule.id).cloned().unwrap_or_default();
                ForwardRule {
                    id: rule.id,
                    name: rule.name,
                    enabled: rule.enabled,
                    scope: match rule.scope.as_str() {
                        "accounts" => ForwardScope::Accounts { ids: ids(&accounts) },
                        "groups" => ForwardScope::Groups { ids: ids(&groups) },
                        _ => ForwardScope::All,
                    },
                    conditions: rule.conditions,
                    format: rule.format,
                    target_masked,
                    target_host,
                    proxy_id: rule.proxy_id,
                    last: rule.last,
                    skipped_recent: rule.skipped_recent,
                    expired_recent: rule.expired_recent,
                    created_at: rule.created_at,
                }
            })
            .collect())
    }

    /// 新建（`id` 为空）或修改一条规则，返回它的编号。哪一项不合格都整条不存。
    ///
    /// 编辑时 `target` 为空表示保留已保存的地址；换了格式时旧地址也要符合新格式的要求。
    /// 目标地址（填了和原来不同的）、格式或代理改了的话，最近一次结果作废。
    pub(crate) fn save_forward_rule(&self, id: Option<i64>, input: &ForwardRuleInput) -> Result<i64> {
        let name = input.name.trim();
        if name.is_empty() {
            return Err(Error::Invalid("请填写规则名称".into()));
        }
        if name.chars().count() > NAME_MAX_CHARS {
            return Err(Error::Invalid(format!("规则名称不能超过 {NAME_MAX_CHARS} 个字")));
        }
        let sender = clean_condition(&input.conditions.sender)?;
        let subject = clean_condition(&input.conditions.subject)?;
        let recipient = clean_condition(&input.conditions.recipient)?;
        let (scope, members): (&str, BTreeSet<i64>) = match &input.scope {
            ForwardScope::All => ("all", BTreeSet::new()),
            ForwardScope::Accounts { ids } => ("accounts", ids.iter().copied().collect()),
            ForwardScope::Groups { ids } => ("groups", ids.iter().copied().collect()),
        };
        match scope {
            "accounts" if members.is_empty() => return Err(Error::Invalid("请至少选择一个邮箱".into())),
            "groups" if members.is_empty() => return Err(Error::Invalid("请至少选择一个分组".into())),
            _ => {}
        }
        let target = input.target.as_deref().map(|raw| validate_target(input.format, raw)).transpose()?;

        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let previous = match id {
            None => None,
            Some(id) => Some(
                tx.query_row(
                    "SELECT format, proxy_id, target_nonce, target_ciphertext FROM forward_rules WHERE id = ?1",
                    [id],
                    |row| {
                        Ok((
                            format_column(row, 0)?,
                            row.get::<_, Option<i64>>(1)?,
                            Sealed { nonce: row.get(2)?, ciphertext: row.get(3)? },
                        ))
                    },
                )
                .optional()?
                .ok_or(Error::NotFound)?,
            ),
        };
        // 地址变没变：照原样再填一遍不算变，原来的解不开算变了
        let (sealed, target_changed) = match (&target, &previous) {
            (Some(url), previous) => {
                let same = previous.as_ref().is_some_and(|(_, _, sealed)| self.open_target(sealed).is_ok_and(|old| old == *url));
                (self.cipher.seal(TARGET_CONTEXT, url.as_bytes())?, !same)
            }
            (None, None) => return Err(Error::Invalid("请填写目标地址".into())),
            (None, Some((_, _, sealed))) => {
                let url = self
                    .open_target(sealed)
                    .map_err(|_| Error::Invalid("保存的目标地址无法读取，请重新填写".into()))?;
                validate_target(input.format, &url)?;
                (sealed.clone(), false)
            }
        };
        if !members.is_empty() {
            let (table, message) = match scope {
                "accounts" => ("accounts", "部分选中的邮箱已被移除，请重新选择"),
                _ => ("groups", "部分选中的分组已被删除，请重新选择"),
            };
            let found: i64 = tx.query_row(
                &format!("SELECT count(*) FROM {table} WHERE id IN (SELECT value FROM json_each(?1))"),
                [serde_json::json!(members).to_string()],
                |row| row.get(0),
            )?;
            if found as usize != members.len() {
                return Err(Error::Invalid(message.into()));
            }
        }
        if let Some(proxy) = input.proxy_id {
            let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM proxies WHERE id = ?1)", [proxy], |row| row.get(0))?;
            if !exists {
                return Err(Error::Invalid("指定的代理已经不在清单里了，请重新选择".into()));
            }
        }
        let now = now_ms();
        let only = input.conditions.verification_only;
        let format = input.format.as_str();
        let rule_id = match (id, &previous) {
            (Some(id), Some((format_before, proxy_before, _))) => {
                tx.execute(
                    "UPDATE forward_rules SET name = ?2, enabled = ?3, scope = ?4, sender_contains = ?5,
                       subject_contains = ?6, recipient_contains = ?7, verification_only = ?8, format = ?9,
                       target_nonce = ?10, target_ciphertext = ?11, proxy_id = ?12, updated_at = ?13
                     WHERE id = ?1",
                    params![
                        id, name, input.enabled, scope, sender, subject, recipient, only, format, sealed.nonce,
                        sealed.ciphertext, input.proxy_id, now
                    ],
                )?;
                if target_changed || *format_before != input.format || *proxy_before != input.proxy_id {
                    tx.execute(
                        "UPDATE forward_rules SET last_status = NULL, last_http = NULL, last_detail = NULL,
                           last_test = 0, last_attempts = NULL, last_at = NULL WHERE id = ?1",
                        [id],
                    )?;
                }
                id
            }
            _ => {
                let count: i64 = tx.query_row("SELECT count(*) FROM forward_rules", [], |row| row.get(0))?;
                if count as usize >= MAX_RULES {
                    return Err(Error::Invalid(format!("转发规则最多 {MAX_RULES} 条")));
                }
                tx.execute(
                    "INSERT INTO forward_rules (name, enabled, scope, sender_contains, subject_contains,
                       recipient_contains, verification_only, format, target_nonce, target_ciphertext, proxy_id,
                       created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12)",
                    params![
                        name, input.enabled, scope, sender, subject, recipient, only, format, sealed.nonce,
                        sealed.ciphertext, input.proxy_id, now
                    ],
                )?;
                tx.last_insert_rowid()
            }
        };
        tx.execute("DELETE FROM forward_rule_accounts WHERE rule_id = ?1", [rule_id])?;
        tx.execute("DELETE FROM forward_rule_groups WHERE rule_id = ?1", [rule_id])?;
        let insert = match scope {
            "accounts" => Some("INSERT INTO forward_rule_accounts (rule_id, account_id) VALUES (?1, ?2)"),
            "groups" => Some("INSERT INTO forward_rule_groups (rule_id, group_id) VALUES (?1, ?2)"),
            _ => None,
        };
        if let Some(sql) = insert {
            let mut statement = tx.prepare(sql)?;
            for member in &members {
                statement.execute(params![rule_id, member])?;
            }
        }
        tx.commit()?;
        Ok(rule_id)
    }

    /// 删除一批规则，返回实际删掉的条数。投递记录随之删掉。
    pub(crate) fn delete_forward_rules(&self, ids: &[i64]) -> Result<usize> {
        Ok(self.conn().execute(
            "DELETE FROM forward_rules WHERE id IN (SELECT value FROM json_each(?1))",
            [serde_json::json!(ids).to_string()],
        )?)
    }

    pub(crate) fn set_forward_rule_enabled(&self, id: i64, on: bool) -> Result<()> {
        match self
            .conn()
            .execute("UPDATE forward_rules SET enabled = ?2, updated_at = ?3 WHERE id = ?1", params![id, on, now_ms()])?
        {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    /// 发送要用的规则信息，带解开的地址。规则已删时是 `None`；地址解不开时报 `Error::Crypto`。
    /// 不管启用没有：发送前由 `forward_rules_for` 核对。
    pub(crate) fn forward_target(&self, id: i64) -> Result<Option<ForwardTarget>> {
        let found = self
            .conn()
            .query_row(
                "SELECT name, format, proxy_id, target_nonce, target_ciphertext FROM forward_rules WHERE id = ?1",
                [id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        format_column(row, 1)?,
                        row.get::<_, Option<i64>>(2)?,
                        Sealed { nonce: row.get(3)?, ciphertext: row.get(4)? },
                    ))
                },
            )
            .optional()?;
        let Some((name, format, proxy_id, sealed)) = found else {
            return Ok(None);
        };
        Ok(Some(ForwardTarget { name, format, url: self.open_target(&sealed)?, proxy_id }))
    }

    /// 启用着、范围覆盖这个邮箱的规则：全部邮箱，或者指定了它，或者指定了它所在的分组。
    pub(crate) fn forward_rules_for(&self, account_id: i64) -> Result<Vec<RuleForMatch>> {
        let conn = self.conn();
        let mut statement = conn.prepare_cached(
            "SELECT r.id, r.sender_contains, r.subject_contains, r.recipient_contains, r.verification_only, r.created_at
             FROM forward_rules r
             WHERE r.enabled AND (r.scope = 'all'
               OR (r.scope = 'accounts' AND EXISTS (SELECT 1 FROM forward_rule_accounts x
                     WHERE x.rule_id = r.id AND x.account_id = ?1))
               OR (r.scope = 'groups' AND EXISTS (SELECT 1 FROM forward_rule_groups x JOIN accounts a ON a.group_id = x.group_id
                     WHERE x.rule_id = r.id AND a.id = ?1)))
             ORDER BY r.id",
        )?;
        let rules = statement
            .query_map([account_id], |row| {
                Ok(RuleForMatch {
                    id: row.get(0)?,
                    conditions: ForwardConditions {
                        sender: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                        subject: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                        recipient: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                        verification_only: row.get(4)?,
                    },
                    created_at: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rules)
    }

    /// 收取开始时调：返回（这一轮从哪个行号以后算新到的，这个邮箱收取成功过没有）。邮箱已删时是 `None`。
    ///
    /// 起点平时是库里当前最大的行号，并记进 `forward_mark`；上一轮收取途中程序退出、没走到入队的话，
    /// 那个记号还在，就从它算起，补上那一轮已经存下的新邮件。入队以后调 `forward_watch_end` 清掉。
    /// 没收取成功过的邮箱，这一轮收下来的都是积压，不转发。
    pub(crate) fn forward_watch_begin(&self, account_id: i64) -> Result<Option<(i64, bool)>> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let found = tx
            .query_row(
                "SELECT forward_mark, viewed_mail_id IS NOT NULL FROM accounts WHERE id = ?1",
                [account_id],
                |row| Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, bool>(1)?)),
            )
            .optional()?;
        let Some((mark, armed)) = found else {
            return Ok(None);
        };
        let before = match mark {
            Some(mark) => mark,
            None => {
                let last: i64 = tx.query_row("SELECT coalesce(max(id), 0) FROM received_mail", [], |row| row.get(0))?;
                tx.execute("UPDATE accounts SET forward_mark = ?2 WHERE id = ?1", params![account_id, last])?;
                last
            }
        };
        tx.commit()?;
        Ok(Some((before, armed)))
    }

    /// 这一轮的转发入队了（不论成败）：清掉收取开始时记下的起点。
    pub(crate) fn forward_watch_end(&self, account_id: i64) -> Result<()> {
        self.conn().execute("UPDATE accounts SET forward_mark = NULL WHERE id = ?1", [account_id])?;
        Ok(())
    }

    /// 邮件的指纹，用本机主密钥派生的子密钥算（见 `forward::fingerprint`）。
    pub(crate) fn forward_fingerprint(&self, mail: &MailRow) -> String {
        fingerprint(&self.cipher, mail)
    }

    /// 写进投递表。同一条规则同一个指纹已经有记录的不再写（只发一次）。返回新写进的等着发的条数。
    pub(crate) fn queue_forward(&self, items: &[QueuedForward]) -> Result<usize> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let mut pending = 0;
        {
            let mut insert = tx.prepare_cached(
                "INSERT INTO forward_deliveries (rule_id, fingerprint, account_id, mail_id, mail_at, state, created_at, finished_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) ON CONFLICT (rule_id, fingerprint) DO NOTHING",
            )?;
            for item in items {
                let finished = (item.state != Queued::Pending).then_some(now);
                let inserted = insert.execute(params![
                    item.rule_id,
                    item.fingerprint,
                    item.account_id,
                    item.mail_id,
                    item.mail_at,
                    item.state.as_str(),
                    now,
                    finished
                ])?;
                if item.state == Queued::Pending {
                    pending += inserted;
                }
            }
        }
        tx.commit()?;
        Ok(pending)
    }

    /// 等着发的投递，最多 `limit` 条，每条规则最多 `per_rule` 条：一条积压很多的规则不会挡住别的规则。
    /// 各规则轮流排（每条规则的第一条、再各自的第二条……），同一条规则里先入队的、邮件早的在前。
    /// 顺带把等了一小时以上的记为过期，清掉七天前就结束了的记录。
    pub(crate) fn take_pending_forwards(&self, now: i64, per_rule: usize, limit: usize) -> Result<Vec<PendingForward>> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        expire_and_prune(&tx, now)?;
        let pending = {
            let mut statement = tx.prepare_cached(
                "SELECT rule_id, fingerprint, account_id, mail_id, created_at FROM (
                   SELECT rule_id, fingerprint, account_id, mail_id, created_at, mail_at,
                     row_number() OVER (PARTITION BY rule_id ORDER BY created_at, mail_at, fingerprint) AS turn
                   FROM forward_deliveries WHERE state = 'pending')
                 WHERE turn <= ?1 ORDER BY turn, created_at, mail_at, rule_id LIMIT ?2",
            )?;
            statement
                .query_map(params![per_rule as i64, limit as i64], |row| {
                    Ok(PendingForward {
                        rule_id: row.get(0)?,
                        fingerprint: row.get(1)?,
                        account_id: row.get(2)?,
                        mail_id: row.get(3)?,
                        created_at: row.get(4)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        tx.commit()?;
        Ok(pending)
    }

    /// 马上要发这一条：从等着发改成正在发。已经不是等着发（被别处处理过）时返回 `false`。
    /// 程序在正在发的时候退出，重启后记为失败、不重发：宁可少发，不重发。
    pub(crate) fn claim_forward(&self, rule_id: i64, fingerprint: &str) -> Result<bool> {
        Ok(self.conn().execute(
            "UPDATE forward_deliveries SET state = 'sending' WHERE rule_id = ?1 AND fingerprint = ?2 AND state = 'pending'",
            params![rule_id, fingerprint],
        )? == 1)
    }

    /// 结束一条投递。
    pub(crate) fn finish_forward(&self, rule_id: i64, fingerprint: &str, state: Delivery, now: i64) -> Result<()> {
        self.conn().execute(
            "UPDATE forward_deliveries SET state = ?3, finished_at = ?4 WHERE rule_id = ?1 AND fingerprint = ?2",
            params![rule_id, fingerprint, state.as_str(), now],
        )?;
        Ok(())
    }

    /// 把一次发送的结果记到规则上（界面上的"最近结果"）。规则已删时什么也不做。
    pub(crate) fn record_forward_result(&self, rule_id: i64, result: &ForwardResult) -> Result<()> {
        self.conn().execute(
            "UPDATE forward_rules SET last_status = ?2, last_http = ?3, last_detail = ?4, last_test = ?5,
               last_attempts = ?6, last_at = ?7 WHERE id = ?1",
            params![
                rule_id,
                if result.ok { "ok" } else { "failed" },
                result.http,
                result.detail,
                result.test,
                result.attempts,
                result.at
            ],
        )?;
        Ok(())
    }

    /// 程序启动时调：上次退出时正在发的记为失败（结果未知，不再重发），并给规则记上原因；
    /// 等太久的记为过期；清掉七天前结束的记录。返回记为失败的条数。
    pub(crate) fn recover_forwards(&self, now: i64) -> Result<usize> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let rules: Vec<i64> = {
            let mut statement = tx.prepare("SELECT DISTINCT rule_id FROM forward_deliveries WHERE state = 'sending'")?;
            statement.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        let failed =
            tx.execute("UPDATE forward_deliveries SET state = 'failed', finished_at = ?1 WHERE state = 'sending'", [now])?;
        for rule in rules {
            tx.execute(
                "UPDATE forward_rules SET last_status = 'failed', last_http = NULL, last_detail = ?2, last_test = 0,
                   last_attempts = NULL, last_at = ?3 WHERE id = ?1",
                params![rule, INTERRUPTED, now],
            )?;
        }
        expire_and_prune(&tx, now)?;
        tx.commit()?;
        Ok(failed)
    }
}

/// 等了一小时以上还没发的记为过期；七天前就结束了的记录删掉。
fn expire_and_prune(conn: &Connection, now: i64) -> Result<()> {
    conn.execute(
        "UPDATE forward_deliveries SET state = 'expired', finished_at = ?1 WHERE state = 'pending' AND created_at < ?2",
        params![now, now - PENDING_TTL_MS],
    )?;
    conn.execute(
        "DELETE FROM forward_deliveries WHERE state NOT IN ('pending', 'sending') AND coalesce(finished_at, created_at) < ?1",
        [now - KEEP_MS],
    )?;
    Ok(())
}

#[cfg(test)]
impl Store {
    /// 投递表里的（规则编号，状态），按规则和创建先后排。
    pub(crate) fn forward_states_for_test(&self) -> Vec<(i64, String)> {
        let conn = self.conn();
        let mut statement =
            conn.prepare("SELECT rule_id, state FROM forward_deliveries ORDER BY rule_id, created_at, fingerprint").unwrap();
        statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::model::NewAccount;
    use crate::secrets::Cipher;
    use crate::store::tests::memory_store;

    pub(crate) const WECOM: &str = "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=example-key-0001";

    pub(crate) fn input(name: &str, scope: ForwardScope, target: Option<&str>) -> ForwardRuleInput {
        ForwardRuleInput {
            name: name.into(),
            enabled: true,
            scope,
            conditions: ForwardConditions::default(),
            format: ForwardFormat::Wecom,
            target: target.map(str::to_owned),
            proxy_id: None,
        }
    }

    fn accounts(store: &Store, count: usize) -> Vec<i64> {
        (0..count)
            .map(|n| store.insert_account(&NewAccount::microsoft(format!("fw{n}@example.com"), None), &[]).unwrap())
            .collect()
    }

    fn rule(store: &Store, id: i64) -> ForwardRule {
        store.list_forward_rules().unwrap().into_iter().find(|rule| rule.id == id).unwrap()
    }

    fn queued(rule_id: i64, fingerprint: &str, account_id: i64, mail_id: i64) -> QueuedForward {
        QueuedForward { rule_id, fingerprint: fingerprint.into(), account_id, mail_id, mail_at: 0, state: Queued::Pending }
    }

    fn fingerprints(pending: &[PendingForward]) -> Vec<&str> {
        pending.iter().map(|item| item.fingerprint.as_str()).collect()
    }

    /// 造一封邮件，返回行号。
    fn mail(store: &Store, account: i64, uid: &str) -> i64 {
        use crate::receive::{FetchedMail, FolderKind};
        let account = store.get_account(account).unwrap();
        let message = FetchedMail {
            folder: "INBOX".into(),
            kind: FolderKind::Inbox,
            remote_id: uid.into(),
            subject: uid.into(),
            sender: "sender@example.com".into(),
            recipients: vec![],
            received_at: now_ms(),
            seen: false,
            body: String::new(),
            html: None,
            complete: true,
            inline_images: vec![],
            attachments: None,
        };
        store.save_mail_page(&account, "r", "fixture", &[message]).unwrap();
        store.last_mail_id().unwrap()
    }

    #[test]
    fn 目标地址加密保存列表里只有遮过的写法() -> Result<()> {
        let store = memory_store();
        let id = store.save_forward_rule(None, &input("  企业微信 ", ForwardScope::All, Some(WECOM)))?;
        let raw: Vec<u8> = store.conn().query_row("SELECT target_ciphertext FROM forward_rules WHERE id = ?1", [id], |r| r.get(0))?;
        assert!(!String::from_utf8_lossy(&raw).contains("example-key-0001"));
        let list = store.list_forward_rules()?;
        assert_eq!(list.len(), 1);
        let first = &list[0];
        assert_eq!(first.name, "企业微信");
        assert_eq!(first.target_masked, "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=exam****");
        assert_eq!(first.target_host, "qyapi.weixin.qq.com");
        assert_eq!((first.scope.clone(), first.last.clone(), first.skipped_recent), (ForwardScope::All, None, 0));
        assert!(!serde_json::to_string(&list).unwrap().contains("example-key-0001"), "给界面的列表里没有密钥");
        let target = store.forward_target(id)?.unwrap();
        assert_eq!((target.url.as_str(), target.format), (WECOM, ForwardFormat::Wecom));

        // 名称、条件、上限
        assert!(store.save_forward_rule(None, &input(" ", ForwardScope::All, Some(WECOM))).is_err());
        assert!(store.save_forward_rule(None, &input(&"长".repeat(41), ForwardScope::All, Some(WECOM))).is_err());
        let mut wordy = input("词太多", ForwardScope::All, Some(WECOM));
        wordy.conditions.subject = (0..21).map(|n| format!("w{n}")).collect::<Vec<_>>().join(",");
        assert!(store.save_forward_rule(None, &wordy).unwrap_err().to_string().contains("20 个词"));
        wordy.conditions.subject = "长".repeat(201);
        assert!(store.save_forward_rule(None, &wordy).unwrap_err().to_string().contains("200 个字"));
        wordy.conditions.subject = " ，, \n".into();
        let blank = store.save_forward_rule(None, &wordy)?;
        assert_eq!(rule(&store, blank).conditions.subject, "", "只有分隔符的条件当作没填");
        for n in 2..MAX_RULES {
            store.save_forward_rule(None, &input(&format!("规则{n}"), ForwardScope::All, Some(WECOM)))?;
        }
        let over = store.save_forward_rule(None, &input("第五十一条", ForwardScope::All, Some(WECOM))).unwrap_err();
        assert!(over.to_string().contains("最多 50 条"), "{over}");
        Ok(())
    }

    #[test]
    fn 编辑时不填地址保留原来的() -> Result<()> {
        let store = memory_store();
        let id = store.save_forward_rule(None, &input("甲", ForwardScope::All, Some(WECOM)))?;
        assert!(matches!(store.save_forward_rule(None, &input("乙", ForwardScope::All, None)), Err(Error::Invalid(_))), "新建必须填地址");
        let failed = ForwardResult { ok: false, http: Some(500), detail: Some("坏了".into()), test: false, at: 9, attempts: 2 };
        store.record_forward_result(id, &failed)?;

        // 只改名字和开关：地址照旧，最近结果照旧
        let mut renamed = input("甲改名", ForwardScope::All, None);
        renamed.enabled = false;
        store.save_forward_rule(Some(id), &renamed)?;
        let after = rule(&store, id);
        assert_eq!((after.name.as_str(), after.enabled), ("甲改名", false));
        assert_eq!(store.forward_target(id)?.unwrap().url, WECOM);
        assert_eq!(after.last, Some(failed.clone()));

        // 照原样再填一遍地址：不算改了地址，最近结果照旧
        store.save_forward_rule(Some(id), &input("甲改名", ForwardScope::All, Some(&format!("  {WECOM} "))))?;
        assert_eq!(rule(&store, id).last, Some(failed.clone()));

        // 换成 Telegram 又不填地址：旧地址不合 Telegram 的要求，不存
        let mut telegram = input("甲改名", ForwardScope::All, None);
        telegram.format = ForwardFormat::Telegram;
        assert!(store.save_forward_rule(Some(id), &telegram).unwrap_err().to_string().contains("chat_id"));
        // 填了新地址：存下，最近结果作废
        telegram.target = Some("https://api.telegram.org/bot42:example-token/sendMessage?chat_id=-100123".into());
        store.save_forward_rule(Some(id), &telegram)?;
        let after = rule(&store, id);
        assert_eq!((after.format, after.last.clone()), (ForwardFormat::Telegram, None));
        assert_eq!(after.target_masked, "https://api.telegram.org/bot42:****/sendMessage?chat_id=-100123");
        assert!(matches!(store.save_forward_rule(Some(999), &input("无", ForwardScope::All, None)), Err(Error::NotFound)));
        Ok(())
    }

    #[test]
    fn 范围里有已删除的邮箱或分组时整条不存() -> Result<()> {
        let store = memory_store();
        let ids = accounts(&store, 2);
        let group = store.create_group("转发组")?.id;
        let refused = store.save_forward_rule(None, &input("甲", ForwardScope::Accounts { ids: vec![ids[0], 999] }, Some(WECOM)));
        assert!(refused.unwrap_err().to_string().contains("已被移除"));
        let refused = store.save_forward_rule(None, &input("乙", ForwardScope::Groups { ids: vec![group, 999] }, Some(WECOM)));
        assert!(refused.unwrap_err().to_string().contains("已被删除"));
        assert!(store.save_forward_rule(None, &input("丙", ForwardScope::Accounts { ids: vec![] }, Some(WECOM))).is_err());
        assert!(store.save_forward_rule(None, &input("丁", ForwardScope::Groups { ids: vec![] }, Some(WECOM))).is_err());
        assert!(store.list_forward_rules()?.is_empty(), "不合格的一条都没存");
        Ok(())
    }

    #[test]
    fn 删掉邮箱和分组后范围随之缩小() -> Result<()> {
        let store = memory_store();
        let ids = accounts(&store, 3);
        let group = store.create_group("转发组")?.id;
        let other = store.create_group("另一组")?.id;
        store.set_accounts_group(&[ids[2]], Some(group))?;
        let by_account = store.save_forward_rule(None, &input("按邮箱", ForwardScope::Accounts { ids: vec![ids[1], ids[0], ids[0]] }, Some(WECOM)))?;
        let by_group = store.save_forward_rule(None, &input("按分组", ForwardScope::Groups { ids: vec![group, other] }, Some(WECOM)))?;
        let all = store.save_forward_rule(None, &input("全部", ForwardScope::All, Some(WECOM)))?;
        assert_eq!(rule(&store, by_account).scope, ForwardScope::Accounts { ids: vec![ids[0], ids[1]] }, "去重并排好");

        let matched = |account: i64| store.forward_rules_for(account).unwrap().iter().map(|rule| rule.id).collect::<Vec<_>>();
        assert_eq!(matched(ids[0]), [by_account, all]);
        assert_eq!(matched(ids[2]), [by_group, all], "按所在分组算");
        store.set_forward_rule_enabled(all, false)?;
        assert_eq!(matched(ids[2]), [by_group], "停用的不算");

        store.delete_accounts(&[ids[0]])?;
        store.delete_group(other)?;
        assert_eq!(rule(&store, by_account).scope, ForwardScope::Accounts { ids: vec![ids[1]] });
        assert_eq!(rule(&store, by_group).scope, ForwardScope::Groups { ids: vec![group] });
        // 邮箱移出分组以后不再归按分组的规则管
        store.set_accounts_group(&[ids[2]], None)?;
        assert!(matched(ids[2]).is_empty());
        assert!(matches!(store.set_forward_rule_enabled(999, true), Err(Error::NotFound)));
        assert_eq!(store.delete_forward_rules(&[by_account, 999])?, 1);
        Ok(())
    }

    #[test]
    fn 指定的代理不存在时不存() -> Result<()> {
        let store = memory_store();
        let mut via = input("经代理", ForwardScope::All, Some(WECOM));
        via.proxy_id = Some(1);
        assert!(store.save_forward_rule(None, &via).unwrap_err().to_string().contains("代理"));
        store.add_proxies(&["socks5h://10.0.0.1:1080".into()], true)?;
        let proxy = store.list_proxies(false)?[0].id;
        via.proxy_id = Some(proxy);
        let id = store.save_forward_rule(None, &via)?;
        assert_eq!(rule(&store, id).proxy_id, Some(proxy));
        Ok(())
    }

    #[test]
    fn 投递同一规则同一指纹只记一次() -> Result<()> {
        let store = memory_store();
        let account = accounts(&store, 1)[0];
        let first = mail(&store, account, "m1");
        let id = store.save_forward_rule(None, &input("甲", ForwardScope::All, Some(WECOM)))?;
        let other = store.save_forward_rule(None, &input("乙", ForwardScope::All, Some(WECOM)))?;
        assert_eq!(store.queue_forward(&[queued(id, "fp1", account, first), queued(other, "fp1", account, first)])?, 2);
        assert_eq!(store.queue_forward(&[queued(id, "fp1", account, first)])?, 0, "同一规则同一指纹不再写");
        let mut skipped = queued(id, "fp2", account, first);
        skipped.state = Queued::Skipped;
        assert_eq!(store.queue_forward(&[skipped])?, 0, "超过上限的只记不发");
        assert_eq!(store.list_forward_rules()?[0].skipped_recent, 1);
        assert_eq!(store.queue_forward(&[queued(id, "fp2", account, first)])?, 0, "记过跳过的以后也不发");
        let mut muted = queued(id, "fp3", account, first);
        muted.state = Queued::Dropped;
        assert_eq!(store.queue_forward(&[muted])?, 0, "第一次收取的积压只记指纹");
        assert_eq!(store.queue_forward(&[queued(id, "fp3", account, first)])?, 0, "以后重新入库也不发");
        assert_eq!((store.list_forward_rules()?[0].skipped_recent, store.list_forward_rules()?[0].expired_recent), (1, 0), "积压不算没转发的");

        let now = now_ms();
        let pending = store.take_pending_forwards(now, 5, 10)?;
        assert_eq!(pending.len(), 2);
        assert!(store.claim_forward(id, "fp1")?);
        assert!(!store.claim_forward(id, "fp1")?, "已经在发的不会再被拿走");
        store.finish_forward(id, "fp1", Delivery::Sent, now)?;
        let left = store.take_pending_forwards(now, 5, 10)?;
        assert_eq!(left.len(), 1);
        assert_eq!((left[0].rule_id, left[0].fingerprint.as_str(), left[0].account_id, left[0].mail_id), (other, "fp1", account, Some(first)));
        assert!((now - 5000..=now).contains(&left[0].created_at), "带着入队的时刻");
        assert_eq!(store.queue_forward(&[queued(id, "fp1", account, first)])?, 0, "发过的不再写");

        // 邮件删了：记录还在，只是没有邮件编号了
        store.execute_for_test("DELETE FROM received_mail")?;
        assert_eq!(store.take_pending_forwards(now, 5, 10)?[0].mail_id, None);
        // 规则删了：记录一起删
        store.delete_forward_rules(&[other])?;
        assert!(store.take_pending_forwards(now, 5, 10)?.is_empty());
        Ok(())
    }

    #[test]
    fn 等着发的各规则轮流拿同一轮按邮件时间从旧到新() -> Result<()> {
        let store = memory_store();
        let account = accounts(&store, 1)[0];
        let mail_id = mail(&store, account, "m1");
        let busy = store.save_forward_rule(None, &input("积压多的", ForwardScope::All, Some(WECOM)))?;
        let quiet = store.save_forward_rule(None, &input("后来的", ForwardScope::All, Some(WECOM)))?;
        // 同一轮入队的三封：指纹的字母顺序和邮件时间的先后对不上
        let at = |fingerprint: &str, mail_at: i64| QueuedForward { mail_at, ..queued(busy, fingerprint, account, mail_id) };
        store.queue_forward(&[at("c-newest", 3000), at("a-middle", 2000), at("b-oldest", 1000)])?;
        let now = now_ms();
        assert_eq!(fingerprints(&store.take_pending_forwards(now, 5, 10)?), ["b-oldest", "a-middle", "c-newest"]);

        // 积压多的规则：再来一轮 30 封，比后来的那条规则的一封早入队
        store.execute_for_test("UPDATE forward_deliveries SET created_at = created_at - 60000")?;
        let backlog: Vec<QueuedForward> = (0..30).map(|n| at(&format!("backlog-{n:02}"), 10_000 + n)).collect();
        store.queue_forward(&backlog)?;
        store.execute_for_test("UPDATE forward_deliveries SET created_at = created_at - 1000 WHERE fingerprint LIKE 'backlog-%'")?;
        store.queue_forward(&[queued(quiet, "code", account, mail_id)])?;
        let batch = store.take_pending_forwards(now_ms(), 5, 100)?;
        assert_eq!(batch.len(), 6, "积压多的规则一批最多 5 条");
        assert_eq!(batch.iter().filter(|item| item.rule_id == quiet).count(), 1, "后来的规则不用等积压发完");
        assert_eq!(&fingerprints(&batch)[..2], ["b-oldest", "code"], "各规则轮流排：先是每条规则的第一条");
        assert_eq!(store.take_pending_forwards(now_ms(), 5, 3)?.len(), 3, "总数也有上限");
        Ok(())
    }

    #[test]
    fn 收取起点在入队前留在库里() -> Result<()> {
        let store = memory_store();
        let account = accounts(&store, 1)[0];
        let first = mail(&store, account, "m1");
        assert_eq!(store.forward_watch_begin(account)?, Some((first, false)), "没收取成功过");
        mail(&store, account, "m2");
        // 程序在这里退出，没走到入队：下一轮还从原来的起点算
        assert_eq!(store.forward_watch_begin(account)?, Some((first, false)));
        store.forward_watch_end(account)?;
        let last = mail(&store, account, "m3");
        store.start_counting_fresh(account)?;
        assert_eq!(store.forward_watch_begin(account)?, Some((last, true)));
        store.forward_watch_end(account)?;
        assert_eq!(store.forward_watch_begin(999)?, None, "邮箱已删");
        Ok(())
    }

    #[test]
    fn 重启时正在发的记为失败不重发超时的等待记为过期七天前的清掉() -> Result<()> {
        let store = memory_store();
        let account = accounts(&store, 1)[0];
        let mail_id = mail(&store, account, "m1");
        let id = store.save_forward_rule(None, &input("甲", ForwardScope::All, Some(WECOM)))?;
        store.queue_forward(&[
            queued(id, "sending", account, mail_id),
            queued(id, "fresh", account, mail_id),
            queued(id, "stale", account, mail_id),
            queued(id, "old-sent", account, mail_id),
        ])?;
        let now = now_ms();
        assert!(store.claim_forward(id, "sending")?);
        store.execute_for_test(&format!(
            "UPDATE forward_deliveries SET created_at = {} WHERE fingerprint = 'stale'",
            now - 2 * PENDING_TTL_MS
        ))?;
        store.execute_for_test(&format!(
            "UPDATE forward_deliveries SET state = 'sent', created_at = {0}, finished_at = {0} WHERE fingerprint = 'old-sent'",
            now - 8 * DAY_MS
        ))?;

        assert_eq!(store.recover_forwards(now)?, 1);
        assert_eq!(rule(&store, id).expired_recent, 1, "等太久的计入近一天没发出去的");
        let states: Vec<(String, String)> = {
            let conn = store.conn();
            let mut statement = conn.prepare("SELECT fingerprint, state FROM forward_deliveries ORDER BY fingerprint")?;
            statement.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
        };
        assert_eq!(states, [("fresh".into(), "pending".into()), ("sending".into(), "failed".into()), ("stale".into(), "expired".into())]);
        let last = rule(&store, id).last.unwrap();
        assert!(!last.ok && last.detail.as_deref() == Some(INTERRUPTED), "{last:?}");
        // 记为失败的不会再被拿去发；之后再到的同一封也不会
        assert_eq!(fingerprints(&store.take_pending_forwards(now, 5, 10)?), ["fresh"]);
        assert_eq!(store.queue_forward(&[queued(id, "sending", account, mail_id)])?, 0);
        assert_eq!(store.recover_forwards(now)?, 0, "没有正在发的");
        Ok(())
    }

    #[test]
    fn 从第16版升级后数据都在且没有规则() -> Result<()> {
        use crate::store::{MIGRATIONS, migrate};
        let mut conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", true)?;
        migrate(&mut conn, &MIGRATIONS[..16])?;
        conn.execute_batch(
            "INSERT INTO groups (id, name, created_at) VALUES (1, '旧分组', 1);
             INSERT INTO accounts (id, email, provider, auth_kind, state, group_id, created_at, updated_at, viewed_mail_id)
             VALUES (1, 'old@example.com', 'microsoft', 'oauth2', 'ok', 1, 1, 1, 0);
             INSERT INTO proxies (id, nonce, ciphertext, created_at) VALUES (1, x'00', x'00', 1);",
        )?;
        let store = Store::init(conn, Cipher::from_key(&[9; 32])?)?;
        assert_eq!(store.get_account(1)?.email, "old@example.com");
        assert_eq!(store.list_groups()?.len(), 1);
        assert!(store.list_forward_rules()?.is_empty());
        assert!(store.forward_rules_for(1)?.is_empty());
        assert_eq!(store.forward_watch_begin(1)?, Some((0, true)), "收取成功过的邮箱升级后照常转发");
        let id = store.save_forward_rule(None, &input("升级后新建", ForwardScope::Groups { ids: vec![1] }, Some(WECOM)))?;
        assert_eq!(store.forward_rules_for(1)?.len(), 1);
        assert_eq!(rule(&store, id).scope, ForwardScope::Groups { ids: vec![1] });
        Ok(())
    }

    #[test]
    fn 存取时主密钥换了列表照常打开() -> Result<()> {
        let store = memory_store();
        let good = store.save_forward_rule(None, &input("好的", ForwardScope::All, Some(WECOM)))?;
        let lost = store.save_forward_rule(None, &input("解不开", ForwardScope::All, Some(WECOM)))?;
        // 用另一把密钥加密的地址，等于换了本机主密钥
        let other = Cipher::from_key(&[7; 32])?.seal(TARGET_CONTEXT, WECOM.as_bytes())?;
        store.conn().execute(
            "UPDATE forward_rules SET target_nonce = ?2, target_ciphertext = ?3 WHERE id = ?1",
            params![lost, other.nonce, other.ciphertext],
        )?;
        let list = store.list_forward_rules()?;
        assert_eq!(list.len(), 2);
        assert_eq!(rule(&store, good).target_host, "qyapi.weixin.qq.com");
        let broken = rule(&store, lost);
        assert_eq!((broken.target_masked.as_str(), broken.target_host.as_str()), (UNREADABLE, ""));
        assert!(matches!(store.forward_target(lost), Err(Error::Crypto)));
        // 不填地址改别的：报要重新填写；填了就好了
        let refused = store.save_forward_rule(Some(lost), &input("解不开", ForwardScope::All, None)).unwrap_err();
        assert!(refused.to_string().contains("重新填写"), "{refused}");
        store.save_forward_rule(Some(lost), &input("解不开", ForwardScope::All, Some(WECOM)))?;
        assert_eq!(store.forward_target(lost)?.unwrap().url, WECOM);
        Ok(())
    }
}
