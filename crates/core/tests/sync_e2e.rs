//! 对着真实的 IMAP 服务器（本地 Dovecot 容器）验证增量同步和已读回写。
//!
//! 这些测试默认不运行。容器的启动方式见 `dovecot_e2e.rs` 开头的说明，然后执行：
//!
//! ```text
//! cargo test -p freemail-core --test sync_e2e -- --ignored --nocapture
//! ```
//!
//! 测试里另开一条连接扮演"别的客户端"：投递邮件、改已读、删除邮件，
//! 再看 FreeMail 这边同步之后是否一致；反过来在 FreeMail 里改已读，用那条连接到服务器上核对。
//! 每次运行用一个新的用户名，互不影响。
//!
//! 最后一条连接环境变量指定的真实服务器（变量和 `import_e2e.rs` 里的一样），不写进代码：
//!
//! ```text
//! FREEMAIL_E2E_HOST=mail.example.com FREEMAIL_E2E_PORT=993 \
//! FREEMAIL_E2E_USER=someone@example.com FREEMAIL_E2E_PASSWORD=... \
//! FREEMAIL_E2E_ACCEPT_INVALID_CERTS=1 \
//! cargo test -p freemail-core --test sync_e2e -- --ignored real_server --nocapture
//! ```
//!
//! 它只读取邮箱，外加把收件箱里一封邮件的已读状态改过去再改回来，结束时邮箱和开始时一样。
//! 收件箱为空时没有邮件可改；加上 `FREEMAIL_E2E_ALLOW_APPEND=1` 会临时投递一封测试邮件，验证完立刻删除。

use std::collections::BTreeMap;

use freemail_core::imap::conn::{self, ImapAuth, ImapEndpoint, ImapSession};
use freemail_core::model::{Account, ImapSecurity, MailServerInput, domain_of};
use freemail_core::receive::{FolderKind, FolderView, MailRow, MailScope, ReceiveFolders, ReceiveMode};
use freemail_core::secrets::MemoryKeyStore;
use freemail_core::service::watch::{WatchOutcome, WatchPlan, WatchSource, WatchWant, watch_code};
use freemail_core::service::{Core, ImportOptions};
use futures::future::BoxFuture;
use futures::{FutureExt, TryStreamExt};

/// 要连接的服务器和登录密码。
struct Server {
    host: String,
    port: u16,
    accept_invalid_certs: bool,
    password: String,
}

impl Server {
    /// 本地 Dovecot 容器：证书是自签名的，任意用户名配固定密码。
    fn dovecot() -> Self {
        Self { host: "127.0.0.1".into(), port: 31993, accept_invalid_certs: true, password: "password".into() }
    }

    fn endpoint(&self) -> ImapEndpoint {
        ImapEndpoint {
            host: self.host.clone(),
            port: self.port,
            security: ImapSecurity::Tls,
            accept_invalid_certs: self.accept_invalid_certs,
        }
    }
}

/// 扮演别的客户端的那条连接。
struct Other {
    session: ImapSession,
}

impl Other {
    async fn login(server: &Server, user: &str) -> Self {
        let auth = ImapAuth::Password { user: user.into(), password: server.password.clone() };
        let session = conn::connect(&server.endpoint(), &auth, |_, _| {})
            .await
            .expect("另一条连接登录失败");
        Self { session }
    }

    async fn deliver(&mut self, subject: &str) {
        self.deliver_to(subject, "me@example.invalid").await;
    }

    /// 投递一封收件人写成 `to` 的邮件（`to` 是完整的邮件头内容，可以带显示名）。
    async fn deliver_to(&mut self, subject: &str, to: &str) {
        let raw = format!(
            "From: sender@example.invalid\r\nTo: {to}\r\nSubject: {subject}\r\n\
             Date: Tue, 01 Dec 2026 10:00:00 +0000\r\nMessage-ID: <{subject}@example.invalid>\r\n\
             MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nbody of {subject}\r\n"
        );
        self.session.append("INBOX", None, None, raw).await.expect("投递失败");
    }

    /// 投递一封原样的邮件。
    async fn deliver_raw(&mut self, raw: &[u8]) {
        self.session.append("INBOX", None, None, raw).await.expect("投递失败");
    }

    /// 服务器上收件箱的现状：邮件编号 → 是否已读。
    async fn inbox(&mut self) -> BTreeMap<u32, bool> {
        self.session.select("INBOX").await.unwrap();
        let fetched: Vec<_> = self
            .session
            .uid_fetch("1:*", "(UID FLAGS)")
            .await
            .unwrap()
            .try_collect()
            .await
            .unwrap();
        fetched
            .iter()
            .map(|f| {
                let seen = f.flags().any(|flag| matches!(flag, async_imap::types::Flag::Seen));
                (f.uid.expect("服务器没有返回邮件编号"), seen)
            })
            .collect()
    }

