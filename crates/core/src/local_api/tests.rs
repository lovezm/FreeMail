use super::*;
use crate::model::{AccountState, Channel, NewAccount, SecretKind};
use crate::probe::tests::FakeTester;
use crate::receive::{FetchedMail, Recipient};
use crate::store::Store;
use crate::store::tests::memory_store;
use std::sync::atomic::{AtomicUsize, Ordering};

const KEY: &str = "freemail-demo-key-0001";
const ALIAS: &str = "sample-alias9x@icloud.com";

/// 扮演外壳的收取：记下被叫了几次；可以让它失败，或者一直不结束直到测试放行。
#[derive(Default)]
struct FakeRefresher {
    calls: Arc<AtomicUsize>,
    finished: Arc<AtomicUsize>,
    /// 每次被叫时要收的文件夹
    folders: Arc<Mutex<Vec<ReceiveFolders>>>,
    error: Option<String>,
    gate: Option<Arc<tokio::sync::Notify>>,
}

impl MailRefresher for FakeRefresher {
    fn refresh(&self, _account: Account, folders: ReceiveFolders) -> BoxFuture<'static, std::result::Result<(), String>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.folders.lock().unwrap().push(folders);
        let (error, gate, finished) = (self.error.clone(), self.gate.clone(), self.finished.clone());
        async move {
            if let Some(gate) = gate {
                gate.notified().await;
            }
            finished.fetch_add(1, Ordering::SeqCst);
            error.map_or(Ok(()), Err)
        }
        .boxed()
    }
}

struct Fixture {
    core: Core,
    store: Arc<Store>,
    api: LocalApi,
    settings: LocalApiSettings,
    refresher: FakeRefresher,
    /// 两个账号：第一个关联了隐藏地址
    owner: Account,
    other: Account,
}

fn mail(uid: &str, stamp: i64, to: &[&str]) -> FetchedMail {
    mail_in(FolderKind::Inbox, uid, stamp, to)
}

fn mail_in(kind: FolderKind, uid: &str, stamp: i64, to: &[&str]) -> FetchedMail {
    FetchedMail {
        folder: match kind { FolderKind::Inbox => "INBOX", FolderKind::Junk => "Junk", FolderKind::Sent => "Sent" }.into(),
        kind,
        remote_id: uid.into(),
        subject: format!("主题 {uid}"),
        sender: "发件人 <sender@example.test>".into(),
        recipients: to
            .iter()
            .map(|address| Recipient { name: String::new(), address: (*address).into(), kind: RecipientKind::To })
            .collect(),
        received_at: stamp,
        seen: false,
        body: format!("正文 {uid}"),
        html: Some(format!("<p>正文 {uid}</p>")),
        complete: true,
        inline_images: vec![],
    }
}

impl Fixture {
    fn new() -> Self {
        let store = Arc::new(memory_store());
        let add = |email: &str| {
            let mut account = NewAccount::microsoft(email, None);
            account.channel = Some(Channel::Graph);
            account.state = AccountState::Ok;
            let id = store.insert_account(&account, &[(SecretKind::RefreshToken, "refresh")]).unwrap();
            store.get_account(id).unwrap()
        };
        let owner = add("owner@example.test");
        let other = add("other@example.test");
        // owner：一封寄给自己，两封寄给隐藏地址；other：一封
        store
            .save_mail_page(
                &owner,
                "round",
                "source",
                &[
                    mail("direct", 1_767_225_600_000, &["owner@example.test"]),
                    mail("alias-old", 1_767_225_700_000, &[ALIAS]),
                    mail("alias-new", 1_767_225_800_000, &[ALIAS]),
                ],
            )
            .unwrap();
        store.save_mail_page(&other, "round", "source", &[mail("elsewhere", 1_767_225_900_000, &["other@example.test"])]).unwrap();
        let http = Arc::new(crate::http::fake::FakeHttp::new(|_| panic!("本地 API 的测试不应访问网络")));
        let core = Core::with_parts(store.clone(), http, Arc::new(FakeTester::default()));
        core.apple_alias_save(ALIAS, owner.id).unwrap();
        let settings = LocalApiSettings {
            enabled: true,
            host: "0.0.0.0".into(),
            port: DEFAULT_PORT,
            auth: LocalApiAuth::Token,
            key: KEY.into(),
        };
        Self { core, store, api: LocalApi::default(), settings, refresher: FakeRefresher::default(), owner, other }
    }

