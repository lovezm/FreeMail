//! 增量同步与已读回写在服务层的行为。微软的令牌服务和 Graph 都由一个内存里的假服务器扮演，
//! 它的邮箱内容可以在测试中途改动，用来模拟"别处读了邮件""服务器上删了邮件"。
//! 转发规则的测试（`forward_tests.rs`）也用这里的假服务器：它还扮演 `HOOKS` 开头的转发目标。
use super::*;
use crate::http::HttpResponse;
use crate::http::fake::{Call, FakeHttp, json};
use crate::probe::tests::FakeTester;
use crate::store::tests::memory_store;
use std::collections::BTreeMap;
use std::sync::Mutex;

/// 假的转发目标地址前缀。
pub(crate) const HOOKS: &str = "https://hooks.example.com/";

pub(crate) struct Server {
    /// 收件箱：邮件标识 → 是否已读
    pub(crate) inbox: BTreeMap<String, bool>,
    /// 修改已读状态的请求一律用这个状态码应答
    pub(crate) patch_status: u16,
    /// 清单里标成很多年前收到的邮件
    pub(crate) ancient: std::collections::BTreeSet<String>,
    /// 单独指定的邮件时间（Graph 的写法）；没指定的是"刚收到"
    pub(crate) stamps: BTreeMap<String, String>,
    /// 单独指定的正文；没指定的是"正文 标识"
    pub(crate) bodies: BTreeMap<String, String>,
    /// 转发目标依次用这些（状态码，正文）应答，用完以后一律 200。
    /// 状态码 0 表示没连上（请求没发出去），1 表示发出以后连接断了（说不准对方收没收到）
    pub(crate) hook_replies: std::collections::VecDeque<(u16, String)>,
    /// 垃圾箱的请求一律报 500：收件箱收完、垃圾箱失败，模拟收取中途出错
    pub(crate) fail_junk: bool,
    /// 附件：邮件标识 → 列附件时给出的各项（Graph 的写法）。有这一项的邮件 hasAttachments 为真
    pub(crate) attachments: BTreeMap<String, Vec<serde_json::Value>>,
    /// 附件内容：附件编号 → 内容；没有的回答 404。不是 UTF-8 的内容按值下载时回答 400，
    /// 让程序退回用 contentBytes 取（假的 HTTP 应答正文只能是文本）
    pub(crate) contents: BTreeMap<String, Vec<u8>>,
    /// 接下来这么多次按值下载附件一律回答 401（令牌中途过期）
    pub(crate) attachment_denials: usize,
    /// 有值时换令牌的请求一律用这个（状态码，正文）应答，例如刷新令牌失效
    pub(crate) token_reply: Option<(u16, &'static str)>,
    /// 有值时收件箱的清单请求一律用这个状态码应答，例如 Graph 拒绝访问
    pub(crate) inbox_status: Option<u16>,
}

pub(crate) type Shared = Arc<Mutex<Server>>;

fn message(server: &Server, id: &str, read: bool) -> serde_json::Value {
    // 刚收到的：新邮件按邮件时间排除补收的老邮件，写死日期过一阵就成了"老邮件"
    let now = chrono::DateTime::from_timestamp_millis(crate::model::now_ms()).unwrap().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let body = server.bodies.get(id).cloned().unwrap_or_else(|| format!("正文 {id}"));
    let mut message = serde_json::json!({
        "id": id, "subject": format!("主题 {id}"), "isRead": read,
        "from": {"emailAddress": {"name": "发件人", "address": "sender@example.com"}},
        "receivedDateTime": server.stamps.get(id).cloned().unwrap_or(now),
        "body": {"contentType": "text", "content": body},
    });
    if server.attachments.contains_key(id) {
        message["hasAttachments"] = serde_json::json!(true);
    }
    message
}

/// `…/me/messages/{邮件}/attachments…`：列附件、按值下载、取 contentBytes。
fn attachment_answer(server: &mut Server, rest: &str) -> crate::Result<HttpResponse> {
    let (mail, tail) = rest.split_once("/attachments").expect("只认附件接口");
    let Some(listed) = server.attachments.get(mail) else { return json(404, "") };
    if tail.starts_with('?') {
        return json(200, &serde_json::json!({ "value": listed }).to_string());
    }
    if tail.ends_with("/$value") && server.attachment_denials > 0 {
        server.attachment_denials -= 1;
        return json(401, "");
    }
    let id = tail.trim_start_matches('/').split(['/', '?']).next().unwrap();
    match server.contents.get(id) {
        Some(content) if tail.ends_with("/$value") => match std::str::from_utf8(content) {
            Ok(text) => json(200, text),
            Err(_) => json(400, ""),
        },
        Some(content) => {
            use base64::Engine;
            json(200, &serde_json::json!({ "contentBytes": base64::engine::general_purpose::STANDARD.encode(content) }).to_string())
        }
        None => json(404, ""),
    }
}

fn answer(server: &Shared, call: &Call) -> crate::Result<HttpResponse> {
    let mut server = server.lock().unwrap();
    // 换令牌的请求带表单
    if !call.form.is_empty() {
        if let Some((status, body)) = server.token_reply {
            return json(status, body);
        }
        return json(200, r#"{"access_token":"token","expires_in":3600,"scope":"Mail.ReadWrite"}"#);
    }
    let url = call.url.as_str();
    if url.starts_with(HOOKS) {
        let (status, body) = server.hook_replies.pop_front().unwrap_or((200, String::new()));
        return match status {
            0 => Err(crate::Error::Network("无法连接到服务器，请检查网络或代理设置".into())),
            1 => Err(crate::Error::Protocol("请求已发出，对方没有及时应答".into())),
            _ => json(status, &body),
        };
    }
    if let Some(rest) = url.split("/me/messages/").nth(1) {
        return attachment_answer(&mut server, rest);
    }
    if url.contains("/junkemail/") {
        return if server.fail_junk { json(500, "") } else { json(200, r#"{"value":[]}"#) };
    }
    let rest = url.split("/inbox/messages").nth(1).expect("只应访问收件箱");
    if let Some(id) = rest.strip_prefix('/') {
        let id = id.split('?').next().unwrap();
        if call.method == "PATCH" {
            if server.patch_status != 200 {
                return json(server.patch_status, "");
            }
            let read = call.json.as_ref().unwrap()["isRead"].as_bool().unwrap();
            return match server.inbox.get_mut(id) {
                Some(current) => {
                    *current = read;
                    json(200, &serde_json::json!({"id": id, "isRead": read}).to_string())
                }
                None => json(404, ""),
            };
        }
        return match server.inbox.get(id) {
            Some(read) => json(200, &message(&server, id, *read).to_string()),
            None => json(404, ""),
        };
    }
    if let Some(status) = server.inbox_status {
        return json(status, r#"{"error":{"code":"ErrorAccessDenied","message":"Access is denied."}}"#);
    }
    let items: Vec<serde_json::Value> = if rest.contains("$top=1000") {
        // 增量同步的轻量清单
        server
            .inbox
            .iter()
            .map(|(id, read)| match server.ancient.contains(id) {
                true => serde_json::json!({"id": id, "isRead": read, "receivedDateTime": "2001-01-01T00:00:00Z"}),
                false => serde_json::json!({"id": id, "isRead": read}),
            })
            .collect()
    } else if rest.contains("$top=50&") {
        // 只看最新一页：按编号倒着排当作从新到旧，最多 50 封
        server.inbox.iter().rev().take(50).map(|(id, read)| message(&server, id, *read)).collect()
    } else {
        server.inbox.iter().map(|(id, read)| message(&server, id, *read)).collect()
    };
    json(200, &serde_json::json!({ "value": items }).to_string())
}

pub(crate) struct Fixture {
    pub(crate) core: Core,
    pub(crate) store: Arc<Store>,
    pub(crate) http: Arc<FakeHttp>,
    pub(crate) server: Shared,
    pub(crate) account: Account,
}

impl Fixture {
    pub(crate) fn new(mails: &[(&str, bool)]) -> Self {
        let store = Arc::new(memory_store());
        let mut account = NewAccount::microsoft("me@outlook.com", None);
        account.channel = Some(Channel::Graph);
        account.state = AccountState::Ok;
        let id = store
            .insert_account(&account, &[(SecretKind::RefreshToken, "refresh")])
            .unwrap();
        let server = Arc::new(Mutex::new(Server {
            inbox: mails.iter().map(|(id, read)| (id.to_string(), *read)).collect(),
            patch_status: 200,
            ancient: Default::default(),
            stamps: Default::default(),
            bodies: Default::default(),
            hook_replies: Default::default(),
            fail_junk: false,
            attachments: Default::default(),
            contents: Default::default(),
            attachment_denials: 0,
            token_reply: None,
            inbox_status: None,
        }));
        let handler = server.clone();
        let http = Arc::new(FakeHttp::new(move |call| answer(&handler, call)));
        let core = Core::with_parts(store.clone(), http.clone(), Arc::new(FakeTester::default()));
        let account = core.get_account(id).unwrap();
        Self { core, store, http, server, account }
    }

    pub(crate) async fn receive(&self, mode: ReceiveMode) -> crate::Result<usize> {
        let mut saved = 0;
        self.core
            .receive_account_with(&self.account, ReceiveFolders::Incoming, mode, |n| saved += n)
            .await?;
        Ok(saved)
    }

    /// 本地缓存：（邮件标识，是否已读），按标识排序。
    pub(crate) fn cache(&self) -> Vec<(String, bool)> {
        let page = self.core.mail_list(&MailScope::All, FolderView::All, 0, 200).unwrap();
        let mut rows: Vec<(String, bool)> = page
            .items
            .iter()
            .map(|row| (self.store.mail_locator(row.id).unwrap().remote_id, row.seen))
            .collect();
        rows.sort();
        rows
    }

    pub(crate) fn id_of(&self, remote: &str) -> i64 {
        let page = self.core.mail_list(&MailScope::All, FolderView::All, 0, 200).unwrap();
        page.items
            .iter()
            .find(|row| self.store.mail_locator(row.id).unwrap().remote_id == remote)
            .unwrap()
            .id
    }

    fn pending(&self) -> usize {
        self.store.pending_seen(self.account.id).unwrap().len()
    }

    /// 从第 `from` 次请求起，对邮件接口的请求（不含换令牌）。
    fn graph_calls(&self, from: usize) -> Vec<Call> {
        self.http.calls().into_iter().skip(from).filter(|c| c.form.is_empty()).collect()
    }

    fn patches(&self) -> Vec<Call> {
        self.http.calls().into_iter().filter(|c| c.method == "PATCH").collect()
    }
}

fn rows(items: &[(&str, bool)]) -> Vec<(String, bool)> {
    items.iter().map(|(id, seen)| (id.to_string(), *seen)).collect()
}

#[tokio::test]
async fn 增量只下载新邮件并同步已读与删除() -> Result<()> {
    let f = Fixture::new(&[("m1", false), ("m2", false)]);
    assert_eq!(f.receive(ReceiveMode::Full).await?, 2);
    let m1 = f.id_of("m1");

    // 别处读了 m1、删了 m2，又来了一封 m3
    {
        let mut server = f.server.lock().unwrap();
        server.inbox.insert("m1".into(), true);
        server.inbox.remove("m2");
        server.inbox.insert("m3".into(), false);
    }
    let before = f.http.calls().len();
    // 只保存了一封新邮件
    assert_eq!(f.receive(ReceiveMode::Sync).await?, 1);

    assert_eq!(f.cache(), rows(&[("m1", true), ("m3", false)]));
    // m1 只是改了已读状态，行号不变，正文没有重新下载
    assert_eq!(f.id_of("m1"), m1);
    assert_eq!(f.core.mail_body(m1)?, "正文 m1");
    assert_eq!(f.core.mail_unread_counts()?.get(&f.account.id), Some(&1));

    let calls = f.graph_calls(before);
    let urls: Vec<&str> = calls.iter().map(|c| c.url.as_str()).collect();
    // 收件箱清单、m3 的正文、垃圾箱清单：没有任何整页带正文的请求
    assert_eq!(urls.len(), 3, "{urls:?}");
    assert!(urls[0].ends_with("/inbox/messages?$top=1000&$select=id,isRead,receivedDateTime"));
    assert!(urls[1].contains("/inbox/messages/m3?"));
    assert!(urls[2].contains("/junkemail/messages?$top=1000"));
    Ok(())
}

#[tokio::test]
async fn 增量同步顺带补齐旧缓存的收件人() -> Result<()> {
    let f = Fixture::new(&[("m1", false), ("m2", false)]);
    f.receive(ReceiveMode::Full).await?;
    // 模拟加入收件人之前收下来的缓存，其中 m1 在本机标了已读但还没写回
    f.store.forget_recipients();
    f.core.mark_mail_seen(&[f.id_of("m1")], true)?;
    f.server.lock().unwrap().patch_status = 500;
    f.server.lock().unwrap().inbox.insert("m3".into(), false);
    let before = f.http.calls().len();

    // 新邮件一封，要补齐的两封
    assert_eq!(f.receive(ReceiveMode::Sync).await?, 3);
    let page = f.core.mail_list(&MailScope::All, FolderView::All, 0, 200)?;
    assert!(page.items.iter().all(|row| row.recipients.is_some()));
    // 先下载新邮件，再补旧缓存
    let fetched: Vec<String> = f
        .graph_calls(before)
        .iter()
        .filter(|c| c.method == "GET" && c.url.contains("/inbox/messages/"))
        .map(|c| c.url.split("/inbox/messages/").nth(1).unwrap().split('?').next().unwrap().to_owned())
        .collect();
    assert_eq!(fetched, ["m3", "m1", "m2"]);
    // 补齐时服务器给的 m1 仍是未读，本机的已读不被冲掉
    assert_eq!(f.cache(), rows(&[("m1", true), ("m2", false), ("m3", false)]));
    assert_eq!(f.pending(), 1);

    // 补齐之后再同步，不再重新下载
    let before = f.http.calls().len();
    assert_eq!(f.receive(ReceiveMode::Sync).await?, 0);
    // （没写回的已读照常重试，那是 PATCH，不是下载）
    assert!(
        f.graph_calls(before)
            .iter()
            .all(|c| c.method != "GET" || !c.url.contains("/inbox/messages/m"))
    );
    Ok(())
}

#[tokio::test]
async fn 没有变化时增量同步不下载任何正文() -> Result<()> {
    let f = Fixture::new(&[("m1", false), ("m2", true)]);
    f.receive(ReceiveMode::Full).await?;
    let before = f.http.calls().len();

    assert_eq!(f.receive(ReceiveMode::Sync).await?, 0);
    assert_eq!(f.cache(), rows(&[("m1", false), ("m2", true)]));
    assert!(f.graph_calls(before).iter().all(|c| c.url.contains("$top=1000")));
    Ok(())
}

#[tokio::test]
async fn 本地还没有缓存时增量走整页带正文的路径() -> Result<()> {
    let f = Fixture::new(&[("m1", false), ("m2", true)]);
    assert_eq!(f.receive(ReceiveMode::Sync).await?, 2);

    assert_eq!(f.cache(), rows(&[("m1", false), ("m2", true)]));
    let calls = f.graph_calls(0);
    assert!(calls.iter().all(|c| c.url.contains("$top=8")), "{:?}", calls.iter().map(|c| &c.url).collect::<Vec<_>>());
    Ok(())
}

#[tokio::test]
async fn 增量同步不会把本机删除过的邮件下载回来() -> Result<()> {
    let f = Fixture::new(&[("m1", false), ("m2", false)]);
    f.receive(ReceiveMode::Full).await?;
    f.core.delete_mail_local(f.id_of("m2")).await?;

    assert_eq!(f.receive(ReceiveMode::Sync).await?, 0);
    assert_eq!(f.cache(), rows(&[("m1", false)]));
    Ok(())
}

#[tokio::test]
async fn 标为已读后立即写回服务器() -> Result<()> {
    let f = Fixture::new(&[("m1", false), ("m2", false)]);
    f.receive(ReceiveMode::Full).await?;

    let outcome = f.core.set_mail_seen(&[f.id_of("m1")], true).await?;
    assert_eq!(outcome, SeenOutcome { synced: 1, pending: 0, errors: vec![] });

    assert_eq!(f.cache(), rows(&[("m1", true), ("m2", false)]));
    assert_eq!(f.core.mail_unread_counts()?.get(&f.account.id), Some(&1));
    // 服务器上也变成了已读
    assert!(f.server.lock().unwrap().inbox["m1"]);
    let patches = f.patches();
    assert_eq!(patches.len(), 1);
    assert!(patches[0].url.ends_with("/inbox/messages/m1"));
    assert_eq!(patches[0].json, Some(serde_json::json!({"isRead": true})));

    // 再标回未读
    let outcome = f.core.set_mail_seen(&[f.id_of("m1")], false).await?;
    assert_eq!(outcome.synced, 1);
    assert!(!f.server.lock().unwrap().inbox["m1"]);
    Ok(())
}

#[tokio::test]
async fn 状态本来就一致时不发任何请求() -> Result<()> {
    let f = Fixture::new(&[("m1", false), ("m2", true)]);
    f.receive(ReceiveMode::Full).await?;
    let before = f.http.calls().len();

    let outcome = f.core.set_mail_seen(&[f.id_of("m1"), 9999], false).await?;
    assert_eq!(outcome, SeenOutcome::default());
    let outcome = f.core.set_mail_seen(&[f.id_of("m2")], true).await?;
    assert_eq!(outcome, SeenOutcome::default());
    assert_eq!(f.http.calls().len(), before);
    Ok(())
}

#[tokio::test]
async fn 写回失败时本机保持已读并在下次收取时重试() -> Result<()> {
    let f = Fixture::new(&[("m1", false), ("m2", false)]);
    f.receive(ReceiveMode::Full).await?;
    f.server.lock().unwrap().patch_status = 500;

    let outcome = f.core.set_mail_seen(&[f.id_of("m1")], true).await?;
    assert_eq!((outcome.synced, outcome.pending), (0, 1));
    assert_eq!(outcome.errors.len(), 1);
    // 本机已经是已读，服务器上还是未读
    assert_eq!(f.cache(), rows(&[("m1", true), ("m2", false)]));
    assert!(!f.server.lock().unwrap().inbox["m1"]);

    // 服务器仍然不可写：两种收取都会先重试、仍然失败，但都不会把本机冲回未读
    f.receive(ReceiveMode::Sync).await?;
    assert_eq!(f.cache(), rows(&[("m1", true), ("m2", false)]));
    f.receive(ReceiveMode::Full).await?;
    assert_eq!(f.cache(), rows(&[("m1", true), ("m2", false)]));
    assert_eq!(f.pending(), 1);
    assert_eq!(f.patches().len(), 3);

    // 服务器恢复：下一次收取开头就把它补写上
    f.server.lock().unwrap().patch_status = 200;
    f.receive(ReceiveMode::Sync).await?;
    assert_eq!(f.pending(), 0);
    assert!(f.server.lock().unwrap().inbox["m1"]);
    assert_eq!(f.cache(), rows(&[("m1", true), ("m2", false)]));

    // 之后重新以服务器为准：别处把它标回未读，本机跟着变
    f.server.lock().unwrap().inbox.insert("m1".into(), false);
    f.receive(ReceiveMode::Sync).await?;
    assert_eq!(f.cache(), rows(&[("m1", false), ("m2", false)]));
    Ok(())
}

#[tokio::test]
async fn 账号正在收取时不抢连接而是留到下次() -> Result<()> {
    let f = Fixture::new(&[("m1", false)]);
    f.receive(ReceiveMode::Full).await?;

    // 模拟这个账号正被一次收取占用
    let busy = f.core.lock_mailbox(f.account.id).await;
    let outcome = f.core.set_mail_seen(&[f.id_of("m1")], true).await?;
    assert_eq!(outcome, SeenOutcome { synced: 0, pending: 1, errors: vec![] });
    assert!(f.patches().is_empty());
    assert_eq!(f.cache(), rows(&[("m1", true)]));
    drop(busy);

    f.receive(ReceiveMode::Sync).await?;
    assert_eq!(f.pending(), 0);
    assert!(f.server.lock().unwrap().inbox["m1"]);
    Ok(())
}

#[tokio::test]
async fn 邮件已不在服务器上时放弃回写() -> Result<()> {
    let f = Fixture::new(&[("m1", false), ("m2", false)]);
    f.receive(ReceiveMode::Full).await?;
    f.server.lock().unwrap().inbox.remove("m1");

    let outcome = f.core.set_mail_seen(&[f.id_of("m1")], true).await?;
    assert_eq!(outcome, SeenOutcome::default());
    assert_eq!(f.pending(), 0);
    // 下一次同步把这封已经不存在的邮件从本地清掉
    f.receive(ReceiveMode::Sync).await?;
    assert_eq!(f.cache(), rows(&[("m2", false)]));
    Ok(())
}

#[tokio::test]
async fn 没有写权限时保留待回写且不再逐封尝试() -> Result<()> {
    let f = Fixture::new(&[("m1", false), ("m2", false), ("m3", false)]);
    f.receive(ReceiveMode::Full).await?;
    f.server.lock().unwrap().patch_status = 403;

    let ids = [f.id_of("m1"), f.id_of("m2"), f.id_of("m3")];
    let outcome = f.core.set_mail_seen(&ids, true).await?;
    assert_eq!((outcome.synced, outcome.pending), (0, 3));
    assert_eq!(outcome.errors.len(), 1);
    assert!(outcome.errors[0].contains("Mail.ReadWrite"), "{:?}", outcome.errors);
    // 第一封就被拒绝，后面两封不再发请求
    assert_eq!(f.patches().len(), 1);
    assert_eq!(f.cache(), rows(&[("m1", true), ("m2", true), ("m3", true)]));
    Ok(())
}

#[tokio::test]
async fn 多个账号的邮件分别写回各自的服务器() -> Result<()> {
    let f = Fixture::new(&[("m1", false)]);
    f.receive(ReceiveMode::Full).await?;
    // 第二个账号用同一个假服务器
    let mut second = NewAccount::microsoft("other@outlook.com", None);
    second.channel = Some(Channel::Graph);
    second.state = AccountState::Ok;
    let second_id = f.store.insert_account(&second, &[(SecretKind::RefreshToken, "refresh-2")])?;
    let second = f.core.get_account(second_id)?;
    f.core
        .receive_account_with(&second, ReceiveFolders::Incoming, ReceiveMode::Full, |_| {})
        .await?;

    let all: Vec<i64> = f
        .core
        .mail_list(&MailScope::All, FolderView::All, 0, 200)?
        .items
        .iter()
        .map(|row| row.id)
        .collect();
    assert_eq!(all.len(), 2);
    let outcome = f.core.set_mail_seen(&all, true).await?;
    assert_eq!(outcome, SeenOutcome { synced: 2, pending: 0, errors: vec![] });
    assert_eq!(f.patches().len(), 2);
    Ok(())
}

#[tokio::test]
async fn 增量不下载范围以前的新邮件但本地已有的旧邮件照常对账() -> crate::Result<()> {
    let f = Fixture::new(&[("m1", false)]);
    f.receive(ReceiveMode::Sync).await?;
    {
        let mut server = f.server.lock().unwrap();
        // m1 本地已有、m2 本地没有，两封都是很多年前的；m3 是新邮件
        server.ancient.extend(["m1".to_string(), "m2".to_string()]);
        server.inbox.insert("m1".into(), true);
        server.inbox.insert("m2".into(), false);
        server.inbox.insert("m3".into(), false);
    }
    f.receive(ReceiveMode::Sync).await?;
    // m2 没下载；m1 没被当成服务器上删了，已读状态跟着服务器改
    assert_eq!(f.cache(), [("m1".to_string(), true), ("m3".to_string(), false)]);

    // 改成不限以后，下一次增量把 m2 补上
    let settings = f.core.receive_settings()?;
    f.core.save_receive_settings(ReceiveSettings { history_days: 0, ..settings })?;
    f.receive(ReceiveMode::Sync).await?;
    assert_eq!(f.cache().len(), 3);
    Ok(())
}

#[tokio::test]
async fn 第一次收下来的不算新邮件且全部已读会写回服务器() -> crate::Result<()> {
    let f = Fixture::new(&[("m1", false), ("m2", false)]);
    f.receive(ReceiveMode::Sync).await?;
    assert_eq!(f.core.mail_unread_counts()?.get(&f.account.id), Some(&2));
    assert!(f.core.mail_fresh_counts()?.is_empty(), "第一次收下来的是积压");

    f.server.lock().unwrap().inbox.insert("m3".into(), false);
    f.receive(ReceiveMode::Sync).await?;
    assert_eq!(f.core.mail_fresh_counts()?.get(&f.account.id), Some(&1));

    let (marked, accounts) = f.core.mark_all_read(&MailScope::Accounts { ids: vec![f.account.id] }, FolderView::All)?;
    assert_eq!((marked, accounts.clone()), (3, vec![f.account.id]));
    assert!(f.core.mail_fresh_counts()?.is_empty() && f.core.mail_unread_counts()?.is_empty());
    let outcome = f.core.write_back_seen(&accounts).await?;
    assert_eq!((outcome.synced, outcome.pending), (3, 0));
    assert!(f.server.lock().unwrap().inbox.values().all(|read| *read), "服务器上也都标成已读");
    // 没有未读了再点一次：什么也不做
    assert_eq!(f.core.mark_all_read(&MailScope::All, FolderView::All)?, (0, vec![]));
    Ok(())
}

impl Fixture {
    async fn receive_auto(&self) -> crate::Result<()> {
        self.core.receive_account_auto(&self.account, |_| {}).await
    }
    /// 这一段时间里发给 Graph 的清单请求：（完整清单的次数，只看最新一页的次数）
    fn listing_kinds(&self, before: usize) -> (usize, usize) {
        let calls = self.graph_calls(before);
        let full = calls.iter().filter(|c| c.url.contains("/inbox/messages?$top=1000")).count();
        let newest = calls.iter().filter(|c| c.url.contains("/inbox/messages?$top=50")).count();
        (full, newest)
    }
}

#[tokio::test]
async fn 自动收取最近对过账的邮箱只找新邮件() -> crate::Result<()> {
    let f = Fixture::new(&[("m1", false), ("m2", false)]);
    // 程序刚开：照常对账
    f.receive_auto().await?;
    assert_eq!(f.cache().len(), 2);

    // 服务器上：别处读了 m1、删了 m2、来了 m3
    {
        let mut server = f.server.lock().unwrap();
        server.inbox.insert("m1".into(), true);
        server.inbox.remove("m2");
        server.inbox.insert("m3".into(), false);
    }
    let before = f.http.calls().len();
    f.receive_auto().await?;
    assert_eq!(f.listing_kinds(before), (0, 1), "只看最新一页");
    // 只下载了新邮件；已读和删除这一轮不同步
    assert_eq!(f.cache(), rows(&[("m1", false), ("m2", false), ("m3", false)]));

    // 手动收取照常对账
    let before = f.http.calls().len();
    f.receive(ReceiveMode::Sync).await?;
    assert_eq!(f.listing_kinds(before), (1, 0));
    assert_eq!(f.cache(), rows(&[("m1", true), ("m3", false)]));

    // 隔了很久没对账（或者程序重开过）：自动收取也照常对账
    f.server.lock().unwrap().inbox.remove("m3");
    f.core.reconciled.lock().unwrap().remove(&f.account.id);
    let before = f.http.calls().len();
    f.receive_auto().await?;
    assert_eq!(f.listing_kinds(before), (1, 0));
    assert_eq!(f.cache(), rows(&[("m1", true)]));
    Ok(())
}

#[tokio::test]
async fn 等验证码的收取遇到邮箱正忙时不排队直接跳过() -> crate::Result<()> {
    let f = Fixture::new(&[("m1", false)]);
    // 邮箱正被一次手动收取占着：不排队等它，这一拍直接跳过
    let busy = f.core.lock_mailbox(f.account.id).await;
    let before = f.http.calls().len();
    let mut saved = 0;
    assert!(!f.core.receive_account_watch(&f.account, |n| saved += n).await?);
    assert_eq!((f.http.calls().len(), saved), (before, 0), "一次请求都没发");
    assert_eq!(f.core.get_account(f.account.id)?.last_receive_at, None, "根本没收，不记收取结果");
    drop(busy);

    // 放开以后照常收（本机还没有缓存，走整页带正文的路径）
    assert!(f.core.receive_account_watch(&f.account, |n| saved += n).await?);
    assert_eq!((saved, f.cache().len()), (1, 1));
    // 刚对过账：和自动收取一样只找新邮件
    f.server.lock().unwrap().inbox.insert("m2".into(), false);
    let before = f.http.calls().len();
    assert!(f.core.receive_account_watch(&f.account, |n| saved += n).await?);
    assert_eq!(f.listing_kinds(before), (0, 1));
    assert_eq!((saved, f.cache().len()), (2, 2));
    Ok(())
}

#[tokio::test]
async fn 最新一页全是新邮件时改回照常对账() -> crate::Result<()> {
    let f = Fixture::new(&[("m00", false)]);
    f.receive_auto().await?;
    {
        let mut server = f.server.lock().unwrap();
        for n in 1..=60 {
            server.inbox.insert(format!("n{n:02}"), false);
        }
    }
    let before = f.http.calls().len();
    f.receive_auto().await?;
    // 最新的 50 封都是本地没有的：新邮件可能不止这些，改回照常对账
    assert_eq!(f.listing_kinds(before), (1, 1));
    assert_eq!(f.cache().len(), 61);
    Ok(())
}

#[tokio::test]
async fn 对账助手只在确实没变时才跳过() -> crate::Result<()> {
    let f = Fixture::new(&[("m1", false)]);
    f.receive(ReceiveMode::Sync).await?;
    let account = f.core.get_account(f.account.id)?;
    let source = f.store.mail_locator(f.id_of("m1"))?.source_key.expect("收下来的邮件有来源");
    let folder = "收件箱";
    let now = FolderState { validity: 7, uid_next: Some(9), exists: Some(1), mod_seq: Some(40) };
    let mut hooks = Reconciler { core: &f.core, account: &account, source: &source, history_days: 365, newest_only: false };
    assert!(!hooks.unchanged(folder, &now)?, "没记过就不能跳过");
    hooks.finished(folder, &now)?;
    assert!(hooks.unchanged(folder, &now)?);
    assert_eq!(hooks.new_since(folder, &now)?, None, "照常对账时不只找新邮件");

    // 任何一个数变了都不跳过
    for changed in [
        FolderState { uid_next: Some(10), ..now },
        FolderState { exists: Some(2), ..now },
        FolderState { mod_seq: Some(41), ..now },
        FolderState { validity: 8, ..now },
    ] {
        assert!(!hooks.unchanged(folder, &changed)?, "{changed:?}");
    }
    // 没有 HIGHESTMODSEQ 看不出标记改没改
    let plain = FolderState { mod_seq: None, ..now };
    hooks.finished(folder, &plain)?;
    assert!(!hooks.unchanged(folder, &plain)?);
    hooks.finished(folder, &now)?;

    // "只收最近多少天"改过：要重新对账补范围里缺的
    let mut longer = Reconciler { history_days: 730, ..hooks };
    assert!(!longer.unchanged(folder, &now)?);
    assert_eq!(Reconciler { newest_only: true, ..longer }.new_since(folder, &now)?, None);

    // 只找新邮件：起点是上次的 UIDNEXT；编号空间换过就不作数
    let mut light = Reconciler { core: &f.core, account: &account, source: &source, history_days: 365, newest_only: true };
    assert_eq!(light.new_since(folder, &now)?, Some(9));
    assert_eq!(light.new_since(folder, &FolderState { validity: 8, ..now })?, None);

    // 还有要补收件人的旧缓存：不跳过
    f.store.execute_for_test("UPDATE received_mail SET recipients=NULL")?;
    assert!(!light.unchanged(folder, &now)?);

    // 全量收取以后忘掉，下一轮照常对账
    f.receive(ReceiveMode::Full).await?;
    assert!(f.store.folder_state(account.id, &source, folder)?.is_none());
    Ok(())
}


/// 刷新令牌被微软确认失效的应答（和 `auth::token` 测试里的写法一样）。
const ERR_GRANT: &str = r#"{"error":"invalid_grant","error_description":"AADSTS70008: expired"}"#;

#[tokio::test]
async fn 收取确认令牌失效后标为需要重新授权成功后恢复() -> crate::Result<()> {
    let f = Fixture::new(&[("m1", false)]);
    f.server.lock().unwrap().token_reply = Some((400, ERR_GRANT));
    let error = f.receive(ReceiveMode::Sync).await.unwrap_err();
    assert_eq!(error.code(), "auth", "{error}");
    let account = f.core.get_account(f.account.id)?;
    assert_eq!(account.state, AccountState::AuthRequired);
    assert!(account.last_error.is_some() && account.last_error == account.last_receive_error, "{account:?}");
    assert!(account.last_receive_at.is_some() && account.last_receive_ok_at.is_none());

    // 等验证码这个入口同样会记：先把记录抹掉，再收一次
    f.store.execute_for_test(
        "UPDATE accounts SET state = 'ok', last_error = NULL, last_receive_at = NULL, last_receive_error = NULL",
    )?;
    assert!(f.core.receive_account_watch(&f.account, |_| {}).await.is_err());
    let account = f.core.get_account(f.account.id)?;
    assert_eq!(account.state, AccountState::AuthRequired);
    assert!(account.last_receive_at.is_some() && account.last_receive_error.is_some());

    // 令牌又能换了：自动收取成功一次就恢复可用
    f.server.lock().unwrap().token_reply = None;
    f.core.receive_account_auto(&f.account, |_| {}).await?;
    let account = f.core.get_account(f.account.id)?;
    assert_eq!((account.state, account.last_error.as_deref()), (AccountState::Ok, None));
    assert_eq!(account.last_receive_error, None);
    assert!(account.last_receive_ok_at.is_some() && account.last_receive_ok_at == account.last_receive_at);
    Ok(())
}

#[tokio::test]
async fn 收取被拒或网络失败只记原因不改状态() -> crate::Result<()> {
    let f = Fixture::new(&[("m1", false)]);
    f.receive(ReceiveMode::Sync).await?;
    let ok_at = f.core.get_account(f.account.id)?.last_receive_ok_at;
    assert!(ok_at.is_some());

    // Graph 拒绝访问（403）：可能只是缺权限，不能断定凭据失效
    f.server.lock().unwrap().inbox_status = Some(403);
    let error = f.receive(ReceiveMode::Sync).await.unwrap_err();
    assert_eq!(error.code(), "auth", "{error}");
    let account = f.core.get_account(f.account.id)?;
    assert_eq!((account.state, account.last_error.as_deref()), (AccountState::Ok, None));
    assert!(account.last_receive_error.as_deref().is_some_and(|m| m.contains("Graph")), "{account:?}");
    assert_eq!(account.last_receive_ok_at, ok_at);

    // 微软服务暂时出错：算网络错误，同样不改状态
    {
        let mut server = f.server.lock().unwrap();
        server.inbox_status = None;
        server.fail_junk = true;
    }
    let error = f.receive(ReceiveMode::Sync).await.unwrap_err();
    assert_eq!(error.code(), "network", "{error}");
    let account = f.core.get_account(f.account.id)?;
    assert_eq!((account.state, account.last_error.as_deref()), (AccountState::Ok, None));
    assert_eq!(account.last_receive_error.as_deref(), Some(error.to_string().as_str()));
    assert_eq!(account.last_receive_ok_at, ok_at);
    Ok(())
}
