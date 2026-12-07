//! 增量同步：服务器端是一个可以在测试里随时改动的收件箱，走真实的环回字节流。
use super::*;
use crate::receive::{FolderState, LocalState, SyncHooks, SyncPlan, plan_sync};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Mailbox {
    validity: u32,
    /// 邮件编号 → 是否已读
    mails: BTreeMap<u32, bool>,
    /// 查编号时列出、取清单时却不返回的邮件
    omitted: Option<u32>,
    /// 上面那封邮件是否真的已被别的客户端删除
    omitted_is_gone: bool,
    /// `UID SEARCH SINCE` 的回答：（要求的日期，落在那天以后的邮件编号）
    recent: Option<(&'static str, Vec<u32>)>,
    /// 支持 CONDSTORE：打开文件夹时报 HIGHESTMODSEQ
    condstore: bool,
    /// 标记改了就要加一；删邮件时不加（有的服务器只开 CONDSTORE 时就是这样），靠 EXISTS 看出来
    mod_seq: u64,
    /// 取正文时不返回这一封（邮件其实还在）
    withheld: Option<u32>,
}

fn mailbox(validity: u32, mails: &[(u32, bool)]) -> Arc<Mutex<Mailbox>> {
    Arc::new(Mutex::new(Mailbox {
        validity,
        mails: mails.iter().copied().collect(),
        ..Default::default()
    }))
}

fn flags(seen: bool) -> &'static str {
    if seen { r"\Seen" } else { "" }
}

fn serve(state: Arc<Mutex<Mailbox>>) -> impl FnMut(&str) -> Option<String> + Send + 'static {
    move |cmd| {
        let state = state.lock().unwrap();
        let mut out = String::new();
        if cmd == "CAPABILITY" {
            out += if state.condstore { "* CAPABILITY IMAP4rev1 CONDSTORE\r\n" } else { "* CAPABILITY IMAP4rev1\r\n" };
        } else if cmd == r#"LIST "" "*""# {
            out += "* LIST () \"/\" INBOX\r\n";
        } else if cmd == r#"EXAMINE "INBOX""# || cmd == r#"EXAMINE "INBOX" (CONDSTORE)"# {
            assert_eq!(cmd.ends_with("(CONDSTORE)"), state.condstore, "只有服务器支持时才带 CONDSTORE：{cmd}");
            let next = state.mails.keys().next_back().map_or(1, |uid| uid + 1);
            out += &format!("* {} EXISTS\r\n", state.mails.len());
            out += &format!("* OK [UIDVALIDITY {}] valid\r\n", state.validity);
            out += &format!("* OK [UIDNEXT {next}] next\r\n");
            if state.condstore {
                out += &format!("* OK [HIGHESTMODSEQ {}] modseq\r\n", state.mod_seq);
            }
        } else if let Some(arg) = cmd.strip_prefix("UID SEARCH UID ").filter(|arg| arg.contains(":*")) {
            // 起点:* —— 起点超过最大编号时照规矩也返回最后一封
            let (range, date) = arg.split_once(" SINCE ").map_or((arg, None), |(range, date)| (range, Some(date)));
            let from: u32 = range.strip_suffix(":*").unwrap().parse().unwrap();
            let mut ids: Vec<u32> = state.mails.keys().copied().filter(|uid| *uid >= from).collect();
            if ids.is_empty() {
                ids.extend(state.mails.keys().next_back());
            }
            if let Some(date) = date {
                let (expected, recent) = state.recent.as_ref().expect("没设日期范围却按日期查了");
                assert_eq!(date, *expected);
                ids.retain(|uid| recent.contains(uid));
            }
            let ids: Vec<String> = ids.iter().map(u32::to_string).collect();
            out += &format!("* SEARCH {}\r\n", ids.join(" "));
        } else if let Some(date) = cmd.strip_prefix("UID SEARCH SINCE ") {
            let (expected, recent) = state.recent.as_ref().expect("没设日期范围却按日期查了");
            assert_eq!(date, *expected);
            let ids: Vec<String> = recent.iter().map(u32::to_string).collect();
            out += &format!("* SEARCH {}\r\n", ids.join(" "));
        } else if cmd == "UID SEARCH ALL" {
            let ids: Vec<String> = state.mails.keys().map(u32::to_string).collect();
            out += &format!("* SEARCH {}\r\n", ids.join(" "));
        } else if let Some(arg) = cmd.strip_prefix("UID SEARCH UID ") {
            let still_there: Vec<&str> = arg
                .split(',')
                .filter(|uid| {
                    let uid: u32 = uid.parse().unwrap();
                    state.mails.contains_key(&uid)
                        && !(state.omitted == Some(uid) && state.omitted_is_gone)
                })
                .collect();
            out += &format!("* SEARCH {}\r\n", still_there.join(" "));
        } else if let Some(range) = cmd
            .strip_prefix("UID FETCH ")
            .and_then(|arg| arg.strip_suffix(" (UID FLAGS)"))
        {
            let (first, last) = range.split_once(':').unwrap();
            let (first, last): (u32, u32) = (first.parse().unwrap(), last.parse().unwrap());
            for (uid, seen) in state.mails.range(first..=last) {
                if state.omitted != Some(*uid) {
                    out += &format!("* 1 FETCH (UID {uid} FLAGS ({}))\r\n", flags(*seen));
                }
            }
        } else if let Some(arg) = cmd.strip_prefix("UID FETCH ") {
            let (uids, fields) = arg.split_once(' ').unwrap();
            assert!(fields.contains("BODY.PEEK[]"), "{cmd}");
            let len = RAW.len();
            for uid in uids.split(',') {
                if state.withheld == uid.parse().ok() {
                    continue;
                }
                if let Some(seen) = state.mails.get(&uid.parse().unwrap()) {
                    out += &format!(
                        "* 1 FETCH (UID {uid} FLAGS ({}) INTERNALDATE \"01-Jan-2026 00:00:00 +0000\" RFC822.SIZE {len} BODY[]<0> {{{len}}}\r\n{RAW})\r\n",
                        flags(*seen)
                    );
                }
            }
        } else {
            panic!("不应发送此命令：{cmd}");
        }
        out += "OK";
        Some(out)
    }
}

