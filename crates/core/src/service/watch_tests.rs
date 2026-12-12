//! 等验证码的循环（`watch.rs`）。收取由假的来源扮演：按脚本收下邮件、报错、卡住，或者向假的 Graph 接口收一次；
//! 查本机直接走内存数据库。时间用 tokio 的暂停时钟推进，"第几秒"都是虚拟时间，测试本身一瞬间跑完。
use super::*;
use crate::http::fake::{FakeHttp, json};
use crate::model::NewAccount;
use crate::receive::{FetchedMail, FolderKind, FolderView, ReceiveFolders, Recipient, RecipientKind};
use crate::store::Store;
use crate::store::tests::memory_store;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

/// 测试里的"现在"（毫秒时间戳）。
const NOW: i64 = 1_800_000_000_000;
fn now() -> i64 {
    NOW
}
const SECOND: i64 = 1000;
const MINUTE: i64 = 60 * SECOND;

/// 一封要存进本机的邮件。
#[derive(Clone)]
struct Mail {
    /// 邮件时间比"现在"早多少毫秒
    age: i64,
    /// 收件地址；空着是邮箱本身
    to: Option<&'static str>,
    seen: bool,
    code: bool,
    /// 正文里带一个认得出的验证链接
    link: bool,
}

fn code_mail(age: i64) -> Mail {
    Mail { age, to: None, seen: false, code: true, link: false }
}

/// 只有验证链接、没有验证码的邮件。
fn link_mail(age: i64) -> Mail {
    Mail { code: false, link: true, ..code_mail(age) }
}

/// 假的来源收一次时做什么。
#[derive(Clone)]
enum Step {
    Nothing,
    /// 邮箱正被别处占着，这次没真去收
    Busy,
    Save(Vec<Mail>),
    Fail(fn() -> Error),
    /// 向一个总是回答这个状态码的假 Graph 接口收一次，错误原样交回
    Graph(u16),
    /// 卡住，直到放行
    Hold(Arc<Notify>),
    /// 收取任务异常结束
    Panic,
}

struct FakeSource {
    store: Arc<Store>,
    accounts: Vec<Account>,
    /// 每个邮箱依次怎么应答；用完以后什么也收不到
    script: Mutex<HashMap<i64, VecDeque<Step>>>,
    /// 每次收取的（邮箱，第几毫秒开始）
    calls: Mutex<Vec<(i64, i64)>>,
    begin: Instant,
    restoring: AtomicBool,
    /// 查本机时报错
    broken: AtomicBool,
}

static SERIAL: AtomicUsize = AtomicUsize::new(0);

fn body(mail: &Mail, n: usize) -> String {
    match (mail.code, mail.link) {
        (true, _) => format!("你的验证码是 {}，10 分钟内有效。", 300_000 + n),
        (false, true) => "点击下面的按钮完成注册".into(),
        (false, false) => "正文".into(),
    }
}