    async fn store(&mut self, uid: u32, change: &str) {
        self.session.select("INBOX").await.unwrap();
        let _: Vec<_> = self
            .session
            .uid_store(uid.to_string(), change)
            .await
            .unwrap()
            .try_collect()
            .await
            .unwrap();
    }

    async fn delete(&mut self, uid: u32) {
        self.store(uid, r"+FLAGS (\Deleted)").await;
        let _: Vec<_> = self.session.expunge().await.unwrap().try_collect().await.unwrap();
    }
}

struct Local {
    core: Core,
    account: Account,
    dir: std::path::PathBuf,
}

impl Local {
    async fn new(name: &str, server: &Server, user: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("freemail-sync-e2e-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let core = Core::open(&dir, &MemoryKeyStore::default()).unwrap();
        core.save_server(&MailServerInput {
            smtp: None,
            id: None,
            name: "测试邮局".into(),
            host: server.host.clone(),
            port: server.port,
            security: ImapSecurity::Tls,
            accept_invalid_certs: server.accept_invalid_certs,
            domains: vec![domain_of(user).expect("用户名应当是完整的邮箱地址")],
        })
        .unwrap();
        let added = core
            .import_insert(&format!("{user}----{}", server.password), &ImportOptions::default())
            .unwrap()
            .added;
        let mut failures = Vec::new();
        core.probe_many(added.clone(), 1, &std::sync::atomic::AtomicBool::new(false), |report| {
            if let Some(error) = report.outcome.error {
                failures.push(error);
            }
        })
        .await;
        assert!(failures.is_empty(), "登录验证失败：{failures:?}");
        let account = core
            .receive_targets(&MailScope::Accounts { ids: added })
            .unwrap()
            .remove(0);
        Self { core, account, dir }
    }

    /// 收取一次，返回这次下载了正文的邮件数。
    async fn receive(&self, mode: ReceiveMode) -> usize {
        let mut downloaded = 0;
        self.core
            .receive_account_with(&self.account, ReceiveFolders::Incoming, mode, |n| downloaded += n)
            .await
            .expect("收取失败");
        downloaded
    }

    /// 像后台自动收取那样收一次，返回这次下载了正文的邮件数。
    async fn auto(&self) -> usize {
        let mut downloaded = 0;
        self.core
            .receive_account_auto(&self.account, |n| downloaded += n)
            .await
            .expect("自动收取失败");
        downloaded
    }

    /// 本地缓存里这个账号的全部来信。
    fn rows(&self) -> Vec<MailRow> {
        let scope = MailScope::Accounts { ids: vec![self.account.id] };
        let mut rows = Vec::new();
        // 列表接口每页最多 200 封
        loop {
            let page = self.core.mail_list(&scope, FolderView::All, rows.len(), 200).unwrap();
            let fetched = page.items.len();
            rows.extend(page.items);
            if fetched == 0 || rows.len() >= page.total {
                assert_eq!(rows.len(), page.total);
                return rows;
            }
        }
    }

    /// 本地缓存：主题 → 邮件行。只用于主题互不相同的测试邮件。
    fn mails(&self) -> BTreeMap<String, MailRow> {
        self.rows().into_iter().map(|row| (row.subject.clone(), row)).collect()
    }

    fn seen(&self) -> BTreeMap<String, bool> {
        self.mails().into_iter().map(|(subject, row)| (subject, row.seen)).collect()
    }
}

impl Drop for Local {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn fresh_user(name: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("{name}-{}-{nanos}@sync.test", std::process::id())
}

fn states(pairs: &[(&str, bool)]) -> BTreeMap<String, bool> {
    pairs.iter().map(|(subject, seen)| (subject.to_string(), *seen)).collect()
}

#[tokio::test]
#[ignore = "需要本地 Dovecot 容器"]
async fn 增量同步只下载新邮件并跟上服务器的已读和删除() {
    let user = fresh_user("incremental");
    let server = Server::dovecot();
    let mut other = Other::login(&server, &user).await;
    for subject in ["m1", "m2", "m3"] {
        other.deliver(subject).await;
    }
    let local = Local::new("incremental", &server, &user).await;

    // 全量：三封都下载，都是未读
    assert_eq!(local.receive(ReceiveMode::Full).await, 3);
    assert_eq!(local.seen(), states(&[("m1", false), ("m2", false), ("m3", false)]));
    // 收取不会把服务器上的邮件变成已读
    assert!(other.inbox().await.values().all(|seen| !seen));

    // 没有变化时增量同步不下载任何正文
    assert_eq!(local.receive(ReceiveMode::Sync).await, 0);
    assert_eq!(local.mails().len(), 3);

    // 新来两封：只下载这两封
    other.deliver("m4").await;
    other.deliver("m5").await;
    assert_eq!(local.receive(ReceiveMode::Sync).await, 2);
    assert_eq!(local.mails().len(), 5);
    let before = local.mails();

    // 别的客户端读了第一封、删了第二封：本地跟着变，不重新下载
    let uids: Vec<u32> = other.inbox().await.into_keys().collect();
    assert_eq!(uids.len(), 5);
    other.store(uids[0], r"+FLAGS (\Seen)").await;
    other.delete(uids[1]).await;
    assert_eq!(local.receive(ReceiveMode::Sync).await, 0);
    assert_eq!(
        local.seen(),
        states(&[("m1", true), ("m3", false), ("m4", false), ("m5", false)])
    );
    // 没动过的邮件还是原来那一行，没有被删掉重建
    let after = local.mails();
    for subject in ["m1", "m3", "m4", "m5"] {
        assert_eq!(after[subject].id, before[subject].id, "{subject}");
    }

    // 别的客户端又标回未读：同样跟上
    other.store(uids[0], r"-FLAGS (\Seen)").await;
    assert_eq!(local.receive(ReceiveMode::Sync).await, 0);
    assert!(!local.seen()["m1"]);

    // 服务器清空后本地也清空
    for uid in other.inbox().await.into_keys() {
        other.delete(uid).await;
    }
    assert_eq!(local.receive(ReceiveMode::Sync).await, 0);
    assert!(local.mails().is_empty());

    // 清空之后再来新邮件，照常下载
    other.deliver("m6").await;
    assert_eq!(local.receive(ReceiveMode::Sync).await, 1);
    assert_eq!(local.seen(), states(&[("m6", false)]));
}

#[tokio::test]
#[ignore = "需要本地 Dovecot 容器"]
async fn 按收件地址只列出寄给别名的邮件() {
    let server = Server::dovecot();
    let user = fresh_user("alias");
    let mut other = Other::login(&server, &user).await;
    let local = Local::new("alias", &server, &user).await;
    let scope = MailScope::Accounts { ids: vec![local.account.id] };

    // 苹果隐藏邮件地址转发来的信：收件人是别名，大小写和登记时不一定一样
    other.deliver("direct").await;
    other.deliver_to("relayed", "Hide My Email <Sample-Alias9x@iCloud.com>").await;
    assert_eq!(local.receive(ReceiveMode::Full).await, 2);

    let by_alias = |address: &str| {
        let page = local.core.mail_list_for(&scope, FolderView::All, Some(address), 0, 50).unwrap();
        assert_eq!(page.total, page.items.len());
        page.items.into_iter().map(|row| row.subject).collect::<Vec<_>>()
    };
    assert_eq!(by_alias("sample-alias9x@icloud.com"), ["relayed"]);
    assert_eq!(by_alias(" SAMPLE-ALIAS9X@ICLOUD.COM "), ["relayed"]);
    assert_eq!(by_alias("me@example.invalid"), ["direct"]);
    assert!(by_alias("nobody@example.invalid").is_empty());

    let mails = local.mails();
    let to = mails["relayed"].recipients.as_ref().expect("新收下来的邮件应当知道收件人");
    assert_eq!((to[0].name.as_str(), to[0].address.as_str()), ("Hide My Email", "sample-alias9x@icloud.com"));

    // 增量同步新到的别名邮件同样能按别名查到
    other.deliver_to("relayed-2", "sample-alias9x@icloud.com").await;
    assert_eq!(local.receive(ReceiveMode::Sync).await, 1);
    let mut found = by_alias("sample-alias9x@icloud.com");
    found.sort();
    assert_eq!(found, ["relayed", "relayed-2"]);
}

#[tokio::test]
#[ignore = "需要本地 Dovecot 容器"]
async fn 本地没有缓存时增量同步等同于全量() {
    let user = fresh_user("first-sync");
    let server = Server::dovecot();
    let mut other = Other::login(&server, &user).await;
    other.deliver("a").await;
    other.deliver("b").await;
    let uids: Vec<u32> = other.inbox().await.into_keys().collect();
    other.store(uids[1], r"+FLAGS (\Seen)").await;

    let local = Local::new("first-sync", &server, &user).await;
    assert_eq!(local.receive(ReceiveMode::Sync).await, 2);
    assert_eq!(local.seen(), states(&[("a", false), ("b", true)]));
    // 正文确实下载了
    let id = local.mails()["a"].id;
    assert!(local.core.mail_body(id).unwrap().contains("body of a"));
}

#[tokio::test]
#[ignore = "需要本地 Dovecot 容器"]
async fn 本地标记的已读会写回服务器() {
    let user = fresh_user("write-back");
    let server = Server::dovecot();
    let mut other = Other::login(&server, &user).await;
    for subject in ["w1", "w2", "w3", "w4"] {
        other.deliver(subject).await;
    }
    let uids: Vec<u32> = other.inbox().await.into_keys().collect();
    let local = Local::new("write-back", &server, &user).await;
    assert_eq!(local.receive(ReceiveMode::Sync).await, 4);
    let mails = local.mails();
    let id = |subject: &str| mails[subject].id;

    // 标为已读：立刻写到服务器
    let outcome = local.core.set_mail_seen(&[id("w1"), id("w2")], true).await.unwrap();
    assert_eq!((outcome.synced, outcome.pending), (2, 0), "{:?}", outcome.errors);
    let server = other.inbox().await;
    assert_eq!(
        uids.iter().map(|uid| server[uid]).collect::<Vec<_>>(),
        vec![true, true, false, false]
    );

    // 标回未读：服务器上的已读标记被去掉
    let outcome = local.core.set_mail_seen(&[id("w2")], false).await.unwrap();
    assert_eq!((outcome.synced, outcome.pending), (1, 0), "{:?}", outcome.errors);
    assert!(!other.inbox().await[&uids[1]]);

    // 状态本来就一样的不算一次修改
    let outcome = local.core.set_mail_seen(&[id("w1")], true).await.unwrap();
    assert_eq!((outcome.synced, outcome.pending), (0, 0));

    // 写回之后再同步，本地和服务器一致，也没有重新下载
    assert_eq!(local.receive(ReceiveMode::Sync).await, 0);
    assert_eq!(
        local.seen(),
        states(&[("w1", true), ("w2", false), ("w3", false), ("w4", false)])
    );
}

#[tokio::test]
#[ignore = "需要本地 Dovecot 容器"]
async fn 没写回的已读在下次收取时补上且不被服务器的状态冲掉() {
    let user = fresh_user("pending");
    let server = Server::dovecot();
    let mut other = Other::login(&server, &user).await;
    for subject in ["p1", "p2", "p3"] {
        other.deliver(subject).await;
    }
    let uids: Vec<u32> = other.inbox().await.into_keys().collect();
    let local = Local::new("pending", &server, &user).await;
    assert_eq!(local.receive(ReceiveMode::Full).await, 3);
    let mails = local.mails();

    // 只改本机并登记待回写，相当于写服务器那一步当时没成功
    let touched = local.core.mark_mail_seen(&[mails["p1"].id, mails["p2"].id], true).unwrap();
    assert_eq!(touched, vec![local.account.id]);
    assert!(local.seen()["p1"]);
    assert!(other.inbox().await.values().all(|seen| !seen), "此时服务器还不应变化");

    // 增量收取：先补写，再同步
    assert_eq!(local.receive(ReceiveMode::Sync).await, 0);
    let server = other.inbox().await;
    assert_eq!(
        uids.iter().map(|uid| server[uid]).collect::<Vec<_>>(),
        vec![true, true, false]
    );
    assert_eq!(local.seen(), states(&[("p1", true), ("p2", true), ("p3", false)]));

    // 全量收取同样先补写，本机的修改不会被冲掉
    local.core.mark_mail_seen(&[mails["p3"].id], true).unwrap();
    local.core.mark_mail_seen(&[mails["p1"].id], false).unwrap();
    assert_eq!(local.receive(ReceiveMode::Full).await, 3);
    let server = other.inbox().await;
    assert_eq!(
        uids.iter().map(|uid| server[uid]).collect::<Vec<_>>(),
        vec![false, true, true]
    );
    assert_eq!(local.seen(), states(&[("p1", false), ("p2", true), ("p3", true)]));

    // 待回写的邮件在服务器上已被别人删掉：放弃这条回写，同步照常完成
    local.core.mark_mail_seen(&[mails["p2"].id], false).unwrap();
    other.delete(uids[1]).await;
    assert_eq!(local.receive(ReceiveMode::Sync).await, 0);
    assert_eq!(local.seen(), states(&[("p1", false), ("p3", true)]));
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("请设置环境变量 {name}"))
}

/// 连接环境变量指定的真实服务器。只读取邮箱，外加把一封邮件的已读状态改过去再改回来。
///
/// 收件箱是空的时候没有邮件可改。设置 `FREEMAIL_E2E_ALLOW_APPEND=1` 后，
/// 会临时投递一封测试邮件，验证完立刻删除，结束时收件箱仍然是空的。
#[tokio::test]
#[ignore = "需要通过环境变量提供真实服务器和账号"]
async fn real_server_增量同步并回写已读后恢复原状() {
    let server = Server {
        host: env("FREEMAIL_E2E_HOST"),
        port: std::env::var("FREEMAIL_E2E_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(993),
        accept_invalid_certs: std::env::var("FREEMAIL_E2E_ACCEPT_INVALID_CERTS").is_ok_and(|v| v == "1"),
        password: env("FREEMAIL_E2E_PASSWORD"),
    };
    let user = env("FREEMAIL_E2E_USER");
    let allow_append = std::env::var("FREEMAIL_E2E_ALLOW_APPEND").is_ok_and(|v| v == "1");

    let mut other = Other::login(&server, &user).await;
    let found = other.inbox().await;
    println!("服务器收件箱：{} 封", found.len());
    let mut temporary: Vec<u32> = Vec::new();
    if found.is_empty() && allow_append {
        other.deliver("freemail-sync-e2e").await;
        temporary = other.inbox().await.into_keys().collect();
        assert_eq!(temporary.len(), 1);
        println!("收件箱是空的：临时投递了 1 封测试邮件，结束时删除");
    }

    let local = Local::new("real", &server, &user).await;
    let verified = std::panic::AssertUnwindSafe(verify_real_server(&local, &mut other))
        .catch_unwind()
        .await;

    // 不论上面是否通过，都用一条新连接把临时邮件删掉
    if !temporary.is_empty() {
        let mut cleaner = Other::login(&server, &user).await;
        for uid in &temporary {
            cleaner.delete(*uid).await;
        }
        assert_eq!(cleaner.inbox().await, found, "没能把邮箱恢复原状");
        println!("已删除临时测试邮件，收件箱恢复为空");
    }
    if let Err(panic) = verified {
        std::panic::resume_unwind(panic);
    }
    if !temporary.is_empty() {
        // 服务器上删掉之后，再同步一次，本地也跟着消失
        assert_eq!(local.receive(ReceiveMode::Sync).await, 0);
        assert!(local.rows().iter().all(|row| row.kind != FolderKind::Inbox));
        println!("服务器上删除后，本地缓存同步移除");
    }
}

async fn verify_real_server(local: &Local, other: &mut Other) {
    let original = other.inbox().await;
    let read_on_server = |state: &BTreeMap<u32, bool>| state.values().filter(|seen| **seen).count();
    let inbox = |local: &Local| -> Vec<MailRow> {
        local.rows().into_iter().filter(|row| row.kind == FolderKind::Inbox).collect()
    };

    // 第一次增量：本地没有缓存，全部下载
    let downloaded = local.receive(ReceiveMode::Sync).await;
    let rows = inbox(local);
    println!("首次增量下载 {downloaded} 封；本地收件箱 {} 封", rows.len());
    assert_eq!(rows.len(), original.len());
    assert_eq!(rows.iter().filter(|row| row.seen).count(), read_on_server(&original));
    // 收取本身不改动服务器
    assert_eq!(other.inbox().await, original);

    // 第二次增量：没有变化就不下载正文
    assert_eq!(local.receive(ReceiveMode::Sync).await, 0);
    assert_eq!(inbox(local).len(), original.len());

    let Some((target, was_seen)) = rows.first().map(|row| (row.id, row.seen)) else {
        println!("收件箱是空的，跳过已读回写的验证（设置 FREEMAIL_E2E_ALLOW_APPEND=1 可临时投递一封）");
        return;
    };
    // 把一封邮件的已读状态改过去
    let flipped = !was_seen;
    let outcome = local.core.set_mail_seen(&[target], flipped).await.unwrap();
    println!("回写结果：已同步 {}，待同步 {}，{:?}", outcome.synced, outcome.pending, outcome.errors);
    let changed = other.inbox().await;
    let differing: Vec<u32> = original
        .iter()
        .filter(|(uid, seen)| changed.get(*uid) != Some(*seen))
        .map(|(uid, _)| *uid)
        .collect();

    // 再改回来；万一程序没改回去，就用这条连接直接恢复，不把邮箱留在被改动的状态
    let restore = local.core.set_mail_seen(&[target], was_seen).await;
    let mut after = other.inbox().await;
    if after != original {
        for (uid, seen) in &original {
            if after.get(uid) != Some(seen) {
                other.store(*uid, if *seen { r"+FLAGS (\Seen)" } else { r"-FLAGS (\Seen)" }).await;
            }
        }
        after = other.inbox().await;
        assert_eq!(after, original, "没能把邮箱恢复原状");
        panic!("程序没有把已读状态改回去：{restore:?}");
    }

    assert_eq!((outcome.synced, outcome.pending), (1, 0), "{:?}", outcome.errors);
    assert_eq!(differing.len(), 1, "服务器上应当恰好有一封邮件的已读状态变了");
    assert_eq!(changed[&differing[0]], flipped);
    let restore = restore.unwrap();
    assert_eq!((restore.synced, restore.pending), (1, 0), "{:?}", restore.errors);

    // 改回来之后再同步：不下载，本地和服务器一致
    assert_eq!(local.receive(ReceiveMode::Sync).await, 0);
    assert_eq!(inbox(local).iter().filter(|row| row.seen).count(), read_on_server(&original));
    println!("已读状态已改回：服务器收件箱和验证前一致");
}

#[tokio::test]
#[ignore = "需要本地 Dovecot 容器"]
async fn 自动收取最近对过账时只找新邮件() {
    let user = fresh_user("auto");
    let server = Server::dovecot();
    let mut other = Other::login(&server, &user).await;
    other.deliver("a1").await;
    other.deliver("a2").await;
    let local = Local::new("auto", &server, &user).await;

    // 程序刚开：照常对账
    assert_eq!(local.auto().await, 2);

    // 别处读了 a1、删了 a2，又来了 a3：只下载 a3，已读和删除留到下次对账
    let uids: Vec<u32> = other.inbox().await.into_keys().collect();
    other.store(uids[0], r"+FLAGS (\Seen)").await;
    other.delete(uids[1]).await;
    other.deliver("a3").await;
    assert_eq!(local.auto().await, 1);
    assert_eq!(local.seen(), states(&[("a1", false), ("a2", false), ("a3", false)]));

    // 没有新邮件：什么也不下载
    assert_eq!(local.auto().await, 0);

    // 手动收取照常对账，已读和删除跟上
    assert_eq!(local.receive(ReceiveMode::Sync).await, 0);
    assert_eq!(local.seen(), states(&[("a1", true), ("a3", false)]));
    // Dovecot 支持 CONDSTORE：对完账记下的文件夹状态里有 HIGHESTMODSEQ，下一轮没变就能跳过
    let db = rusqlite::Connection::open(local.dir.join("freemail.db")).unwrap();
    let mod_seq: Option<i64> = db.query_row("SELECT mod_seq FROM mail_folder_state", [], |r| r.get(0)).unwrap();
    assert!(mod_seq.is_some(), "没读到 HIGHESTMODSEQ");
    // 对完账再收一次：服务器没变，什么也不变
    assert_eq!(local.receive(ReceiveMode::Sync).await, 0);
    assert_eq!(local.seen(), states(&[("a1", true), ("a3", false)]));

    // 再来一封：只找新邮件也收得到
    other.deliver("a4").await;
    assert_eq!(local.auto().await, 1);
    assert_eq!(local.mails().len(), 3);
}

/// 等验证码时的收取和查本机都交给真的核心库。
struct CoreSource(std::sync::Arc<Local>);

impl WatchSource for CoreSource {
    fn last_mail_id(&self) -> freemail_core::Result<i64> {
        self.0.core.last_mail_id()
    }

    fn search(
        &self,
        scope: &MailScope,
        filter: &freemail_core::receive::MailFilter<'_>,
        limit: usize,
    ) -> freemail_core::Result<freemail_core::receive::MailPage> {
        self.0.core.mail_search(scope, FolderView::All, filter, 0, limit)
    }

    fn fetch(&self, account: Account) -> BoxFuture<'static, freemail_core::Result<bool>> {
        let local = self.0.clone();
        async move { local.core.receive_account_watch(&account, |_| {}).await }.boxed()
    }
}

#[tokio::test]
#[ignore = "需要本地 Dovecot 容器"]
async fn 等验证码时几秒后投递的验证码能等到() {
    use std::time::Duration;
    let user = fresh_user("watch");
    let server = Server::dovecot();
    let mut other = Other::login(&server, &user).await;
    other.deliver("w1").await;
    let local = std::sync::Arc::new(Local::new("watch", &server, &user).await);
    // 先像自动收取那样对一次账：之后每 5 秒只找新邮件
    assert_eq!(local.auto().await, 1);

    let plan = WatchPlan {
        targets: vec![local.account.clone()],
        recipient: None,
        skip: vec![],
        want: WatchWant::Any,
        deadline: tokio::time::Instant::now() + Duration::from_secs(15),
    };
    // 3 秒后另一条连接投递一封 UTF-8 正文的验证码邮件；不指定内部日期，邮件时间就是现在
    let to = user.clone();
    let deliver = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(3)).await;
        let raw = format!(
            "From: no-reply@example.invalid\r\nTo: {to}\r\nSubject: Your login code\r\n\
             Message-ID: <watch-code@example.invalid>\r\nMIME-Version: 1.0\r\n\
             Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\n\
             你的验证码是 482913，10 分钟内有效。\r\n"
        );
        other.deliver_raw(raw.as_bytes()).await;
    });
    let (_stop, halted) = tokio::sync::watch::channel(None);
    let started = std::time::Instant::now();
    let outcome = watch_code(&plan, &CoreSource(local.clone()), halted, freemail_core::model::now_ms, |_| {}).await;
    deliver.await.unwrap();
    let waited = started.elapsed();
    let WatchOutcome::Found { mail, earlier } = outcome else { panic!("应该等到验证码：{outcome:?}") };
    assert_eq!((mail.code.as_deref(), earlier), (Some("482913"), false));
    assert!(waited >= Duration::from_secs(3) && waited < Duration::from_secs(15), "等了 {waited:?}");
}

