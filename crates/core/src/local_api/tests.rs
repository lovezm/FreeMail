use super::*;
use crate::alias::{AliasInput, AliasKind};
use crate::model::{AccountState, Channel, NewAccount, SecretKind};
use crate::probe::tests::FakeTester;
use crate::receive::{FetchedMail, Recipient};
use crate::store::{ReceiveResult, Store};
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
    /// 第几次被叫时顺手做点什么，比如让一封新邮件"到达"
    on_call: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    /// 扮演外壳里正在检测的账号
    probing: HashSet<i64>,
    /// 领取、标记以后通知了几次界面
    changed_accounts: Arc<AtomicUsize>,
}

impl MailRefresher for FakeRefresher {
    fn refresh(&self, _account: Account, folders: ReceiveFolders) -> BoxFuture<'static, std::result::Result<(), String>> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        self.folders.lock().unwrap().push(folders);
        let (error, gate, finished, on_call) =
            (self.error.clone(), self.gate.clone(), self.finished.clone(), self.on_call.clone());
        async move {
            if let Some(gate) = gate {
                gate.notified().await;
            }
            if let Some(on_call) = on_call {
                on_call(call);
            }
            finished.fetch_add(1, Ordering::SeqCst);
            error.map_or(Ok(()), Err)
        }
        .boxed()
    }

    fn probing(&self) -> HashSet<i64> {
        self.probing.clone()
    }

    fn accounts_changed(&self) {
        self.changed_accounts.fetch_add(1, Ordering::SeqCst);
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
        attachments: None,
    }
}

/// 一封带验证码和验证链接的邮件。
fn code_mail(uid: &str, stamp: i64, to: &[&str], code: &str) -> FetchedMail {
    FetchedMail {
        subject: format!("登录验证 {uid}"),
        sender: "Example 账号 <no-reply@accounts.example.test>".into(),
        body: format!("你的验证码是 {code}，10 分钟内有效。"),
        html: Some(format!(
            r#"<p>你的验证码是 <b>{code}</b></p><a href="https://example.test/verify?t={uid}">验证邮箱</a>"#
        )),
        ..mail(uid, stamp, to)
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
        core.alias_save(&AliasInput { address: ALIAS.into(), account_id: owner.id, kind: AliasKind::Apple, note: None }, false).unwrap();
        let settings = LocalApiSettings {
            enabled: true,
            host: "0.0.0.0".into(),
            port: DEFAULT_PORT,
            auth: LocalApiAuth::Token,
            key: KEY.into(),
            allow_claim: false,
        };
        // 时钟固定在示例邮件之后一分钟，等待时"邮件够不够新"的判断才有确定的结果
        let api = LocalApi { now: || NOW, ..LocalApi::default() };
        Self { core, store, api, settings, refresher: FakeRefresher::default(), owner, other }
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

/// 和 `request` 一样，只是方法是 POST。
fn post(target: &str) -> ApiRequest {
    ApiRequest { method: "POST".into(), ..request(target) }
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
    assert_eq!(list.body["via"], json!("alias"));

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
async fn 整域地址和加号地址找到收信邮箱且只返回寄给它的() {
    let f = Fixture::new();
    let input = AliasInput { address: "*@catchall.example".into(), account_id: f.owner.id, kind: AliasKind::Domain, note: Some("全收".into()) };
    f.core.alias_save(&input, false).unwrap();
    f.deliver(
        &f.owner,
        &[
            mail("shop", 1_767_225_650_000, &["shop@catchall.example"]),
            mail("bank", 1_767_225_660_000, &["Bank+2fa@catchall.example"]),
            mail("news", 1_767_225_670_000, &["owner+news@example.test"]),
            mail("sub", 1_767_225_680_000, &["shop@sub.catchall.example"]),
        ],
    );
    // 同一个域名下的真实账号
    let mut account = NewAccount::microsoft("colleague@catchall.example", None);
    account.state = AccountState::Ok;
    let colleague = f.store.get_account(f.store.insert_account(&account, &[(SecretKind::RefreshToken, "refresh")]).unwrap()).unwrap();
    f.deliver(&colleague, &[mail("colleague", 1_767_225_690_000, &["colleague@catchall.example"])]);

    let fixture = &f;
    let list = move |email: &str, token: &str| {
        let target = format!("/api/mails?email={email}&token={token}");
        async move { fixture.get(&target).await }
    };
    let shop = list("shop@catchall.example", KEY).await;
    assert_eq!(shop.status, 200, "{:?}", shop.body);
    assert_eq!((&shop.body["via"], &shop.body["account"]), (&json!("domain"), &json!("owner@example.test")));
    assert_eq!(subjects(&shop), ["主题 shop"]);
    let whole = list("*@catchall.example", KEY).await;
    assert_eq!((&whole.body["via"], &whole.body["email"]), (&json!("domain"), &json!("*@catchall.example")));
    assert_eq!(subjects(&whole), ["主题 bank", "主题 shop"], "不认子域名");
    let plus = list("owner+news@example.test", KEY).await;
    assert_eq!((&plus.body["via"], &plus.body["account"]), (&json!("plus"), &json!("owner@example.test")));
    assert_eq!(subjects(&plus), ["主题 news"]);
    // 同域名的真实账号优先，读到的是它自己的邮件
    let real = list("colleague@catchall.example", KEY).await;
    assert_eq!((&real.body["via"], &real.body["account"]), (&json!("account"), &json!("colleague@catchall.example")));
    assert_eq!(subjects(&real), ["主题 colleague"]);

    // 单独令牌只认请求里写的那个地址
    let shop_token = mailbox_token(KEY, "shop@catchall.example");
    let domain_token = mailbox_token(KEY, "*@catchall.example");
    assert_eq!(subjects(&list("shop@catchall.example", &shop_token).await), ["主题 shop"]);
    assert_eq!(list("*@catchall.example", &shop_token).await.status, 401);
    assert_eq!(list("owner@example.test", &shop_token).await.status, 401);
    assert_eq!(subjects(&list("*@catchall.example", &domain_token).await), ["主题 bank", "主题 shop"]);
    assert_eq!(list("shop@catchall.example", &domain_token).await.status, 401);
    assert_eq!(list("owner+news@example.test", &mailbox_token(KEY, "owner@example.test")).await.status, 401);
    assert_eq!(subjects(&list("owner+news@example.test", &mailbox_token(KEY, "owner+news@example.test")).await), ["主题 news"]);
    // 单封邮件：编号要属于这个邮箱，而且是寄到这个域名的
    let news = f.id_of(&f.owner, "主题 news");
    let bank = f.id_of(&f.owner, "主题 bank");
    let one = |id: i64| {
        let target = format!("/api/mail?email=*@catchall.example&id={id}&token={domain_token}");
        async move { fixture.get(&target).await }
    };
    assert_eq!(one(news).await.status, 404);
    assert_eq!(one(bank).await.body["mail"]["subject"], json!("主题 bank"));

    // 没登记的地址：404 里提示去别名簿登记
    let missing = list("someone@nowhere.example", KEY).await;
    assert_eq!((missing.status, error_code(&missing)), (404, "not_found"));
    assert!(missing.body["error"]["message"].as_str().unwrap().contains("别名簿"));

    // 邮箱清单里带上整域登记和备注
    let accounts = f.get(&format!("/api/accounts?token={KEY}")).await;
    assert_eq!(accounts.body["accounts"][0]["aliases"], json!(["*@catchall.example", ALIAS]));
    assert_eq!(
        accounts.body["accounts"][0]["aliasDetails"],
        json!([
            { "address": "*@catchall.example", "kind": "domain", "note": "全收" },
            { "address": ALIAS, "kind": "apple", "note": null },
        ])
    );

    // 别名、加号地址和域名地址只管收进来的邮件：读不到用户发给它们（或发到整个域名）的已发送邮件
    let team = AliasInput { address: "team@lists.example.org".into(), account_id: f.owner.id, kind: AliasKind::Other, note: None };
    f.core.alias_save(&team, false).unwrap();
    f.deliver(
        &f.owner,
        &[
            mail_in(FolderKind::Sent, "sent-team", 1_767_225_700_000, &["team@lists.example.org"]),
            mail_in(FolderKind::Sent, "sent-boss", 1_767_225_710_000, &["boss@catchall.example"]),
        ],
    );
    let sent = move |email: &str, token: &str| {
        let target = format!("/api/mails?email={email}&folder=sent&token={token}");
        async move { fixture.get(&target).await }
    };
    let team_token = mailbox_token(KEY, "team@lists.example.org");
    for (email, token) in [
        ("team@lists.example.org", team_token.as_str()),
        ("*@catchall.example", domain_token.as_str()),
        ("boss@catchall.example", KEY),
        ("owner+news@example.test", KEY),
    ] {
        let refused = sent(email, token).await;
        assert_eq!((refused.status, error_code(&refused)), (400, "bad_request"), "{email}");
        assert!(refused.body["error"]["message"].as_str().unwrap().contains("只能读收到的邮件"), "{email}");
    }
    // 不写 folder 时也只有收进来的邮件；按编号也读不到已发送
    assert!(subjects(&list("team@lists.example.org", &team_token).await).is_empty());
    assert_eq!(subjects(&list("*@catchall.example", &domain_token).await), ["主题 bank", "主题 shop"]);
    let sent_scope = MailScope::Accounts { ids: vec![f.owner.id] };
    let sent_rows = f.store.mail_list(&sent_scope, FolderView::Sent, 0, 10).unwrap().items;
    let boss = sent_rows.iter().find(|row| row.subject == "主题 sent-boss").unwrap().id;
    assert_eq!(one(boss).await.status, 404);
    // 账号本身的令牌照常能读已发送
    let own = sent("owner@example.test", &mailbox_token(KEY, "owner@example.test")).await;
    assert_eq!(own.status, 200, "{:?}", own.body);
    assert_eq!(subjects(&own), ["主题 sent-boss", "主题 sent-team"]);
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
            {
                "email": "owner@example.test", "aliases": [ALIAS], "aliasDetails": [{ "address": ALIAS, "kind": "apple", "note": null }],
                "group": null, "status": "ok", "note": null, "autoReceive": false, "used": false, "unread": 3, "lastReceiveOkAt": null,
            },
            {
                "email": "other@example.test", "aliases": [], "aliasDetails": [],
                "group": null, "status": "ok", "note": null, "autoReceive": false, "used": false, "unread": 1, "lastReceiveOkAt": null,
            },
        ])
    );
    assert_eq!(f.get("/api/accounts").await.status, 401);
    let own = mailbox_token(KEY, "owner@example.test");
    assert_eq!(f.get(&format!("/api/accounts?email=owner@example.test&token={own}")).await.status, 401);
}

