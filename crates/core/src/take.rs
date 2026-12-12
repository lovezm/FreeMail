//! 取下一个未用邮箱的规则：侧栏怎么分桶、哪些邮箱能取、在哪个范围里按什么顺序挑。
//! 本地 API 的领取接口用它（见 `store/claim.rs`）。
//!
//! 规则和 src/features/accounts/takeNext.ts 一致，两边共用 tests/fixtures/take-next-cases.json。
//! 界面那边另有「检测后能取的」名单（retry），这里用不上，不做。

use std::collections::HashMap;

use serde::Serialize;

use crate::model::{Account, AccountState};

/// 在哪里挑：全部邮箱，或者某个分组（`Group(None)` 是未分组）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TakeRange {
    All,
    Group(Option<i64>),
}

/// 挑号时要看的几项。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TakeFacts {
    pub id: i64,
    pub group_id: Option<i64>,
    pub used: bool,
    /// 正在检测：状态灯随时会变，旧状态不可信
    pub probing: bool,
    pub state: AccountState,
    pub last_probe_at: Option<i64>,
    pub last_receive_at: Option<i64>,
    /// 上次收取失败（有失败原因）
    pub receive_error: bool,
}

impl TakeFacts {
    pub fn of(account: &Account, probing: bool) -> Self {
        Self {
            id: account.id,
            group_id: account.group_id,
            used: account.used_at.is_some(),
            probing,
            state: account.state,
            last_probe_at: account.last_probe_at,
            last_receive_at: account.last_receive_at,
            receive_error: account.last_receive_error.is_some(),
        }
    }
}

/// 不能取的原因各有几个。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockerCounts {
    pub used: usize,
    pub probing: usize,
    pub pending: usize,
    pub problem: usize,
    pub receive_failed: usize,
}

/// 不能取的原因：已用、正在检测、待检测、状态异常、最近一次收取失败。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blocker {
    Used,
    Probing,
    Pending,
    Problem,
    ReceiveFailed,
}

impl BlockerCounts {
    fn add(&mut self, blocker: Blocker) {
        let count = match blocker {
            Blocker::Used => &mut self.used,
            Blocker::Probing => &mut self.probing,
            Blocker::Pending => &mut self.pending,
            Blocker::Problem => &mut self.problem,
            Blocker::ReceiveFailed => &mut self.receive_failed,
        };
        *count += 1;
    }
}

/// 最近一次收取失败、而且之后没有检测通过把问题排除掉：有失败原因，并且没检测过，或者上次收取晚于上次检测。
/// 和 src/lib/account.ts 的 receiveFailed 同口径。
pub fn receive_failed(facts: &TakeFacts) -> bool {
    facts.receive_error && facts.last_probe_at.is_none_or(|probe| facts.last_receive_at.unwrap_or(0) > probe)
}

/// 这个邮箱为什么不能取；能取时为空。按顺序判断：已用、正在检测、待检测、状态异常、最近一次收取失败。
pub fn take_blocker(facts: &TakeFacts) -> Option<Blocker> {
    if facts.used {
        Some(Blocker::Used)
    } else if facts.probing {
        Some(Blocker::Probing)
    } else if facts.state == AccountState::New {
        Some(Blocker::Pending)
    } else if facts.state != AccountState::Ok {
        Some(Blocker::Problem)
    } else if receive_failed(facts) {
        Some(Blocker::ReceiveFailed)
    } else {
        None
    }
}

/// 一个都取不到的原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoneReason {
    /// 范围里一个邮箱都没有
    Empty,
    /// 全部已用
    AllUsed,
    /// 有未用的，但都不能直接用
    NotReady,
}

impl NoneReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::AllUsed => "allUsed",
            Self::NotReady => "notReady",
        }
    }
}

/// 取不到时的说明：原因、范围里的邮箱数、各原因的计数。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortage {
    pub reason: NoneReason,
    pub total: usize,
    pub counts: BlockerCounts,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    Found(i64),
    None(Shortage),
}