/// 直接存进本机，返回邮件编号（按存入先后递增）。
fn save(store: &Store, account: &Account, mails: &[Mail]) -> Vec<i64> {
    let fetched: Vec<FetchedMail> = mails
        .iter()
        .map(|mail| {
            let n = SERIAL.fetch_add(1, Ordering::Relaxed);
            FetchedMail {
                folder: "INBOX".into(),
                kind: FolderKind::Inbox,
                remote_id: format!("m{n}"),
                subject: format!("登录验证 {n}"),
                sender: "no-reply@example.com".into(),
                recipients: vec![Recipient {
                    name: String::new(),
                    address: mail.to.map_or_else(|| account.email.to_lowercase(), str::to_owned),
                    kind: RecipientKind::To,
                }],
                received_at: NOW - mail.age,
                seen: mail.seen,
                body: body(mail, n),
                // 和 store/mail.rs 测试里认得出的写法一样
                html: mail.link.then(|| {
                    format!(r#"<p>{}</p><a href="https://example.test/activate?k=n{n}">激活账号</a>"#, body(mail, n))
                }),
                complete: true,
                inline_images: vec![],
                attachments: None,
            }
        })
        .collect();
    store.save_mail_page(account, "round", "fixture", &fetched).unwrap();
    let page = store.mail_search(&MailScope::All, FolderView::All, &MailFilter::default(), 0, 200).unwrap();
    let mut ids: Vec<i64> =
        page.items.iter().filter(|row| fetched.iter().any(|mail| mail.subject == row.subject)).map(|row| row.id).collect();
    ids.sort_unstable();
    ids
}

impl FakeSource {
    fn new(count: usize) -> Arc<Self> {
        let store = Arc::new(memory_store());
        let accounts = (0..count)
            .map(|n| {
                let id = store.insert_account(&NewAccount::microsoft(format!("user{n}@example.com"), None), &[]).unwrap();
                store.get_account(id).unwrap()
            })
            .collect();
        Arc::new(Self {
            store,
            accounts,
            script: Mutex::default(),
            calls: Mutex::default(),
            begin: Instant::now(),
            restoring: AtomicBool::new(false),
            broken: AtomicBool::new(false),
        })
    }

    fn plan(&self, seconds: u64) -> WatchPlan {
        WatchPlan {
            targets: self.accounts.clone(),
            recipient: None,
            skip: vec![],
            want: WatchWant::Any,
            deadline: self.begin + Duration::from_secs(seconds),
        }
    }

    fn script(&self, account: usize, steps: Vec<Step>) {
        self.script.lock().unwrap().insert(self.accounts[account].id, steps.into());
    }

    /// 某个邮箱各次收取开始于第几毫秒
    fn calls_of(&self, account: usize) -> Vec<i64> {
        let id = self.accounts[account].id;
        self.calls.lock().unwrap().iter().filter(|(of, _)| *of == id).map(|(_, at)| *at).collect()
    }

    fn elapsed(&self) -> i64 {
        self.begin.elapsed().as_millis() as i64
    }
}

impl WatchSource for FakeSource {
    fn last_mail_id(&self) -> Result<i64> {
        self.store.last_mail_id()
    }

    fn search(&self, scope: &MailScope, filter: &MailFilter<'_>, limit: usize) -> Result<MailPage> {
        if self.broken.load(Ordering::SeqCst) {
            return Err(Error::Protocol("磁盘读不出来".into()));
        }
        self.store.mail_search(scope, FolderView::All, filter, 0, limit)
    }

    fn fetch(&self, account: Account) -> BoxFuture<'static, Result<bool>> {
        self.calls.lock().unwrap().push((account.id, self.elapsed()));
        let step = self.script.lock().unwrap().get_mut(&account.id).and_then(VecDeque::pop_front).unwrap_or(Step::Nothing);
        let store = self.store.clone();
        async move {
            match step {
                Step::Nothing => Ok(true),
                Step::Busy => Ok(false),
                Step::Save(mails) => {
                    save(&store, &account, &mails);
                    Ok(true)
                }
                Step::Fail(make) => Err(make()),
                Step::Graph(status) => {
                    let http = FakeHttp::new(move |_| json(status, ""));
                    crate::graph::fetch(&http, "t", ReceiveFolders::Incoming, |_| Ok(())).await.map(|_| true)
                }
                Step::Hold(gate) => {
                    gate.notified().await;
                    Ok(true)
                }
                Step::Panic => panic!("故意让收取任务异常结束"),
            }
        }
        .boxed()
    }

    fn restoring(&self) -> bool {
        self.restoring.load(Ordering::SeqCst)
    }
}

/// 跑一次等待，返回结果和每一拍汇报的被移出邮箱。`stop` 的发送端由调用方拿着。
async fn run(source: &FakeSource, plan: &WatchPlan, stop: signal::Receiver<Option<Halt>>) -> (WatchOutcome, Vec<Vec<WatchFailure>>) {
    let mut reports = Vec::new();
    let outcome = watch_code(plan, source, stop, now, |progress| reports.push(progress.dropped.to_vec())).await;
    (outcome, reports)
}

