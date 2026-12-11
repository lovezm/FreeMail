//! 别名簿的读写，以及"这个地址归哪个邮箱"和"邮件里出现过哪些还没登记的地址"。

use std::collections::{HashMap, HashSet};

use rusqlite::{OptionalExtension, params};

use super::{Store, conversion_error, is_foreign_key_violation};
use crate::alias::{
    self, AddressMatch, AliasInput, AliasKind, DiscoverOptions, Discovery, FoundAddress, MailAlias, Resolution, Via,
    coverage, guess_kind, plus_bases, split, wildcard_domain,
};
use crate::imap::presets;
use crate::model::{domain_of, now_ms};
use crate::{Error, Result};

fn alias_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MailAlias> {
    let kind: String = row.get(2)?;
    Ok(MailAlias {
        address: row.get(0)?,
        account_id: row.get(1)?,
        kind: AliasKind::parse(&kind).map_err(|e| conversion_error(2, e))?,
        note: row.get(3)?,
        created_at: row.get(4)?,
    })
}

const ALIAS_COLUMNS: &str = "address, account_id, kind, note, created_at";

/// 只去空白、转小写，不检查写法：删除和查找时用，旧数据或别处来的写法也认。
fn loose(address: &str) -> String {
    address.trim().to_lowercase()
}