struct Outcome {
    result: Result<Vec<String>>,
    /// 下载到的邮件：（标识，是否已读）
    fetched: Vec<(String, bool)>,
    /// 每个文件夹的对账结论
    plans: Vec<SyncPlan>,
    commands: Vec<String>,
}

impl Outcome {
    /// 带正文的下载命令。
    fn body_fetches(&self) -> Vec<&String> {
        self.commands.iter().filter(|c| c.contains("BODY.PEEK[]")).collect()
    }
}

fn cached(id: i64, remote_id: &str, seen: bool) -> LocalState {
    LocalState { id, remote_id: remote_id.into(), seen, pending: false, stale: false }
}

/// 对着假服务器做一次增量同步，用给定的本地缓存来对账。
async fn run_sync(state: &Arc<Mutex<Mailbox>>, cache: &[LocalState]) -> Outcome {
    run_sync_since(state, cache, None).await
}

/// 和服务层的对账一样：早于日期范围的邮件本地没有就不下载。
async fn run_sync_since(state: &Arc<Mutex<Mailbox>>, cache: &[LocalState], since: Option<i64>) -> Outcome {
    let (ep, auth, server) = fixture(serve(state.clone())).await;
    let mut plans = Vec::new();
    let mut fetched = Vec::new();
    let result = sync(
        &ep,
        &auth,
        ReceiveFolders::Incoming,
        since,
        |listing| {
            assert_eq!((listing.folder.as_str(), listing.kind), ("INBOX", FolderKind::Inbox));
            let plan = plan_sync(&listing.mails, cache, &listing.older);
            let wanted = plan.fetch.clone();
            plans.push(plan);
            Ok(wanted)
        },
        |mails| {
            fetched.extend(mails.iter().map(|m| (m.remote_id.clone(), m.seen)));
            Ok(())
        },
    )
    .await;
    Outcome { result, fetched, plans, commands: server.await.unwrap() }
}

#[tokio::test]
async fn 本地没有缓存时下载全部邮件() {
    let state = mailbox(7, &[(1, false), (2, true)]);
    let out = run_sync(&state, &[]).await;

    assert_eq!(out.result.as_ref().unwrap(), &vec!["INBOX".to_string()]);
    assert_eq!(out.fetched, vec![("imap:7:1".into(), false), ("imap:7:2".into(), true)]);
    // 先取一份不含正文的清单，再按编号下载
    assert!(out.commands.contains(&"UID FETCH 1:2 (UID FLAGS)".to_string()));
    assert_eq!(out.body_fetches().len(), 1);
    assert!(out.body_fetches()[0].starts_with("UID FETCH 1,2 "));
    // 只读打开，不会改动服务器
    assert!(out.commands.iter().all(|c| !c.starts_with("SELECT") && !c.contains("STORE")));
}