fn found(outcome: WatchOutcome) -> (MailRow, bool) {
    match outcome {
        WatchOutcome::Found { mail, earlier } => (mail, earlier),
        other => panic!("应该等到了：{other:?}"),
    }
}

#[test]
fn 网络出错后的间隔依次加倍最长三十秒() {
    let secs: Vec<u64> = (1..=6).map(|n| backoff(n).as_secs()).collect();
    assert_eq!(secs, [5, 10, 20, 30, 30, 30]);
}

#[tokio::test(start_paused = true)]
async fn 开始前两分钟内到的未读验证码直接算等到() {
    let source = FakeSource::new(1);
    let account = &source.accounts[0];
    // 依次是：复制过的、读过的、三分钟前的、一分钟前没读的、不是验证码的
    let ids = save(
        &source.store,
        account,
        &[
            code_mail(30 * SECOND),
            Mail { seen: true, ..code_mail(10 * SECOND) },
            code_mail(3 * MINUTE),
            code_mail(MINUTE),
            Mail { code: false, ..code_mail(5 * SECOND) },
        ],
    );
    let (_stop, halted) = signal::channel(None);
    let plan = WatchPlan { skip: vec![ids[0]], ..source.plan(60) };
    let (mail, earlier) = found(run(&source, &plan, halted.clone()).await.0);
    assert_eq!((mail.id, earlier), (ids[3], true));
    assert!(source.calls.lock().unwrap().is_empty(), "一次都没收");
    assert_eq!(source.elapsed(), 0);

    // 那一封也复制过：不算等到，接着等，到点结束；开始前就在的不算时间太早的
    let plan = WatchPlan { skip: vec![ids[0], ids[3]], ..source.plan(2) };
    let (outcome, _) = run(&source, &plan, halted).await;
    assert!(matches!(outcome, WatchOutcome::Timeout { skipped: 0 }), "{outcome:?}");
    assert_eq!(source.calls_of(0), [0]);
}

#[tokio::test(start_paused = true)]
async fn 收到新验证码就停且之后不再收() {
    let source = FakeSource::new(1);
    source.script(0, vec![Step::Nothing, Step::Save(vec![code_mail(10 * SECOND)])]);
    let (_stop, halted) = signal::channel(None);
    let (outcome, _) = run(&source, &source.plan(60), halted).await;
    let (mail, earlier) = found(outcome);
    assert!(!earlier);
    assert!(mail.code.is_some());
    assert_eq!(source.elapsed(), 6000, "第 5 秒收下来，第 6 秒那一拍看到");
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert_eq!(source.calls_of(0), [0, 5000], "等到以后不再收");
}

#[tokio::test(start_paused = true)]
async fn 等不到就到点结束并报告时间太早的封数() {
    let source = FakeSource::new(1);
    // 头一回收完以后又收下来一封六分钟前的验证码：可能是这台电脑的时钟不准
    source.script(0, vec![Step::Nothing, Step::Save(vec![code_mail(6 * MINUTE)])]);
    let (_stop, halted) = signal::channel(None);
    let (outcome, reports) = run(&source, &source.plan(12), halted).await;
    assert!(matches!(outcome, WatchOutcome::Timeout { skipped: 1 }), "{outcome:?}");
    assert_eq!(source.elapsed(), 12_000);
    assert_eq!(source.calls_of(0), [0, 5000, 10_000]);
    assert_eq!(reports.len(), 12, "每一拍汇报一次");
}