    async fn call(&self, request: ApiRequest) -> ApiResponse {
        self.api.handle(&self.core, &self.settings, &request, &self.refresher).await
    }

    /// 用 `路径?查询` 发一个 GET，`Host` 是本机地址。
    async fn get(&self, target: &str) -> ApiResponse {
        self.call(request(target)).await
    }

    fn deliver(&self, account: &Account, messages: &[FetchedMail]) {
        self.store.save_mail_page(account, "round", "source", messages).unwrap();
    }

    fn id_of(&self, account: &Account, subject: &str) -> i64 {
        let scope = MailScope::Accounts { ids: vec![account.id] };
        let page = self.store.mail_list(&scope, FolderView::All, 0, 200).unwrap();
        page.items.iter().find(|row| row.subject == subject).expect("没有这封测试邮件").id
    }
}

fn request(target: &str) -> ApiRequest {
    let (path, query) = match target.split_once('?') {
        Some((path, query)) => (path, Some(query.to_owned())),
        None => (target, None),
    };
    ApiRequest {
        method: "GET".into(),
        path: path.into(),
        query,
        host: Some("127.0.0.1:18765".into()),
        ..Default::default()
    }
}

fn subjects(response: &ApiResponse) -> Vec<&str> {
    response.body["mails"].as_array().expect("应答里应有邮件列表").iter().map(|m| m["subject"].as_str().unwrap()).collect()
}

fn error_code(response: &ApiResponse) -> &str {
    assert_eq!(response.body["ok"], json!(false));
    response.body["error"]["code"].as_str().unwrap()
}

#[test]
fn 邮箱单独令牌的算法和文档里的测试向量一致() {
    // 与 `printf '%s' 'user@example.com' | openssl dgst -sha256 -hmac 'freemail-demo-key-0001'` 的结果相同
    let expected = "50ec42c13395631629cc7c77663f557144ff08aef600b7c818907c1cfe9ad9eb";
    assert_eq!(mailbox_token(KEY, "user@example.com"), expected);
    // 计算前先去掉首尾空白并转成小写
    assert_eq!(mailbox_token(KEY, "  User@Example.COM "), expected);
    assert_ne!(mailbox_token(KEY, "user2@example.com"), expected);
    assert_ne!(mailbox_token("another-demo-key-0002", "user@example.com"), expected);
}

#[test]
fn 设置要填合法的地址端口和够长的密钥() {
    let base = LocalApiSettings::fresh().unwrap();
    assert!(!base.enabled && base.host == "0.0.0.0" && base.port == DEFAULT_PORT && base.auth == LocalApiAuth::Token);
    assert_eq!(base.key.len(), 32);
    assert_ne!(base.key, LocalApiSettings::fresh().unwrap().key, "每次生成的密钥都应不同");
    assert_eq!(base.clone().validated().unwrap(), base);

    let with = |change: &dyn Fn(&mut LocalApiSettings)| {
        let mut settings = base.clone();
        change(&mut settings);
        settings.validated()
    };
    assert_eq!(with(&|s| s.host = " LocalHost ".into()).unwrap().host, "127.0.0.1");
    assert_eq!(with(&|s| s.host = "[::1]".into()).unwrap().host, "::1");
    assert_eq!(with(&|s| s.host = "192.168.1.20".into()).unwrap().addr().unwrap().to_string(), "192.168.1.20:18765");
    assert!(with(&|s| s.host = "example.com".into()).is_err(), "监听地址不接受域名");
    assert!(with(&|s| s.host = String::new()).is_err());
    assert!(with(&|s| s.port = 0).is_err());
    assert!(with(&|s| s.key = "short".into()).is_err(), "太短的密钥可以被穷举");
    assert!(with(&|s| s.key = "a".repeat(129)).is_err());
    assert!(with(&|s| s.key = "has space in the key".into()).is_err());
    assert!(with(&|s| s.key = "带中文的访问密钥带中文的访问密钥".into()).is_err());
    assert!(with(&|s| s.key = "abc&token=1234567890".into()).is_err(), "密钥要能原样放进网址");
    assert_eq!(with(&|s| s.key = "  my-key_0123456789.~  ".into()).unwrap().key, "my-key_0123456789.~");
    // 不验证时也要留着一把合法的密钥，切回令牌验证时直接可用
    assert!(with(&|s| { s.auth = LocalApiAuth::None; s.key = String::new(); }).is_err());
}

