//! 代理清单的存取，以及一个邮箱最终走哪个代理。

use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension, params};

use super::{Store, is_foreign_key_violation, now_ms, proxy_route_from_row};
use crate::netroute::proxy_parts;
use crate::proxy::{ProxyEntry, ProxyRoute};
use crate::receive::DefaultRoute;
use crate::secrets::Sealed;
use crate::{Error, Result};

pub(super) const PROXY_CONTEXT: &[u8] = b"freemail:proxy:1";
const PROXY_NOTE_MAX_CHARS: usize = 64;

/// "这个邮箱现在是从代理池分配的"。`a` 是 accounts，`g` 是它左连接的 groups，
/// `?1` 是全局设置是不是从代理池分配。和 `effective` 是同一条规则的两种写法。
const POOLED: &str = "(a.proxy_mode = 'pool' OR (a.proxy_mode = 'inherit' AND \
     (coalesce(g.proxy_mode, 'inherit') = 'pool' OR (coalesce(g.proxy_mode, 'inherit') = 'inherit' AND ?1))))";

/// 邮箱自己、所在分组、全局设置三层看下来，最后走哪条路。
#[derive(Debug, PartialEq, Eq)]
enum Effective<'a> {
    Direct,
    Url(&'a str),
    Fixed(i64),
    Pool,
}

fn effective<'a>(account: ProxyRoute, group: Option<ProxyRoute>, fallback: DefaultRoute<'a>) -> Effective<'a> {
    let own = match account {
        ProxyRoute::Inherit => group.unwrap_or_default(),
        own => own,
    };
    match own {
        ProxyRoute::Direct => Effective::Direct,
        ProxyRoute::Pool => Effective::Pool,
        ProxyRoute::Fixed { proxy_id } => Effective::Fixed(proxy_id),
        ProxyRoute::Inherit => match fallback {
            DefaultRoute::Direct => Effective::Direct,
            DefaultRoute::Url(url) => Effective::Url(url),
            DefaultRoute::Pool => Effective::Pool,
        },
    }
}

impl Store {
    fn open_proxy(&self, sealed: &Sealed) -> Result<String> {
        String::from_utf8(self.cipher.open(PROXY_CONTEXT, sealed)?).map_err(|_| Error::Crypto)
    }

    fn proxy_url_in(&self, conn: &Connection, id: i64) -> Result<Option<String>> {
        conn.query_row("SELECT nonce, ciphertext FROM proxies WHERE id = ?1", [id], |row| {
            Ok(Sealed { nonce: row.get(0)?, ciphertext: row.get(1)? })
        })
        .optional()?
        .map(|sealed| self.open_proxy(&sealed))
        .transpose()
    }

    /// 一个代理的完整地址，带凭据。只给建立连接用。
    pub(crate) fn proxy_url(&self, id: i64) -> Result<String> {
        self.proxy_url_in(&self.conn(), id)?.ok_or(Error::NotFound)
    }