#[tokio::test(start_paused = true)]
async fn 头一回收取下载的积压不算时间太早的() {
    let source = FakeSource::new(1);
    source.script(
        0,
        vec![
            // 第 0 秒邮箱被别处占着，没真去收
            Step::Busy,
            // 第 5 秒头一回真正收完：对账下载下来七天前、六分钟前的积压
            Step::Save(vec![code_mail(7 * 24 * 60 * MINUTE), code_mail(6 * MINUTE)]),
            // 第 10 秒又到一封六分钟前的：这一封才算
            Step::Save(vec![code_mail(6 * MINUTE)]),
        ],
    );
    // 占着邮箱的那一方（比如自动收取）在第 2.5 秒存下积压里的一封
    let elsewhere = source.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(2500)).await;
        save(&elsewhere.store, &elsewhere.accounts[0], &[code_mail(30 * MINUTE)]);
    });
    let (_stop, halted) = signal::channel(None);
    let (outcome, _) = run(&source, &source.plan(12), halted).await;
    assert!(matches!(outcome, WatchOutcome::Timeout { skipped: 1 }), "{outcome:?}");
    assert_eq!(source.calls_of(0), [0, 5000, 10_000]);
}

#[tokio::test(start_paused = true)]
async fn 积压的旧验证码不算随后刚到的算() {
    let source = FakeSource::new(1);
    source.script(
        0,
        vec![
            // 第一次收取对账下载下来的积压：七天前、六分钟前，都没读过，编号却比起点大
            Step::Save(vec![code_mail(7 * 24 * 60 * MINUTE), code_mail(6 * MINUTE)]),
            Step::Save(vec![code_mail(0)]),
        ],
    );
    let (_stop, halted) = signal::channel(None);
    let (mail, _) = found(run(&source, &source.plan(60), halted).await.0);
    assert_eq!(mail.received_at, NOW);
    assert_eq!(source.elapsed(), 6000);
}

#[tokio::test(start_paused = true)]
async fn 取消后立刻停下() {
    let source = FakeSource::new(1);
    let (stop, halted) = signal::channel(None);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(3000)).await;
        stop.send(Some(Halt::Cancelled)).unwrap();
        // 收到结果之前不放开发送端
        tokio::time::sleep(Duration::from_secs(600)).await;
    });
    let (outcome, _) = run(&source, &source.plan(60), halted).await;
    assert!(matches!(outcome, WatchOutcome::Halted(Halt::Cancelled)), "{outcome:?}");
    assert_eq!(source.elapsed(), 3000);

    // 发信号的一方没了，也当作取消
    let (stop, halted) = signal::channel(None);
    drop(stop);
    let (outcome, _) = run(&source, &source.plan(60), halted).await;
    assert!(matches!(outcome, WatchOutcome::Halted(Halt::Cancelled)), "{outcome:?}");
}

#[tokio::test(start_paused = true)]
async fn 正在恢复备份时下一拍停下() {
    let source = FakeSource::new(1);
    let flag = source.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(2500)).await;
        flag.restoring.store(true, Ordering::SeqCst);
    });
    let (_stop, halted) = signal::channel(None);
    let (outcome, _) = run(&source, &source.plan(60), halted).await;
    assert!(matches!(outcome, WatchOutcome::Halted(Halt::Restoring)), "{outcome:?}");
    assert_eq!(source.elapsed(), 3000);
}

#[tokio::test(start_paused = true)]
async fn 授权失败的邮箱立即移出其余照常收() {
    let source = FakeSource::new(2);
    source.script(0, vec![Step::Fail(|| Error::Auth("密码不对，请重新填写".into()))]);
    let (_stop, halted) = signal::channel(None);
    let (outcome, reports) = run(&source, &source.plan(7), halted).await;
    assert!(matches!(outcome, WatchOutcome::Timeout { .. }), "{outcome:?}");
    assert_eq!(source.calls_of(0), [0], "授权失败不重试");
    assert_eq!(source.calls_of(1), [0, 5000]);
    assert!(reports[0].is_empty(), "第 0 秒还不知道");
    let last = reports.last().unwrap();
    assert_eq!(last.len(), 1);
    assert_eq!((last[0].account_id, last[0].email.as_str()), (source.accounts[0].id, "user0@example.com"));
    assert_eq!(last[0].message, "密码不对，请重新填写");
}