/// 简单的 quoted-printable 编码：可见 ASCII 原样，其余写成 =XX，回车换行保留，每行不超过 72 个字符。
fn quoted_printable(data: &[u8]) -> String {
    let mut out = String::new();
    let mut line = 0;
    let mut i = 0;
    while i < data.len() {
        if data[i..].starts_with(b"\r\n") {
            out.push_str("\r\n");
            line = 0;
            i += 2;
            continue;
        }
        let b = data[i];
        let piece = if (33..=126).contains(&b) && b != b'=' { (b as char).to_string() } else { format!("={b:02X}") };
        if line + piece.len() > 72 {
            out.push_str("=\r\n");
            line = 0;
        }
        line += piece.len();
        out.push_str(&piece);
        i += 1;
    }
    out
}

fn wrapped_base64(data: &[u8]) -> String {
    use base64::Engine;
    let encoded = base64::engine::general_purpose::STANDARD.encode(data);
    encoded.as_bytes().chunks(76).map(|line| String::from_utf8_lossy(line).into_owned()).collect::<Vec<_>>().join("\r\n")
}

fn sha256(data: &[u8]) -> Vec<u8> {
    use sha2::Digest;
    sha2::Sha256::digest(data).to_vec()
}

#[tokio::test]
#[ignore = "需要本地 Dovecot 容器"]
async fn 附件按部件下载后内容一致且不会标成已读() {
    use base64::Engine;
    let server = Server::dovecot();
    let user = fresh_user("attachments");
    let local = Local::new("attachments", &server, &user).await;
    let mut other = Other::login(&server, &user).await;

    let png = base64::engine::general_purpose::STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGPQSpkAAAHaAR/7nIohAAAAAElFTkSuQmCC")
        .unwrap();
    let note = "第一行说明\r\n第二行 = 等号，行尾有空格 \r\n".as_bytes().to_vec();
    let data: Vec<u8> = (0..40 * 1024u32).map(|i| (i * 31 % 251) as u8).collect();
    // 小邮件：mixed[alternative[plain, related[html 引用 cid:logo, png]], 说明.txt（quoted-printable，RFC 2047 B 写法的名字）, 数据.bin（base64）]
    let small = format!(
        "From: sender@example.invalid\r\nTo: {user}\r\nSubject: =?UTF-8?B?5bim6ZmE5Lu255qE5bCP6YKu5Lu2?=\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=m\r\n\r\n\
         --m\r\nContent-Type: multipart/alternative; boundary=a\r\n\r\n\
         --a\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n正文\r\n\
         --a\r\nContent-Type: multipart/related; boundary=r\r\n\r\n\
         --r\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>正文</p><img src=\"cid:logo@example.invalid\">\r\n\
         --r\r\nContent-Type: image/png\r\nContent-ID: <logo@example.invalid>\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n--r--\r\n\
         --a--\r\n\
         --m\r\nContent-Type: text/plain; charset=utf-8; name=\"=?UTF-8?B?6K+05piOLnR4dA==?=\"\r\nContent-Disposition: attachment; filename=\"=?UTF-8?B?6K+05piOLnR4dA==?=\"\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n{}\r\n\
         --m\r\nContent-Type: application/octet-stream; name=\"=?UTF-8?B?5pWw5o2uLmJpbg==?=\"\r\nContent-Disposition: attachment; filename*=UTF-8''%E6%95%B0%E6%8D%AE.bin\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n--m--\r\n",
        wrapped_base64(&png),
        quoted_printable(&note),
        wrapped_base64(&data),
    );
    // 大邮件（约 1.6 MiB）：mixed[plain, 报告.pdf（RFC 2231 gb18030 续行写法的名字）, message/rfc822]
    let pdf: Vec<u8> = (0..1_200_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    let inner = "From: a@example.invalid\r\nSubject: =?UTF-8?B?6KKr6L2s5Y+R55qE6YKu5Lu2?=\r\nContent-Type: text/plain\r\n\r\ninner body";
    let big = format!(
        "From: sender@example.invalid\r\nTo: {user}\r\nSubject: =?UTF-8?B?5bim6ZmE5Lu255qE5aSn6YKu5Lu2?=\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=b\r\n\r\n\
         --b\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n见附件\r\n\
         --b\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment;\r\n filename*0*=gb18030''%B1%A8;\r\n filename*1*=%B8%E6.pdf\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n\
         --b\r\nContent-Type: message/rfc822\r\n\r\n{inner}\r\n--b--\r\n",
        wrapped_base64(&pdf),
    );
    assert!(small.len() < 512 * 1024 && big.len() > 1024 * 1024);
    other.deliver_raw(small.as_bytes()).await;
    other.deliver_raw(big.as_bytes()).await;
    local.receive(ReceiveMode::Full).await;
    let mails = local.mails();
    let (small_id, big_id) = (mails["带附件的小邮件"].id, mails["带附件的大邮件"].id);
    assert_eq!((mails["带附件的小邮件"].attachment_count, mails["带附件的大邮件"].attachment_count), (Some(2), Some(2)));

    let listed = |list: &freemail_core::service::AttachmentList| -> Vec<(String, bool)> {
        list.items.iter().map(|i| (i.file_name.clone(), i.inline)).collect()
    };
    let small_list = local.core.mail_attachments(small_id).await.unwrap();
    assert_eq!(listed(&small_list), [("附件-1.png".to_string(), true), ("说明.txt".into(), false), ("数据.bin".into(), false)]);
    let big_list = local.core.mail_attachments(big_id).await.unwrap();
    assert_eq!(listed(&big_list), [("报告.pdf".to_string(), false), ("被转发的邮件.eml".into(), false)]);

    let dir = tempfile::tempdir().unwrap();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let mut quiet = |_: freemail_core::attachment::DownloadProgress| {};
    let mut control = freemail_core::attachment::DownloadControl { cancel: &cancel, progress: &mut quiet };
    for id in [small_id, big_id] {
        let report = local.core.save_attachments_into(id, dir.path(), &mut control).await.unwrap();
        assert!(report.failed.is_empty() && !report.cancelled, "{:?}", report.failed);
    }
    let read = |name: &str| std::fs::read(dir.path().join(name)).unwrap();
    assert_eq!(sha256(&read("说明.txt")), sha256(&note));
    assert_eq!(sha256(&read("数据.bin")), sha256(&data));
    assert_eq!(sha256(&read("报告.pdf")), sha256(&pdf));
    assert_eq!(read("被转发的邮件.eml"), inner.as_bytes(), "转发的邮件按原文存成 .eml");
    // 内嵌图片也能单独保存，内容和原图一致
    let logo = dir.path().join("logo.png");
    local.core.save_attachment(small_id, &small_list.items[0].part, &logo, &mut control).await.unwrap();
    assert_eq!(std::fs::read(&logo).unwrap(), png);

    // 再存一次：同名文件已在，得到 (1) 版本，原文件不变
    std::fs::write(dir.path().join("报告.pdf"), "原来的文件").unwrap();
    let again = local.core.save_attachments_into(big_id, dir.path(), &mut control).await.unwrap();
    assert_eq!(again.saved.iter().map(|s| s.file_name.as_str()).collect::<Vec<_>>(), ["报告 (1).pdf", "被转发的邮件 (1).eml"]);
    assert_eq!(std::fs::read_to_string(dir.path().join("报告.pdf")).unwrap(), "原来的文件");
    assert_eq!(sha256(&read("报告 (1).pdf")), sha256(&pdf));
    assert!(std::fs::read_dir(dir.path()).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".part")));

    // 只用了只读命令：服务器上两封都还是未读
    assert!(other.inbox().await.values().all(|seen| !seen), "保存附件不应把邮件标成已读");
}