    /// 清单，连同每个代理现在有多少邮箱、多少分组在用。
    pub(crate) fn list_proxies(&self, pool_by_default: bool) -> Result<Vec<ProxyEntry>> {
        let conn = self.conn();
        let mut statement = conn.prepare(&format!(
            "SELECT p.id, p.nonce, p.ciphertext, p.note, p.in_pool,
               (SELECT count(*) FROM accounts a WHERE a.proxy_mode = 'fixed' AND a.proxy_id = p.id)
               + (SELECT count(*) FROM groups g JOIN accounts a ON a.group_id = g.id
                  WHERE g.proxy_mode = 'fixed' AND g.proxy_id = p.id AND a.proxy_mode = 'inherit')
               + (SELECT count(*) FROM accounts a LEFT JOIN groups g ON g.id = a.group_id
                  WHERE p.in_pool AND a.pool_proxy_id = p.id AND {POOLED}),
               (SELECT count(*) FROM groups g WHERE g.proxy_mode = 'fixed' AND g.proxy_id = p.id)
             FROM proxies p ORDER BY p.id"
        ))?;
        let rows = statement
            .query_map([pool_by_default], |row| {
                Ok((
                    Sealed { nonce: row.get(1)?, ciphertext: row.get(2)? },
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, bool>(4)?,
                    row.get::<_, i64>(5)? as usize,
                    row.get::<_, i64>(6)? as usize,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|(sealed, id, note, in_pool, accounts, groups)| {
                let parts = proxy_parts(&self.open_proxy(&sealed)?)?;
                Ok(ProxyEntry {
                    id,
                    scheme: parts.scheme.into(),
                    host: parts.host,
                    port: parts.port,
                    username: parts.username,
                    note,
                    in_pool,
                    accounts,
                    groups,
                })
            })
            .collect()
    }

    /// 把一批整理过的地址加进清单，已经有的跳过。返回（新加的个数，跳过的个数）。
    pub(crate) fn add_proxies(&self, urls: &[String], in_pool: bool) -> Result<(usize, usize)> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let mut known = HashSet::new();
        {
            // 地址是加密的，库里比不了，只能解开来比
            let mut statement = tx.prepare("SELECT nonce, ciphertext FROM proxies")?;
            let sealed = statement
                .query_map([], |row| Ok(Sealed { nonce: row.get(0)?, ciphertext: row.get(1)? }))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for sealed in sealed {
                known.insert(self.open_proxy(&sealed)?);
            }
        }
        let now = now_ms();
        let mut added = 0;
        {
            let mut insert =
                tx.prepare("INSERT INTO proxies (nonce, ciphertext, in_pool, created_at) VALUES (?1, ?2, ?3, ?4)")?;
            for url in urls {
                if known.insert(url.clone()) {
                    let sealed = self.cipher.seal(PROXY_CONTEXT, url.as_bytes())?;
                    insert.execute(params![sealed.nonce, sealed.ciphertext, in_pool, now])?;
                    added += 1;
                }
            }
        }
        tx.commit()?;
        Ok((added, urls.len() - added))
    }

    /// 改备注和是否参与自动分配。地址不能改：要换就删掉重新加。
    pub(crate) fn update_proxy(&self, id: i64, note: Option<&str>, in_pool: bool) -> Result<()> {
        let note = note.map(str::trim).filter(|text| !text.is_empty());
        if note.is_some_and(|text| text.chars().count() > PROXY_NOTE_MAX_CHARS) {
            return Err(Error::Invalid(format!("代理备注最多 {PROXY_NOTE_MAX_CHARS} 个字符")));
        }
        match self
            .conn()
            .execute("UPDATE proxies SET note = ?2, in_pool = ?3 WHERE id = ?1", params![id, note, in_pool])?
        {
            0 => Err(Error::NotFound),
            _ => Ok(()),
        }
    }

    /// 删除一批代理，返回实际删掉的个数。还被邮箱、分组或转发规则指定着的不能删，整批都不动。
    /// 代理池分出去的不拦：那些邮箱下次联网时会重新分到别的代理。
    pub(crate) fn delete_proxies(&self, ids: &[i64]) -> Result<usize> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let (mut accounts, mut groups, mut rules, mut deleted) = (0i64, 0i64, 0i64, 0);
        for id in ids.iter().collect::<HashSet<_>>() {
            accounts += tx.query_row(
                "SELECT count(*) FROM accounts WHERE proxy_mode = 'fixed' AND proxy_id = ?1",
                [id],
                |row| row.get::<_, i64>(0),
            )?;
            groups += tx.query_row(
                "SELECT count(*) FROM groups WHERE proxy_mode = 'fixed' AND proxy_id = ?1",
                [id],
                |row| row.get::<_, i64>(0),
            )?;
            rules += tx.query_row("SELECT count(*) FROM forward_rules WHERE proxy_id = ?1", [id], |row| row.get::<_, i64>(0))?;
        }
        if rules > 0 {
            return Err(Error::Invalid(format!(
                "还有 {accounts} 个邮箱、{groups} 个分组、{rules} 条转发规则指定了要删的代理，不能删除。请先给它们换一个代理或改成别的方式"
            )));
        }
        if accounts + groups > 0 {
            return Err(Error::Invalid(format!(
                "还有 {accounts} 个邮箱、{groups} 个分组指定了要删的代理，不能删除。请先给它们换一个代理或改成别的方式"
            )));
        }
        for id in ids {
            deleted += tx.execute("DELETE FROM proxies WHERE id = ?1", [id])?;
        }
        tx.commit()?;
        Ok(deleted)
    }

    /// 给一批邮箱设置走哪条路。返回去重后处理的邮箱数；选择里有已删除的邮箱时整批回滚。
    pub(crate) fn set_accounts_proxy(&self, ids: &[i64], route: ProxyRoute) -> Result<usize> {
        if ids.is_empty() {
            return Err(Error::Invalid("请先选择要设置代理的邮箱".into()));
        }
        let (mode, proxy_id) = route.columns();
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let now = now_ms();
        let mut processed = HashSet::with_capacity(ids.len());
        {
            let mut update = tx
                .prepare_cached("UPDATE accounts SET proxy_mode = ?2, proxy_id = ?3, updated_at = ?4 WHERE id = ?1")?;
            for &id in ids {
                if !processed.insert(id) {
                    continue;
                }
                match update.execute(params![id, mode, proxy_id, now]) {
                    Ok(1) => {}
                    Ok(_) => return Err(Error::Invalid("所选邮箱已发生变化，请重新选择后再设置代理".into())),
                    Err(e) if is_foreign_key_violation(&e) => return Err(missing_proxy()),
                    Err(e) => return Err(e.into()),
                }
            }
        }
        commit_route(tx)?;
        Ok(processed.len())
    }

    /// 给分组设置走哪条路：组里跟随分组的邮箱都用它。
    pub(crate) fn set_group_proxy(&self, id: i64, route: ProxyRoute) -> Result<()> {
        let (mode, proxy_id) = route.columns();
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        match tx.execute("UPDATE groups SET proxy_mode = ?2, proxy_id = ?3 WHERE id = ?1", params![id, mode, proxy_id]) {
            Ok(0) => return Err(Error::NotFound),
            Ok(_) => {}
            Err(e) if is_foreign_key_violation(&e) => return Err(missing_proxy()),
            Err(e) => return Err(e.into()),
        }
        commit_route(tx)
    }

    /// 清掉代理池已经分好的结果，各邮箱下次联网时重新分。返回清掉了多少个邮箱的分配。
    pub(crate) fn reset_proxy_pool(&self) -> Result<usize> {
        Ok(self
            .conn()
            .execute("UPDATE accounts SET pool_proxy_id = NULL WHERE pool_proxy_id IS NOT NULL", [])?)
    }

    /// 这个邮箱现在是不是经代理联网。只看设置，不分配。
    pub(crate) fn account_uses_proxy(&self, account_id: i64, fallback: DefaultRoute<'_>) -> Result<bool> {
        let (account, group, _) = read_routes(&self.conn(), account_id)?;
        Ok(effective(account, group, fallback) != Effective::Direct)
    }

    /// 这个邮箱联网要用的代理地址，带凭据；`None` 是直连。
    ///
    /// 该走代理却没有可用的代理时报错，不改走直连。从代理池分配的邮箱第一次到这里时
    /// 分一个当前用的人最少的代理并记下来，以后一直用它，直到它被删掉或者退出自动分配。
    pub(crate) fn resolve_proxy(&self, account_id: i64, fallback: DefaultRoute<'_>) -> Result<Option<String>> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let (account, group, assigned) = read_routes(&tx, account_id)?;
        let url = match effective(account, group, fallback) {
            Effective::Direct => None,
            Effective::Url(url) => Some(url.to_owned()),
            Effective::Fixed(id) => Some(self.proxy_url_in(&tx, id)?.ok_or_else(missing_proxy)?),
            Effective::Pool => {
                let kept: Option<i64> = match assigned {
                    Some(id) => tx
                        .query_row("SELECT id FROM proxies WHERE id = ?1 AND in_pool", [id], |row| row.get(0))
                        .optional()?,
                    None => None,
                };
                let id = match kept {
                    Some(id) => id,
                    None => {
                        let id = least_loaded(&tx, fallback)?;
                        tx.execute("UPDATE accounts SET pool_proxy_id = ?2 WHERE id = ?1", params![account_id, id])?;
                        id
                    }
                };
                Some(self.proxy_url_in(&tx, id)?.ok_or_else(missing_proxy)?)
            }
        };
        tx.commit()?;
        Ok(url)
    }
}

impl Store {
    /// 还没保存的邮箱（添加前的连接测试）该走哪个代理：按它将要进的分组和全局设置来。
    /// 从代理池分配的话用当前最空的那个，但不记下来；保存后第一次联网时再正式分。
    pub(crate) fn resolve_new_proxy(&self, group_id: Option<i64>, fallback: DefaultRoute<'_>) -> Result<Option<String>> {
        let conn = self.conn();
        let group = match group_id {
            Some(id) => conn
                .query_row("SELECT proxy_mode, proxy_id FROM groups WHERE id = ?1", [id], |row| proxy_route_from_row(row, 0))
                .optional()?,
            None => None,
        };
        let id = match effective(ProxyRoute::Inherit, group, fallback) {
            Effective::Direct => return Ok(None),
            Effective::Url(url) => return Ok(Some(url.to_owned())),
            Effective::Fixed(id) => id,
            Effective::Pool => least_loaded(&conn, fallback)?,
        };
        Ok(Some(self.proxy_url_in(&conn, id)?.ok_or_else(missing_proxy)?))
    }
}

/// 代理池里现在分到邮箱最少的那个代理。一个可分配的都没有时报错。
fn least_loaded(conn: &Connection, fallback: DefaultRoute<'_>) -> Result<i64> {
    conn.query_row(
        &format!(
            "SELECT p.id FROM proxies p WHERE p.in_pool
             ORDER BY (SELECT count(*) FROM accounts a LEFT JOIN groups g ON g.id = a.group_id
                       WHERE a.pool_proxy_id = p.id AND {POOLED}), p.id
             LIMIT 1"
        ),
        [fallback == DefaultRoute::Pool],
        |row| row.get(0),
    )
    .optional()?
    .ok_or_else(|| Error::Invalid("代理池里没有可以分配的代理。请先在代理池里添加，或者把这个邮箱改成直连".into()))
}

fn missing_proxy() -> Error {
    Error::Invalid("指定的代理已经不在清单里了，请重新设置代理".into())
}

/// 外键是提交时才检查的话，指向不存在的代理会在这里报出来。
fn commit_route(tx: rusqlite::Transaction<'_>) -> Result<()> {
    match tx.commit() {
        Ok(()) => Ok(()),
        Err(e) if is_foreign_key_violation(&e) => Err(missing_proxy()),
        Err(e) => Err(e.into()),
    }
}

/// 邮箱自己的设置、所在分组的设置（未分组时为空）、代理池已经分给它的代理。
fn read_routes(conn: &Connection, account_id: i64) -> Result<(ProxyRoute, Option<ProxyRoute>, Option<i64>)> {
    conn.query_row(
        "SELECT a.proxy_mode, a.proxy_id, g.id IS NOT NULL, coalesce(g.proxy_mode, 'inherit'), g.proxy_id,
                a.pool_proxy_id
         FROM accounts a LEFT JOIN groups g ON g.id = a.group_id WHERE a.id = ?1",
        [account_id],
        |row| {
            let group = if row.get::<_, bool>(2)? { Some(proxy_route_from_row(row, 3)?) } else { None };
            Ok((proxy_route_from_row(row, 0)?, group, row.get(5)?))
        },
    )
    .optional()?
    .ok_or(Error::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::NewAccount;
    use crate::store::tests::memory_store;

    const A: &str = "socks5h://10.0.0.1:1080";
    const B: &str = "socks5h://user:secret-proxy-word@10.0.0.2:1080";
    const C: &str = "http://10.0.0.3:8080/";

    fn accounts(store: &Store, count: usize) -> Vec<i64> {
        (0..count)
            .map(|n| store.insert_account(&NewAccount::microsoft(format!("box{n}@example.com"), None), &[]).unwrap())
            .collect()
    }

    fn proxies(store: &Store, urls: &[&str]) -> Vec<i64> {
        let urls: Vec<String> = urls.iter().map(|url| (*url).to_owned()).collect();
        store.add_proxies(&urls, true).unwrap();
        store.list_proxies(false).unwrap().into_iter().map(|proxy| proxy.id).collect()
    }

    #[test]
    fn 清单加密保存且重复的不再加() -> Result<()> {
        let store = memory_store();
        assert_eq!(store.add_proxies(&[A.into(), B.into()], true)?, (2, 0));
        assert_eq!(store.add_proxies(&[B.into(), C.into()], false)?, (1, 1));
        let list = store.list_proxies(false)?;
        assert_eq!(list.len(), 3);
        assert_eq!(
            (list[1].scheme.as_str(), list[1].host.as_str(), list[1].port, list[1].username.as_deref()),
            ("socks5", "10.0.0.2", 1080, Some("user"))
        );
        assert_eq!((list[0].in_pool, list[2].in_pool), (true, false));
        assert_eq!(store.proxy_url(list[1].id)?, B);
        let raw: Vec<u8> = store.conn().query_row("SELECT ciphertext FROM proxies WHERE id = ?1", [list[1].id], |r| r.get(0))?;
        assert!(!String::from_utf8_lossy(&raw).contains("secret-proxy-word"));
        assert!(!serde_json::to_string(&list).unwrap().contains("secret-proxy-word"), "给界面的清单里没有密码");

        store.update_proxy(list[0].id, Some("  美国一号 "), false)?;
        let first = &store.list_proxies(false)?[0];
        assert_eq!((first.note.as_deref(), first.in_pool), (Some("美国一号"), false));
        store.update_proxy(list[0].id, Some("  "), true)?;
        assert_eq!(store.list_proxies(false)?[0].note, None);
        assert!(store.update_proxy(list[0].id, Some(&"长".repeat(65)), true).is_err());
        assert!(matches!(store.update_proxy(999, None, true), Err(Error::NotFound)));
        Ok(())
    }

    #[test]
    fn 邮箱看分组分组看全局且该走代理时不会落到直连() -> Result<()> {
        let store = memory_store();
        let ids = accounts(&store, 3);
        let proxy = proxies(&store, &[A, B]);
        let group = store.create_group("甲组")?.id;
        store.set_accounts_group(&ids[..2], Some(group))?;
        let global = "http://127.0.0.1:9999/";

        // 都没设置：跟全局
        assert_eq!(store.resolve_proxy(ids[0], DefaultRoute::Direct)?, None);
        assert_eq!(store.resolve_proxy(ids[0], DefaultRoute::Url(global))?.as_deref(), Some(global));
        assert!(!store.account_uses_proxy(ids[0], DefaultRoute::Direct)?);
        assert!(store.account_uses_proxy(ids[0], DefaultRoute::Url(global))?);

        // 分组指定了代理：组里跟随的邮箱用它，组外的不受影响
        store.set_group_proxy(group, ProxyRoute::Fixed { proxy_id: proxy[1] })?;
        assert_eq!(store.list_groups()?[0].proxy, ProxyRoute::Fixed { proxy_id: proxy[1] });
        assert_eq!(store.resolve_proxy(ids[0], DefaultRoute::Direct)?.as_deref(), Some(B));
        assert_eq!(store.resolve_proxy(ids[2], DefaultRoute::Direct)?, None);

        // 邮箱自己的设置盖过分组
        assert_eq!(store.set_accounts_proxy(&[ids[1], ids[1]], ProxyRoute::Direct)?, 1);
        assert_eq!(store.get_account(ids[1])?.proxy, ProxyRoute::Direct);
        assert_eq!(store.resolve_proxy(ids[1], DefaultRoute::Url(global))?, None);
        store.set_accounts_proxy(&[ids[1]], ProxyRoute::Fixed { proxy_id: proxy[0] })?;
        assert_eq!(store.resolve_proxy(ids[1], DefaultRoute::Direct)?.as_deref(), Some(A));

        let listed = store.list_proxies(false)?;
        assert_eq!((listed[0].accounts, listed[0].groups), (1, 0));
        assert_eq!((listed[1].accounts, listed[1].groups), (1, 1), "跟随分组的那一个邮箱算在内");

        // 分组改成直连：全局代理也盖不过它
        store.set_group_proxy(group, ProxyRoute::Direct)?;
        assert_eq!(store.resolve_proxy(ids[0], DefaultRoute::Url(global))?, None);

        // 指定不存在的代理存不进去；选择里有不存在的邮箱时整批不改
        assert!(store.set_accounts_proxy(&[ids[2]], ProxyRoute::Fixed { proxy_id: 999 }).is_err());
        assert!(store.set_group_proxy(group, ProxyRoute::Fixed { proxy_id: 999 }).is_err());
        assert!(store.set_accounts_proxy(&[ids[2], -1], ProxyRoute::Direct).is_err());
        assert_eq!(store.get_account(ids[2])?.proxy, ProxyRoute::Inherit);
        assert!(store.set_accounts_proxy(&[], ProxyRoute::Direct).is_err());
        assert!(matches!(store.set_group_proxy(999, ProxyRoute::Direct), Err(Error::NotFound)));
        assert!(matches!(store.resolve_proxy(999, DefaultRoute::Direct), Err(Error::NotFound)));
        Ok(())
    }

    #[test]
    fn 删掉的代理编号不给新加的用() -> Result<()> {
        let store = memory_store();
        let ids = proxies(&store, &[A, B]);
        store.delete_proxies(&[ids[1]])?;
        let after = proxies(&store, &[C]);
        assert_eq!(after.len(), 2);
        assert!(after[1] > ids[1], "新加的拿到了删掉的编号：{ids:?} -> {after:?}");
        Ok(())
    }

    #[test]
    fn 被指定的代理不能删而代理池分出去的可以() -> Result<()> {
        let store = memory_store();
        let ids = accounts(&store, 2);
        let proxy = proxies(&store, &[A, B, C]);
        let group = store.create_group("甲组")?.id;
        store.set_accounts_proxy(&[ids[0]], ProxyRoute::Fixed { proxy_id: proxy[0] })?;
        store.set_group_proxy(group, ProxyRoute::Fixed { proxy_id: proxy[1] })?;

        let refused = store.delete_proxies(&[proxy[0], proxy[1], proxy[2]]).unwrap_err().to_string();
        assert!(refused.contains("1 个邮箱") && refused.contains("1 个分组"), "{refused}");
        assert_eq!(store.list_proxies(false)?.len(), 3, "有一个不能删时整批都不动");

        // 万一库里指定的代理真的没了（绕过检查直接删掉）：报错，不改走直连
        {
            let conn = store.conn();
            conn.pragma_update(None, "foreign_keys", false)?;
            conn.execute("DELETE FROM proxies WHERE id = ?1", [proxy[2]])?;
            conn.execute("UPDATE accounts SET proxy_id = ?2 WHERE id = ?1", params![ids[1], proxy[2]])?;
            conn.execute("UPDATE accounts SET proxy_mode = 'fixed' WHERE id = ?1", [ids[1]])?;
            conn.pragma_update(None, "foreign_keys", true)?;
        }
        let gone = store.resolve_proxy(ids[1], DefaultRoute::Direct).unwrap_err().to_string();
        assert!(gone.contains("已经不在清单里"), "{gone}");
        assert!(store.account_uses_proxy(ids[1], DefaultRoute::Direct)?);
        store.set_accounts_proxy(&[ids[1]], ProxyRoute::Inherit)?;

        // 换成别的方式以后就能删了
        store.set_accounts_proxy(&[ids[0]], ProxyRoute::Pool)?;
        store.set_group_proxy(group, ProxyRoute::Inherit)?;
        assert_eq!(store.resolve_proxy(ids[0], DefaultRoute::Direct)?.as_deref(), Some(A));
        assert_eq!(store.delete_proxies(&[proxy[0], proxy[0], 999])?, 1);
        // 分到的代理被删了：下次重新分一个，不会落到直连
        assert_eq!(store.resolve_proxy(ids[0], DefaultRoute::Direct)?.as_deref(), Some(B));
        Ok(())
    }

    #[test]
    fn 被转发规则指定的代理删不掉() -> Result<()> {
        use crate::forward::ForwardScope;
        use crate::store::forward::tests::{WECOM, input};
        let store = memory_store();
        let ids = accounts(&store, 1);
        let proxy = proxies(&store, &[A, B]);
        store.set_accounts_proxy(&ids, ProxyRoute::Fixed { proxy_id: proxy[1] })?;
        let mut rule = input("经代理转发", ForwardScope::All, Some(WECOM));
        rule.proxy_id = Some(proxy[0]);
        let rule_id = store.save_forward_rule(None, &rule)?;

        let refused = store.delete_proxies(&[proxy[0]]).unwrap_err().to_string();
        assert!(refused.contains("0 个邮箱、0 个分组、1 条转发规则"), "{refused}");
        let both = store.delete_proxies(&[proxy[0], proxy[1]]).unwrap_err().to_string();
        assert!(both.contains("1 个邮箱、0 个分组、1 条转发规则"), "{both}");
        assert_eq!(store.list_proxies(false)?.len(), 2, "整批都不动");

        // 规则改成直连以后就能删了
        rule.proxy_id = None;
        rule.target = None;
        store.save_forward_rule(Some(rule_id), &rule)?;
        assert_eq!(store.delete_proxies(&[proxy[0]])?, 1);
        Ok(())
    }

    #[test]
    fn 代理池分配均衡固定且只算真正在用代理池的邮箱() -> Result<()> {
        let store = memory_store();
        let ids = accounts(&store, 7);
        let pool = DefaultRoute::Pool;

        // 池是空的：报错，不直连
        let empty = store.resolve_proxy(ids[0], pool).unwrap_err().to_string();
        assert!(empty.contains("代理池里没有可以分配的代理"), "{empty}");

        let proxy = proxies(&store, &[A, B, C]);
        let used = |store: &Store| -> Vec<usize> {
            store.list_proxies(true).unwrap().iter().map(|proxy| proxy.accounts).collect()
        };
        let first: Vec<_> = ids[..6].iter().map(|&id| store.resolve_proxy(id, pool).unwrap().unwrap()).collect();
        assert_eq!(used(&store), [2, 2, 2], "六个邮箱三个代理，每个两个");
        // 再问一遍还是原来那个
        let again: Vec<_> = ids[..6].iter().map(|&id| store.resolve_proxy(id, pool).unwrap().unwrap()).collect();
        assert_eq!(first, again);

        // 两个邮箱改成直连以后不再占名额：新来的邮箱补到空出来的代理上
        let leaving: Vec<i64> = ids[..6].iter().copied().filter(|&id| store.resolve_proxy(id, pool).unwrap().as_deref() == Some(A)).collect();
        store.set_accounts_proxy(&leaving, ProxyRoute::Direct)?;
        assert_eq!(used(&store), [0, 2, 2]);
        assert_eq!(store.resolve_proxy(ids[6], pool)?.as_deref(), Some(A));
        // 改回来还是用原来分到的那个
        store.set_accounts_proxy(&leaving, ProxyRoute::Inherit)?;
        assert_eq!(store.resolve_proxy(leaving[0], pool)?.as_deref(), Some(A));
        assert_eq!(used(&store), [3, 2, 2]);

        // 全局不是代理池时，跟随全局的邮箱不算代理池的
        assert_eq!(store.list_proxies(false)?.iter().map(|proxy| proxy.accounts).sum::<usize>(), 0);

        // 一个代理退出自动分配：原来分到它的邮箱下次换到别的代理上
        store.update_proxy(proxy[0], None, false)?;
        for &id in &ids {
            assert_ne!(store.resolve_proxy(id, pool)?.as_deref(), Some(A));
        }
        assert_eq!(used(&store), [0, 4, 3]);

        // 还没保存的邮箱：用现在最空的那个，但不占名额
        assert_eq!(store.resolve_new_proxy(None, pool)?.as_deref(), Some(C));
        assert_eq!(used(&store), [0, 4, 3]);
        assert_eq!(store.resolve_new_proxy(None, DefaultRoute::Direct)?, None);
        let group = store.create_group("新邮箱要进的组")?.id;
        store.set_group_proxy(group, ProxyRoute::Fixed { proxy_id: proxy[0] })?;
        assert_eq!(store.resolve_new_proxy(Some(group), DefaultRoute::Direct)?.as_deref(), Some(A));
        store.set_group_proxy(group, ProxyRoute::Direct)?;
        assert_eq!(store.resolve_new_proxy(Some(group), pool)?, None, "分组设了直连，盖过全局的代理池");

        // 全部重新分
        store.update_proxy(proxy[0], None, true)?;
        assert_eq!(store.reset_proxy_pool()?, 7);
        assert_eq!(used(&store), [0, 0, 0]);
        for &id in &ids {
            store.resolve_proxy(id, pool)?;
        }
        assert_eq!(used(&store), [3, 2, 2]);
        Ok(())
    }

    #[test]
    fn 从第十三版升级后邮箱和分组都跟随全局设置() -> Result<()> {
        use crate::secrets::Cipher;
        use crate::store::{MIGRATIONS, migrate};
        let mut conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", true)?;
        migrate(&mut conn, &MIGRATIONS[..13])?;
        conn.execute_batch(
            "INSERT INTO groups (id, name, created_at) VALUES (1, '旧分组', 1);
             INSERT INTO accounts (id, email, provider, auth_kind, state, group_id, created_at, updated_at)
             VALUES (1, 'old@example.com', 'microsoft', 'oauth2', 'ok', 1, 1, 1);",
        )?;
        let store = Store::init(conn, Cipher::from_key(&[9; 32])?)?;
        assert_eq!(store.get_account(1)?.proxy, ProxyRoute::Inherit);
        assert_eq!(store.list_groups()?[0].proxy, ProxyRoute::Inherit);
        assert!(store.list_proxies(false)?.is_empty());
        assert_eq!(store.resolve_proxy(1, DefaultRoute::Direct)?, None);
        Ok(())
    }
}