#[tokio::test(start_paused = true)]
async fn 全部邮箱都收不了时结束并逐个列出原因() {
    let source = FakeSource::new(3);
    source.script(0, vec![Step::Fail(|| Error::Auth("授权已失效".into()))]);
    source.script(1, vec![Step::Fail(|| Error::NotFound)]);
    source.script(2, vec![Step::Panic]);
    let (_stop, halted) = signal::channel(None);
    let (outcome, _) = run(&source, &source.plan(60), halted).await;
    let WatchOutcome::Failed { reason, errors } = outcome else { panic!("应该失败：{outcome:?}") };
    assert_eq!(reason, "这 3 个邮箱都收不了");
    let mut messages: Vec<(String, String)> = errors.into_iter().map(|e| (e.email, e.message)).collect();
    messages.sort();
    assert_eq!(
        messages,
        [
            ("user0@example.com".to_owned(), "授权已失效".to_owned()),
            ("user1@example.com".to_owned(), "未找到对应的数据".to_owned()),
            ("user2@example.com".to_owned(), "收取任务意外结束".to_owned()),
        ]
    );
    assert_eq!(source.elapsed(), 1000);

    // 只等一个邮箱是最常见的用法：说"这个邮箱"
    let source = FakeSource::new(1);
    source.script(0, vec![Step::Fail(|| Error::Auth("授权已失效".into()))]);
    let (_stop, halted) = signal::channel(None);
    let (outcome, _) = run(&source, &source.plan(60), halted).await;
    let WatchOutcome::Failed { reason, errors } = outcome else { panic!("应该失败：{outcome:?}") };
    assert_eq!((reason.as_str(), errors.len()), ("这个邮箱收不了", 1));
}

#[tokio::test(start_paused = true)]
async fn 网络出错时按邮箱退避后接着收() {
    let source = FakeSource::new(1);
    let offline = || Error::Network("连不上服务器".into());
    source.script(0, vec![Step::Fail(offline), Step::Fail(offline), Step::Fail(offline), Step::Nothing]);
    let (_stop, halted) = signal::channel(None);
    let (outcome, reports) = run(&source, &source.plan(40), halted).await;
    assert!(matches!(outcome, WatchOutcome::Timeout { .. }), "{outcome:?}");
    assert_eq!(source.calls_of(0), [0, 5000, 15_000, 35_000]);
    assert!(reports.iter().all(Vec::is_empty), "网络错误不移出邮箱");
}

#[tokio::test(start_paused = true)]
async fn 微软服务暂时故障或限流时按退避接着收不移出() {
    let source = FakeSource::new(1);
    // 第 0 秒 502 马上失败；第 5 秒 429 按 1、2、4 秒重试三次，第 12 秒失败；第 22 秒照常收
    source.script(0, vec![Step::Graph(502), Step::Graph(429), Step::Nothing]);
    let (_stop, halted) = signal::channel(None);
    let (outcome, reports) = run(&source, &source.plan(25), halted).await;
    assert!(matches!(outcome, WatchOutcome::Timeout { .. }), "{outcome:?}");
    assert_eq!(source.calls_of(0), [0, 5000, 22_000]);
    assert!(reports.iter().all(Vec::is_empty), "暂时故障不移出邮箱");

    // 服务器明确拒绝的（比如 400）重试也没用：移出
    let source = FakeSource::new(1);
    source.script(0, vec![Step::Graph(400)]);
    let (_stop, halted) = signal::channel(None);
    let (outcome, _) = run(&source, &source.plan(30), halted).await;
    let WatchOutcome::Failed { errors, .. } = outcome else { panic!("应该失败：{outcome:?}") };
    assert!(errors[0].message.contains("HTTP 400"), "{}", errors[0].message);
}