/// 邮箱清单测试用的数据：owner 在「Signup」分组、有备注、开着自动收取；other 要重新授权；
/// 再加一个刚导入、还没检测的 third。另建一个没有邮箱的分组「备用」。
fn with_groups() -> (Fixture, Account) {
    let f = Fixture::new();
    let signup = f.core.create_group("Signup").unwrap();
    f.core.create_group("备用").unwrap();
    f.core.set_accounts_group(&[f.owner.id], Some(signup.id)).unwrap();
    f.core.set_accounts_note(&[f.owner.id], Some("主力号")).unwrap();
    f.core.set_accounts_auto_receive(&[f.owner.id], true).unwrap();
    f.store
        .set_probe_result(f.other.id, Some(Channel::Graph), AccountState::AuthRequired, Some("服务器原话 SECRET-ERROR"))
        .unwrap();
    let id = f
        .store
        .insert_account(&NewAccount::microsoft("third@example.test", None), &[(SecretKind::RefreshToken, "refresh")])
        .unwrap();
    let third = f.store.get_account(id).unwrap();
    (f, third)
}

fn emails(response: &ApiResponse) -> Vec<&str> {
    assert_eq!(response.status, 200, "{:?}", response.body);
    response.body["accounts"].as_array().expect("应答里应有邮箱清单").iter().map(|a| a["email"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn 邮箱清单带分组状态备注自动收取和未读数() {
    let (f, _) = with_groups();
    // owner 再收一封垃圾邮件、发出一封，读掉一封：未读数算收件箱加垃圾箱，不算已发送和读过的
    f.deliver(
        &f.owner,
        &[
            mail_in(FolderKind::Junk, "junk-1", 1_767_226_100_000, &["owner@example.test"]),
            mail_in(FolderKind::Sent, "sent-1", 1_767_226_200_000, &["someone@example.test"]),
        ],
    );
    f.core.mark_mail_seen(&[f.id_of(&f.owner, "主题 direct")], true).unwrap();
    // owner 上次收取成功；other 上次收取失败，原因不出现在清单里
    f.store.record_receive_result(f.owner.id, f.owner.created_at, 1_767_226_300_000, 1_767_226_301_000, ReceiveResult::Ok).unwrap();
    f.store
        .record_receive_result(f.other.id, f.other.created_at, 1_767_226_300_000, 1_767_226_302_000, ReceiveResult::Failed("服务器原话 SECRET-RECEIVE"))
        .unwrap();
    // owner 标为已用：清单里只给是不是已用，不给标记时刻
    f.core.set_accounts_used(&[f.owner.id], true).unwrap();

    let response = f.get(&format!("/api/accounts?token={KEY}")).await;
    assert_eq!(emails(&response), ["owner@example.test", "other@example.test", "third@example.test"]);
    let list = response.body["accounts"].as_array().unwrap();
    let pick = |item: &Value| {
        (item["group"].clone(), item["status"].clone(), item["note"].clone(), item["autoReceive"].clone(), item["unread"].clone())
    };
    assert_eq!(pick(&list[0]), (json!("Signup"), json!("ok"), json!("主力号"), json!(true), json!(3)));
    assert_eq!(pick(&list[1]), (Value::Null, json!("auth_required"), Value::Null, json!(false), json!(1)));
    assert_eq!(pick(&list[2]), (Value::Null, json!("new"), Value::Null, json!(false), json!(0)));
    assert_eq!(list[0]["aliases"], json!([ALIAS]));
    assert_eq!(list[2]["aliases"], json!([]));
    let ok_at: Vec<&Value> = list.iter().map(|item| &item["lastReceiveOkAt"]).collect();
    assert_eq!(ok_at, [&json!(1_767_226_301_000i64), &Value::Null, &Value::Null], "只有成功收取过的才有时刻");
    let used: Vec<&Value> = list.iter().map(|item| &item["used"]).collect();
    assert_eq!(used, [&json!(true), &json!(false), &json!(false)]);
    // 出错原文、收取失败的原文、凭据、代理、登录名这类内容不出现在清单里
    let text = response.body.to_string();
    assert!(!text.contains("SECRET-ERROR") && !text.contains("SECRET-RECEIVE") && !text.contains("refresh"), "{text}");
    for item in list {
        for field in ["lastError", "lastReceiveError", "lastReceiveAt", "lastProbeAt", "proxy", "loginName", "clientId", "displayName", "channel", "usedAt"] {
            assert!(item.get(field).is_none(), "清单里不应有 {field}");
        }
    }
}

#[tokio::test]
async fn 邮箱清单按分组和状态筛选() {
    let (f, third) = with_groups();
    let list = |query: &str| {
        let target = format!("/api/accounts?{query}&token={KEY}");
        let fixture = &f;
        async move { fixture.get(&target).await }
    };
    let (owner, other, third_email) = ("owner@example.test", "other@example.test", "third@example.test");
    // 分组名不分英文大小写，首尾空白不算（没转义的加号解码成空格）
    for query in ["group=Signup", "group=signup", "group=+SIGNUP+", "group=%20signup%20"] {
        assert_eq!(emails(&list(query).await), [owner], "{query}");
    }
    // 分组在、只是没有邮箱：空清单，不是 404
    assert!(emails(&list("group=%E5%A4%87%E7%94%A8").await).is_empty());
    assert_eq!(emails(&list("ungrouped=1").await), [other, third_email]);
    assert_eq!(emails(&list("ungrouped=true&status=new").await), [third_email]);
    assert_eq!(emails(&list("status=ok").await), [owner]);
    assert_eq!(emails(&list("status=auth_required").await), [other]);
    assert!(emails(&list("status=error").await).is_empty());
    // 几个条件要同时满足；ungrouped=0 等于没写
    assert!(emails(&list("group=Signup&status=error").await).is_empty());
    assert_eq!(emails(&list("group=Signup&ungrouped=0").await), [owner]);
    assert_eq!(emails(&list("ungrouped=0").await), [owner, other, third_email]);
    // 空值等于没写，不认识的参数忽略，同名参数只认第一个
    for query in ["group=&status=", "group=%20&ungrouped=", "foo=bar"] {
        assert_eq!(emails(&list(query).await), [owner, other, third_email], "{query}");
    }
    assert_eq!(emails(&list("status=new&status=ok").await), [third_email]);

    // 只差非英文字母大小写的两个分组是两个分组，按名字只对上它自己
    let upper = f.core.create_group("Équipe").unwrap();
    f.core.create_group("équipe").unwrap();
    f.core.set_accounts_group(&[third.id], Some(upper.id)).unwrap();
    assert_eq!(emails(&list("group=%C3%89QUIPE").await), [third_email]);
    assert!(emails(&list("group=%C3%A9quipe").await).is_empty());
    let all = f.get(&format!("/api/accounts?token={KEY}")).await;
    assert_eq!(all.body["accounts"][2]["group"], json!("Équipe"));
    assert_eq!(emails(&list("ungrouped=1").await), [other]);
}

#[tokio::test]
async fn 邮箱清单按是否已用筛选() {
    let (f, _) = with_groups();
    f.core.set_accounts_used(&[f.owner.id], true).unwrap();
    let list = |query: &str| {
        let target = format!("/api/accounts?{query}&token={KEY}");
        let fixture = &f;
        async move { fixture.get(&target).await }
    };
    let (owner, other, third) = ("owner@example.test", "other@example.test", "third@example.test");
    for query in ["used=1", "used=true", "used=%201%20"] {
        assert_eq!(emails(&list(query).await), [owner], "{query}");
    }
    for query in ["used=0", "used=false"] {
        assert_eq!(emails(&list(query).await), [other, third], "{query}");
    }
    // 空值等于没写
    for query in ["used=", "used=%20"] {
        assert_eq!(emails(&list(query).await), [owner, other, third], "{query}");
    }
    // 和分组、状态条件叠加
    assert_eq!(emails(&list("group=Signup&used=1").await), [owner]);
    assert!(emails(&list("group=Signup&used=0").await).is_empty());
    assert_eq!(emails(&list("ungrouped=1&used=0&status=new").await), [third]);
    // 取消以后回到未用
    f.core.set_accounts_used(&[f.owner.id], false).unwrap();
    assert!(emails(&list("used=1").await).is_empty());
    assert_eq!(emails(&list("used=0").await), [owner, other, third]);
}

#[tokio::test]
async fn 邮箱清单参数不对时说明哪里不对且先验令牌() {
    let (mut f, _) = with_groups();
    let call = |query: &str, token: &str| {
        let target = format!("/api/accounts?{query}{token}");
        let fixture = &f;
        async move { fixture.get(&target).await }
    };
    let key = format!("&token={KEY}");
    for query in [
        "group=Signup&ungrouped=1",
        "group=Signup&ungrouped=true",
        "status=OK",
        "status=probing",
        "status=SECRET-VALUE",
        "ungrouped=maybe",
        "used=2",
        "used=yes",
        "used=SECRET-VALUE",
    ] {
        let response = call(query, &key).await;
        assert_eq!((response.status, error_code(&response)), (400, "bad_request"), "{query}");
        // 报错不回显请求里的值
        assert!(!response.body.to_string().contains("SECRET-VALUE"), "{query}");
    }
    let missing = call("group=nobody", &key).await;
    assert_eq!((missing.status, error_code(&missing)), (404, "not_found"));
    assert!(missing.body["error"]["message"].as_str().unwrap().contains("分组"));
    assert!(!missing.body.to_string().contains("nobody"));
    // 写法不对优先于分组不存在
    for query in ["group=nobody&status=bogus", "group=nobody&ungrouped=maybe", "group=nobody&ungrouped=1", "group=nobody&used=maybe"] {
        assert_eq!(call(query, &key).await.status, 400, "{query}");
    }

    // 没有令牌：一律 401，分组在不在的应答完全一样
    let absent = call("group=nobody", "").await;
    assert_eq!((absent.status, error_code(&absent)), (401, "unauthorized"));
    assert_eq!(call("group=Signup", "").await, absent);
    assert_eq!(call("status=bogus", "").await, absent);
    assert_eq!(call("group=Signup", "&token=wrong-key-0000000000").await, absent);
    // 单独令牌也不行
    let own = mailbox_token(KEY, "owner@example.test");
    assert_eq!(call("email=owner@example.test&group=Signup", &format!("&token={own}")).await, absent);
    // 请求头里的访问密钥照样能用
    let mut header = request("/api/accounts?group=signup");
    header.authorization = Some(format!("Bearer {KEY}"));
    assert_eq!(emails(&f.call(header).await), ["owner@example.test"]);

    // 不验证模式不提供清单，带着访问密钥和筛选条件也不行
    f.settings.auth = LocalApiAuth::None;
    let open = f.get(&format!("/api/accounts?group=Signup&token={KEY}")).await;
    assert_eq!((open.status, error_code(&open)), (403, "forbidden"));
    assert_eq!(f.get("/api/accounts?group=nobody").await.status, 403);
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

// ---------- 验证码、验证链接与等待 ----------

const T0: i64 = 1_767_226_000_000;
/// 测试里"现在"的时间
const NOW: i64 = T0 + 60_000;
const MINUTE: i64 = 60_000;

#[tokio::test]
async fn 邮件里认出的验证码和验证链接随邮件一起返回() {
    let f = Fixture::new();
    f.deliver(&f.owner, &[code_mail("c1", T0, &["owner@example.test"], "482913")]);
    let list = f.get(&format!("/api/mails?email=owner@example.test&token={KEY}")).await;
    let mails = list.body["mails"].as_array().unwrap();
    assert_eq!(mails[0]["code"], json!("482913"));
    assert_eq!(mails[0]["link"], json!("https://example.test/verify?t=c1"));
    // 没认出东西的邮件是 null，字段照样在
    assert_eq!((&mails[1]["code"], &mails[1]["link"]), (&Value::Null, &Value::Null));
    assert!(mails[1].as_object().unwrap().contains_key("code"));

    let latest = f.get(&format!("/api/mails/latest?email=owner@example.test&token={KEY}")).await;
    assert_eq!(latest.body["mail"]["code"], json!("482913"));
    assert!(latest.body["mail"]["text"].as_str().unwrap().contains("482913"));
    let id = f.id_of(&f.owner, "登录验证 c1");
    let one = f.get(&format!("/api/mail?email=owner@example.test&id={id}&token={KEY}")).await;
    assert_eq!(one.body["mail"]["link"], json!("https://example.test/verify?t=c1"));

    // 列表可以只要认出了验证码或验证链接的
    for has in ["code", "link"] {
        let only = f.get(&format!("/api/mails?email=owner@example.test&has={has}&token={KEY}")).await;
        assert_eq!((subjects(&only), &only.body["total"]), (vec!["登录验证 c1"], &json!(1)));
    }
    assert_eq!(f.get(&format!("/api/mails?email=owner@example.test&has=image&token={KEY}")).await.status, 400);
}

#[tokio::test]
async fn 取验证码的接口返回最新一封带验证码的邮件() {
    let f = Fixture::new();
    let url = format!("/api/code?email=owner@example.test&token={KEY}");
    // 还没有带验证码的邮件：不是错误，只是都为空
    let none = f.get(&url).await;
    assert_eq!(none.status, 200);
    assert_eq!(none.body["ok"], json!(true));
    assert_eq!((&none.body["code"], &none.body["link"], &none.body["mail"]), (&Value::Null, &Value::Null, &Value::Null));
    assert!(none.body.get("waited").is_none() && none.body.get("refresh").is_none());

    let link_only = FetchedMail {
        subject: "Welcome".into(),
        sender: "Team <hello@other.test>".into(),
        body: "Confirm your address".into(),
        html: Some(r#"<a href="https://other.test/confirm?k=1">Confirm email</a>"#.into()),
        ..mail("welcome", T0 + 3000, &["owner@example.test"])
    };
    f.deliver(
        &f.owner,
        &[
            code_mail("c1", T0, &["owner@example.test"], "111222"),
            code_mail("c2", T0 + 1000, &[ALIAS], "333444"),
            code_mail("c3", T0 + 2000, &["owner@example.test"], "555666"),
            link_only,
        ],
    );
    f.deliver(&f.other, &[code_mail("c9", T0 + 9000, &["other@example.test"], "999000")]);

    // 最新的一封邮件只有链接，取验证码时跳过它
    let found = f.get(&url).await;
    assert_eq!(found.body["code"], json!("555666"));
    assert_eq!(found.body["link"], json!("https://example.test/verify?t=c3"));
    assert_eq!(found.body["mail"]["subject"], json!("登录验证 c3"));
    assert_eq!(found.body["mail"]["timestamp"], json!(T0 + 2000));
    // 只给邮件头，不带正文
    assert!(found.body["mail"].get("text").is_none());
    // 取验证链接时它才是最新的
    let link = f.get(&format!("/api/link?email=owner@example.test&token={KEY}")).await;
    assert_eq!((&link.body["code"], &link.body["link"]), (&Value::Null, &json!("https://other.test/confirm?k=1")));
    assert_eq!(link.body["mail"]["subject"], json!("Welcome"));

    // 隐藏地址：只看寄给它的
    let alias = f.get(&format!("/api/code?email={ALIAS}&token={}", mailbox_token(KEY, ALIAS))).await;
    assert_eq!(alias.body["code"], json!("333444"));
    assert_eq!(alias.body["account"], json!("owner@example.test"));
    // 单独令牌照样只管自己的邮箱
    let stolen = f.get(&format!("/api/code?email=other@example.test&token={}", mailbox_token(KEY, "owner@example.test"))).await;
    assert_eq!(stolen.status, 401);
    assert_eq!(f.get("/api/code?email=owner@example.test").await.status, 401);

    // 按时间、发件人、主题筛选
    let since = |stamp: i64| format!("{url}&since={stamp}");
    assert_eq!(f.get(&since(T0 + 1999)).await.body["code"], json!("555666"));
    assert_eq!(f.get(&since(T0 + 2000)).await.body["code"], Value::Null, "since 是晚于，不含等于");
    // 也可以给秒
    assert_eq!(f.get(&since(T0 / 1000)).await.body["code"], json!("555666"));
    assert_eq!(f.get(&since(T0 / 1000 + 2)).await.body["code"], Value::Null);
    assert_eq!(f.get(&format!("{url}&subject=c1")).await.body["code"], json!("111222"));
    assert_eq!(f.get(&format!("{url}&from=ACCOUNTS.example")).await.body["code"], json!("555666"));
    assert_eq!(f.get(&format!("{url}&from=nobody")).await.body["code"], Value::Null);
    let link = f.get(&format!("/api/link?email=owner@example.test&from=accounts.example&token={KEY}")).await;
    assert_eq!(link.body["link"], json!("https://example.test/verify?t=c3"));
    // 垃圾箱里的也算在内，可以单独指定文件夹
    assert_eq!(f.get(&format!("{url}&folder=junk")).await.body["code"], Value::Null);
    // 这两个接口要什么是定死的，has 参数不起作用，也不会让它们互相变成对方
    let link = f.get(&format!("/api/link?email=owner@example.test&has=code&token={KEY}")).await;
    assert_eq!(link.body["mail"]["subject"], json!("Welcome"));
    assert_eq!(f.get(&format!("{url}&has=link")).await.body["code"], json!("555666"));
    // 这些都不触发收取
    assert_eq!(f.refresher.calls.load(Ordering::SeqCst), 0);

    for bad in ["since=昨天", "since=-5", "wait=61", "wait=abc", "wait=-1"] {
        let response = f.get(&format!("{url}&{bad}")).await;
        assert_eq!((response.status, error_code(&response)), (400, "bad_request"), "{bad}");
    }
}

#[tokio::test(start_paused = true)]
async fn 等验证码时定期收取_新邮件一到就返回() {
    let mut f = Fixture::new();
    // 本机早就有一封带验证码的旧邮件：没说从什么时候算起，它不算
    f.deliver(&f.owner, &[code_mail("old", T0, &["owner@example.test"], "100001")]);
    let (store, owner) = (f.store.clone(), f.owner.clone());
    f.refresher.on_call = Some(Arc::new(move |call| {
        // 第二次收取收到一封不相干的邮件，第三次才是验证码
        let arrived = match call {
            2 => mail("notice", T0 + 5000, &["owner@example.test"]),
            3 => code_mail("fresh", T0 + 9000, &["owner@example.test"], "246810"),
            _ => return,
        };
        store.save_mail_page(&owner, "round", "source", &[arrived]).unwrap();
    }));
    let started = Instant::now();
    let found = f.get(&format!("/api/code?email=owner@example.test&wait=30&token={KEY}")).await;
    assert_eq!(found.status, 200);
    assert_eq!(found.body["code"], json!("246810"));
    assert_eq!(found.body["mail"]["subject"], json!("登录验证 fresh"));
    assert_eq!(found.body["refresh"], json!({ "status": "done" }));
    // 每五秒收取一次：第 0、5、10 秒
    assert_eq!(f.refresher.calls.load(Ordering::SeqCst), 3);
    assert_eq!(started.elapsed(), Duration::from_secs(10));
    assert_eq!(found.body["waited"], json!(10_000));

    // 等"任意一封新邮件"：最新一封接口同样能等，并带着正文
    let (store, owner) = (f.store.clone(), f.owner.clone());
    f.refresher.on_call = Some(Arc::new(move |call| {
        if call == 5 {
            store.save_mail_page(&owner, "round", "source", &[mail("hello", T0 + 20_000, &["owner@example.test"])]).unwrap();
        }
    }));
    tokio::time::advance(Duration::from_secs(60)).await;
    let latest = f.get(&format!("/api/mails/latest?email=owner@example.test&wait=30&token={KEY}")).await;
    assert_eq!(latest.body["mail"]["subject"], json!("主题 hello"));
    assert_eq!(latest.body["mail"]["text"], json!("正文 hello"));
    assert_eq!(f.refresher.calls.load(Ordering::SeqCst), 5);
}

#[tokio::test(start_paused = true)]
async fn 等不到就到点返回空_收取失败则不再等() {
    let mut f = Fixture::new();
    let url = format!("/api/code?email=owner@example.test&wait=12&token={KEY}");
    let started = Instant::now();
    let none = f.get(&url).await;
    assert_eq!(none.status, 200);
    assert_eq!((&none.body["code"], &none.body["mail"]), (&Value::Null, &Value::Null));
    assert_eq!(started.elapsed(), Duration::from_secs(12));
    assert_eq!(none.body["waited"], json!(12_000));
    // 第 0、5、10 秒各收取一次
    assert_eq!(f.refresher.calls.load(Ordering::SeqCst), 3);
    // 说的是这段时间收取得怎么样，而不是最后一拍碰巧的"刚收过"
    assert_eq!(none.body["refresh"], json!({ "status": "done" }));
    assert!(none.body.get("skipped").is_none());

    // 登录不上这类失败：重试没有意义，立刻返回并说明原因
    tokio::time::advance(Duration::from_secs(60)).await;
    f.refresher.error = Some("示例：密码不对".into());
    let started = Instant::now();
    let failed = f.get(&url).await;
    assert_eq!(failed.status, 200);
    assert_eq!(failed.body["code"], Value::Null);
    assert_eq!(failed.body["refresh"], json!({ "status": "failed", "error": "示例：密码不对" }));
    assert_eq!(started.elapsed(), Duration::ZERO);
    assert_eq!(f.refresher.calls.load(Ordering::SeqCst), 4);
}

#[tokio::test(start_paused = true)]
async fn 给了起始时间时本机已有的直接返回_别处收下来的也能等到() {
    let mut f = Fixture::new();
    f.deliver(&f.owner, &[code_mail("c1", T0, &["owner@example.test"], "135790")]);
    // 起始时间之后的邮件已经在本机：不用等，也不用收取
    let started = Instant::now();
    let ready = f.get(&format!("/api/code?email=owner@example.test&wait=30&since={}&token={KEY}", T0 - 1)).await;
    assert_eq!(ready.body["code"], json!("135790"));
    assert_eq!(started.elapsed(), Duration::ZERO);
    assert_eq!(f.refresher.calls.load(Ordering::SeqCst), 0);
    assert_eq!(ready.body["waited"], json!(0));

    // 接口自己的收取一直卡着，邮件是别处（比如界面上点了收取）收下来的：下一秒看本机时就发现了
    f.refresher.gate = Some(Arc::new(tokio::sync::Notify::new()));
    let (store, owner) = (f.store.clone(), f.owner.clone());
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(7_500)).await;
        store.save_mail_page(&owner, "round", "source", &[code_mail("c2", T0 + 60_000, &["owner@example.test"], "864200")]).unwrap();
    });
    let started = Instant::now();
    let found = f.get(&format!("/api/code?email=owner@example.test&wait=40&since={T0}&token={KEY}")).await;
    assert_eq!(found.body["code"], json!("864200"));
    // 收取没结束也每秒看一眼本机，不用等它收完
    assert_eq!(started.elapsed(), Duration::from_secs(8));
    assert_eq!(found.body["refresh"], json!({ "status": "timeout" }));
    assert_eq!(f.refresher.calls.load(Ordering::SeqCst), 1);

    // 带 refresh=1 时先收取一次再看，哪怕本机已经有符合条件的
    let mut f = Fixture::new();
    f.deliver(&f.owner, &[code_mail("c1", T0, &["owner@example.test"], "135790")]);
    let (store, owner) = (f.store.clone(), f.owner.clone());
    f.refresher.on_call = Some(Arc::new(move |_| {
        store.save_mail_page(&owner, "round", "source", &[code_mail("c2", T0 + 1000, &["owner@example.test"], "975310")]).unwrap();
    }));
    let newest = f.get(&format!("/api/code?email=owner@example.test&refresh=1&since={}&token={KEY}", T0 - 1)).await;
    assert_eq!(newest.body["code"], json!("975310"));
    assert_eq!(f.refresher.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn 没说起始时间时_刚下载下来的旧邮件不算新邮件() {
    let mut f = Fixture::new();
    let url = format!("/api/code?email=owner@example.test&wait=12&token={KEY}");
    // 邮箱有积压：第一次收取下载下来的是一周前和六分钟前的验证码，第二次才是刚到的
    let (store, owner) = (f.store.clone(), f.owner.clone());
    f.refresher.on_call = Some(Arc::new(move |call| {
        let arrived = match call {
            1 => vec![
                code_mail("last-week", NOW - 7 * 24 * 60 * MINUTE, &["owner@example.test"], "700001"),
                code_mail("stale", NOW - 6 * MINUTE, &["owner@example.test"], "700002"),
            ],
            2 => vec![code_mail("fresh", NOW + 3000, &["owner@example.test"], "700003")],
            _ => return,
        };
        store.save_mail_page(&owner, "round", "source", &arrived).unwrap();
    }));
    let started = Instant::now();
    let found = f.get(&url).await;
    assert_eq!(found.body["code"], json!("700003"), "{}", found.body);
    assert_eq!(started.elapsed(), Duration::from_secs(5));
    assert!(found.body.get("skipped").is_none());

    // 一直没有新的：到点返回空，并说明期间收下来过几封太旧的
    let mut f = Fixture::new();
    let (store, owner) = (f.store.clone(), f.owner.clone());
    f.refresher.on_call = Some(Arc::new(move |call| {
        if call == 1 {
            let old = [
                code_mail("last-week", NOW - 7 * 24 * 60 * MINUTE, &["owner@example.test"], "700001"),
                code_mail("stale", NOW - 6 * MINUTE, &["owner@example.test"], "700002"),
                // 不带验证码的旧邮件和别的条件对不上，不计入
                mail("old-notice", NOW - 9 * MINUTE, &["owner@example.test"]),
            ];
            store.save_mail_page(&owner, "round", "source", &old).unwrap();
        }
    }));
    let none = f.get(&url).await;
    assert_eq!((&none.body["code"], &none.body["mail"]), (&Value::Null, &Value::Null));
    assert_eq!(none.body["skipped"], json!(2));
    // 给了 since 就按 since 算，不受这条限制
    let since = f.get(&format!("{url}&since={}", NOW - 10 * MINUTE)).await;
    assert_eq!(since.body["code"], json!("700002"));
    assert!(since.body.get("skipped").is_none());

    // 本机时钟和邮箱服务器差几分钟也认：四分钟前的算新邮件
    let mut f = Fixture::new();
    let (store, owner) = (f.store.clone(), f.owner.clone());
    f.refresher.on_call = Some(Arc::new(move |_| {
        store.save_mail_page(&owner, "round", "source", &[code_mail("skewed", NOW - 4 * MINUTE, &["owner@example.test"], "700004")]).unwrap();
    }));
    assert_eq!(f.get(&url).await.body["code"], json!("700004"));
}

#[tokio::test(start_paused = true)]
async fn 同一个邮箱同时等待的请求有上限() {
    let mut f = Fixture::new();
    // 收取一直卡着，等待的请求都停在那里
    f.refresher.gate = Some(Arc::new(tokio::sync::Notify::new()));
    let url = format!("/api/code?email=owner@example.test&wait=30&token={KEY}");
    {
        let waiting: Vec<_> = (0..WAITERS_PER_MAILBOX).map(|_| Box::pin(f.get(&url))).collect();
        let mut waiting = waiting;
        for request in waiting.iter_mut() {
            assert!(futures::poll!(request.as_mut()).is_pending());
        }
        let extra = f.get(&url).await;
        assert_eq!((extra.status, error_code(&extra)), (429, "too_many_requests"));
        // 隐藏地址和账号本身算同一个邮箱；别的邮箱不受影响；不等待的请求也不受影响
        let alias = f.get(&format!("/api/code?email={ALIAS}&wait=30&token={KEY}")).await;
        assert_eq!(alias.status, 429);
        let other = f.get(&format!("/api/code?email=other@example.test&wait=1&token={KEY}")).await;
        assert_eq!(other.status, 200);
        assert_eq!(f.get(&format!("/api/code?email=owner@example.test&token={KEY}")).await.status, 200);
        // 令牌不对的请求在占名额之前就被挡掉
        assert_eq!(f.get("/api/code?email=owner@example.test&wait=30&token=wrong").await.status, 401);
    }
    // 那几个请求被中断（客户端断开）以后，名额放开
    let again = f.get(&format!("/api/code?email=owner@example.test&wait=1&token={KEY}")).await;
    assert_eq!(again.status, 200);
    assert!(f.api.waiting.lock().unwrap().is_empty(), "等待结束后不应留下计数");
}

#[tokio::test(start_paused = true)]
async fn 先收取再等待时总时长不超过等待的时限() {
    let mut f = Fixture::new();
    f.refresher.gate = Some(Arc::new(tokio::sync::Notify::new()));
    let started = Instant::now();
    let none = f.get(&format!("/api/code?email=owner@example.test&wait=3&refresh=1&token={KEY}")).await;
    assert_eq!(none.status, 200);
    assert_eq!(none.body["code"], Value::Null);
    // 先收取的那一次卡住了：只陪它等到时限，而不是平时的二十秒
    assert_eq!(started.elapsed(), Duration::from_secs(3));
    assert_eq!(none.body["waited"], json!(3000));
    assert_eq!(none.body["refresh"], json!({ "status": "timeout" }));
    assert_eq!(f.refresher.calls.load(Ordering::SeqCst), 1);
}

// ---------- 按发件地址找信 ----------

/// 查询串里的一个值，照浏览器表单的写法转义（加号写成 %2B）
fn encoded(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

#[tokio::test]
async fn 按发件地址精确筛选且不被显示名冒充() {
    let fixture = Fixture::new();
    let f = &fixture;
    f.deliver(&f.owner, &[code_mail("real", T0, &["owner@example.test"], "111222")]);
    // 更新的一封冒充邮件：显示名写成真实地址，实际地址是别处的，也带验证码
    let spoof = FetchedMail {
        sender: "no-reply@accounts.example.test <evil@phish.example.test>".into(),
        ..code_mail("spoof", T0 + 1000, &["owner@example.test"], "999888")
    };
    f.deliver(&f.owner, &[spoof]);
    let code = |query: String| async move { f.get(&format!("/api/code?email=owner@example.test&{query}&token={KEY}")).await };

    // from 是包含匹配、也查名字：冒充那封更新，拿到的是它
    assert_eq!(code("from=no-reply@accounts.example.test".into()).await.body["code"], json!("999888"));
    // fromAddress 只认真实地址，英文字母不分大小写
    let real = code("fromAddress=no-reply@accounts.example.test".into()).await;
    assert_eq!((real.status, &real.body["code"]), (200, &json!("111222")));
    assert_eq!(real.body["mail"]["fromAddress"], json!("no-reply@accounts.example.test"));
    assert_eq!(code("fromAddress=No-Reply@Accounts.Example.TEST".into()).await.body["code"], json!("111222"));
    assert_eq!(code("fromAddress=evil@phish.example.test".into()).await.body["code"], json!("999888"));
    assert_eq!(code("fromAddress=nobody@example.test".into()).await.body["code"], Value::Null);
    // 值两头的空白（制表符、换行、U+0085 这类也算）和别的参数一样先去掉，再校验
    for written in ["no-reply@accounts.example.test%09", "%C2%85No-Reply@Accounts.Example.TEST%0A", "%20%20no-reply@accounts.example.test"] {
        let response = code(format!("fromAddress={written}")).await;
        assert_eq!((response.status, &response.body["code"]), (200, &json!("111222")), "{written}");
    }

    // 加号地址：查询串里写字面量的 +、写 %2B、写成大写都能查到
    f.deliver(&f.owner, &[FetchedMail {
        sender: "Bounce <bounce+tag@example.test>".into(),
        ..code_mail("bounce", T0 + 2000, &["owner@example.test"], "333444")
    }]);
    for written in ["bounce+tag@example.test", "bounce%2Btag@example.test", "BOUNCE%2BTAG@EXAMPLE.TEST"] {
        assert_eq!(code(format!("fromAddress={written}")).await.body["code"], json!("333444"), "{written}");
    }

    // 应答里的 fromAddress 原样传回去：拿到的正好是发件地址相同的那些
    let list = f.get(&format!("/api/mails?email=owner@example.test&token={KEY}")).await;
    let mails = list.body["mails"].as_array().unwrap().clone();
    assert_eq!(mails.len(), 6);
    for mail in &mails {
        let address = mail["fromAddress"].as_str().unwrap();
        let url = format!("/api/mails?email=owner@example.test&fromAddress={}&token={KEY}", encoded(address));
        let same = f.get(&url).await;
        assert_eq!(same.status, 200, "{address}");
        let expected: Vec<&Value> = mails.iter().filter(|m| m["fromAddress"].as_str().unwrap().eq_ignore_ascii_case(address)).map(|m| &m["id"]).collect();
        let got: Vec<&Value> = same.body["mails"].as_array().unwrap().iter().map(|m| &m["id"]).collect();
        assert_eq!(got, expected, "{address}");
    }
    // 列表接口同样可以叠加别的条件
    let both = f.get(&format!("/api/mails?email=owner@example.test&fromAddress=sender@example.test&subject=alias&token={KEY}")).await;
    assert_eq!(subjects(&both), ["主题 alias-new", "主题 alias-old"]);

    // 发件人只有名字：应答里的 fromAddress 和以前一样是名字原样；它不是地址，传回来是 400
    f.deliver(&f.owner, &[FetchedMail { sender: "只有名字".into(), ..mail("name-only", T0 + 3000, &["owner@example.test"]) }]);
    let latest = f.get(&format!("/api/mails/latest?email=owner@example.test&token={KEY}")).await;
    assert_eq!((&latest.body["mail"]["from"], &latest.body["mail"]["fromAddress"]), (&json!("只有名字"), &json!("只有名字")));
    let back = f.get(&format!("/api/mails?email=owner@example.test&fromAddress={}&token={KEY}", encoded("只有名字"))).await;
    assert_eq!(back.status, 400);
    // 写法不规范的旧数据（尖括号里带空白）：应答里的 fromAddress 照旧拆得出来，但按它找不到这封，和界面上入口不可用一致
    f.deliver(&f.owner, &[FetchedMail { sender: "Old < spaced@example.test >".into(), ..mail("spaced", T0 + 4000, &["owner@example.test"]) }]);
    let latest = f.get(&format!("/api/mails/latest?email=owner@example.test&token={KEY}")).await;
    assert_eq!(latest.body["mail"]["fromAddress"], json!("spaced@example.test"));
    let back = f.get(&format!("/api/mails?email=owner@example.test&fromAddress=spaced@example.test&token={KEY}")).await;
    assert_eq!((back.status, back.body["mails"].as_array().map(Vec::len)), (200, Some(0)));
}

#[tokio::test(start_paused = true)]
async fn 发件地址参数写错时先报错不收取() {
    let fixture = Fixture::new();
    let f = &fixture;
    let started = Instant::now();
    let check = |target: String| async move {
        let response = f.get(&target).await;
        assert_eq!((response.status, error_code(&response)), (400, "bad_request"), "{target}");
        // 报错不回显请求里的值
        assert!(!response.body.to_string().contains("wrong.example"), "{target}：{}", response.body);
        response
    };
    let base = format!("/api/mails?email=owner@example.test&token={KEY}");
    // 和 from 同时给
    check(format!("{base}&from=x&fromAddress=a@wrong.example")).await;
    // 不合格的值：即使要求先收取，也先报错，不去收取
    // 两头不是空白的控制字符（这里是 U+0001）不会被去掉，同样报错
    for value in ["a@@wrong.example", "wrong.example", "a%09b@wrong.example", "%3Ca@wrong.example%3E", "a%E2%80%AE@wrong.example", "a@wrong.example%01"] {
        check(format!("{base}&refresh=1&fromAddress={value}")).await;
    }
    assert_eq!(f.refresher.calls.load(Ordering::SeqCst), 0, "参数写错时不应先去收取");
    // 等待接口：马上报错，不等，也不占等待名额
    check(format!("/api/code?email=owner@example.test&wait=5&refresh=1&fromAddress=x@@wrong.example&token={KEY}")).await;
    assert_eq!(started.elapsed(), Duration::ZERO);
    assert!(f.api.waiting.lock().unwrap().is_empty(), "不应占等待名额");
    assert_eq!(f.refresher.calls.load(Ordering::SeqCst), 0);
    // 参数名的大小写写错：读接口本来不拒绝不认识的参数，这里单独拦下
    for name in ["fromaddress", "FromAddress", "FROMADDRESS"] {
        let response = check(format!("{base}&{name}=a@wrong.example")).await;
        assert!(response.body["error"]["message"].as_str().unwrap().contains("fromAddress"));
    }
    // 空值当作没写，和别的读参数一样
    assert_eq!(f.get(&format!("{base}&fromAddress=")).await.status, 200);
    // 令牌不对时先报令牌，不透露参数的事
    assert_eq!(f.get("/api/mails?email=owner@example.test&fromaddress=a@wrong.example&token=wrong").await.status, 401);
}


// ---------- 附件 ----------

/// 附件的测试用的邮箱：两个微软邮箱（Graph 通道），附件内容由假的 Graph 按值给出。
struct Attachments {
    core: Core,
    api: LocalApi,
    settings: LocalApiSettings,
    owner: Account,
    other: Account,
    http: Arc<crate::http::fake::FakeHttp>,
    /// 列附件（补清单）的请求一律报 500
    listing_fails: Arc<std::sync::atomic::AtomicBool>,
}

fn listed(part: &str, name: &str, mime: &str, size: u64) -> crate::attachment::AttachmentInfo {
    crate::attachment::AttachmentInfo {
        part: part.into(),
        name: name.into(),
        mime: mime.into(),
        size,
        approx: true,
        inline: false,
        kind: crate::attachment::AttachmentKind::File,
        cid: None,
    }
}

fn with_attachments(mut mail: FetchedMail, items: Vec<crate::attachment::AttachmentInfo>) -> FetchedMail {
    let count = items.iter().filter(|i| !i.inline).count() as u32;
    mail.attachments = Some(crate::attachment::Manifest { items, count, truncated: false, small: false });
    mail
}

impl Attachments {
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
        // 和收取时一样的来源标识，附件才能按需从"服务器"取
        let source = |account: &Account| json!(["graph", account.email]).to_string();
        let mut logo = listed("logo", "", "image/png", 10);
        logo.inline = true;
        logo.cid = Some("logo@x".into());
        let mut link = listed("ref", "共享文档", "application/octet-stream", 10);
        link.kind = crate::attachment::AttachmentKind::Link;
        let pdf = listed("file/1", "报告 2026.pdf", "application/pdf", 11);
        store
            .save_mail_page(
                &owner,
                "round",
                &source(&owner),
                &[
                    with_attachments(mail("direct", 1_767_225_600_000, &["owner@example.test"]), vec![pdf.clone(), logo, link]),
                    with_attachments(mail("alias-new", 1_767_225_800_000, &[ALIAS]), vec![listed("a2", "说明.txt", "text/plain", 5)]),
                    with_attachments(mail("huge", 1_767_225_500_000, &["owner@example.test"]), vec![listed("big", "大.zip", "application/zip", 200 * 1024 * 1024)]),
                    mail("unknown", 1_767_225_400_000, &["owner@example.test"]),
                ],
            )
            .unwrap();
        store.save_mail_page(&owner, "sent", &source(&owner), &[with_attachments(mail_in(FolderKind::Sent, "sent-1", 1_767_225_300_000, &[ALIAS]), vec![listed("s1", "发出.pdf", "application/pdf", 3)])]).unwrap();
        store.save_mail_page(&other, "round", &source(&other), &[with_attachments(mail("elsewhere", 1_767_225_900_000, &["other@example.test"]), vec![listed("o1", "别人的.pdf", "application/pdf", 3)])]).unwrap();
        let listing_fails = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let failing = listing_fails.clone();
        let http = Arc::new(crate::http::fake::FakeHttp::new(move |call| {
            if !call.form.is_empty() {
                return crate::http::fake::json(200, r#"{"access_token":"token","expires_in":3600,"scope":"Mail.ReadWrite"}"#);
            }
            assert_eq!(call.method, "GET", "取附件只发 GET");
            match call.url.rsplit("/attachments").next().unwrap() {
                "/file%2F1/$value" => crate::http::fake::json(200, "PDF-content"),
                "/a2/$value" => crate::http::fake::json(200, "说明"),
                // 升级前的旧缓存：打开时列一次附件
                tail if tail.starts_with('?') && failing.load(std::sync::atomic::Ordering::SeqCst) => crate::http::fake::json(500, ""),
                tail if tail.starts_with('?') => crate::http::fake::json(200, r##"{"value":[{"id":"u1","@odata.type":"#microsoft.graph.fileAttachment","name":"补.pdf","contentType":"application/pdf","size":2}]}"##),
                other => panic!("意外的请求：{other}"),
            }
        }));
        let core = Core::with_parts(store.clone(), http.clone(), Arc::new(FakeTester::default()));
        core.alias_save(&AliasInput { address: ALIAS.into(), account_id: owner.id, kind: AliasKind::Apple, note: None }, false).unwrap();
        let settings = LocalApiSettings {
            enabled: true,
            host: "0.0.0.0".into(),
            port: DEFAULT_PORT,
            auth: LocalApiAuth::Token,
            key: KEY.into(),
            allow_claim: false,
        };
        Self { core, api: LocalApi::default(), settings, owner, other, http, listing_fails }
    }

    async fn get(&self, target: &str) -> ApiResponse {
        self.api.handle(&self.core, &self.settings, &request(target), &FakeRefresher::default()).await
    }

    async fn file(&self, target: &str) -> std::result::Result<ApiFile, ApiResponse> {
        self.api.attachment(&self.core, &self.settings, &request(target)).await
    }

    fn id_of(&self, account: &Account, subject: &str) -> i64 {
        let page = self.core.mail_list(&MailScope::Accounts { ids: vec![account.id] }, FolderView::All, 0, 50).unwrap();
        let sent = self.core.mail_list(&MailScope::Accounts { ids: vec![account.id] }, FolderView::Sent, 0, 50).unwrap();
        page.items.iter().chain(&sent.items).find(|row| row.subject == subject).expect("没有这封测试邮件").id
    }
}

fn error_of(result: std::result::Result<ApiFile, ApiResponse>) -> (u16, String) {
    let response = result.expect_err("应当被拒绝");
    (response.status, response.body["error"]["code"].as_str().unwrap().to_owned())
}

#[tokio::test]
async fn 单封邮件带附件清单和下载地址而列表带附件个数() {
    let f = Attachments::new();
    let direct = f.id_of(&f.owner, "主题 direct");
    let one = f.get(&format!("/api/mail?email=owner@example.test&id={direct}&token={KEY}")).await;
    assert_eq!(one.status, 200, "{}", one.body);
    let attachments = one.body["mail"]["attachments"].as_array().expect("附件清单");
    assert_eq!(attachments.len(), 3);
    assert_eq!(attachments[0]["name"], json!("报告 2026.pdf"));
    assert_eq!(attachments[0]["fileName"], json!("报告 2026.pdf"));
    assert_eq!((&attachments[0]["type"], &attachments[0]["size"], &attachments[0]["approxSize"]), (&json!("application/pdf"), &json!(11), &json!(true)));
    assert_eq!(attachments[0]["url"], json!(format!("/api/attachment?email=owner%40example.test&id={direct}&part=file%2F1")), "相对地址，不带令牌");
    assert_eq!((&attachments[1]["inline"], &attachments[2]["kind"]), (&json!(true), &json!("link")));
    assert_eq!(one.body["mail"]["attachmentCount"], json!(2));
    let list = f.get(&format!("/api/mails?email=owner@example.test&token={KEY}")).await;
    let counts: Vec<&Value> = list.body["mails"].as_array().unwrap().iter().map(|m| &m["attachmentCount"]).collect();
    assert_eq!(counts, [&json!(1), &json!(2), &json!(1), &Value::Null], "null 表示还不知道");
    let latest = f.get(&format!("/api/mails/latest?email={ALIAS}&token={}", mailbox_token(KEY, ALIAS))).await;
    assert_eq!(latest.body["mail"]["attachments"][0]["url"], json!(format!("/api/attachment?email={}&id={}&part=a2", ALIAS.replace('@', "%40"), f.id_of(&f.owner, "主题 alias-new"))));

    // 升级前收下来、还不知道附件的：打开时联网补一次
    let unknown = f.id_of(&f.owner, "主题 unknown");
    let filled = f.get(&format!("/api/mail?email=owner@example.test&id={unknown}&token={KEY}")).await;
    assert_eq!(filled.body["mail"]["attachments"][0]["name"], json!("补.pdf"), "{}", filled.body);
    assert!(filled.body["mail"].get("attachmentsError").is_none());
}

#[tokio::test]
async fn 下载附件给出内容类型和文件名() {
    let f = Attachments::new();
    let direct = f.id_of(&f.owner, "主题 direct");
    let file = f.file(&format!("/api/attachment?email=owner@example.test&id={direct}&part=file%2F1&token={KEY}")).await.unwrap();
    assert_eq!(std::fs::read(&file.path).unwrap(), b"PDF-content");
    assert_eq!((file.len, file.content_type.as_str()), (11, "application/pdf"));
    assert_eq!(file.content_disposition, "attachment; filename=\"___2026.pdf\"; filename*=UTF-8''%E6%8A%A5%E5%91%8A%202026.pdf");
    let path = file.path.to_path_buf();
    drop(file);
    assert!(!path.exists(), "发完即删");
    // 别名的令牌取寄给别名的来信
    let alias_mail = f.id_of(&f.owner, "主题 alias-new");
    let token = mailbox_token(KEY, ALIAS);
    let note = f.file(&format!("/api/attachment?email={ALIAS}&id={alias_mail}&part=a2&token={token}")).await.unwrap();
    assert_eq!(std::fs::read(&note.path).unwrap(), "说明".as_bytes());
    assert_eq!(note.content_type, "text/plain");
}

#[tokio::test]
async fn 下载附件的令牌隔离和参数检查与读邮件一致() {
    let f = Attachments::new();
    let direct = f.id_of(&f.owner, "主题 direct");
    let elsewhere = f.id_of(&f.other, "主题 elsewhere");
    let sent = f.id_of(&f.owner, "主题 sent-1");
    let owner_token = mailbox_token(KEY, "owner@example.test");
    let other_token = mailbox_token(KEY, "other@example.test");
    let alias_token = mailbox_token(KEY, ALIAS);
    let at = |email: &str, id: i64, part: &str, token: &str| format!("/api/attachment?email={email}&id={id}&part={part}&token={token}");
    assert_eq!(error_of(f.file(&at("owner@example.test", elsewhere, "o1", &owner_token)).await), (404, "not_found".into()), "取不到别的邮箱的邮件");
    assert_eq!(error_of(f.file(&at("owner@example.test", direct, "file%2F1", &other_token)).await), (401, "unauthorized".into()));
    assert_eq!(error_of(f.file(&at(ALIAS, direct, "file%2F1", &alias_token)).await), (404, "not_found".into()), "别名令牌取不到直接寄给邮箱的");
    assert_eq!(error_of(f.file(&at(ALIAS, sent, "s1", &alias_token)).await), (404, "not_found".into()), "别名令牌取不到已发送");
    assert_eq!(error_of(f.file(&at("owner@example.test", direct, "nothing", KEY)).await), (404, "not_found".into()), "清单里没有的编号");
    assert_eq!(error_of(f.file(&at("owner@example.test", direct, "a%0Ab", KEY)).await).0, 400, "编号里有控制字符");
    assert_eq!(error_of(f.file(&format!("/api/attachment?email=owner@example.test&id={direct}&token={KEY}")).await).0, 400, "没给编号");
    assert_eq!(error_of(f.file(&at("owner@example.test", direct, "ref", KEY)).await).0, 400, "云端附件不能下载");
    let huge = f.id_of(&f.owner, "主题 huge");
    assert_eq!(error_of(f.file(&at("owner@example.test", huge, "big", KEY)).await), (413, "too_large".into()));
    let mut scripted = request(&at("owner@example.test", direct, "file%2F1", KEY));
    scripted.origin = Some("https://example.com".into());
    assert_eq!(error_of(f.api.attachment(&f.core, &f.settings, &scripted).await).0, 403);
    let mut post = request(&at("owner@example.test", direct, "file%2F1", KEY));
    post.method = "POST".into();
    assert_eq!(error_of(f.api.attachment(&f.core, &f.settings, &post).await).0, 405);
    let open = LocalApiSettings { auth: LocalApiAuth::None, ..f.settings.clone() };
    let mut rebound = request(&format!("/api/attachment?email=owner@example.test&id={direct}&part=file%2F1"));
    rebound.host = Some("evil.example.com".into());
    assert_eq!(error_of(f.api.attachment(&f.core, &open, &rebound).await).0, 403, "不验证时用域名访问");
    let local = request(&format!("/api/attachment?email=owner@example.test&id={direct}&part=file%2F1"));
    assert!(f.api.attachment(&f.core, &open, &local).await.is_ok(), "不验证时用 IP 访问可以");
}

#[tokio::test]
async fn 补清单失败后一段时间内直接给上次的原因而不反复联网() {
    let f = Attachments::new();
    let unknown = f.id_of(&f.owner, "主题 unknown");
    f.listing_fails.store(true, std::sync::atomic::Ordering::SeqCst);
    let target = format!("/api/mail?email=owner@example.test&id={unknown}&token={KEY}");
    let first = f.get(&target).await;
    assert_eq!(first.status, 200);
    assert_eq!(first.body["mail"]["attachments"], Value::Null);
    let reason = first.body["mail"]["attachmentsError"].as_str().expect("说明原因").to_owned();
    let calls = f.http.calls().len();
    // 接着再问（包括下载附件的接口）：不再联网，原因照旧
    let again = f.get(&target).await;
    assert_eq!(again.body["mail"]["attachmentsError"].as_str(), Some(reason.as_str()));
    let latest = f.get(&format!("/api/mails/latest?email=owner@example.test&subject=unknown&token={KEY}")).await;
    assert_eq!(latest.body["mail"]["id"], json!(unknown), "{}", latest.body);
    assert_eq!(latest.body["mail"]["attachmentsError"].as_str(), Some(reason.as_str()), "轮询最新一封也不反复登录");
    assert_eq!(error_of(f.file(&format!("/api/attachment?email=owner@example.test&id={unknown}&part=u1&token={KEY}")).await).0, 502);
    assert_eq!(f.http.calls().len(), calls, "两分钟内不再去登录服务器");
    // 已知清单的邮件不受影响
    let direct = f.id_of(&f.owner, "主题 direct");
    assert!(f.get(&format!("/api/mail?email=owner@example.test&id={direct}&token={KEY}")).await.body["mail"]["attachments"].is_array());
}

#[tokio::test]
async fn 下载附件的名额占到应答体发完() {
    let f = Attachments::new();
    let direct = f.id_of(&f.owner, "主题 direct");
    let target = format!("/api/attachment?email=owner@example.test&id={direct}&part=file%2F1&token={KEY}");
    // 取到了、还没发完的四个文件占着全部名额
    let mut held = Vec::new();
    for _ in 0..API_DOWNLOADS {
        held.push(f.file(&target).await.expect("名额内照常下载"));
    }
    assert_eq!(error_of(f.file(&target).await), (429, "too_many_requests".into()), "第五个要等前面的发完");
    // 发完一个（应答体被丢掉）：名额回来，临时文件也删了
    let first = held.remove(0);
    let path = first.path.to_path_buf();
    drop(first);
    assert!(!path.exists());
    assert!(f.file(&target).await.is_ok());
}

#[test]
fn 读写临时文件出错时应答里不带本机路径() {
    let error = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "Permission denied (os error 13) at path \"C:\\Users\\someone\\AppData\\Local\\Temp\\.freemail-x1.part\"");
    let response = attachment_failure(Error::Io(error));
    assert_eq!((response.status, response.body["error"]["code"].as_str()), (500, Some("internal")));
    let message = response.body["error"]["message"].as_str().unwrap();
    assert!(!message.contains(['/', '\\']) && !message.contains(".part") && !message.contains("someone"), "{message}");
    assert_eq!(attachment_failure(Error::Network("连不上".into())).status, 502);
    assert_eq!(attachment_failure(Error::Invalid("参数不对".into())).status, 400);
}

#[test]
fn 附件应答头的文件名和类型() {
    assert_eq!(content_disposition("report.pdf"), "attachment; filename=\"report.pdf\"; filename*=UTF-8''report.pdf");
    assert_eq!(content_disposition("报告.pdf"), "attachment; filename=\"attachment.pdf\"; filename*=UTF-8''%E6%8A%A5%E5%91%8A.pdf");
    assert_eq!(content_disposition("a\"b;c.txt"), "attachment; filename=\"a_b_c.txt\"; filename*=UTF-8''a%22b%3Bc.txt");
    assert_eq!(content_disposition("附件"), "attachment; filename=\"attachment\"; filename*=UTF-8''%E9%99%84%E4%BB%B6");
    assert_eq!(content_type("Application/PDF"), "application/pdf");
    assert_eq!(content_type("text/html"), "text/html");
    assert_eq!(content_type("bad type/x"), "application/octet-stream");
    assert_eq!(content_type("text/plain\r\nX: y"), "application/octet-stream");
    assert_eq!(content_type("nothing"), "application/octet-stream");
}

// ---------- 领取与标记 ----------

/// 领取、标记的请求：POST，带着访问密钥。
fn claim(query: &str) -> ApiRequest {
    post(&format!("/api/accounts/claim?{query}&token={KEY}"))
}

fn used_of(f: &Fixture, id: i64) -> Option<i64> {
    f.store.get_account(id).unwrap().used_at
}

fn changed(f: &Fixture) -> usize {
    f.refresher.changed_accounts.load(Ordering::SeqCst)
}

#[test]
fn 旧格式的设置读出来访问密钥不变而领取开关是关的() {
    let f = Fixture::new();
    // 加这一项以前存下的设置：没有 allowClaim。解析失败会被当成解密失败、整份设置连同密钥换新
    f.store
        .save_sealed_setting("local-api", &json!({ "enabled": true, "host": "127.0.0.1", "port": 18765, "auth": "token", "key": KEY }))
        .unwrap();
    let settings = f.core.local_api_settings().unwrap();
    assert_eq!((settings.key.as_str(), settings.enabled, settings.allow_claim), (KEY, true, false));
    assert!(!LocalApiSettings::fresh().unwrap().allow_claim, "第一次使用时也是关的");
    // 写回去带上这一项，旧版本读到多出来的字段照样能读
    let raw = serde_json::to_value(&settings).unwrap();
    assert_eq!(raw["allowClaim"], json!(false));
}

#[test]
fn 不验证时保存会把领取开关关掉() {
    let f = Fixture::new();
    let base = LocalApiSettings { allow_claim: true, ..f.core.local_api_settings().unwrap() };
    assert!(f.core.save_local_api_settings(base.clone()).unwrap().allow_claim, "验证令牌时可以打开");
    assert!(f.core.local_api_settings().unwrap().allow_claim);
    let open = f.core.save_local_api_settings(LocalApiSettings { auth: LocalApiAuth::None, ..base.clone() }).unwrap();
    assert!(!open.allow_claim, "不验证时强制关闭");
    assert!(!f.core.local_api_settings().unwrap().allow_claim);
    // 换回验证令牌不会自己打开
    let back = f.core.save_local_api_settings(LocalApiSettings { auth: LocalApiAuth::Token, ..open }).unwrap();
    assert!(!back.allow_claim);
}

#[tokio::test]
async fn 领取和标记只认post而其余接口照旧只认get() {
    let mut f = Fixture::new();
    f.settings.allow_claim = true;
    assert_eq!((allowed_method(CLAIM_PATH), allowed_method(USED_PATH)), ("POST", "POST"));
    for path in ["/api/accounts", "/api/mails", "/api/health", "/api/attachment", "/", "/api/nothing"] {
        assert_eq!(allowed_method(path), "GET", "{path}");
    }
    for target in [format!("{CLAIM_PATH}?token={KEY}"), format!("{USED_PATH}?email=owner@example.test&used=1&token={KEY}")] {
        let response = f.get(&target).await;
        assert_eq!((response.status, error_code(&response)), (405, "method_not_allowed"), "{target}");
        assert_eq!(response.body["error"]["message"], json!("这个接口只支持 POST 请求"));
    }
    for target in [
        format!("/api/accounts?token={KEY}"),
        format!("/api/mails?email=owner@example.test&token={KEY}"),
        "/api/health".to_owned(),
    ] {
        let response = f.call(post(&target)).await;
        assert_eq!((response.status, error_code(&response)), (405, "method_not_allowed"), "{target}");
        assert_eq!(response.body["error"]["message"], json!("只支持 GET 请求"));
    }
    let attachment = f.api.attachment(&f.core, &f.settings, &post(&format!("/api/attachment?email=owner@example.test&id=1&part=2&token={KEY}"))).await;
    assert_eq!(attachment.unwrap_err().status, 405);
    // OPTIONS 预检同样 405，应答里没有允许跨域的东西
    let options = f.call(ApiRequest { method: "OPTIONS".into(), origin: Some("https://example.com".into()), ..request(CLAIM_PATH) }).await;
    assert_eq!(options.status, 405);
    assert!(used_of(&f, f.owner.id).is_none() && used_of(&f, f.other.id).is_none());
    assert_eq!(changed(&f), 0);
}

#[tokio::test]
async fn 领取和标记先看模式再验访问密钥最后看开关() {
    let mut f = Fixture::new();
    let mark = format!("{USED_PATH}?email=owner@example.test&used=1");
    // 不验证模式：带着访问密钥也一律 403（假如设置里残留着打开的开关）
    f.settings.auth = LocalApiAuth::None;
    f.settings.allow_claim = true;
    for request in [claim(""), post(&format!("{mark}&token={KEY}")), post(CLAIM_PATH)] {
        let response = f.call(request).await;
        assert_eq!((response.status, error_code(&response)), (403, "forbidden"));
        assert!(response.body["error"]["message"].as_str().unwrap().contains("不验证令牌"));
    }
    // 验证令牌、开关关着：没带密钥的人只看到 401，探不出开关开没开
    f.settings.auth = LocalApiAuth::Token;
    f.settings.allow_claim = false;
    let absent = f.call(post(CLAIM_PATH)).await;
    assert_eq!((absent.status, error_code(&absent)), (401, "unauthorized"));
    assert_eq!(f.call(post(&mark)).await, absent);
    assert_eq!(f.call(post(&format!("{CLAIM_PATH}?token=wrong-key-0000000000"))).await, absent);
    // 带着访问密钥才告诉他开关没开、去哪里打开
    let off = f.call(claim("")).await;
    assert_eq!((off.status, error_code(&off)), (403, "forbidden"));
    assert!(off.body["error"]["message"].as_str().unwrap().contains("本地 API 服务"), "{:?}", off.body);
    let mut header = post(&mark);
    header.authorization = Some(format!("Bearer {KEY}"));
    assert_eq!(f.call(header.clone()).await, off, "请求头里的访问密钥一样");

    f.settings.allow_claim = true;
    // 单个邮箱的令牌：和邮箱清单一样 401
    let own = mailbox_token(KEY, "owner@example.test");
    assert_eq!(f.call(post(&format!("{mark}&token={own}"))).await, absent);
    assert_eq!(f.call(post(&format!("{CLAIM_PATH}?email=owner@example.test&token={own}"))).await, absent);
    // 网页发来的：带 Origin、Sec-Fetch-Site 是别的站点
    let scripted = ApiRequest { origin: Some("https://example.com".into()), ..claim("") };
    assert_eq!(f.call(scripted).await.status, 403);
    let embedded = ApiRequest { fetch_site: Some("cross-site".into()), ..header.clone() };
    assert_eq!(f.call(embedded).await.status, 403);
    // 带请求体：参数要写在地址里
    for request in [ApiRequest { has_body: true, ..claim("") }, ApiRequest { has_body: true, ..header }] {
        let response = f.call(request).await;
        assert_eq!((response.status, error_code(&response)), (400, "bad_request"));
        assert!(response.body["error"]["message"].as_str().unwrap().contains("地址"));
    }
    assert!(used_of(&f, f.owner.id).is_none() && used_of(&f, f.other.id).is_none(), "一个邮箱都没标");
    assert_eq!(changed(&f), 0, "没有通知界面");
}

#[tokio::test]
async fn 领取和标记的参数写错一律400且不回显() {
    let (mut f, _) = with_groups();
    f.settings.allow_claim = true;
    for query in [
        "group=",
        "group=%20",
        "grp=Signup",
        "group=Signup&group=%E5%A4%87%E7%94%A8",
        "group=Signup&ungrouped=1",
        "ungrouped=maybe",
        "ungrouped=",
        "SECRET-VALUE=1",
        "group=Signup&note=SECRET-VALUE",
        "ungrouped=SECRET-VALUE",
    ] {
        let response = f.call(claim(query)).await;
        assert_eq!((response.status, error_code(&response)), (400, "bad_request"), "{query}");
        assert!(!response.body.to_string().contains("SECRET-VALUE"), "{query}");
    }
    // 访问密钥也只能写一次
    assert_eq!(f.call(post(&format!("{CLAIM_PATH}?token={KEY}&token={KEY}"))).await.status, 400);
    for query in [
        "email=owner@example.test&used=2",
        "email=owner@example.test&used=SECRET-VALUE",
        "email=owner@example.test",
        "used=1",
        "email=&used=1",
        "email=not-an-address&used=1",
        "email=owner@example.test&used=1&used=0",
        "email=owner@example.test&used=1&group=Signup",
    ] {
        let response = f.call(post(&format!("{USED_PATH}?{query}&token={KEY}"))).await;
        assert_eq!((response.status, error_code(&response)), (400, "bad_request"), "{query}");
        assert!(!response.body.to_string().contains("SECRET-VALUE"), "{query}");
    }
    let missing = f.call(post(&format!("{USED_PATH}?email=owner@example.test&token={KEY}"))).await;
    assert!(missing.body["error"]["message"].as_str().unwrap().contains("used=1"));
    assert!(used_of(&f, f.owner.id).is_none());
    assert_eq!(changed(&f), 0);
}

#[tokio::test]
async fn 领取按侧栏顺序并在取不到时说明原因() {
    let (mut f, third) = with_groups();
    f.settings.allow_claim = true;
    // owner 在第一个分组「Signup」里，可用；other 要重新授权、third 待检测，都在未分组里
    let first = f.call(claim("")).await;
    assert_eq!(first.status, 200, "{:?}", first.body);
    assert_eq!(first.body, json!({ "ok": true, "email": "owner@example.test", "group": "Signup", "aliases": [ALIAS] }));
    assert!(used_of(&f, f.owner.id).is_some(), "领到的同时标为已用");
    assert_eq!(changed(&f), 1, "通知界面刷新一次");

    let none = f.call(claim("")).await;
    assert_eq!((none.status, error_code(&none)), (409, "none_available"));
    assert_eq!(none.body["reason"], json!("notReady"));
    assert_eq!(none.body["total"], json!(3));
    assert_eq!(none.body["counts"], json!({ "used": 1, "probing": 0, "pending": 1, "problem": 1, "receiveFailed": 0 }));
    // 只给计数，不列地址
    assert!(!none.body.to_string().contains("@example.test"));
    let signup = f.call(claim("group=signup")).await;
    assert_eq!((signup.status, &signup.body["reason"], &signup.body["total"]), (409, &json!("allUsed"), &json!(1)));
    assert!(signup.body["error"]["message"].as_str().unwrap().contains("1 个邮箱都已用过"));
    let spare = f.call(claim("group=%E5%A4%87%E7%94%A8")).await;
    assert_eq!((spare.status, &spare.body["reason"], &spare.body["total"]), (409, &json!("empty"), &json!(0)));
    let nobody = f.call(claim("group=nobody")).await;
    assert_eq!((nobody.status, error_code(&nobody)), (404, "not_found"));
    assert!(!nobody.body.to_string().contains("nobody"));
    let loose = f.call(claim("ungrouped=1")).await;
    assert_eq!((loose.status, &loose.body["reason"], &loose.body["total"]), (409, &json!("notReady"), &json!(2)));
    assert_eq!(changed(&f), 1, "领不到不通知");

    // third 检测通过以后能领；ungrouped=0 等于没写
    f.store.set_probe_result(third.id, Some(Channel::Graph), AccountState::Ok, None).unwrap();
    let next = f.call(claim("ungrouped=0")).await;
    assert_eq!(next.body, json!({ "ok": true, "email": "third@example.test", "group": null, "aliases": [] }));
    assert_eq!(changed(&f), 2);
}

#[tokio::test]
async fn 正在检测的邮箱不领() {
    let mut f = Fixture::new();
    f.settings.allow_claim = true;
    f.refresher.probing.insert(f.owner.id);
    let taken = f.call(claim("")).await;
    assert_eq!(taken.body["email"], json!("other@example.test"), "owner 排在前面，但正在检测");
    let none = f.call(claim("")).await;
    assert_eq!(none.status, 409);
    assert_eq!(none.body["counts"], json!({ "used": 1, "probing": 1, "pending": 0, "problem": 0, "receiveFailed": 0 }));
    assert!(used_of(&f, f.owner.id).is_none());
}

#[tokio::test]
async fn 标记已用和取消只认邮箱本身的地址() {
    let mut f = Fixture::new();
    f.settings.allow_claim = true;
    let mark = |query: &str| post(&format!("{USED_PATH}?{query}&token={KEY}"));
    // 大写地址也认，应答里是库里的写法
    let marked = f.call(mark("email=OWNER@Example.TEST&used=1")).await;
    assert_eq!(marked.body, json!({ "ok": true, "email": "owner@example.test", "used": true }));
    assert!(used_of(&f, f.owner.id).is_some());
    // 重复标记保留第一次的时刻
    f.store.execute_for_test(&format!("UPDATE accounts SET used_at = 12345 WHERE id = {}", f.owner.id)).unwrap();
    assert_eq!(f.call(mark("email=owner@example.test&used=true")).await.status, 200);
    assert_eq!(used_of(&f, f.owner.id), Some(12345));
    // 取消
    let cleared = f.call(mark("email=owner@example.test&used=0")).await;
    assert_eq!(cleared.body, json!({ "ok": true, "email": "owner@example.test", "used": false }));
    assert_eq!(used_of(&f, f.owner.id), None);
    assert_eq!(f.call(mark("email=owner@example.test&used=false")).await.status, 200, "已经是未用也照常成功");
    assert_eq!(changed(&f), 4, "每次成功都通知界面");
    // 别名、不存在的地址：404，不标任何邮箱
    for query in [format!("email={ALIAS}&used=1"), "email=nobody@example.test&used=1".to_owned()] {
        let response = f.call(mark(&query)).await;
        assert_eq!((response.status, error_code(&response)), (404, "not_found"), "{query}");
        assert!(response.body["error"]["message"].as_str().unwrap().contains("别名"));
    }
    assert_eq!(used_of(&f, f.owner.id), None);
    assert_eq!(changed(&f), 4);
}