#[test]
fn 第一次读取设置时生成密钥并保存之后不再变() {
    let f = Fixture::new();
    let first = f.core.local_api_settings().unwrap();
    assert!(!first.enabled, "默认不开启");
    assert_eq!(f.core.local_api_settings().unwrap(), first, "再读一次还是同一把密钥");

    let saved = f
        .core
        .save_local_api_settings(LocalApiSettings { enabled: true, host: "localhost".into(), port: 9000, ..first.clone() })
        .unwrap();
    assert_eq!((saved.host.as_str(), saved.port, saved.enabled), ("127.0.0.1", 9000, true));
    assert_eq!(f.core.local_api_settings().unwrap(), saved);
    // 不合法的设置不会覆盖已保存的
    assert!(f.core.save_local_api_settings(LocalApiSettings { port: 0, ..saved.clone() }).is_err());
    assert_eq!(f.core.local_api_settings().unwrap(), saved);
    // 密钥是加密保存的，数据库里看不到明文
    let raw = f.store.get_setting("local-api").unwrap().expect("设置应已保存");
    assert!(!raw.contains(&saved.key));
}

#[test]
fn 设置读不出来时换成新的默认设置而同时第一次读取拿到同一把密钥() {
    let f = Fixture::new();
    let saved = f
        .core
        .save_local_api_settings(LocalApiSettings { enabled: true, ..f.core.local_api_settings().unwrap() })
        .unwrap();
    // 换了主密钥或这一行坏了：读出来的是一份关着的新设置，并且已经存好，界面可以照常打开和保存
    f.store.set_setting("local-api", "not-a-sealed-value").unwrap();
    let recovered = f.core.local_api_settings().unwrap();
    assert!(!recovered.enabled, "恢复出来的设置必须是关着的");
    assert_ne!(recovered.key, saved.key);
    assert_eq!(f.core.local_api_settings().unwrap(), recovered);

    // 几处同时第一次读取：大家拿到的是库里同一份
    let fresh = Fixture::new();
    let keys: Vec<String> = std::thread::scope(|scope| {
        let readers: Vec<_> = (0..8).map(|_| scope.spawn(|| fresh.core.local_api_settings().unwrap().key)).collect();
        readers.into_iter().map(|reader| reader.join().unwrap()).collect()
    });
    let stored = fresh.core.local_api_settings().unwrap().key;
    assert!(keys.iter().all(|key| *key == stored), "{keys:?} 应都等于 {stored}");
}

#[tokio::test]
async fn 访问密钥能读所有邮箱而单独令牌只能读自己的邮箱() {
    let f = Fixture::new();
    for email in ["owner@example.test", "other@example.test"] {
        let all = f.get(&format!("/api/mails?email={email}&token={KEY}")).await;
        assert_eq!(all.status, 200, "{:?}", all.body);
        assert_eq!(all.body["ok"], json!(true));
    }
    let own = mailbox_token(KEY, "owner@example.test");
    let mine = f.get(&format!("/api/mails?email=owner@example.test&token={own}")).await;
    assert_eq!(mine.status, 200);
    assert_eq!(subjects(&mine), ["主题 alias-new", "主题 alias-old", "主题 direct"]);
    assert_eq!(mine.body["total"], json!(3));

    // 同一个令牌拿去读别的邮箱：401
    let stolen = f.get(&format!("/api/mails?email=other@example.test&token={own}")).await;
    assert_eq!((stolen.status, error_code(&stolen)), (401, "unauthorized"));
    // 邮箱地址大小写不影响令牌；令牌本身的十六进制大小写也不影响
    let upper = f.get(&format!("/api/mails?email=OWNER@Example.Test&token={}", own.to_uppercase())).await;
    assert_eq!(upper.status, 200);
    assert_eq!(upper.body["email"], json!("owner@example.test"));
}

#[tokio::test]
async fn 没有令牌或令牌不对一律拒绝且不透露邮箱是否存在() {
    let f = Fixture::new();
    let known = f.get("/api/mails?email=owner@example.test&token=wrong").await;
    let unknown = f.get("/api/mails?email=nobody@example.test&token=wrong").await;
    assert_eq!(known.status, 401);
    assert_eq!(known, unknown, "两种情况的应答必须一模一样");
    assert_eq!(f.get("/api/mails?email=owner@example.test").await.status, 401);
    assert_eq!(f.get("/api/mails").await.status, 401, "没有令牌时先报未授权，而不是参数错误");
    assert_eq!(f.get("/api/mails/latest?email=owner@example.test&token=").await.status, 401);
    assert_eq!(f.get(&format!("/api/mail?email=owner@example.test&id=1&token={}", "0".repeat(64))).await.status, 401);
    // 令牌对了，邮箱不存在才是 404
    let missing = f.get(&format!("/api/mails?email=nobody@example.test&token={KEY}")).await;
    assert_eq!((missing.status, error_code(&missing)), (404, "not_found"));
    let own = mailbox_token(KEY, "nobody@example.test");
    assert_eq!(f.get(&format!("/api/mails?email=nobody@example.test&token={own}")).await.status, 404);
}