#[tokio::test]
async fn 缺内容的旧缓存跟在新邮件后面重新下载() {
    let state = mailbox(7, &[(1, true), (2, true), (3, false), (4, false)]);
    let cache = [
        LocalState { stale: true, ..cached(10, "imap:7:1", true) },
        cached(11, "imap:7:2", true),
    ];
    let out = run_sync(&state, &cache).await;

    assert!(out.result.is_ok());
    // 新来的 3、4 在前，要补齐的 1 在后；内容完整的 2 不动
    assert_eq!(
        out.fetched.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
        ["imap:7:3", "imap:7:4", "imap:7:1"]
    );
    let bodies = out.body_fetches();
    assert_eq!(bodies.len(), 1);
    assert!(bodies[0].starts_with("UID FETCH 3,4,1 "), "{}", bodies[0]);
    assert!(out.plans[0].remove.is_empty());
}

#[tokio::test]
async fn 没有变化时不下载任何正文() {
    let state = mailbox(7, &[(1, false), (2, true)]);
    let cache = [cached(10, "imap:7:1", false), cached(11, "imap:7:2", true)];
    let out = run_sync(&state, &cache).await;

    assert!(out.result.is_ok());
    assert!(out.fetched.is_empty());
    assert!(out.body_fetches().is_empty());
    assert_eq!(out.plans, vec![SyncPlan::default()]);
}

#[tokio::test]
async fn 只下载新邮件并得出已读变化和删除() {
    // 服务器上：1 被别处读过，2 没变，3 是新来的；本地还留着已经被删掉的 9
    let state = mailbox(7, &[(1, true), (2, true), (3, false)]);
    let cache = [
        cached(10, "imap:7:1", false),
        cached(11, "imap:7:2", true),
        cached(19, "imap:7:9", false),
    ];
    let out = run_sync(&state, &cache).await;

    assert!(out.result.is_ok());
    assert_eq!(out.fetched, vec![("imap:7:3".into(), false)]);
    let bodies = out.body_fetches();
    assert_eq!(bodies.len(), 1);
    assert!(bodies[0].starts_with("UID FETCH 3 "), "{}", bodies[0]);
    assert_eq!(out.plans[0].seen, vec![(10, true)]);
    assert_eq!(out.plans[0].remove, vec![19]);
}

#[tokio::test]
async fn 编号空间变化后旧缓存作废并全部重新下载() {
    let state = mailbox(8, &[(1, false), (2, false)]);
    let cache = [cached(10, "imap:7:1", true), cached(11, "imap:7:2", true)];
    let out = run_sync(&state, &cache).await;

    assert!(out.result.is_ok());
    assert_eq!(out.fetched.len(), 2);
    assert_eq!(out.fetched[0].0, "imap:8:1");
    assert_eq!(out.plans[0].remove, vec![10, 11]);
}

#[tokio::test]
async fn 服务器清空后只查一次编号就结束() {
    let state = mailbox(7, &[]);
    let cache = [cached(10, "imap:7:1", true)];
    let out = run_sync(&state, &cache).await;

    assert!(out.result.is_ok());
    assert_eq!(out.plans[0].remove, vec![10]);
    // 没有邮件就不发任何 FETCH
    assert!(out.commands.iter().all(|c| !c.starts_with("UID FETCH")), "{:?}", out.commands);
}

#[tokio::test]
async fn 清单不完整时报错且不做对账() {
    let state = mailbox(7, &[(1, false), (2, false), (3, false)]);
    state.lock().unwrap().omitted = Some(2);
    let cache = [cached(10, "imap:7:1", false), cached(11, "imap:7:2", false)];
    let out = run_sync(&state, &cache).await;

    // 服务器查得到 2 号却没有给出它的状态：不能据此删除本地缓存
    assert!(matches!(&out.result, Err(Error::Protocol(m)) if m.contains("没有完整返回")), "{:?}", out.result);
    assert!(out.plans.is_empty());
    assert!(out.fetched.is_empty());
}

