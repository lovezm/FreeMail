//! 领取和取号：先挑后改都在同一个事务里，再加上 `used_at IS NULL` 条件，同一个邮箱不会被领走两次。
//!
//! Store 只有一条连接，放在 Mutex 后面，所有写库操作本来就是串行的：本地 API 的脚本和脚本之间、
//! 脚本和界面按 N 取号（`take_account`）之间都不会重复领取。挑号规则见 `crate::take`。

use std::collections::HashSet;

use rusqlite::{OptionalExtension, params};

use super::{ACCOUNT_COLUMNS, Store, account_from_row};
use crate::model::{Account, now_ms};
use crate::take::{Pick, Shortage, TakeFacts, TakeRange, pick_next};
use crate::{Error, Result};

/// 领到的邮箱。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claimed {
    pub id: i64,
    pub email: String,
    /// 所在的分组，未分组为空
    pub group_id: Option<i64>,
}

/// 领取的结果。不放整个 `Account`：它比 `Shortage` 大很多，枚举的两边会差得太远。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Claim {
    Taken(Claimed),
    None(Shortage),
}

const TAKE_SQL: &str = "UPDATE accounts SET used_at = ?2, updated_at = ?2 WHERE id = ?1 AND used_at IS NULL";

impl Store {
    /// 在范围里按侧栏顺序挑第一个能取的邮箱，标为已用。`probing` 是调用方先拍好的「正在检测」快照：
    /// 持着库锁时不去碰外壳的锁。范围是一个已经不在的分组时报 `NotFound`，不落到未分组里领错号。
    pub fn claim_next_unused(&self, range: TakeRange, probing: &HashSet<i64>) -> Result<Claim> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let accounts: Vec<Account> = {
            let mut statement = tx.prepare(&format!("SELECT {ACCOUNT_COLUMNS} FROM accounts ORDER BY sort_order, id"))?;
            statement.query_map([], account_from_row)?.collect::<rusqlite::Result<_>>()?
        };
        let groups: Vec<i64> = {
            let mut statement = tx.prepare("SELECT id FROM groups ORDER BY sort_order, id")?;
            statement.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        if let TakeRange::Group(Some(id)) = range
            && !groups.contains(&id)
        {
            return Err(Error::NotFound);
        }
        let facts: Vec<TakeFacts> =
            accounts.iter().map(|account| TakeFacts::of(account, probing.contains(&account.id))).collect();
        let id = match pick_next(&facts, &groups, range) {
            Pick::Found(id) => id,
            Pick::None(shortage) => return Ok(Claim::None(shortage)),
        };
        let account = accounts.into_iter().find(|account| account.id == id).ok_or(Error::NotFound)?;
        if tx.execute(TAKE_SQL, params![id, now_ms()])? != 1 {
            return Err(Error::Invalid("领取时这个邮箱刚被改动，请重试".into()));
        }
        tx.commit()?;
        Ok(Claim::Taken(Claimed { id, email: account.email, group_id: account.group_id }))
    }

    /// 按 N 取号：只在这个邮箱仍未用时标上，返回真。已经用了（比如刚被本地 API 的脚本领走）返回假，
    /// 时刻不动；邮箱不在了报 `NotFound`。
    pub fn take_account(&self, id: i64) -> Result<bool> {
        let conn = self.conn();
        if conn.execute(TAKE_SQL, params![id, now_ms()])? == 1 {
            return Ok(true);
        }
        match conn.query_row("SELECT 1 FROM accounts WHERE id = ?1", [id], |_| Ok(())).optional()? {
            Some(()) => Ok(false),
            None => Err(Error::NotFound),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier};

    use super::*;
    use crate::model::NewAccount;
    use crate::store::tests::memory_store;
    use crate::take::{BlockerCounts, NoneReason};

    /// 新建一个状态可用的邮箱，放进分组（空是未分组）。
    fn ready(db: &Store, email: &str, group: Option<i64>) -> i64 {
        let id = db.insert_account(&NewAccount::microsoft(email, None), &[]).unwrap();
        db.conn().execute("UPDATE accounts SET state = 'ok', last_probe_at = 1000 WHERE id = ?1", [id]).unwrap();
        if group.is_some() {
            db.set_accounts_group(&[id], group).unwrap();
        }
        id
    }

    fn taken(claim: Result<Claim>) -> String {
        match claim.unwrap() {
            Claim::Taken(claimed) => claimed.email,
            Claim::None(shortage) => panic!("应该领到：{shortage:?}"),
        }
    }

    fn shortage(claim: Result<Claim>) -> Shortage {
        match claim.unwrap() {
            Claim::None(shortage) => shortage,
            Claim::Taken(claimed) => panic!("不该领到：{claimed:?}"),
        }
    }

    #[test]
    fn 几个线程同时领取拿到不同的邮箱() {
        let db = Arc::new(memory_store());
        let mut emails: Vec<String> = (0..6).map(|n| format!("box{n}@example.com")).collect();
        for email in &emails {
            ready(&db, email, None);
        }
        let barrier = Arc::new(Barrier::new(6));
        let threads: Vec<_> = (0..6)
            .map(|_| {
                let (db, barrier) = (db.clone(), barrier.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    taken(db.claim_next_unused(TakeRange::All, &HashSet::new()))
                })
            })
            .collect();
        let mut got: Vec<String> = threads.into_iter().map(|thread| thread.join().unwrap()).collect();
        got.sort();
        emails.sort();
        assert_eq!(got, emails, "六个线程领到的互不相同");
        assert!(db.list_accounts().unwrap().iter().all(|account| account.used_at.is_some()), "都标上了");
        let none = shortage(db.claim_next_unused(TakeRange::All, &HashSet::new()));
        assert_eq!((none.reason, none.total, none.counts.used), (NoneReason::AllUsed, 6, 6));
    }