#[tokio::test(start_paused = true)]
async fn 同一邮箱上一次没收完不开新的() {
    let source = FakeSource::new(1);
    let gate = Arc::new(Notify::new());
    source.script(0, vec![Step::Hold(gate.clone())]);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(30)).await;
        gate.notify_one();
    });
    let (_stop, halted) = signal::channel(None);
    let (outcome, _) = run(&source, &source.plan(40), halted).await;
    assert!(matches!(outcome, WatchOutcome::Timeout { .. }), "{outcome:?}");
    assert_eq!(source.calls_of(0), [0, 35_000], "卡住的 30 秒里只收了一次，放行以后过 5 秒再收");
}

#[tokio::test(start_paused = true)]
async fn 别处收下来的也能等到() {
    let source = FakeSource::new(1);
    let elsewhere = source.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(7500)).await;
        save(&elsewhere.store, &elsewhere.accounts[0], &[code_mail(2 * SECOND)]);
    });
    let (_stop, halted) = signal::channel(None);
    let (mail, earlier) = found(run(&source, &source.plan(60), halted).await.0);
    assert!(!earlier && mail.code.is_some());
    assert_eq!(source.elapsed(), 8000);
    assert_eq!(source.calls_of(0), [0, 5000]);
}

#[tokio::test(start_paused = true)]
async fn 查本机出错时结束() {
    let source = FakeSource::new(1);
    let flag = source.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(2500)).await;
        flag.broken.store(true, Ordering::SeqCst);
    });
    let (_stop, halted) = signal::channel(None);
    let (outcome, _) = run(&source, &source.plan(60), halted).await;
    let WatchOutcome::Failed { reason, errors } = outcome else { panic!("应该失败：{outcome:?}") };
    assert_eq!(reason, "读取本机邮件时出错：磁盘读不出来");
    assert!(errors.is_empty());
    assert_eq!(source.elapsed(), 3000);
}

#[tokio::test(start_paused = true)]
async fn 给了收件地址时只等寄给它的() {
    let source = FakeSource::new(1);
    source.script(
        0,
        vec![
            Step::Save(vec![code_mail(SECOND), Mail { to: Some("other@example.com"), ..code_mail(SECOND) }]),
            Step::Save(vec![Mail { to: Some("shop@example.com"), ..code_mail(SECOND) }]),
        ],
    );
    let (_stop, halted) = signal::channel(None);
    let plan = WatchPlan { recipient: Some("shop@example.com".into()), ..source.plan(60) };
    let (mail, _) = found(run(&source, &plan, halted).await.0);
    let to: Vec<String> = mail.recipients.unwrap_or_default().into_iter().map(|r| r.address).collect();
    assert_eq!(to, ["shop@example.com"]);
    assert_eq!(source.elapsed(), 6000);
}

#[tokio::test(start_paused = true)]
async fn 只有验证链接也算等到() {
    let source = FakeSource::new(1);
    let account = &source.accounts[0];
    // 开始前半分钟到的、没读的只带链接的邮件：直接算等到
    let ids = save(&source.store, account, &[link_mail(30 * SECOND)]);
    let (_stop, halted) = signal::channel(None);
    let (mail, earlier) = found(run(&source, &source.plan(60), halted.clone()).await.0);
    assert_eq!((mail.id, earlier, mail.code.as_deref()), (ids[0], true, None));
    assert!(mail.link.as_deref().is_some_and(|link| link.starts_with("https://example.test/activate?k=n")), "{:?}", mail.link);
    assert!(source.calls.lock().unwrap().is_empty());

    // 复制过那一封：接着等，第 5 秒收下来的只带链接的邮件第 6 秒等到
    source.script(0, vec![Step::Nothing, Step::Save(vec![link_mail(10 * SECOND)])]);
    let plan = WatchPlan { skip: ids, ..source.plan(60) };
    let (mail, earlier) = found(run(&source, &plan, halted).await.0);
    assert!(!earlier);
    assert_eq!(mail.code, None);
    assert!(mail.link.is_some());
    assert_eq!(source.elapsed(), 6000);
}