#[tokio::test]
async fn 清单里缺的邮件确实刚被删除时正常继续() {
    let state = mailbox(7, &[(1, false), (2, false)]);
    {
        let mut state = state.lock().unwrap();
        state.omitted = Some(2);
        state.omitted_is_gone = true;
    }
    let cache = [cached(10, "imap:7:1", false), cached(11, "imap:7:2", false)];
    let out = run_sync(&state, &cache).await;

    assert!(out.result.is_ok());
    assert_eq!(out.plans[0].remove, vec![11]);
    assert!(out.commands.contains(&"UID SEARCH UID 2".to_string()));
}

#[tokio::test]
async fn 只下载属于当前编号空间的标识() {
    let state = mailbox(7, &[(1, false), (2, false)]);
    let (ep, auth, server) = fixture(serve(state.clone())).await;
    let mut fetched = Vec::new();
    sync(
        &ep,
        &auth,
        ReceiveFolders::Incoming,
        None,
        // 调用方给了过期的、乱写的和重复的标识
        |_| Ok(vec!["imap:999:1".into(), "乱写".into(), "imap:7:2".into(), "imap:7:2".into()]),
        |mails| {
            fetched.extend(mails.iter().map(|m| m.remote_id.clone()));
            Ok(())
        },
    )
    .await
    .unwrap();
    assert_eq!(fetched, vec!["imap:7:2"]);
    let commands = server.await.unwrap();
    let bodies: Vec<_> = commands.iter().filter(|c| c.contains("BODY.PEEK[]")).collect();
    assert_eq!(bodies.len(), 1);
    assert!(bodies[0].starts_with("UID FETCH 2 "));
}

#[tokio::test]
async fn 调用方对账出错时整次同步失败且不下载() {
    let state = mailbox(7, &[(1, false)]);
    let (ep, auth, server) = fixture(serve(state.clone())).await;
    let result = sync(
        &ep,
        &auth,
        ReceiveFolders::Incoming,
        None,
        |_| Err(Error::NotFound),
        |_| panic!("不应保存"),
    )
    .await;
    assert!(matches!(result, Err(Error::NotFound)));
    assert!(server.await.unwrap().iter().all(|c| !c.contains("BODY.PEEK[]")));
}