    #[test]
    fn 领取的范围和顺序和侧栏一致() {
        let db = memory_store();
        let first = db.create_group("先").unwrap().id;
        let second = db.create_group("后").unwrap().id;
        // 分组按 sort_order 排：「后」排到「先」前面
        db.conn().execute("UPDATE groups SET sort_order = 2 WHERE id = ?1", [first]).unwrap();
        db.conn().execute("UPDATE groups SET sort_order = 1 WHERE id = ?1", [second]).unwrap();
        let loose = ready(&db, "loose@example.com", None);
        ready(&db, "first@example.com", Some(first));
        ready(&db, "second-a@example.com", Some(second));
        let later = ready(&db, "second-b@example.com", Some(second));
        // 组内按 sort_order、编号排
        db.conn().execute("UPDATE accounts SET sort_order = -1 WHERE id = ?1", [later]).unwrap();
        let none = HashSet::new();
        assert_eq!(taken(db.claim_next_unused(TakeRange::All, &none)), "second-b@example.com");
        assert_eq!(taken(db.claim_next_unused(TakeRange::Group(Some(first)), &none)), "first@example.com");
        let empty = shortage(db.claim_next_unused(TakeRange::Group(Some(first)), &none));
        assert_eq!((empty.reason, empty.total), (NoneReason::AllUsed, 1), "分组里取完了不跑到别的分组");
        assert_eq!(taken(db.claim_next_unused(TakeRange::Group(None), &none)), "loose@example.com");
        match db.claim_next_unused(TakeRange::All, &none).unwrap() {
            Claim::Taken(claimed) => assert_eq!((claimed.email.as_str(), claimed.group_id), ("second-a@example.com", Some(second))),
            other => panic!("{other:?}"),
        }
        let all = shortage(db.claim_next_unused(TakeRange::All, &none));
        assert_eq!((all.reason, all.total), (NoneReason::AllUsed, 4));
        // 分组删掉了：不落到未分组里领错号
        db.delete_group(first).unwrap();
        db.set_accounts_used(&[loose], false).unwrap();
        assert!(matches!(db.claim_next_unused(TakeRange::Group(Some(first)), &none), Err(Error::NotFound)));
        assert!(db.get_account(loose).unwrap().used_at.is_none(), "没有领走未分组里的");
    }

    #[test]
    fn 正在检测的和最近一次收取失败的不领() {
        let db = memory_store();
        let probing = ready(&db, "probing@example.com", None);
        let failed = ready(&db, "failed@example.com", None);
        db.conn()
            .execute("UPDATE accounts SET last_receive_at = 2000, last_receive_error = '连接超时' WHERE id = ?1", [failed])
            .unwrap();
        ready(&db, "fine@example.com", None);
        let checking = HashSet::from([probing]);
        assert_eq!(taken(db.claim_next_unused(TakeRange::All, &checking)), "fine@example.com");
        let none = shortage(db.claim_next_unused(TakeRange::All, &checking));
        assert_eq!(none.reason, NoneReason::NotReady);
        assert_eq!(none.counts, BlockerCounts { used: 1, probing: 1, receive_failed: 1, ..BlockerCounts::default() });
        // 检测结束以后能领
        assert_eq!(taken(db.claim_next_unused(TakeRange::All, &HashSet::new())), "probing@example.com");
        assert!(db.get_account(failed).unwrap().used_at.is_none());
    }

    #[test]
    fn 按n取号只在仍未用时标上() {
        let db = memory_store();
        let id = ready(&db, "box@example.com", None);
        assert!(db.take_account(id).unwrap());
        let first = db.get_account(id).unwrap().used_at;
        assert!(first.is_some());
        assert!(!db.take_account(id).unwrap(), "已经用了：返回假");
        assert_eq!(db.get_account(id).unwrap().used_at, first, "时刻不变");
        assert!(matches!(db.take_account(id + 100), Err(Error::NotFound)));
    }
}