#[tokio::test(start_paused = true)]
async fn 同一拍里验证码优先() {
    let source = FakeSource::new(1);
    // 同一次收下来：较旧的验证码邮件、较新的只带链接的邮件。按时间排在前面的是链接那封
    source.script(0, vec![Step::Nothing, Step::Save(vec![code_mail(20 * SECOND), link_mail(5 * SECOND)])]);
    let (_stop, halted) = signal::channel(None);
    let (mail, earlier) = found(run(&source, &source.plan(60), halted).await.0);
    assert!(!earlier);
    assert!(mail.code.is_some(), "等到的是验证码那封：{mail:?}");
    assert_eq!(mail.received_at, NOW - 20 * SECOND);
    assert_eq!(source.elapsed(), 6000);
}

#[tokio::test(start_paused = true)]
async fn 开始前查到时验证码优先于链接() {
    let source = FakeSource::new(1);
    let ids = save(&source.store, &source.accounts[0], &[code_mail(40 * SECOND), link_mail(10 * SECOND)]);
    let (_stop, halted) = signal::channel(None);
    let (mail, _) = found(run(&source, &source.plan(60), halted.clone()).await.0);
    assert_eq!(mail.id, ids[0], "链接那封更新，也先取验证码那封");
    // 验证码那封复制过：退回链接那封
    let plan = WatchPlan { skip: vec![ids[0]], ..source.plan(60) };
    let (mail, earlier) = found(run(&source, &plan, halted).await.0);
    assert_eq!((mail.id, earlier), (ids[1], true));
}

#[tokio::test(start_paused = true)]
async fn 只要验证码时跳过只有链接的() {
    let source = FakeSource::new(1);
    save(&source.store, &source.accounts[0], &[link_mail(30 * SECOND)]);
    // 开始前的链接邮件、第 0 秒收下来的链接邮件都不算；第 5 秒收下来的验证码第 6 秒等到
    source.script(0, vec![Step::Save(vec![link_mail(5 * SECOND)]), Step::Save(vec![code_mail(SECOND)])]);
    let (_stop, halted) = signal::channel(None);
    let plan = WatchPlan { want: WatchWant::Code, ..source.plan(60) };
    let (mail, earlier) = found(run(&source, &plan, halted).await.0);
    assert!(!earlier);
    assert!(mail.code.is_some());
    assert_eq!(source.elapsed(), 6000);
    assert_eq!(source.calls_of(0), [0, 5000]);

    // 头一回收完以后又收下来一封六分钟前的链接邮件：只等验证码时不算时间太早的，验证码或链接都等时算
    for (want, skipped) in [(WatchWant::Code, 0), (WatchWant::Any, 1)] {
        let source = FakeSource::new(1);
        source.script(0, vec![Step::Nothing, Step::Save(vec![link_mail(6 * MINUTE)])]);
        let (_stop, halted) = signal::channel(None);
        let plan = WatchPlan { want, ..source.plan(12) };
        let (outcome, _) = run(&source, &plan, halted).await;
        assert!(matches!(outcome, WatchOutcome::Timeout { skipped: n } if n == skipped), "{want:?}：{outcome:?}");
    }
}

#[test]
fn 等待目标只认两种写法() {
    assert_eq!(WatchWant::parse("code"), Some(WatchWant::Code));
    assert_eq!(WatchWant::parse("any"), Some(WatchWant::Any));
    for text in ["link", "CODE", "", " any"] {
        assert_eq!(WatchWant::parse(text), None, "{text:?}");
    }
    assert_eq!(WatchWant::default(), WatchWant::Any);
    assert_eq!(serde_json::to_value(WatchWant::Code).unwrap(), "code");
}