#[tokio::test]
async fn 全量收取不发清单命令() {
    let state = mailbox(7, &[(1, false), (2, true)]);
    let (ep, auth, server) = fixture(serve(state.clone())).await;
    let mut count = 0;
    fetch(&ep, &auth, ReceiveFolders::Incoming, None, |mails| {
        count += mails.len();
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(count, 2);
    assert!(server.await.unwrap().iter().all(|c| !c.ends_with("(UID FLAGS)")));
}

/// 2025-06-01 08:00 UTC
const SINCE: i64 = 1_748_764_800_000;

#[tokio::test]
async fn 限了日期的全量只按日期查编号() {
    let state = mailbox(7, &[(1, false), (2, true), (3, false)]);
    state.lock().unwrap().recent = Some(("1-Jun-2025", vec![2, 3]));
    let (ep, auth, server) = fixture(serve(state.clone())).await;
    let mut fetched = Vec::new();
    fetch(&ep, &auth, ReceiveFolders::Incoming, Some(SINCE), |mails| {
        fetched.extend(mails.iter().map(|m| m.remote_id.clone()));
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(fetched, ["imap:7:2", "imap:7:3"]);
    let commands = server.await.unwrap();
    assert!(!commands.contains(&"UID SEARCH ALL".to_string()), "{commands:?}");
}

#[tokio::test]
async fn 限了日期的增量清单照旧完整但不下载更早的新邮件() {
    // 1、2 早于范围：1 本地已经有，2 本地没有；3、4 在范围里，3 本地已有
    let state = mailbox(7, &[(1, true), (2, false), (3, false), (4, false)]);
    state.lock().unwrap().recent = Some(("1-Jun-2025", vec![3, 4]));
    let cache = [cached(10, "imap:7:1", false), cached(11, "imap:7:3", false)];
    let out = run_sync_since(&state, &cache, Some(SINCE)).await;
    out.result.as_ref().unwrap();
    // 只下载范围里本地没有的 4
    assert_eq!(out.fetched, vec![("imap:7:4".into(), false)]);
    // 本地已有的旧邮件照常对账：没被当成服务器上删了，已读状态跟着服务器改
    assert_eq!(out.plans[0].remove, Vec::<i64>::new());
    assert_eq!(out.plans[0].seen, vec![(10, true)]);
    assert!(out.commands.contains(&"UID FETCH 1:4 (UID FLAGS)".to_string()), "{:?}", out.commands);
}

/// 模仿服务层的对账助手：记着上次对完账时的文件夹状态，按它决定跳过或只找新邮件。
#[derive(Default)]
struct Hooks {
    cache: Vec<LocalState>,
    saved: Option<FolderState>,
    newest_only: bool,
    /// 每次照常对账收到的清单长度
    listings: Vec<usize>,
    finished: Vec<FolderState>,
}

impl SyncHooks for Hooks {
    fn unchanged(&mut self, _folder: &str, now: &FolderState) -> Result<bool> {
        Ok(now.mod_seq.is_some() && self.saved == Some(*now))
    }
    fn new_since(&mut self, _folder: &str, now: &FolderState) -> Result<Option<u32>> {
        Ok(self.saved.filter(|saved| self.newest_only && saved.validity == now.validity).and_then(|saved| saved.uid_next))
    }
    fn choose(&mut self, listing: &FolderListing) -> Result<Vec<String>> {
        self.listings.push(listing.mails.len());
        Ok(plan_sync(&listing.mails, &self.cache, &listing.older).fetch)
    }
    fn pick_new(&mut self, _folder: &str, candidates: &[String], older: &HashSet<String>) -> Result<Vec<String>> {
        let known: HashSet<&str> = self.cache.iter().map(|mail| mail.remote_id.as_str()).collect();
        Ok(candidates.iter().filter(|id| !known.contains(id.as_str()) && !older.contains(*id)).cloned().collect())
    }
    fn finished(&mut self, _folder: &str, state: &FolderState) -> Result<()> {
        self.finished.push(*state);
        self.saved = Some(*state);
        Ok(())
    }
}

/// 用 `hooks` 做一次增量收取，返回（结果，下载到的邮件，发出的命令）。下载到的邮件记进 `hooks.cache`。
async fn run_hooked(state: &Arc<Mutex<Mailbox>>, hooks: &mut Hooks) -> (Result<Vec<String>>, Vec<String>, Vec<String>) {
    let (ep, auth, server) = fixture(serve(state.clone())).await;
    let mut fetched = Vec::new();
    let result = sync_with(&ep, &auth, ReceiveFolders::Incoming, None, hooks, |mails| {
        fetched.extend(mails.iter().map(|m| m.remote_id.clone()));
        Ok(())
    })
    .await;
    let next = hooks.cache.len() as i64 + 100;
    for (n, id) in fetched.iter().enumerate() {
        hooks.cache.push(cached(next + n as i64, id, false));
    }
    (result, fetched, server.await.unwrap())
}

fn listed(commands: &[String]) -> bool {
    commands.iter().any(|c| c == "UID SEARCH ALL" || c.ends_with("(UID FLAGS)"))
}

#[tokio::test]
async fn 文件夹和上次对完账时一样就整个跳过() {
    let state = mailbox(7, &[(1, false), (2, true)]);
    state.lock().unwrap().condstore = true;
    state.lock().unwrap().mod_seq = 40;
    let mut hooks = Hooks::default();
    let (result, fetched, commands) = run_hooked(&state, &mut hooks).await;
    assert_eq!(result.unwrap(), ["INBOX"]);
    assert_eq!(fetched.len(), 2);
    assert!(listed(&commands));
    assert_eq!(hooks.finished, [FolderState { validity: 7, uid_next: Some(3), exists: Some(2), mod_seq: Some(40) }]);

    // 什么都没变：不查编号、不取清单、不下载，文件夹照样算在服务器上
    let (result, fetched, commands) = run_hooked(&state, &mut hooks).await;
    assert_eq!(result.unwrap(), ["INBOX"], "跳过的文件夹也要算在，不然本地缓存会被当成文件夹没了清掉");
    assert!(fetched.is_empty() && !listed(&commands), "{commands:?}");
    assert_eq!(hooks.listings.len(), 1);
}

#[tokio::test]
async fn 改了标记删了邮件来了新邮件都照常对账() {
    let state = mailbox(7, &[(1, false), (2, true), (3, false)]);
    state.lock().unwrap().condstore = true;
    let mut hooks = Hooks::default();
    run_hooked(&state, &mut hooks).await.0.unwrap();

    // 别处读了一封：HIGHESTMODSEQ 变了
    {
        let mut s = state.lock().unwrap();
        s.mails.insert(1, true);
        s.mod_seq += 1;
    }
    let (_, _, commands) = run_hooked(&state, &mut hooks).await;
    assert!(listed(&commands), "改了标记要对账");

    // 别处删了一封：HIGHESTMODSEQ 没变，邮件数变了
    state.lock().unwrap().mails.remove(&2);
    let (_, _, commands) = run_hooked(&state, &mut hooks).await;
    assert!(listed(&commands), "删了邮件要对账");

    // 来了新邮件：UIDNEXT 变了
    state.lock().unwrap().mails.insert(9, false);
    let (_, fetched, commands) = run_hooked(&state, &mut hooks).await;
    assert!(listed(&commands));
    assert_eq!(fetched, ["imap:7:9"]);
    assert_eq!(hooks.listings.len(), 4);
}

#[tokio::test]
async fn 不支持条件存储的服务器每次都对账() {
    let state = mailbox(7, &[(1, false)]);
    let mut hooks = Hooks::default();
    run_hooked(&state, &mut hooks).await.0.unwrap();
    assert_eq!(hooks.finished[0].mod_seq, None);
    let (_, _, commands) = run_hooked(&state, &mut hooks).await;
    assert!(listed(&commands), "没有 HIGHESTMODSEQ 就看不出标记改没改，不能跳过");
    assert!(commands.iter().all(|c| !c.contains("CONDSTORE")), "服务器不支持就不带参数：{commands:?}");
}

#[tokio::test]
async fn 下载没完成就不记文件夹状态() {
    let state = mailbox(7, &[(1, false), (2, false)]);
    {
        let mut s = state.lock().unwrap();
        s.condstore = true;
        // 清单是完整的，取正文时服务器却漏了一封，而且邮件还在
        s.withheld = Some(2);
    }
    let mut hooks = Hooks::default();
    let (result, fetched, _) = run_hooked(&state, &mut hooks).await;
    assert!(result.is_err());
    assert_eq!(hooks.listings.len(), 1, "清单取到了，失败在下载");
    assert_eq!(fetched, ["imap:7:1"]);
    assert!(hooks.finished.is_empty(), "没下载完就记下来，下一轮会把这封漏掉");
}

#[tokio::test]
async fn 只找新邮件时从上次的起点往后找且不对账() {
    let state = mailbox(7, &[(1, false), (2, true), (3, false)]);
    state.lock().unwrap().condstore = true;
    let mut hooks = Hooks { newest_only: true, ..Hooks::default() };
    // 还没记过起点：照常对账
    run_hooked(&state, &mut hooks).await.0.unwrap();
    assert_eq!(hooks.listings.len(), 1);

    // 没有新邮件：打开文件夹看 UIDNEXT 就够了，一条查询也不发
    {
        let mut s = state.lock().unwrap();
        s.mails.insert(1, true);
        s.mod_seq += 1;
    }
    let (result, fetched, commands) = run_hooked(&state, &mut hooks).await;
    assert_eq!(result.unwrap(), ["INBOX"]);
    assert!(fetched.is_empty());
    assert!(commands.iter().all(|c| !c.starts_with("UID ")), "{commands:?}");

    // 来了两封、删了一封：只下载新的，不取清单，也不把删了的那封当回事
    {
        let mut s = state.lock().unwrap();
        s.mails.insert(4, false);
        s.mails.insert(5, false);
        s.mails.remove(&2);
    }
    let (_, fetched, commands) = run_hooked(&state, &mut hooks).await;
    assert_eq!(fetched, ["imap:7:4", "imap:7:5"]);
    assert!(commands.contains(&"UID SEARCH UID 4:*".to_string()), "{commands:?}");
    assert!(!listed(&commands));
    assert_eq!(hooks.listings.len(), 1, "只找新邮件时不对账");
    assert_eq!(hooks.finished.len(), 1, "只找新邮件不算对过账，起点不挪");

    // 起点还是 4：再来一轮时已经收过的 4、5 按本地缓存过滤掉
    let (_, fetched, _) = run_hooked(&state, &mut hooks).await;
    assert!(fetched.is_empty());
}