#[tokio::test]
async fn 令牌可以放在请求头里且请求头优先() {
    let f = Fixture::new();
    let mut with_header = request("/api/mails?email=owner@example.test");
    with_header.authorization = Some(format!("Bearer {KEY}"));
    assert_eq!(f.call(with_header.clone()).await.status, 200);
    with_header.authorization = Some(format!("bearer   {KEY}  "));
    assert_eq!(f.call(with_header.clone()).await.status, 200, "方案名不分大小写");
    with_header.authorization = Some(format!("Basic {KEY}"));
    assert_eq!(f.call(with_header.clone()).await.status, 401);
    // 两处都写了，以请求头为准
    let mut both = request(&format!("/api/mails?email=owner@example.test&token={KEY}"));
    both.authorization = Some("Bearer wrong".into());
    assert_eq!(f.call(both).await.status, 401);
}

#[tokio::test]
async fn 传入隐藏地址只返回寄给它的邮件() {
    let f = Fixture::new();
    let token = mailbox_token(KEY, ALIAS);
    let list = f.get(&format!("/api/mails?email={ALIAS}&token={token}")).await;
    assert_eq!(list.status, 200, "{:?}", list.body);
    assert_eq!(subjects(&list), ["主题 alias-new", "主题 alias-old"]);
    assert_eq!(list.body["account"], json!("owner@example.test"));
    assert_eq!(list.body["email"], json!(ALIAS));

    // 账号里最新的一封不是寄给隐藏地址的：它的"最新一封"不能是这一封
    f.deliver(&f.owner, &[mail("direct-newest", 1_767_226_000_000, &["owner@example.test"])]);
    let whole = f.get(&format!("/api/mails/latest?email=owner@example.test&token={KEY}")).await;
    assert_eq!(whole.body["mail"]["subject"], json!("主题 direct-newest"));
    assert_eq!(subjects(&f.get(&format!("/api/mails?email={ALIAS}&token={token}")).await), ["主题 alias-new", "主题 alias-old"]);
    let latest = f.get(&format!("/api/mails/latest?email={ALIAS}&token={token}")).await;
    assert_eq!(latest.body["mail"]["subject"], json!("主题 alias-new"));
    assert_eq!(latest.body["mail"]["text"], json!("正文 alias-new"));
    assert_eq!(latest.body["mail"]["to"], json!([{ "name": "", "address": ALIAS }]));

    // 隐藏地址的令牌读不了这个账号里寄给别的地址的邮件
    let direct = f.id_of(&f.owner, "主题 direct");
    let blocked = f.get(&format!("/api/mail?email={ALIAS}&id={direct}&token={token}")).await;
    assert_eq!((blocked.status, error_code(&blocked)), (404, "not_found"));
    let allowed = f.id_of(&f.owner, "主题 alias-old");
    let read = f.get(&format!("/api/mail?email={ALIAS}&id={allowed}&token={token}")).await;
    assert_eq!(read.body["mail"]["html"], json!("<p>正文 alias-old</p>"));
    // 隐藏地址的令牌也不能当成收件账号的令牌用
    assert_eq!(f.get(&format!("/api/mails?email=owner@example.test&token={token}")).await.status, 401);
}