impl Store {
    /// 别名簿里的全部登记，按地址排序。
    pub fn list_aliases(&self) -> Result<Vec<MailAlias>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!("SELECT {ALIAS_COLUMNS} FROM mail_aliases ORDER BY address"))?;
        Ok(stmt.query_map([], alias_from_row)?.collect::<rusqlite::Result<_>>()?)
    }

    /// 这个完整地址登记成了哪类别名。整个域名的登记不算：它不挡同域名的真实账号。
    pub(crate) fn exact_alias_kind(&self, address: &str) -> Result<Option<AliasKind>> {
        let kind: Option<String> = self
            .conn()
            .query_row(
                "SELECT kind FROM mail_aliases WHERE address = ?1 AND kind <> 'domain'",
                [loose(address)],
                |r| r.get(0),
            )
            .optional()?;
        kind.map(|kind| AliasKind::parse(&kind)).transpose()
    }

    /// 所有登记的完整地址和它们的类型，导入时逐行判断用。
    pub(crate) fn exact_aliases(&self) -> Result<HashMap<String, AliasKind>> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT lower(address), kind FROM mail_aliases WHERE kind <> 'domain'")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = HashMap::new();
        for row in rows {
            let (address, kind) = row?;
            out.insert(address, AliasKind::parse(&kind)?);
        }
        Ok(out)
    }

    /// 登记或修改一条别名。地址已经登记到别的邮箱时，只有 `allow_move` 才改到这次选的邮箱。
    ///
    /// 加号地址跟着它的本体走（本体是登录账号，或登记过的完整地址）：
    /// - 新登记或换邮箱的加号地址，只能放在本体所在的邮箱；在原来的邮箱上改备注、改类型不受影响；
    /// - 本体新登记或换了邮箱时，登记在别的邮箱下、跟着它的加号地址一起改过去（`allow_move`），
    ///   不带 `allow_move` 时报错说明，不擅自改动别的登记。
    pub fn save_alias(&self, input: &AliasInput, allow_move: bool) -> Result<MailAlias> {
        let address = alias::normalize(&input.address, input.kind)?;
        let note = alias::clean_note(input.note.as_deref())?;
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let email_of = |id: i64| -> Result<Option<String>> {
            Ok(tx.query_row("SELECT email FROM accounts WHERE id = ?1", [id], |r| r.get(0)).optional()?)
        };
        let is_account = |email: &str| -> Result<bool> {
            Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM accounts WHERE email = ?1)", [email], |r| r.get(0))?)
        };
        let target = email_of(input.account_id)?.ok_or_else(|| Error::Invalid("收信邮箱已不存在，请重新选择".into()))?;
        if domain_of(&target).is_some_and(|domain| presets::apple_relay_hint(&domain).is_some()) {
            return Err(Error::Invalid("请选择实际收件邮箱，而不是另一个 Apple 隐私转发地址".into()));
        }
        let existing: Option<i64> = tx
            .query_row("SELECT account_id FROM mail_aliases WHERE address = ?1", [&address], |r| r.get(0))
            .optional()?;
        // 新登记，或者换了收信邮箱
        let moving = existing != Some(input.account_id);
        let mut followers = Vec::new();
        if input.kind != AliasKind::Domain {
            if target.eq_ignore_ascii_case(&address) {
                return Err(Error::Invalid("别名不能和收信邮箱本身相同".into()));
            }
            if is_account(&address)? {
                return Err(Error::Invalid("这个地址已经是登录账号，不能再登记为别名".into()));
            }
            if moving {
                // 逐级去掉加号找本体，先找到的算数：本体是别的邮箱（或登记在别的邮箱下）时，不能登记到这里
                for base in plus_bases(&address) {
                    let owner: Option<i64> = tx
                        .query_row(
                            "SELECT id FROM accounts WHERE email = ?1
                             UNION ALL SELECT account_id FROM mail_aliases WHERE address = ?1 AND kind <> 'domain'
                             LIMIT 1",
                            [&base],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(owner) = owner else { continue };
                    if owner != input.account_id {
                        let email = email_of(owner)?.unwrap_or_default();
                        return Err(Error::Invalid(format!("这个加号地址本来就归 {email} 这个邮箱，不能登记到别的邮箱")));
                    }
                    break;
                }
                // 登记在别的邮箱下、跟着这个地址的加号地址。中间隔着登录账号的不算：那些跟着账号
                let (_, pattern) = AddressMatch::Exact(address.clone()).sql_args();
                let variants: Vec<(String, i64)> = {
                    let mut stmt = tx.prepare(
                        "SELECT address, account_id FROM mail_aliases
                         WHERE address LIKE ?1 ESCAPE '\\' AND kind <> 'domain' AND account_id <> ?2 ORDER BY address",
                    )?;
                    stmt.query_map(params![pattern, input.account_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                        .collect::<rusqlite::Result<_>>()?
                };
                for (variant, owner) in variants {
                    let mut follows = false;
                    for base in plus_bases(&variant) {
                        if base == address {
                            follows = true;
                            break;
                        }
                        if is_account(&base)? {
                            break;
                        }
                    }
                    if follows {
                        followers.push((variant, owner));
                    }
                }
            }
        }
        if let Some(owner) = existing.filter(|owner| *owner != input.account_id && !allow_move) {
            let email = email_of(owner)?.unwrap_or_default();
            let what = if input.kind == AliasKind::Domain { "这个域名已整域登记到" } else { "这个地址已登记到" };
            return Err(Error::Invalid(format!("{what} {email}，要换收信邮箱请在别名簿里编辑")));
        }
        if let Some((variant, owner)) = followers.first().filter(|_| !allow_move) {
            let email = email_of(*owner)?.unwrap_or_default();
            return Err(Error::Invalid(format!(
                "它的加号地址 {variant} 已登记到 {email}；加号地址要和本体在同一个邮箱，请先在别名簿里把它改到这次选的邮箱，或者移除它"
            )));
        }
        let now = now_ms();
        for (variant, _) in &followers {
            tx.execute(
                "UPDATE mail_aliases SET account_id = ?1, updated_at = ?2 WHERE address = ?3",
                params![input.account_id, now, variant],
            )?;
        }
        let written = tx.execute(
            "INSERT INTO mail_aliases(address, account_id, kind, note, created_at, updated_at) VALUES(?1, ?2, ?3, ?4, ?5, ?5)
             ON CONFLICT(address) DO UPDATE SET account_id = excluded.account_id, kind = excluded.kind,
               note = excluded.note, updated_at = excluded.updated_at",
            params![address, input.account_id, input.kind.as_str(), note, now],
        );
        match written {
            Ok(_) => {}
            Err(e) if is_foreign_key_violation(&e) => return Err(Error::Invalid("收信邮箱已不存在，请重新选择".into())),
            Err(e) => return Err(e.into()),
        }
        // 登记了的地址不再算"被忽略"，以后在任何邮箱里重新出现都照常列出
        tx.execute("DELETE FROM alias_dismissals WHERE address = ?1", [&address])?;
        let saved = tx.query_row(
            &format!("SELECT {ALIAS_COLUMNS} FROM mail_aliases WHERE address = ?1"),
            [&address],
            alias_from_row,
        )?;
        tx.commit()?;
        Ok(saved)
    }

    /// 从别名簿里移除。没有登记过也不报错。
    pub fn remove_alias(&self, address: &str) -> Result<()> {
        self.conn().execute("DELETE FROM mail_aliases WHERE address = ?1", [loose(address)])?;
        Ok(())
    }

    /// 这个地址的邮件在哪个邮箱里收，按优先级依次看：
    /// 1. 登录账号本身：这个邮箱的邮件都算；
    /// 2. 别名簿里登记的地址（也可以直接传 `*@域名`）：只要寄给它的；
    /// 3. 逐级去掉最后一段加号（`a+b+c@x` 先看 `a+b@x` 再看 `a@x`），先查到登录账号或登记过的完整地址的那一级算数：
    ///    只要寄给这个加号地址的；
    /// 4. 这个域名整域登记了：只要寄给这个地址的。
    ///
    /// 所以整域登记不会盖过同域名的真实账号。每一步都只按账号地址或别名主键查。
    pub fn resolve_address(&self, address: &str) -> Result<Option<Resolution>> {
        let address = loose(address);
        if address.is_empty() {
            return Ok(None);
        }
        let conn = self.conn();
        let account =
            |email: &str| conn.query_row("SELECT id FROM accounts WHERE email = ?1", [email], |r| r.get::<_, i64>(0)).optional();
        let alias = |key: &str| {
            conn.query_row("SELECT account_id, kind FROM mail_aliases WHERE address = ?1", [key], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })
            .optional()
        };
        let only = |account_id: i64, via: Via| Some(Resolution { account_id, recipient: Some(address.clone()), via });
        if let Some(id) = account(&address)? {
            return Ok(Some(Resolution { account_id: id, recipient: None, via: Via::Account }));
        }
        if let Some((id, kind)) = alias(&address)? {
            return Ok(only(id, if kind == AliasKind::Domain.as_str() { Via::Domain } else { Via::Alias }));
        }
        if wildcard_domain(&address).is_some() {
            return Ok(None);
        }
        for base in plus_bases(&address) {
            if let Some(id) = account(&base)? {
                return Ok(only(id, Via::Plus));
            }
            if let Some((id, _)) = alias(&base)?.filter(|(_, kind)| kind != AliasKind::Domain.as_str()) {
                return Ok(only(id, Via::Plus));
            }
        }
        if let Some((_, domain)) = split(&address)
            && let Some((id, _)) = alias(&format!("*@{domain}"))?
        {
            return Ok(only(id, Via::Domain));
        }
        Ok(None)
    }

    /// 自动发现：邮件里出现过、既不是登录账号也还没登记的收件地址，按邮箱分开统计。
    ///
    /// 只看收件箱和垃圾箱里已经知道收件人的邮件（旧缓存不算），不算邮箱自己的地址。
    /// 一封邮件的收件人或抄送里已经有这个邮箱认得的地址（邮箱本身、登记在它名下的完整地址，
    /// 以及它们的加号地址）时，邮件是经由那个地址收到的，其他地址是一起收到的人，不算。
    ///
    /// 已被认出的（见 `FoundAddress::covered_by`）和忽略过的，只在 `show` 打开对应开关时列出；
    /// 先挑出要列的，再按出现次数从多到少、最近时间从新到旧取最多 `limit` 个，没列出的只给个数。
    pub fn discover_addresses(&self, account_id: Option<i64>, show: DiscoverOptions, limit: usize) -> Result<Discovery> {
        let accounts: HashMap<i64, String> = {
            let conn = self.conn();
            let mut stmt = conn.prepare("SELECT id, lower(email) FROM accounts")?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
        };
        let aliases = self.list_aliases()?;
        let found: Vec<(i64, String, u32, i64, bool)> = {
            let conn = self.conn();
            let mut stmt = conn.prepare_cached(
                // entries 先算出来存着：下面要用两遍，不存的话每封邮件的收件人 JSON 要拆两次
                "WITH entries AS MATERIALIZED (
                   SELECT m.id AS mail_id, m.account_id, m.received_at, lower(a.email) AS mailbox,
                          lower(json_extract(r.value, '$.address')) AS address, json_extract(r.value, '$.kind') AS kind
                   FROM received_mail m JOIN accounts a ON a.id = m.account_id, json_each(m.recipients) r
                   WHERE m.kind <> 'sent' AND m.recipients IS NOT NULL AND (?1 IS NULL OR m.account_id = ?1)
                 ),
                 -- 每个邮箱认得的完整地址，拆出加号变体的开头（本地部分加 +）和结尾（@域名）
                 known AS (
                   SELECT account_id, address, substr(address, 1, instr(address, '@') - 1) || '+' AS head,
                          substr(address, instr(address, '@')) AS tail
                   FROM (SELECT id AS account_id, lower(email) AS address FROM accounts WHERE ?1 IS NULL OR id = ?1
                         UNION SELECT account_id, lower(address) FROM mail_aliases
                         WHERE kind <> 'domain' AND (?1 IS NULL OR account_id = ?1))
                 ),
                 -- 收件人或抄送里有认得的地址的邮件，以及是哪个地址：邮件是经由它收到的
                 via AS (
                   SELECT e.mail_id, e.address FROM entries e JOIN known k ON k.account_id = e.account_id
                   WHERE e.kind IN ('to', 'cc')
                     AND (e.address = k.address
                          OR (length(e.address) >= length(k.head) + length(k.tail)
                              AND substr(e.address, 1, length(k.head)) = k.head
                              AND substr(e.address, -length(k.tail)) = k.tail))
                 )
                 SELECT e.account_id, e.address, count(DISTINCT e.mail_id), max(e.received_at), d.address IS NOT NULL
                 FROM entries e LEFT JOIN alias_dismissals d ON d.account_id = e.account_id AND d.address = e.address
                 WHERE e.address IS NOT NULL AND e.address <> e.mailbox
                   -- 这些邮件里其他地址是一起收到的人；经由的那个地址本身照常统计（会标成已被认出）
                   AND (e.mail_id NOT IN (SELECT mail_id FROM via)
                        OR (e.mail_id, e.address) IN (SELECT mail_id, address FROM via))
                   AND NOT EXISTS (SELECT 1 FROM accounts x WHERE x.email = e.address)
                   AND NOT EXISTS (SELECT 1 FROM mail_aliases y WHERE y.address = e.address)
                 GROUP BY e.account_id, e.address
                 ORDER BY count(DISTINCT e.mail_id) DESC, max(e.received_at) DESC, e.address",
            )?;
            stmt.query_map(params![account_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        let wildcards: HashSet<&str> = aliases.iter().filter_map(|a| wildcard_domain(&a.address)).collect();
        let mut by_account: HashMap<i64, Vec<&MailAlias>> = HashMap::new();
        for alias in &aliases {
            by_account.entry(alias.account_id).or_default().push(alias);
        }
        // 加号地址的本体归谁：登录账号，或登记过的完整地址所在的邮箱
        let owners: HashMap<&str, i64> = accounts
            .iter()
            .map(|(id, email)| (email.as_str(), *id))
            .chain(aliases.iter().filter(|a| a.kind != AliasKind::Domain).map(|a| (a.address.as_str(), a.account_id)))
            .collect();
        let mut out = Discovery::default();
        for (account_id, address, hits, last_at, dismissed) in found {
            let mailbox = accounts.get(&account_id).map(String::as_str).unwrap_or_default();
            let mut covered_by = coverage(&address, mailbox, by_account.get(&account_id).map(Vec::as_slice).unwrap_or_default());
            // 邮箱自己的规则认不出、但本体在别的邮箱：它跟着本体走，不能登记到这个邮箱
            let mut belongs_to = None;
            if covered_by.is_none()
                && let Some((base, owner)) =
                    plus_bases(&address).into_iter().find_map(|base| owners.get(base.as_str()).map(|owner| (base, *owner)))
                && owner != account_id
            {
                covered_by = Some(base);
                belongs_to = Some(owner);
            }
            let shown_covered = show.covered || covered_by.is_none();
            if dismissed && shown_covered {
                out.dismissed += 1;
            }
            if !(shown_covered && (show.dismissed || !dismissed)) {
                out.hidden += 1;
                continue;
            }
            if out.addresses.len() >= limit {
                out.truncated = true;
                continue;
            }
            let domain = split(&address).map(|(_, domain)| domain).unwrap_or_default();
            out.addresses.push(FoundAddress {
                covered_by,
                belongs_to,
                kind: guess_kind(&address),
                whole_domain: !domain.is_empty()
                    && alias::normalize(&format!("*@{domain}"), AliasKind::Domain).is_ok()
                    && !wildcards.contains(domain),
                address,
                account_id,
                hits,
                last_at,
                dismissed,
            });
        }
        Ok(out)
    }

    /// 在自动发现里忽略这个地址（只对这个邮箱），或者恢复。
    pub fn set_address_dismissed(&self, account_id: i64, address: &str, dismissed: bool) -> Result<()> {
        let address = loose(address);
        if split(&address).is_none() || address.len() > 254 {
            return Err(Error::Invalid("请给出完整的地址".into()));
        }
        let conn = self.conn();
        if !dismissed {
            conn.execute("DELETE FROM alias_dismissals WHERE account_id = ?1 AND address = ?2", params![account_id, address])?;
            return Ok(());
        }
        match conn.execute(
            "INSERT INTO alias_dismissals(account_id, address, created_at) VALUES(?1, ?2, ?3) ON CONFLICT DO NOTHING",
            params![account_id, address, now_ms()],
        ) {
            Ok(_) => Ok(()),
            Err(e) if is_foreign_key_violation(&e) => Err(Error::Invalid("这个邮箱已不存在".into())),
            Err(e) => Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{NewAccount, SecretKind},
        receive::{FetchedMail, FolderKind, Recipient, RecipientKind},
        secrets::{Cipher, MemoryKeyStore},
        store::tests::memory_store,
    };

    /// 已被认出的、已忽略的都列出
    const EVERYTHING: DiscoverOptions = DiscoverOptions { covered: true, dismissed: true };

    fn input(address: &str, account_id: i64, kind: AliasKind) -> AliasInput {
        AliasInput { address: address.into(), account_id, kind, note: None }
    }

    fn temp_db(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("freemail-{tag}-{:x}", getrandom::u64().unwrap()));
        std::fs::create_dir(&dir).unwrap();
        dir
    }

    #[test]
    fn 别名与登录账号互斥_整域登记不挡真实账号() -> Result<()> {
        use AliasKind::*;
        let db = memory_store();
        let a = db.insert_account(&NewAccount::microsoft("owner@example.test", None), &[])?;
        let b = db.insert_account(&NewAccount::microsoft("other@example.test", None), &[])?;
        // 收信邮箱要在，别名不能是收信邮箱本身，也不能是别的登录账号
        assert!(db.save_alias(&input("x@icloud.com", -1, Apple), false).unwrap_err().to_string().contains("不存在"));
        assert!(db.save_alias(&input("Owner@Example.test", a, Other), false).unwrap_err().to_string().contains("本身"));
        assert!(db.save_alias(&input("other@example.test", a, Other), false).unwrap_err().to_string().contains("登录账号"));
        assert!(db.list_aliases()?.is_empty());

        // 登记以后不能再作为账号添加：苹果和其他类型各给各的说明
        db.save_alias(&input(" Sample-Alias9x@iCloud.com ", a, Apple), false)?;
        db.save_alias(&AliasInput { note: Some(" 转发来的 ".into()), ..input("team@forward.example.net", a, Other) }, false)?;
        let apple = db.insert_account(&NewAccount::microsoft("sample-alias9x@icloud.com", None), &[]).unwrap_err().to_string();
        assert!(apple.contains("Apple"), "{apple}");
        let other = db.insert_account(&NewAccount::microsoft("TEAM@forward.example.net", None), &[]).unwrap_err().to_string();
        assert_eq!(other, Error::Invalid(alias::ALIAS_LOGIN_HINT.into()).to_string());

        // 整域登记不挡同域名的真实账号，收信邮箱本身也可以在这个域名下
        db.save_alias(&input("*@example.test", a, Domain), false)?;
        db.insert_account(&NewAccount::microsoft("new@example.test", None), &[])?;
        assert!(db.save_alias(&input("*@example.test", b, Domain), false).unwrap_err().to_string().contains("整域登记到 owner@example.test"));

        // 已登记到别的邮箱：不带 allow_move 报错，带上就改过去；同一个邮箱改备注和类型
        let moved = db.save_alias(&input("team@forward.example.net", b, Other), false).unwrap_err().to_string();
        assert!(moved.contains("已登记到 owner@example.test"), "{moved}");
        let saved = db.save_alias(&input("team@forward.example.net", b, Other), true)?;
        assert_eq!((saved.account_id, saved.note), (b, None));
        let edited = db.save_alias(&AliasInput { note: Some("邮件列表".into()), ..input("team@forward.example.net", b, Plus) }, false);
        assert!(edited.is_err(), "没有加号的地址不能改成加号别名");
        let edited = db.save_alias(&AliasInput { note: Some("邮件列表".into()), ..input("TEAM@forward.example.net", b, Other) }, false)?;
        assert_eq!(edited.note.as_deref(), Some("邮件列表"));

        // 加号地址只能跟着它的本体：本体是账号或登记过的完整地址时，只能登记到那个邮箱
        let wrong = db.save_alias(&input("owner+shop@example.test", b, Plus), false).unwrap_err().to_string();
        assert!(wrong.contains("本来就归 owner@example.test"), "{wrong}");
        db.save_alias(&input("owner+shop@example.test", a, Plus), false)?;
        assert!(db.save_alias(&input("team+x@forward.example.net", a, Plus), false).unwrap_err().to_string().contains("other@example.test"));
        db.save_alias(&input("team+x@forward.example.net", b, Plus), false)?;
        // 苹果转发地址不能当收信邮箱
        let relay = db.insert_account(&NewAccount::microsoft("x@example.org", None), &[])?;
        db.conn().execute("UPDATE accounts SET email = 'x@privaterelay.appleid.com' WHERE id = ?1", [relay])?;
        assert!(db.save_alias(&input("y@icloud.com", relay, Apple), false).unwrap_err().to_string().contains("转发"));

        let listed: Vec<(String, i64, AliasKind)> = db.list_aliases()?.into_iter().map(|a| (a.address, a.account_id, a.kind)).collect();
        assert_eq!(listed, [
            ("*@example.test".to_string(), a, Domain),
            ("owner+shop@example.test".to_string(), a, Plus),
            ("sample-alias9x@icloud.com".to_string(), a, Apple),
            ("team+x@forward.example.net".to_string(), b, Plus),
            ("team@forward.example.net".to_string(), b, Other),
        ]);
        assert_eq!(db.exact_alias_kind(" TEAM@forward.example.net ")?, Some(Other));
        assert_eq!(db.exact_alias_kind("*@example.test")?, None, "整域登记不算完整地址");
        assert_eq!(db.exact_aliases()?.len(), 4);
        // 移除以后可以作为账号添加
        db.remove_alias(" Team@Forward.example.net ")?;
        db.insert_account(&NewAccount::microsoft("team@forward.example.net", None), &[])?;
        Ok(())
    }

    #[test]
    fn 从第17版升级后苹果隐藏地址原样搬进别名簿() -> Result<()> {
        let dir = temp_db("alias-v17");
        let path = dir.join("test.db");
        let key = MemoryKeyStore::default();
        {
            let mut old = rusqlite::Connection::open(&path)?;
            crate::store::migrate(&mut old, &crate::store::MIGRATIONS[..17])?;
            old.execute("INSERT INTO accounts(email,provider,auth_kind,state,created_at,updated_at) VALUES('inbox@example.test','imap','password','ok',1,1)", [])?;
            for address in ["a@icloud.com", "b@private.icloud.com", "c@privaterelay.appleid.com"] {
                old.execute("INSERT INTO apple_mail_aliases(address, account_id) VALUES(?1, 1)", [address])?;
            }
            // 第 17 版的触发器照样挡着
            assert!(old.execute("INSERT INTO accounts(email,provider,auth_kind,state,created_at,updated_at) VALUES('A@icloud.com','imap','password','ok',1,1)", []).is_err());
        }
        let db = Store::open(&path, Cipher::load_or_create(&key)?)?;
        let moved: Vec<(String, i64, AliasKind, Option<String>)> =
            db.list_aliases()?.into_iter().map(|a| (a.address, a.account_id, a.kind, a.note)).collect();
        assert_eq!(moved, [
            ("a@icloud.com".to_string(), 1, AliasKind::Apple, None),
            ("b@private.icloud.com".to_string(), 1, AliasKind::Apple, None),
            ("c@privaterelay.appleid.com".to_string(), 1, AliasKind::Apple, None),
        ]);
        let leftovers: i64 = db.conn().query_row(
            "SELECT count(*) FROM sqlite_master WHERE name = 'apple_mail_aliases' OR sql LIKE '%apple_mail_aliases%'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(leftovers, 0, "旧表和引用旧表的触发器都应删掉");
        // 搬过来的地址仍然不能作为账号添加，移除以后可以
        let hint = db.insert_account(&NewAccount::microsoft("A@iCloud.com", None), &[]).unwrap_err().to_string();
        assert!(hint.contains("Apple"), "{hint}");
        db.remove_alias("a@icloud.com")?;
        db.insert_account(&NewAccount::microsoft("a@icloud.com", None), &[])?;
        drop(db);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn 隐藏地址在升级重启后保留且随目标删除不留孤儿() -> Result<()> {
        let dir = temp_db("alias");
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
            for address in ["a@icloud.com", "b@private.icloud.com", "c@privaterelay.appleid.com"] {
                db.save_alias(&input(address, id, AliasKind::Apple), false)?;
            }
            db.save_alias(&input("*@catchall.example", id, AliasKind::Domain), false)?;
            db.set_address_dismissed(id, "list@example.org", true)?;
            id
        };
        {
            let db = open()?;
            assert_eq!(db.list_aliases()?.len(), 4);
            assert!(db.list_aliases()?.iter().all(|r| r.account_id == target));
            assert_eq!(db.get_secret(target, SecretKind::Password)?.as_deref(), Some("target-fixture"));
            assert_eq!(db.list_accounts()?.len(), 1);
            db.delete_accounts(&[target])?;
        }
        let db = open()?;
        assert!(db.list_aliases()?.is_empty());
        let dismissed: i64 = db.conn().query_row("SELECT count(*) FROM alias_dismissals", [], |r| r.get(0))?;
        assert_eq!(dismissed, 0, "删掉邮箱后忽略记录也跟着清掉");
        drop(db);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn 按地址找收信邮箱的优先级() -> Result<()> {
        let db = memory_store();
        let owner = db.insert_account(&NewAccount::microsoft("owner@example.test", None), &[])?;
        let other = db.insert_account(&NewAccount::microsoft("other@example.test", None), &[])?;
        let colleague = db.insert_account(&NewAccount::microsoft("colleague@catchall.example", None), &[])?;
        db.save_alias(&input("*@catchall.example", owner, AliasKind::Domain), false)?;
        db.save_alias(&input("vip@catchall.example", other, AliasKind::Other), false)?;
        db.save_alias(&input("list@lists.example.org", other, AliasKind::Other), false)?;
        let found = |address: &str| db.resolve_address(address).unwrap().map(|r| (r.account_id, r.recipient, r.via));

        // 1. 登录账号本身，大小写和空白不影响；整域登记不盖过同域名的真实账号
        assert_eq!(found(" OWNER@example.test "), Some((owner, None, Via::Account)));
        assert_eq!(found("colleague@catchall.example"), Some((colleague, None, Via::Account)));
        // 2. 登记的地址，`*@域名` 本身也能查
        assert_eq!(found("VIP@catchall.example"), Some((other, Some("vip@catchall.example".into()), Via::Alias)));
        assert_eq!(found("*@CatchAll.example"), Some((owner, Some("*@catchall.example".into()), Via::Domain)));
        // 3. 加号：本体是账号或登记过的完整地址
        assert_eq!(found("owner+news@example.test"), Some((owner, Some("owner+news@example.test".into()), Via::Plus)));
        assert_eq!(found("list+digest@lists.example.org"), Some((other, Some("list+digest@lists.example.org".into()), Via::Plus)));
        assert_eq!(found("colleague+x@catchall.example"), Some((colleague, Some("colleague+x@catchall.example".into()), Via::Plus)));
        assert_eq!(found("vip+x@catchall.example").map(|r| (r.0, r.2)), Some((other, Via::Plus)), "加号先于整域");
        // 4. 整个域名
        assert_eq!(found("shop@catchall.example"), Some((owner, Some("shop@catchall.example".into()), Via::Domain)));
        // 子域名、别的域名、没登记的都找不到
        for none in ["shop@sub.catchall.example", "nobody@example.test", "nobody+x@example.org", "*@example.test", "", "   "] {
            assert_eq!(found(none), None, "{none:?}");
        }
        Ok(())
    }

    fn to(address: &str, kind: RecipientKind) -> Recipient {
        Recipient { name: String::new(), address: address.into(), kind }
    }

    fn mail(uid: &str, stamp: i64, folder: FolderKind, recipients: Vec<Recipient>) -> FetchedMail {
        FetchedMail {
            folder: folder.as_str().into(),
            kind: folder,
            remote_id: uid.into(),
            subject: uid.into(),
            sender: "sender@example.org".into(),
            recipients,
            received_at: stamp,
            seen: false,
            body: String::new(),
            html: None,
            complete: true,
            inline_images: vec![],
            attachments: None,
        }
    }

    #[test]
    fn 自动发现收件地址() -> Result<()> {
        use RecipientKind::{Cc, Delivered, To};
        let dir = temp_db("alias-found");
        let path = dir.join("test.db");
        let key = MemoryKeyStore::default();
        let open = || Store::open(&path, Cipher::load_or_create(&key)?);
        let db = open()?;
        let add = |email: &str| -> Result<crate::model::Account> {
            let id = db.insert_account(&NewAccount::microsoft(email, None), &[])?;
            db.get_account(id)
        };
        let owner = add("owner@example.test")?;
        let other = add("other@example.test")?;
        let me = || to("owner@example.test", Delivered);
        db.save_mail_page(&owner, "r", "s", &[
            // 转发来的地址：两封，投递地址是邮箱本身
            mail("1", 100, FolderKind::Inbox, vec![to("team@forward.example.net", To), me()]),
            mail("2", 300, FolderKind::Junk, vec![to("Team@Forward.example.net", To), me()]),
            // 邮箱自己的加号地址：被邮箱本身认出
            mail("3", 200, FolderKind::Inbox, vec![to("owner+news@example.test", To), me()]),
            // 整域登记认出的地址
            mail("4", 150, FolderKind::Inbox, vec![to("shop@catchall.example", To), me()]),
            // 同时收到的人：收件人或抄送里已经有邮箱本身
            mail("5", 400, FolderKind::Inbox, vec![to("owner@example.test", To), to("colleague@example.org", Cc)]),
            // 已发送的、别的登录账号、已登记的地址都不算
            mail("6", 500, FolderKind::Sent, vec![to("friend@example.org", To)]),
            mail("7", 600, FolderKind::Inbox, vec![to("other@example.test", To), me()]),
            mail("8", 700, FolderKind::Inbox, vec![to("vip@example.org", To), me()]),
            mail("9", 50, FolderKind::Inbox, vec![to("list@lists.example.org", To), me()]),
        ])?;
        db.save_mail_page(&other, "r", "s", &[mail("1", 800, FolderKind::Inbox, vec![to("list@lists.example.org", To)])])?;
        db.save_alias(&input("*@catchall.example", owner.id, AliasKind::Domain), false)?;
        db.save_alias(&input("vip@example.org", owner.id, AliasKind::Other), false)?;

        /// 邮箱、地址、次数、最近时间、被谁认出、是否忽略
        type Found = (i64, String, u32, i64, Option<String>, bool);
        let summary = |db: &Store, account: Option<i64>| -> Result<Vec<Found>> {
            Ok(db.discover_addresses(account, EVERYTHING, 2000)?.addresses.into_iter()
                .map(|f| (f.account_id, f.address, f.hits, f.last_at, f.covered_by, f.dismissed)).collect())
        };
        let s = |text: &str| text.to_string();
        assert_eq!(summary(&db, Some(owner.id))?, [
            (owner.id, s("team@forward.example.net"), 2, 300, None, false),
            (owner.id, s("owner+news@example.test"), 1, 200, Some(s("owner@example.test")), false),
            (owner.id, s("shop@catchall.example"), 1, 150, Some(s("*@catchall.example")), false),
            (owner.id, s("list@lists.example.org"), 1, 50, None, false),
        ]);
        // 默认不列已被认出的，只给个数
        let plain = db.discover_addresses(Some(owner.id), DiscoverOptions::default(), 2000)?;
        let addresses: Vec<&str> = plain.addresses.iter().map(|f| f.address.as_str()).collect();
        assert_eq!(addresses, ["team@forward.example.net", "list@lists.example.org"]);
        assert_eq!((plain.hidden, plain.dismissed, plain.truncated), (2, 0, false));
        let all = db.discover_addresses(None, EVERYTHING, 2000)?.addresses;
        assert_eq!(all.len(), 5, "不限邮箱时同一个地址在两个邮箱里各算一条");
        assert_eq!((all[0].account_id, all[0].address.as_str()), (owner.id, "team@forward.example.net"));
        let first_two = db.discover_addresses(None, EVERYTHING, 2)?;
        assert_eq!((first_two.addresses.len(), first_two.truncated), (2, true));
        let team = &all[0];
        assert_eq!((team.kind, team.whole_domain, team.belongs_to), (AliasKind::Other, true, None));
        let news = all.iter().find(|f| f.address == "owner+news@example.test").unwrap();
        assert_eq!((news.kind, news.belongs_to), (AliasKind::Plus, None));
        let shop = all.iter().find(|f| f.address == "shop@catchall.example").unwrap();
        assert!(!shop.whole_domain, "已经整域登记过的域名不再提示整域登记");

        // 忽略只对这个邮箱生效，关掉重开仍然记得
        db.set_address_dismissed(owner.id, " LIST@lists.example.org ", true)?;
        db.set_address_dismissed(owner.id, "list@lists.example.org", true)?;
        assert!(db.set_address_dismissed(owner.id, "not-an-address", true).is_err());
        assert!(db.set_address_dismissed(-1, "list@lists.example.org", true).is_err());
        drop(db);
        let db = open()?;
        let flags: Vec<(i64, bool)> = db.discover_addresses(None, EVERYTHING, 2000)?.addresses.into_iter()
            .filter(|f| f.address == "list@lists.example.org").map(|f| (f.account_id, f.dismissed)).collect();
        assert_eq!(flags, [(other.id, false), (owner.id, true)]);
        // 默认不列忽略过的；打开"已忽略"开关才列，个数不论开关都给
        let plain = db.discover_addresses(Some(owner.id), DiscoverOptions::default(), 2000)?;
        assert_eq!(plain.addresses.iter().map(|f| f.address.as_str()).collect::<Vec<_>>(), ["team@forward.example.net"]);
        assert_eq!((plain.hidden, plain.dismissed), (3, 1));
        let with_dismissed = db.discover_addresses(Some(owner.id), DiscoverOptions { dismissed: true, covered: false }, 2000)?;
        assert_eq!(with_dismissed.addresses.len(), 2);
        assert_eq!((with_dismissed.hidden, with_dismissed.dismissed), (2, 1));
        // 恢复以后重新照常列出
        db.set_address_dismissed(owner.id, "list@lists.example.org", false)?;
        assert!(!db.discover_addresses(Some(owner.id), EVERYTHING, 2000)?.addresses.iter().any(|f| f.dismissed));
        // 登记一个地址会清掉它的忽略记录，并且不再出现在发现里
        db.set_address_dismissed(other.id, "list@lists.example.org", true)?;
        db.save_alias(&input("list@lists.example.org", other.id, AliasKind::Other), false)?;
        let left: i64 = db.conn().query_row("SELECT count(*) FROM alias_dismissals", [], |r| r.get(0))?;
        assert_eq!(left, 0);
        assert!(!db.discover_addresses(None, EVERYTHING, 2000)?.addresses.iter().any(|f| f.address == "list@lists.example.org"));
        // 删掉邮箱后它的忽略记录跟着清掉
        db.set_address_dismissed(owner.id, "team@forward.example.net", true)?;
        db.delete_accounts(&[owner.id])?;
        let left: i64 = db.conn().query_row("SELECT count(*) FROM alias_dismissals", [], |r| r.get(0))?;
        assert_eq!(left, 0);
        // 旧缓存（还不知道收件人）不参与
        db.forget_recipients();
        assert_eq!(db.discover_addresses(None, EVERYTHING, 2000)?, Discovery::default());
        drop(db);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn 加号地址跟着本体换邮箱() -> Result<()> {
        use AliasKind::*;
        let db = memory_store();
        let a = db.insert_account(&NewAccount::microsoft("owner@example.test", None), &[])?;
        let b = db.insert_account(&NewAccount::microsoft("other@example.test", None), &[])?;
        let owner_of = |address: &str| db.resolve_address(address).unwrap().map(|r| (r.account_id, r.via));

        // 本体和加号地址都在 A，本体在别名簿里换到 B：加号地址一起改过去，同一组地址不会拆到两个邮箱
        db.save_alias(&input("team@forward.example.net", a, Other), false)?;
        db.save_alias(&input("team+x@forward.example.net", a, Plus), false)?;
        db.save_alias(&input("team+x+y@forward.example.net", a, Plus), false)?;
        let refused = db.save_alias(&input("team@forward.example.net", b, Other), false).unwrap_err().to_string();
        assert!(refused.contains("已登记到 owner@example.test"), "{refused}");
        db.save_alias(&input("team@forward.example.net", b, Other), true)?;
        assert_eq!(owner_of("team+x@forward.example.net"), Some((b, Via::Alias)));
        assert_eq!(owner_of("team+x+y@forward.example.net"), Some((b, Via::Alias)));
        assert_eq!(owner_of("team+z@forward.example.net"), Some((b, Via::Plus)));
        // 在原来的邮箱上改加号别名的备注和类型（别名簿编辑时带着 allow_move 提交），不受加号检查影响
        let edited = db.save_alias(&AliasInput { note: Some("购物".into()), ..input("team+x@forward.example.net", b, Plus) }, true)?;
        assert_eq!(edited.note.as_deref(), Some("购物"));
        db.save_alias(&input("team+x@forward.example.net", b, Other), false)?;

        // 先登记加号地址、再把本体登记到别的邮箱：不带 allow_move 报错说明、什么都不改；带上就一起改过去
        db.save_alias(&input("t2+x@forward.example.net", a, Plus), false)?;
        let refused = db.save_alias(&input("t2@forward.example.net", b, Other), false).unwrap_err().to_string();
        assert!(refused.contains("t2+x@forward.example.net 已登记到 owner@example.test"), "{refused}");
        assert_eq!(owner_of("t2@forward.example.net"), None, "报错时本体没有登记");
        db.save_alias(&input("t2@forward.example.net", b, Other), true)?;
        assert_eq!(owner_of("t2+x@forward.example.net"), Some((b, Via::Alias)));
        db.save_alias(&AliasInput { note: Some("改备注".into()), ..input("t2+x@forward.example.net", b, Plus) }, true)?;
        // 本体登记到加号地址已经在的邮箱：不用 allow_move
        db.save_alias(&input("t4+x@forward.example.net", a, Plus), false)?;
        db.save_alias(&input("t4@forward.example.net", a, Other), false)?;

        // 先登记加号地址、本体后来作为账号添加：加号地址仍能在原来的邮箱上编辑，也能换到本体那个邮箱，但不能换到别处
        db.save_alias(&input("t3+x@example.org", a, Plus), false)?;
        let t3 = db.insert_account(&NewAccount::microsoft("t3@example.org", None), &[])?;
        db.save_alias(&AliasInput { note: Some("旧的".into()), ..input("t3+x@example.org", a, Plus) }, true)?;
        let moved = db.save_alias(&input("t3+x@example.org", b, Plus), true).unwrap_err().to_string();
        assert!(moved.contains("本来就归 t3@example.org"), "{moved}");
        db.save_alias(&input("t3+x@example.org", t3, Plus), true)?;

        // 中间隔着登录账号的加号地址跟着那个账号，不跟着更外层的本体
        let middle = db.insert_account(&NewAccount::microsoft("m+a@example.org", None), &[])?;
        db.save_alias(&input("m+a+b@example.org", middle, Plus), false)?;
        db.save_alias(&input("m@example.org", b, Other), false)?;
        assert_eq!(owner_of("m+a+b@example.org"), Some((middle, Via::Alias)));
        Ok(())
    }

    #[test]
    fn 嵌套加号地址认最近的本体() -> Result<()> {
        use AliasKind::*;
        let db = memory_store();
        let a = db.insert_account(&NewAccount::microsoft("owner@example.test", None), &[])?;
        let c = db.insert_account(&NewAccount::microsoft("third@example.test", None), &[])?;
        // a@x.example 既不是账号也没登记，a+b@x.example 登记在 A
        db.save_alias(&input("a+b@x.example", a, Plus), false)?;
        let found = |address: &str| db.resolve_address(address).unwrap().map(|r| (r.account_id, r.recipient, r.via));
        assert_eq!(found("A+b+C@x.example"), Some((a, Some("a+b+c@x.example".into()), Via::Plus)));
        assert!(AddressMatch::Exact("a+b@x.example".into()).matches("a+b+c@x.example"), "筛选规则也认它");
        assert_eq!(found("a+c@x.example"), None, "同一层的别的加号地址不算");
        // 不能登记到别的邮箱，能登记到本体所在的邮箱
        let wrong = db.save_alias(&input("a+b+c@x.example", c, Plus), false).unwrap_err().to_string();
        assert!(wrong.contains("本来就归 owner@example.test"), "{wrong}");
        db.save_alias(&input("a+b+c@x.example", a, Plus), false)?;
        // 近的本体先算数：外层的本体是别的登录账号，也跟着近的
        let outer = db.insert_account(&NewAccount::microsoft("n@y.example", None), &[])?;
        db.save_alias(&input("n+m@y.example", a, Plus), false).unwrap_err();
        db.save_alias(&input("n+m@y.example", outer, Plus), false)?;
        assert_eq!(found("n+m+k@y.example").map(|r| r.0), Some(outer));
        Ok(())
    }

    #[test]
    fn 自动发现先挑出要处理的地址再截断() -> Result<()> {
        use RecipientKind::{Cc, Delivered, To};
        let db = memory_store();
        let add = |email: &str| -> Result<crate::model::Account> {
            let id = db.insert_account(&NewAccount::microsoft(email, None), &[])?;
            db.get_account(id)
        };
        let owner = add("owner@example.test")?;
        let other = add("other@example.test")?;
        db.save_alias(&input("*@catchall.example", owner.id, AliasKind::Domain), false)?;
        db.save_alias(&input("team@forward.example.net", owner.id, AliasKind::Other), false)?;
        let me = || to("owner@example.test", Delivered);
        let mut mails = Vec::new();
        // 整域登记认出的地址，各 2 封；忽略过的地址 3 封；真正要处理的转发地址只有 1 封
        for n in 0..5 {
            for k in 0..2 {
                mails.push(mail(&format!("site{n}-{k}"), 100 + n, FolderKind::Inbox, vec![to(&format!("site{n}@catchall.example"), To), me()]));
            }
        }
        for k in 0..3 {
            mails.push(mail(&format!("ignored-{k}"), 50, FolderKind::Inbox, vec![to("ignored@example.org", To), me()]));
        }
        mails.push(mail("real", 10, FolderKind::Inbox, vec![to("real-forward@example.net", To), me()]));
        // 经由登记的地址、它的加号地址、邮箱自己的加号地址或邮箱本身收到的邮件：抄送里的人是一起收到的
        mails.push(mail("via-alias", 20, FolderKind::Inbox, vec![to("team@forward.example.net", To), to("bob@example.org", Cc), me()]));
        mails.push(mail("via-own-plus", 21, FolderKind::Inbox, vec![to("owner+news@example.test", To), to("carol@example.org", Cc), me()]));
        mails.push(mail("via-self", 22, FolderKind::Inbox, vec![to("owner@example.test", To), to("dave@example.org", Cc)]));
        mails.push(mail("via-alias-plus", 23, FolderKind::Inbox, vec![to("team+x@forward.example.net", To), to("erin@example.org", Cc), me()]));
        // 别的邮箱的加号地址出现在这个邮箱里：它只能跟着本体
        mails.push(mail("other-plus", 5, FolderKind::Inbox, vec![to("other+x@example.test", To), me()]));
        db.save_mail_page(&owner, "r", "s", &mails)?;
        db.set_address_dismissed(owner.id, "ignored@example.org", true)?;

        // 上限是 5：已被认出的 5 个和忽略过的 1 个不占名额，要处理的地址照样列出
        let plain = db.discover_addresses(Some(owner.id), DiscoverOptions::default(), 5)?;
        assert_eq!(plain.addresses.iter().map(|f| f.address.as_str()).collect::<Vec<_>>(), ["real-forward@example.net"]);
        // 被藏起来的：5 个整域认出的、忽略的、邮箱自己的加号地址、登记地址的加号地址、别的邮箱的加号地址
        assert_eq!((plain.hidden, plain.dismissed, plain.truncated), (9, 1, false));
        // 打开两个开关时按出现次数排，超出上限的标出来
        let everything = db.discover_addresses(Some(owner.id), EVERYTHING, 5)?;
        assert_eq!(everything.addresses[0].address, "ignored@example.org");
        assert_eq!((everything.addresses.len(), everything.hidden, everything.truncated), (5, 0, true));
        let everything = db.discover_addresses(Some(owner.id), EVERYTHING, 2000)?.addresses;
        let listed: Vec<&str> = everything.iter().map(|f| f.address.as_str()).collect();
        for together in ["bob@example.org", "carol@example.org", "dave@example.org", "erin@example.org"] {
            assert!(!listed.contains(&together), "一起收到的 {together} 不该列出：{listed:?}");
        }
        let rule = |address: &str| everything.iter().find(|f| f.address == address).map(|f| (f.covered_by.clone(), f.belongs_to));
        assert_eq!(rule("owner+news@example.test"), Some((Some("owner@example.test".into()), None)));
        assert_eq!(rule("team+x@forward.example.net"), Some((Some("team@forward.example.net".into()), None)));
        assert_eq!(rule("other+x@example.test"), Some((Some("other@example.test".into()), Some(other.id))));
        Ok(())
    }
}