/// 在范围里按侧栏顺序挑第一个能取的邮箱。
///
/// 侧栏顺序：分组按 `groups` 的顺序，未分组排最后（指向已删分组的也算未分组），组内保持 `accounts` 原顺序。
/// 范围是分组时只看这一个分组，取完了不跑到别的分组；指向已删分组的范围按未分组算，和界面一致。
pub fn pick_next(accounts: &[TakeFacts], groups: &[i64], range: TakeRange) -> Pick {
    let order: HashMap<i64, usize> = groups.iter().enumerate().map(|(at, &id)| (id, at)).collect();
    // 未分组是最后一个桶
    let bucket = |group: Option<i64>| group.and_then(|id| order.get(&id).copied()).unwrap_or(groups.len());
    let mut pool: Vec<&TakeFacts> = match range {
        TakeRange::All => accounts.iter().collect(),
        TakeRange::Group(id) => {
            let wanted = bucket(id);
            accounts.iter().filter(|facts| bucket(facts.group_id) == wanted).collect()
        }
    };
    // 稳定排序：同一个桶里保持原顺序
    pool.sort_by_key(|facts| bucket(facts.group_id));
    let mut counts = BlockerCounts::default();
    for facts in &pool {
        match take_blocker(facts) {
            None => return Pick::Found(facts.id),
            Some(blocker) => counts.add(blocker),
        }
    }
    let reason = if pool.is_empty() {
        NoneReason::Empty
    } else if counts.used == pool.len() {
        NoneReason::AllUsed
    } else {
        NoneReason::NotReady
    };
    Pick::None(Shortage { reason, total: pool.len(), counts })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Fixture {
        groups: Vec<i64>,
        cases: Vec<Case>,
    }

    #[derive(Deserialize)]
    struct Case {
        name: String,
        accounts: Vec<Facts>,
        range: Range,
        expect: Expect,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Facts {
        id: i64,
        group_id: Option<i64>,
        used_at: Option<i64>,
        probing: bool,
        state: AccountState,
        last_probe_at: Option<i64>,
        last_receive_at: Option<i64>,
        last_receive_error: Option<String>,
    }

    #[derive(Deserialize)]
    #[serde(tag = "kind", rename_all = "camelCase")]
    enum Range {
        All,
        #[serde(rename_all = "camelCase")]
        Group {
            group_id: Option<i64>,
        },
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Expect {
        Found { found: i64 },
        None { reason: String, total: usize, counts: serde_json::Value },
    }

    #[test]
    fn 和界面共用的取号样例() {
        let fixture: Fixture = serde_json::from_str(include_str!("../../../tests/fixtures/take-next-cases.json")).unwrap();
        assert!(fixture.cases.len() >= 10);
        for case in fixture.cases {
            let accounts: Vec<TakeFacts> = case
                .accounts
                .iter()
                .map(|a| TakeFacts {
                    id: a.id,
                    group_id: a.group_id,
                    used: a.used_at.is_some(),
                    probing: a.probing,
                    state: a.state,
                    last_probe_at: a.last_probe_at,
                    last_receive_at: a.last_receive_at,
                    receive_error: a.last_receive_error.is_some(),
                })
                .collect();
            let range = match case.range {
                Range::All => TakeRange::All,
                Range::Group { group_id } => TakeRange::Group(group_id),
            };
            let picked = pick_next(&accounts, &fixture.groups, range);
            match (case.expect, picked) {
                (Expect::Found { found }, Pick::Found(id)) => assert_eq!(id, found, "{}", case.name),
                (Expect::None { reason, total, counts }, Pick::None(shortage)) => {
                    assert_eq!(shortage.reason.as_str(), reason, "{}", case.name);
                    assert_eq!(shortage.total, total, "{}", case.name);
                    assert_eq!(serde_json::to_value(shortage.counts).unwrap(), counts, "{}", case.name);
                }
                (_, picked) => panic!("{}：结果不对 {picked:?}", case.name),
            }
        }
    }

    #[test]
    fn 从账号取出挑号要看的几项() {
        let account = Account {
            id: 7,
            email: "box@example.com".into(),
            display_name: None,
            provider: crate::model::Provider::Imap,
            channel: None,
            auth_kind: crate::model::AuthKind::Password,
            login_name: None,
            server_id: None,
            group_id: Some(3),
            note: None,
            oauth_client_id: None,
            oauth_token_endpoint: None,
            state: AccountState::Ok,
            last_error: None,
            last_probe_at: Some(10),
            last_receive_at: Some(20),
            last_receive_ok_at: None,
            last_receive_error: Some("连接超时".into()),
            created_at: 1,
            auto_receive: true,
            proxy: Default::default(),
            used_at: None,
        };
        let facts = TakeFacts::of(&account, true);
        assert_eq!((facts.id, facts.group_id, facts.used, facts.probing), (7, Some(3), false, true));
        assert!(facts.receive_error && receive_failed(&facts));
        assert_eq!(take_blocker(&facts), Some(Blocker::Probing));
        assert_eq!(take_blocker(&TakeFacts { probing: false, ..facts.clone() }), Some(Blocker::ReceiveFailed));
        assert!(TakeFacts::of(&Account { used_at: Some(5), ..account }, false).used);
    }
}