#[tokio::test]
async fn 邮件编号必须属于请求里的邮箱() {
    let f = Fixture::new();
    let elsewhere = f.id_of(&f.other, "主题 elsewhere");
    let own = mailbox_token(KEY, "owner@example.test");
    let stolen = f.get(&format!("/api/mail?email=owner@example.test&id={elsewhere}&token={own}")).await;
    assert_eq!((stolen.status, error_code(&stolen)), (404, "not_found"));
    // 访问密钥也一样：email 和 id 对不上就是没有
    assert_eq!(f.get(&format!("/api/mail?email=owner@example.test&id={elsewhere}&token={KEY}")).await.status, 404);

    let mine = f.id_of(&f.owner, "主题 direct");
    let read = f.get(&format!("/api/mail?email=owner@example.test&id={mine}&token={own}")).await;
    assert_eq!(read.status, 200);
    let mail = &read.body["mail"];
    assert_eq!(mail["id"], json!(mine));
    assert_eq!(mail["from"], json!("发件人 <sender@example.test>"));
    assert_eq!(mail["fromAddress"], json!("sender@example.test"));
    assert_eq!(mail["date"], json!("2026-01-01T00:00:00Z"));
    assert_eq!(mail["timestamp"], json!(1_767_225_600_000_i64));
    assert_eq!((&mail["folder"], &mail["seen"], &mail["complete"]), (&json!("inbox"), &json!(false), &json!(true)));
    assert_eq!(mail["cc"], json!([]));
}

#[tokio::test]
async fn 列表支持分页和文件夹且最新一封没有时返回空() {
    let f = Fixture::new();
    let base = format!("/api/mails?email=owner@example.test&token={KEY}");
    let page = f.get(&format!("{base}&limit=2&offset=1")).await;
    assert_eq!(subjects(&page), ["主题 alias-old", "主题 direct"]);
    assert_eq!((&page.body["total"], &page.body["limit"], &page.body["offset"]), (&json!(3), &json!(2), &json!(1)));
    assert!(page.body["mails"][0].get("text").is_none(), "列表里不带正文");
    assert!(subjects(&f.get(&format!("{base}&offset=99")).await).is_empty());
    assert_eq!(subjects(&f.get(&format!("{base}&folder=inbox")).await).len(), 3);
    assert!(subjects(&f.get(&format!("{base}&folder=junk")).await).is_empty());

    let empty = f.get(&format!("/api/mails/latest?email=owner@example.test&folder=sent&token={KEY}")).await;
    assert_eq!(empty.status, 200);
    assert_eq!(empty.body["mail"], Value::Null);

    // 各个文件夹各看各的：垃圾箱和已发送都比收件箱里的新
    f.deliver(
        &f.owner,
        &[
            mail_in(FolderKind::Junk, "junk-1", 1_767_226_100_000, &["owner@example.test"]),
            mail_in(FolderKind::Sent, "sent-1", 1_767_226_200_000, &["someone@example.test"]),
        ],
    );
    assert_eq!(subjects(&f.get(&format!("{base}&folder=junk")).await), ["主题 junk-1"]);
    assert_eq!(subjects(&f.get(&format!("{base}&folder=sent")).await), ["主题 sent-1"]);
    assert_eq!(subjects(&f.get(&format!("{base}&folder=inbox")).await), ["主题 alias-new", "主题 alias-old", "主题 direct"]);
    // 不写 folder 是收件箱加垃圾箱，不含已发送
    assert_eq!(subjects(&f.get(&base).await), ["主题 junk-1", "主题 alias-new", "主题 alias-old", "主题 direct"]);
    let latest = |folder: &str| format!("/api/mails/latest?email=owner@example.test&folder={folder}&token={KEY}");
    assert_eq!(f.get(&latest("sent")).await.body["mail"]["subject"], json!("主题 sent-1"));
    assert_eq!(f.get(&latest("sent")).await.body["mail"]["folder"], json!("sent"));
    assert_eq!(f.get(&latest("inbox")).await.body["mail"]["subject"], json!("主题 alias-new"));
    assert_eq!(f.get(&latest("all")).await.body["mail"]["folder"], json!("junk"));
}

#[tokio::test]
async fn 邮箱地址里的加号不转义也认而离谱的时间不写成日期() {
    let f = Fixture::new();
    // 查询串里没转义的加号会被解码成空格。令牌是按带加号的地址算的：认得出就是 404（没有这个邮箱），认不出会是 401
    let token = mailbox_token(KEY, "nobody+tag@example.test");
    assert_eq!(f.get(&format!("/api/mails?email=nobody+tag@example.test&token={token}")).await.status, 404);
    assert_eq!(f.get(&format!("/api/mails?email=nobody%2Btag@example.test&token={token}")).await.status, 404);
    assert_eq!(f.get(&format!("/api/mails?email=nobody@example.test&token={token}")).await.status, 401);

    // 公元一万年以后、零和负数的时间：date 为空，timestamp 原样给出，不出错
    f.deliver(
        &f.other,
        &[mail("far-future", 253_402_300_800_000, &["other@example.test"]), mail("no-date", 0, &["other@example.test"])],
    );
    let list = f.get(&format!("/api/mails?email=other@example.test&token={KEY}")).await;
    assert_eq!(list.status, 200);
    let dates: Vec<_> = list.body["mails"].as_array().unwrap().iter().map(|m| (&m["subject"], &m["date"], &m["timestamp"])).collect();
    assert_eq!(dates[0], (&json!("主题 far-future"), &Value::Null, &json!(253_402_300_800_000_i64)));
    assert_eq!(dates[1].1, &json!("2026-01-01T00:05:00Z"));
    assert_eq!(dates[2], (&json!("主题 no-date"), &Value::Null, &json!(0)));
}

#[tokio::test]
async fn 从别的网页发起的请求一律拒绝() {
    let mut f = Fixture::new();
    let from = |site: Option<&str>, target: &str| ApiRequest { fetch_site: site.map(str::to_owned), ..request(target) };
    let authed = format!("/api/mails?email=owner@example.test&token={KEY}");
    // 浏览器给网页里的图片、链接这类请求注明来源；命令行和脚本不带这个请求头
    for site in ["cross-site", "same-site", "CROSS-SITE", "anything-else"] {
        let response = f.call(from(Some(site), &authed)).await;
        assert_eq!((response.status, error_code(&response)), (403, "forbidden"), "{site}");
    }
    // 直接在地址栏里打开（none）和没有这个请求头的都放行
    for site in [None, Some("none"), Some("same-origin"), Some(" none ")] {
        assert_eq!(f.call(from(site, &authed)).await.status, 200, "{site:?}");
    }
    // 不验证令牌时，网页里的一张图片不能悄悄触发收取
    f.settings.auth = LocalApiAuth::None;
    let image = f.call(from(Some("cross-site"), "/api/mails?email=owner@example.test&refresh=1")).await;
    assert_eq!(image.status, 403);
    assert_eq!(f.refresher.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn 参数不对时说明哪里不对() {
    let f = Fixture::new();
    let base = format!("/api/mails?email=owner@example.test&token={KEY}");
    for bad in ["&limit=abc", "&limit=0", "&limit=101", "&limit=-1", "&offset=x", "&folder=trash", "&refresh=maybe"] {
        let response = f.get(&format!("{base}{bad}")).await;
        assert_eq!((response.status, error_code(&response)), (400, "bad_request"), "{bad}");
    }
    assert_eq!(f.get(&format!("/api/mails?token={KEY}")).await.status, 400, "缺少 email");
    assert_eq!(f.get(&format!("/api/mails?email=not-an-address&token={KEY}")).await.status, 400);
    assert_eq!(f.get(&format!("/api/mail?email=owner@example.test&token={KEY}")).await.status, 400, "缺少 id");
    assert_eq!(f.get(&format!("/api/mail?email=owner@example.test&id=abc&token={KEY}")).await.status, 400);
    assert_eq!(f.get(&format!("/api/nothing?token={KEY}")).await.status, 404);

    let mut post = request(&base);
    post.method = "POST".into();
    assert_eq!(f.call(post).await.status, 405);
    // 网页脚本的跨站请求带 Origin，令牌对了也不接受
    let mut scripted = request(&base);
    scripted.origin = Some("https://example.com".into());
    assert_eq!(f.call(scripted).await.status, 403);
}

#[tokio::test]
async fn 健康检查不需要令牌而邮箱清单只认访问密钥() {
    let f = Fixture::new();
    for path in ["/api/health", "/api", "/"] {
        let health = f.get(path).await;
        assert_eq!(health.status, 200);
        assert_eq!(health.body, json!({ "ok": true, "name": "FreeMail", "version": env!("CARGO_PKG_VERSION"), "auth": "token" }));
    }
    let accounts = f.get(&format!("/api/accounts?token={KEY}")).await;
    assert_eq!(
        accounts.body["accounts"],
        json!([
            { "email": "owner@example.test", "aliases": [ALIAS] },
            { "email": "other@example.test", "aliases": [] },
        ])
    );
    assert_eq!(f.get("/api/accounts").await.status, 401);
    let own = mailbox_token(KEY, "owner@example.test");
    assert_eq!(f.get(&format!("/api/accounts?email=owner@example.test&token={own}")).await.status, 401);
}

#[tokio::test]
async fn 不验证时任何人可读但挡住域名访问和邮箱清单() {
    let mut f = Fixture::new();
    f.settings.auth = LocalApiAuth::None;
    let open = f.get("/api/mails?email=owner@example.test").await;
    assert_eq!(open.status, 200);
    assert_eq!(subjects(&open).len(), 3);
    assert_eq!(f.get("/api/health").await.body["auth"], json!("none"));
    assert_eq!(f.get("/api/mails?email=nobody@example.test").await.status, 404);

    // 邮箱清单在这个模式下不提供，带上访问密钥也不行
    let accounts = f.get(&format!("/api/accounts?token={KEY}")).await;
    assert_eq!((accounts.status, error_code(&accounts)), (403, "forbidden"));

    // Host 只能是 IP 或 localhost：挡住把域名解析到本机的网页
    let with_host = |host: Option<&str>| {
        let mut request = request("/api/mails?email=owner@example.test");
        request.host = host.map(str::to_owned);
        request
    };
    for host in ["127.0.0.1", "192.168.1.20:18765", "localhost:18765", "LOCALHOST", "[::1]:18765", "[fe80::1]"] {
        assert_eq!(f.call(with_host(Some(host))).await.status, 200, "{host}");
    }
    for host in ["evil.example.com", "evil.example.com:18765", "127.0.0.1.evil.example.com", "localhost.evil.example", ""] {
        assert_eq!(f.call(with_host(Some(host))).await.status, 403, "{host}");
    }
    assert_eq!(f.call(with_host(None)).await.status, 403);
    assert_eq!(f.call(ApiRequest { host: Some("evil.example.com".into()), ..request("/api/health") }).await.status, 403);

    // 验证令牌时不看 Host：没有令牌的网页本来就读不到
    f.settings.auth = LocalApiAuth::Token;
    let mut named = request(&format!("/api/mails?email=owner@example.test&token={KEY}"));
    named.host = Some("my-mac.local:18765".into());
    assert_eq!(f.call(named).await.status, 200);
}

#[tokio::test(start_paused = true)]
async fn 带刷新参数时先收取一次并合并短时间内的重复请求() {
    let f = Fixture::new();
    let url = format!("/api/mails?email=owner@example.test&refresh=1&token={KEY}");
    let first = f.get(&url).await;
    assert_eq!(first.body["refresh"], json!({ "status": "done" }));
    assert_eq!(subjects(&first).len(), 3);
    assert_eq!(f.refresher.calls.load(Ordering::SeqCst), 1);

    // 十秒内再来：不重复收取，直接给本机已有的
    tokio::time::advance(Duration::from_secs(9)).await;
    let again = f.get(&url).await;
    assert_eq!(again.body["refresh"], json!({ "status": "recent" }));
    assert_eq!(f.refresher.calls.load(Ordering::SeqCst), 1);
    // 同一个账号的隐藏地址也算同一个邮箱
    let alias = f.get(&format!("/api/mails/latest?email={ALIAS}&refresh=true&token={KEY}")).await;
    assert_eq!(alias.body["refresh"], json!({ "status": "recent" }));
    // 别的邮箱、已发送文件夹各算各的
    f.get(&format!("/api/mails?email=other@example.test&refresh=1&token={KEY}")).await;
    f.get(&format!("{url}&folder=sent")).await;
    assert_eq!(f.refresher.calls.load(Ordering::SeqCst), 3);
    // 读已发送就去收已发送，其余收来信
    assert_eq!(*f.refresher.folders.lock().unwrap(), [ReceiveFolders::Incoming, ReceiveFolders::Incoming, ReceiveFolders::Sent]);
    tokio::time::advance(Duration::from_secs(11)).await;
    f.get(&format!("{url}&folder=junk")).await;
    assert_eq!(f.refresher.folders.lock().unwrap().last(), Some(&ReceiveFolders::Incoming));
    assert_eq!(f.refresher.calls.load(Ordering::SeqCst), 4);

    tokio::time::advance(Duration::from_secs(11)).await;
    assert_eq!(f.get(&url).await.body["refresh"], json!({ "status": "done" }));
    assert_eq!(f.refresher.calls.load(Ordering::SeqCst), 5);
    // 不带 refresh 的请求不收取，应答里也没有这一项
    let plain = f.get(&format!("/api/mails?email=owner@example.test&refresh=0&token={KEY}")).await;
    assert!(plain.body.get("refresh").is_none());
    assert_eq!(f.refresher.calls.load(Ordering::SeqCst), 5);
    // 读单封邮件不触发收取
    let id = f.id_of(&f.owner, "主题 direct");
    f.get(&format!("/api/mail?email=owner@example.test&id={id}&refresh=1&token={KEY}")).await;
    assert_eq!(f.refresher.calls.load(Ordering::SeqCst), 5);
}

#[tokio::test(start_paused = true)]
async fn 收取失败时照常返回本机已有的邮件并说明原因() {
    let mut f = Fixture::new();
    f.refresher.error = Some("示例：邮箱服务器连不上".into());
    let url = format!("/api/mails?email=owner@example.test&refresh=1&token={KEY}");
    let response = f.get(&url).await;
    assert_eq!(response.status, 200);
    assert_eq!(response.body["refresh"], json!({ "status": "failed", "error": "示例：邮箱服务器连不上" }));
    assert_eq!(subjects(&response).len(), 3);
    // 刚失败过也不立刻重试，把上次的原因再说一遍
    assert_eq!(f.get(&url).await.body["refresh"]["status"], json!("failed"));
    assert_eq!(f.refresher.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn 收取太慢时先返回已有邮件而收取在后台做完() {
    let mut f = Fixture::new();
    let gate = Arc::new(tokio::sync::Notify::new());
    f.refresher.gate = Some(gate.clone());
    let url = format!("/api/mails?email=owner@example.test&refresh=1&token={KEY}");

    // 两个请求同时等同一次收取；时间到了都返回"超时"，但只收取了一次
    let (a, b) = tokio::join!(f.get(&url), f.get(&url));
    assert_eq!(a.body["refresh"], json!({ "status": "timeout" }));
    assert_eq!(b.body["refresh"], json!({ "status": "timeout" }));
    assert_eq!(subjects(&a).len(), 3);
    assert_eq!(f.refresher.calls.load(Ordering::SeqCst), 1);
    assert_eq!(f.refresher.finished.load(Ordering::SeqCst), 0);

    // 还在收取时再来的请求接着等这一次，放行后拿到结果
    let waiting = f.get(&url);
    tokio::pin!(waiting);
    assert!(futures::poll!(waiting.as_mut()).is_pending());
    gate.notify_one();
    assert_eq!(waiting.await.body["refresh"], json!({ "status": "done" }));
    assert_eq!(f.refresher.calls.load(Ordering::SeqCst), 1);
    assert_eq!(f.refresher.finished.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn 同时进行的收取有上限() {
    let store = Arc::new(memory_store());
    let core = Core::with_parts(
        store.clone(),
        Arc::new(crate::http::fake::FakeHttp::new(|_| panic!("不应访问网络"))),
        Arc::new(FakeTester::default()),
    );
    for n in 0..=REFRESH_PARALLEL {
        store.insert_account(&NewAccount::microsoft(format!("u{n}@example.test"), None), &[]).unwrap();
    }
    let gate = Arc::new(tokio::sync::Notify::new());
    let refresher = FakeRefresher { gate: Some(gate.clone()), ..Default::default() };
    let api = LocalApi::default();
    let settings = LocalApiSettings { enabled: true, key: KEY.into(), ..LocalApiSettings::fresh().unwrap() };
    let get = |n: usize| {
        let target = format!("/api/mails?email=u{n}@example.test&refresh=1&token={KEY}");
        let (api, core, settings, refresher) = (&api, &core, &settings, &refresher);
        async move { api.handle(core, settings, &request(&target), refresher).await }
    };

    // 前四个邮箱占满名额（都卡在收取里，等到超时）
    let waiting = futures::future::join_all((0..REFRESH_PARALLEL).map(get)).await;
    assert!(waiting.iter().all(|r| r.body["refresh"] == json!({ "status": "timeout" })));
    // 第五个邮箱：不排队，直接返回本机已有的邮件
    let extra = get(REFRESH_PARALLEL).await;
    assert_eq!(extra.status, 200);
    assert_eq!(extra.body["refresh"], json!({ "status": "busy" }));
    assert_eq!(refresher.calls.load(Ordering::SeqCst), REFRESH_PARALLEL);

    // 有一个收完了，名额空出来
    gate.notify_one();
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_millis(1)).await;
    while refresher.finished.load(Ordering::SeqCst) == 0 {
        tokio::task::yield_now().await;
    }
    let retry = get(REFRESH_PARALLEL);
    tokio::pin!(retry);
    assert!(futures::poll!(retry.as_mut()).is_pending(), "这次应当真的开始收取");
    assert_eq!(refresher.calls.load(Ordering::SeqCst), REFRESH_PARALLEL + 1);
}
