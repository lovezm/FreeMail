//! 新邮件转发在服务层的行为：收取时入队、后台发送、只发一次、重试、测试消息、代理。
//! 邮箱服务器和转发目标都由 `sync_tests` 里的假服务器扮演（转发目标是 `HOOKS` 开头的地址）。
use super::receiving::sync_tests::{Fixture, HOOKS};
use super::*;
use crate::forward::{ForwardFormat, ForwardRuleInput, ForwardScope};
use crate::http::fake::Call;
use crate::receive::{FetchedMail, FolderKind, ReceiveMode};
use crate::store::forward::PENDING_TTL_MS;

const SECRET: &str = "example-secret-77";
/// 指向假转发目标的企业微信格式地址
const WECOM_HOOK: &str = "https://hooks.example.com/wecom?key=example-key-0001";

fn hook_rule(name: &str, scope: ForwardScope) -> ForwardRuleInput {
    ForwardRuleInput {
        name: name.into(),
        enabled: true,
        scope,
        conditions: Default::default(),
        format: ForwardFormat::Json,
        target: Some(format!("{HOOKS}in?token={SECRET}")),
        proxy_id: None,
    }
}

fn hook_calls(f: &Fixture) -> Vec<Call> {
    f.http.calls().into_iter().filter(|call| call.url.starts_with(HOOKS)).collect()
}

fn states(f: &Fixture) -> Vec<(i64, String)> {
    f.store.forward_states_for_test()
}

fn last(f: &Fixture, id: i64) -> crate::forward::ForwardResult {
    f.core.forward_rules().unwrap().into_iter().find(|rule| rule.id == id).unwrap().last.expect("应有最近一次结果")
}

/// Graph 的邮件时间写法，`hours` 小时以前。
fn hours_ago(hours: i64) -> String {
    chrono::DateTime::from_timestamp_millis(crate::model::now_ms() - hours * 3_600_000)
        .unwrap()
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

/// 来一封新邮件，收一次。
async fn arrive(f: &Fixture, id: &str) {
    f.server.lock().unwrap().inbox.insert(id.into(), false);
    f.receive(ReceiveMode::Sync).await.unwrap();
}

fn fetched(folder: &str, kind: FolderKind, uid: &str, received_at: i64) -> FetchedMail {
    FetchedMail {
        folder: folder.into(),
        kind,
        remote_id: uid.into(),
        subject: "同一封邮件".into(),
        sender: "sender@example.com".into(),
        recipients: vec![],
        received_at,
        seen: false,
        body: "你的验证码是 482913，10 分钟内有效。".into(),
        html: None,
        complete: true,
        inline_images: vec![],
        attachments: None,
    }
}

/// 把这些邮件当作一轮收取存下来，再走入队。
fn round(f: &Fixture, messages: Vec<FetchedMail>, source: &str) {
    let account = f.core.get_account(f.account.id).unwrap();
    let watch = f.core.forward_watch(account.id).unwrap();
    f.store.save_mail_page(&account, "r", source, &messages).unwrap();
    f.core.queue_forwards(account.id, watch);
}

#[tokio::test]
async fn 首次收取不转发之后新到的只转发一次() -> Result<()> {
    let f = Fixture::new(&[("m1", false)]);
    let rule = f.core.forward_rule_save(None, hook_rule("全部", ForwardScope::All))?;
    f.receive(ReceiveMode::Sync).await?;
    assert_eq!(states(&f), [(rule.id, "dropped".to_string())], "第一次收下来的是积压，只记下指纹不转发");
    assert_eq!(f.core.forward_dispatch().await?, 0);

    arrive(&f, "m2").await;
    assert_eq!(states(&f), [(rule.id, "dropped".to_string()), (rule.id, "pending".to_string())]);
    let progress = f.core.forward_progress();
    assert_eq!(f.core.forward_dispatch().await?, 1);
    assert!(tokio::time::timeout(Duration::from_millis(5), progress.notified()).await.is_ok(), "发完一条就叫醒界面刷新");
    let calls = hook_calls(&f);
    assert_eq!(calls.len(), 1);
    let call = &calls[0];
    assert_eq!((call.method, call.bearer.as_deref()), ("POST", None));
    assert_eq!(call.url, format!("{HOOKS}in?token={SECRET}"));
    let body = call.json.as_ref().unwrap();
    assert_eq!((body["subject"].as_str(), body["mailbox"].as_str(), body["test"].as_bool()), (Some("主题 m2"), Some("me@outlook.com"), Some(false)));
    assert_eq!(body["sender"], "发件人 <sender@example.com>");
    assert_eq!(states(&f), [(rule.id, "dropped".to_string()), (rule.id, "sent".to_string())]);
    let result = last(&f, rule.id);
    assert!(result.ok && !result.test && result.http == Some(200) && result.attempts == 1, "{result:?}");

    // 再收一次、再发一次：都不会再发
    f.receive(ReceiveMode::Sync).await?;
    f.receive(ReceiveMode::Full).await?;
    assert_eq!(f.core.forward_dispatch().await?, 0);
    assert_eq!(hook_calls(&f).len(), 1);
    Ok(())
}

#[tokio::test]
async fn 收取时不发请求只入队() -> Result<()> {
    let f = Fixture::new(&[("m1", false)]);
    f.core.forward_rule_save(None, hook_rule("全部", ForwardScope::All))?;
    f.receive(ReceiveMode::Sync).await?;
    let signal = f.core.forward_signal();
    assert!(tokio::time::timeout(Duration::from_millis(5), signal.notified()).await.is_err(), "第一次收取只记积压，没有要发的");

    arrive(&f, "m2").await;
    assert!(hook_calls(&f).is_empty(), "收取过程中不该发转发");
    assert_eq!(states(&f).iter().filter(|(_, state)| state == "pending").count(), 1);
    assert!(tokio::time::timeout(Duration::from_millis(100), signal.notified()).await.is_ok(), "入队后要叫醒发送任务");
    Ok(())
}

#[tokio::test]
async fn 补收的老邮件已发送停用的规则范围外的邮箱都不转发() -> Result<()> {
    let f = Fixture::new(&[("m1", false)]);
    f.receive(ReceiveMode::Sync).await?;
    let other = f.store.insert_account(&NewAccount::microsoft("other@example.com", None), &[])?;
    let group = f.core.create_group("别的组")?.id;
    let mut disabled = hook_rule("停用的", ForwardScope::All);
    disabled.enabled = false;
    f.core.forward_rule_save(None, disabled)?;
    f.core.forward_rule_save(None, hook_rule("别的邮箱", ForwardScope::Accounts { ids: vec![other] }))?;
    f.core.forward_rule_save(None, hook_rule("别的组", ForwardScope::Groups { ids: vec![group] }))?;
    let mut by_subject = hook_rule("早就建好的", ForwardScope::All);
    by_subject.conditions.subject = "主题 new, 主题 old, 主题 earlier".into();
    let all = f.core.forward_rule_save(None, by_subject)?;
    // 这条规则十天前就建好了：三天前的邮件挡掉它的只有"一天以内"这一条
    f.store.execute_for_test(&format!("UPDATE forward_rules SET created_at = created_at - 864000000 WHERE id = {}", all.id))?;
    let mut fresh_rule = hook_rule("刚建的", ForwardScope::All);
    fresh_rule.conditions.subject = "主题 earlier".into();
    f.core.forward_rule_save(None, fresh_rule)?;

    {
        let mut server = f.server.lock().unwrap();
        // 补收下来的老邮件（比如把"只收最近"改长了）：三天前的
        server.stamps.insert("old".into(), hours_ago(72));
        // 两小时前到的：在"早就建好的"规则之后，在"刚建的"规则之前
        server.stamps.insert("earlier".into(), hours_ago(2));
        server.inbox.extend([("old".to_string(), false), ("earlier".to_string(), false), ("new".to_string(), false), ("other".to_string(), false)]);
    }
    f.receive(ReceiveMode::Sync).await?;
    let pending = (all.id, "pending".to_string());
    assert_eq!(states(&f), [pending.clone(), pending], "只有早就建好的规则转发新到的和两小时前的，三天前的不转发");

    // 已发送的不转发：直接存一封已发送的新邮件
    round(&f, vec![fetched("Sent", FolderKind::Sent, "s1", crate::model::now_ms())], "fixture");
    assert_eq!(states(&f).len(), 2);
    Ok(())
}

#[tokio::test]
async fn 邮件换了文件夹重新入库也不重发() -> Result<()> {
    let f = Fixture::new(&[("m1", false)]);
    f.receive(ReceiveMode::Sync).await?;
    let mut only = hook_rule("只要验证码", ForwardScope::Accounts { ids: vec![f.account.id] });
    only.conditions.verification_only = true;
    let rule = f.core.forward_rule_save(None, only)?;
    let now = crate::model::now_ms();

    round(&f, vec![fetched("INBOX", FolderKind::Inbox, "u1", now)], "source-a");
    assert_eq!(states(&f).len(), 1);
    assert_eq!(f.core.forward_dispatch().await?, 1);
    assert_eq!(hook_calls(&f)[0].json.as_ref().unwrap()["code"], "482913");

    // 挪到垃圾箱（新的行号）、换了服务器标识重新入库：都还是同一封
    round(&f, vec![fetched("Junk", FolderKind::Junk, "u9", now)], "source-a");
    round(&f, vec![fetched("INBOX", FolderKind::Inbox, "u1", now)], "source-b");
    assert_eq!(states(&f), [(rule.id, "sent".to_string())]);
    assert_eq!(f.core.forward_dispatch().await?, 0);
    assert_eq!(hook_calls(&f).len(), 1);
    Ok(())
}

#[tokio::test]
async fn 第一次收取的积压以后挪了文件夹也不转发() -> Result<()> {
    let f = Fixture::new(&[]);
    let rule = f.core.forward_rule_save(None, hook_rule("全部", ForwardScope::All))?;
    let now = crate::model::now_ms();
    // 第一次收取：这个邮箱还没收取成功过，收下来的都是积压
    round(&f, vec![fetched("Junk", FolderKind::Junk, "u1", now)], "source-a");
    assert_eq!(states(&f), [(rule.id, "dropped".to_string())]);
    f.store.start_counting_fresh(f.account.id)?;
    // 用户在网页版点了"不是垃圾邮件"：挪回收件箱，以新的行号重新入库
    round(&f, vec![fetched("INBOX", FolderKind::Inbox, "u9", now)], "source-a");
    assert_eq!(states(&f), [(rule.id, "dropped".to_string())]);
    assert_eq!(f.core.forward_dispatch().await?, 0);
    assert!(hook_calls(&f).is_empty());
    // 真正新到的照常转发
    round(&f, vec![FetchedMail { subject: "新到的".into(), ..fetched("INBOX", FolderKind::Inbox, "u10", now) }], "source-a");
    assert_eq!(f.core.forward_dispatch().await?, 1);
    Ok(())
}

#[tokio::test]
async fn 收取途中程序退出时已存下的新邮件下一轮补上() -> Result<()> {
    let f = Fixture::new(&[("m1", false)]);
    f.receive(ReceiveMode::Sync).await?;
    let rule = f.core.forward_rule_save(None, hook_rule("全部", ForwardScope::All))?;
    let account = f.core.get_account(f.account.id)?;
    let now = crate::model::now_ms();
    // 这一轮开始收取，存下了一封新邮件，然后程序退出了：没走到入队
    assert!(f.core.forward_watch(account.id).is_some());
    f.store.save_mail_page(&account, "r", "source-a", &[fetched("INBOX", FolderKind::Inbox, "u1", now)])?;
    assert!(states(&f).is_empty());

    // 下一轮从上次留下的起点算起，被打断那一轮存下的也算新到的
    round(&f, vec![FetchedMail { subject: "下一轮的".into(), ..fetched("INBOX", FolderKind::Inbox, "u2", now) }], "source-a");
    assert_eq!(states(&f), [(rule.id, "pending".to_string()), (rule.id, "pending".to_string())]);
    assert_eq!(f.core.forward_dispatch().await?, 2);
    // 起点用过就清掉：再来一轮不会把它们再算一遍
    round(&f, vec![], "source-a");
    assert_eq!(states(&f).len(), 2);
    assert_eq!(hook_calls(&f).len(), 2);
    Ok(())
}

#[tokio::test]
async fn 只在确定对方没收下时重试一次() -> Result<()> {
    let f = Fixture::new(&[("m1", false)]);
    f.receive(ReceiveMode::Sync).await?;
    let rule = f.core.forward_rule_save(None, hook_rule("全部", ForwardScope::All))?;
    let send = |id: &'static str, replies: Vec<(u16, String)>| {
        let f = &f;
        async move {
            f.server.lock().unwrap().hook_replies.extend(replies);
            arrive(f, id).await;
            f.core.forward_dispatch().await.unwrap();
            last(f, rule.id)
        }
    };

    // 500：说不准对方处理了没有，不重发。摘要里没有密钥
    let result = send("m2", vec![(500, format!("internal error for token={SECRET}\r\n"))]).await;
    assert!(!result.ok && result.http == Some(500) && result.attempts == 1, "{result:?}");
    let detail = result.detail.unwrap();
    assert!(!detail.contains(SECRET) && detail.contains("****"), "{detail}");
    assert_eq!(hook_calls(&f).len(), 1);
    assert_eq!(states(&f), [(rule.id, "failed".to_string())]);

    // 两次 503：对方明说暂时不可用，重试一次后仍失败
    let busy = (503, format!(r#"{{"message":"upstream rejected token {SECRET}"}}"#));
    let result = send("m3", vec![busy.clone(), busy]).await;
    assert!(!result.ok && result.http == Some(503) && result.attempts == 2, "{result:?}");
    assert!(!result.detail.unwrap().contains(SECRET));
    assert_eq!(hook_calls(&f).len(), 3);

    // 400 是配置问题，502、504 说不准，都不重试
    let result = send("m4", vec![(400, r#"{"error":"bad payload"}"#.into())]).await;
    assert!(!result.ok && result.http == Some(400) && result.attempts == 1 && result.detail.as_deref() == Some("bad payload"), "{result:?}");
    assert_eq!(send("m5", vec![(502, String::new())]).await.attempts, 1);
    assert_eq!(send("m6", vec![(504, String::new())]).await.attempts, 1);
    assert_eq!(hook_calls(&f).len(), 6);

    // 503 后成功；429 按对方说的时间重试
    let result = send("m7", vec![(503, String::new()), (200, String::new())]).await;
    assert!(result.ok && result.attempts == 2 && result.detail.is_none(), "{result:?}");
    let result = send("m8", vec![(429, r#"{"parameters":{"retry_after":1}}"#.into()), (200, String::new())]).await;
    assert!(result.ok && result.attempts == 2, "{result:?}");
    assert_eq!(hook_calls(&f).len(), 10);

    // 没连上：肯定没发出去，再试一次
    let result = send("m9", vec![(0, String::new()), (200, String::new())]).await;
    assert!(result.ok && result.attempts == 2, "{result:?}");
    // 发出去以后连接断了：可能已经送到，不重发
    let result = send("m10", vec![(1, String::new())]).await;
    assert!(!result.ok && result.attempts == 1 && result.http.is_none(), "{result:?}");
    assert!(result.detail.as_deref().is_some_and(|detail| detail.contains("没有重发")), "{result:?}");
    assert_eq!(hook_calls(&f).len(), 13);

    assert_eq!(f.core.forward_dispatch().await?, 0);
    assert_eq!(hook_calls(&f).len(), 13, "失败的那几封不会再发");
    Ok(())
}

#[tokio::test]
async fn 企业微信超频时等一会儿再发一次() -> Result<()> {
    let f = Fixture::new(&[("m1", false)]);
    f.receive(ReceiveMode::Sync).await?;
    let mut input = hook_rule("企业微信", ForwardScope::All);
    input.format = ForwardFormat::Wecom;
    input.target = Some(WECOM_HOOK.into());
    let rule = f.core.forward_rule_save(None, input)?;
    f.server.lock().unwrap().hook_replies.extend([
        (200, r#"{"errcode":45009,"errmsg":"api freq out of limit"}"#.into()),
        (200, r#"{"errcode":0,"errmsg":"ok"}"#.into()),
    ]);
    arrive(&f, "m2").await;
    f.core.forward_dispatch().await?;
    let result = last(&f, rule.id);
    assert!(result.ok && result.attempts == 2, "{result:?}");

    // 别的错误码是配置问题，不重试
    f.server.lock().unwrap().hook_replies.push_back((200, r#"{"errcode":93000,"errmsg":"invalid webhook url"}"#.into()));
    arrive(&f, "m3").await;
    f.core.forward_dispatch().await?;
    let result = last(&f, rule.id);
    assert!(!result.ok && result.attempts == 1 && result.detail.as_deref().is_some_and(|d| d.contains("93000")), "{result:?}");
    Ok(())
}

#[tokio::test]
async fn 发往同一个机器人的消息不论哪条规则都隔开() -> Result<()> {
    let f = Fixture::new(&[("m1", false)]);
    f.receive(ReceiveMode::Sync).await?;
    let mut input = hook_rule("甲", ForwardScope::All);
    input.format = ForwardFormat::Wecom;
    input.target = Some(WECOM_HOOK.into());
    f.core.forward_rule_save(None, input.clone())?;
    f.core.forward_rule_save(None, ForwardRuleInput { name: "乙".into(), ..input.clone() })?;
    f.server.lock().unwrap().hook_replies.extend((0..3).map(|_| (200, r#"{"errcode":0}"#.to_string())));
    arrive(&f, "m2").await;
    let started = tokio::time::Instant::now();
    assert_eq!(f.core.forward_dispatch().await?, 2);
    // 两条规则同时在发，指向同一个机器人：第二条要等 3 秒（测试里是 30 毫秒）
    assert!(started.elapsed() >= Duration::from_millis(30), "{:?}", started.elapsed());
    // 紧接着的测试消息也要排在后面
    let (result, recorded) = f.core.forward_test(None, input).await?;
    assert!(result.ok && !recorded, "{result:?}");
    assert!(started.elapsed() >= Duration::from_millis(60), "{:?}", started.elapsed());
    assert_eq!(hook_calls(&f).len(), 3);
    Ok(())
}

#[tokio::test]
async fn 收取中途失败时已入库的新邮件照样转发() -> Result<()> {
    let f = Fixture::new(&[("m1", false)]);
    f.receive(ReceiveMode::Sync).await?;
    let rule = f.core.forward_rule_save(None, hook_rule("全部", ForwardScope::All))?;
    {
        let mut server = f.server.lock().unwrap();
        server.inbox.insert("m2".into(), false);
        server.fail_junk = true;
    }
    assert!(f.receive(ReceiveMode::Sync).await.is_err(), "垃圾箱失败，这一轮算失败");
    assert!(f.cache().iter().any(|(id, _)| id == "m2"), "收件箱的新邮件已经存下");
    assert_eq!(states(&f), [(rule.id, "pending".to_string())]);
    f.server.lock().unwrap().fail_junk = false;
    f.receive(ReceiveMode::Sync).await?;
    assert_eq!(f.core.forward_dispatch().await?, 1);
    assert_eq!(hook_calls(&f).len(), 1);
    Ok(())
}

#[tokio::test]
async fn 等着发的时候规则停用或邮件删了就不发() -> Result<()> {
    let f = Fixture::new(&[("m1", false)]);
    f.receive(ReceiveMode::Sync).await?;
    let mut first = hook_rule("会停用", ForwardScope::All);
    first.conditions.subject = "主题 m2".into();
    let paused = f.core.forward_rule_save(None, first)?;
    let mut second = hook_rule("邮件会删", ForwardScope::All);
    second.conditions.subject = "主题 m3".into();
    let kept = f.core.forward_rule_save(None, second)?;
    f.server.lock().unwrap().inbox.insert("m2".into(), false);
    arrive(&f, "m3").await;
    assert_eq!(states(&f).len(), 2);
    f.core.forward_rule_set_enabled(paused.id, false)?;
    f.core.delete_mail_local(f.id_of("m3")).await?;
    assert_eq!(f.core.forward_dispatch().await?, 2);
    assert!(hook_calls(&f).is_empty());
    assert_eq!(states(&f), [(paused.id, "dropped".to_string()), (kept.id, "dropped".to_string())]);
    Ok(())
}

#[tokio::test]
async fn 等着发的时候改了范围或条件就不发() -> Result<()> {
    let f = Fixture::new(&[("m1", false)]);
    f.receive(ReceiveMode::Sync).await?;
    let other = f.store.insert_account(&NewAccount::microsoft("other@example.com", None), &[])?;
    let narrowed = f.core.forward_rule_save(None, hook_rule("会缩小范围", ForwardScope::Accounts { ids: vec![f.account.id] }))?;
    let tightened = f.core.forward_rule_save(None, hook_rule("会收紧条件", ForwardScope::All))?;
    let kept = f.core.forward_rule_save(None, hook_rule("不动的", ForwardScope::All))?;
    arrive(&f, "m2").await;
    assert_eq!(states(&f).len(), 3);

    let mut keep = hook_rule("会缩小范围", ForwardScope::Accounts { ids: vec![other] });
    keep.target = None;
    f.core.forward_rule_save(Some(narrowed.id), keep)?;
    let mut only = hook_rule("会收紧条件", ForwardScope::All);
    only.target = None;
    only.conditions.verification_only = true;
    f.core.forward_rule_save(Some(tightened.id), only)?;

    assert_eq!(f.core.forward_dispatch().await?, 3);
    assert_eq!(hook_calls(&f).len(), 1, "只有没改的那条发了");
    assert_eq!(
        states(&f),
        [(narrowed.id, "dropped".to_string()), (tightened.id, "dropped".to_string()), (kept.id, "sent".to_string())]
    );
    Ok(())
}

#[tokio::test]
async fn 轮到时已经等了一小时以上的不发() -> Result<()> {
    let f = Fixture::new(&[("m1", false)]);
    f.receive(ReceiveMode::Sync).await?;
    let rule = f.core.forward_rule_save(None, hook_rule("全部", ForwardScope::All))?;
    arrive(&f, "m2").await;
    arrive(&f, "m3").await;
    // 两封都还差一点就满一小时；第一封让对方说等 30 秒（测试里 300 毫秒）再发，轮到第二封时就过了
    let now = crate::model::now_ms();
    for (remote, margin) in [("m2", 50), ("m3", 100)] {
        f.store.execute_for_test(&format!(
            "UPDATE forward_deliveries SET created_at = {} WHERE mail_id = {}",
            now - PENDING_TTL_MS + margin,
            f.id_of(remote)
        ))?;
    }
    f.server.lock().unwrap().hook_replies.extend([(429, r#"{"parameters":{"retry_after":30}}"#.into()), (200, String::new())]);
    assert_eq!(f.core.forward_dispatch().await?, 2);
    assert_eq!(hook_calls(&f).len(), 2, "第二封没有发");
    assert_eq!(states(&f), [(rule.id, "sent".to_string()), (rule.id, "expired".to_string())]);
    let listed = f.core.forward_rules()?.into_iter().find(|item| item.id == rule.id).unwrap();
    assert_eq!(listed.expired_recent, 1, "列表上提示有一封等太久没发");
    Ok(())
}

#[tokio::test]
async fn 测试消息用未保存的表单编辑时留空用已保存的地址() -> Result<()> {
    let f = Fixture::new(&[("m1", false)]);
    // 还没保存的表单
    let (result, recorded) = f.core.forward_test(None, hook_rule("  ", ForwardScope::All)).await?;
    assert!(result.ok && result.test && result.attempts == 1 && !recorded, "{result:?}");
    let body = hook_calls(&f)[0].json.clone().unwrap();
    assert_eq!((body["test"].as_bool(), body["rule"].as_str(), body["mailbox"].as_str()), (Some(true), Some("未命名规则"), Some("me@outlook.com")));
    assert_eq!((body["code"].as_str(), body["sender"].as_str()), (Some("123456"), Some("FreeMail <test@example.com>")));
    let mut blank = hook_rule("没地址", ForwardScope::All);
    blank.target = None;
    assert!(matches!(f.core.forward_test(None, blank.clone()).await, Err(Error::Invalid(_))));
    let mut bad = hook_rule("坏地址", ForwardScope::All);
    bad.target = Some("ftp://hooks.example.com/".into());
    assert!(matches!(f.core.forward_test(None, bad).await, Err(Error::Invalid(_))));
    assert!(f.core.forward_rules()?.is_empty(), "测试不存规则");

    // 编辑已保存的规则：地址留空就用保存的那个，结果记在规则上
    let rule = f.core.forward_rule_save(None, hook_rule("已保存", ForwardScope::All))?;
    f.server.lock().unwrap().hook_replies.push_back((400, r#"{"error":"nope"}"#.into()));
    let (failed, recorded) = f.core.forward_test(Some(rule.id), blank.clone()).await?;
    assert!(!failed.ok && failed.test && failed.http == Some(400) && recorded, "发送失败不算出错：{failed:?}");
    assert_eq!(last(&f, rule.id), failed);
    assert_eq!(hook_calls(&f).last().unwrap().url, format!("{HOOKS}in?token={SECRET}"));

    // 填了还没保存的新地址：结果只给编辑页看，不记到规则上，规则的最近结果还是原来那条
    f.server.lock().unwrap().hook_replies.push_back((500, String::new()));
    let mut other = blank.clone();
    other.target = Some(format!("{HOOKS}other"));
    let (result, recorded) = f.core.forward_test(Some(rule.id), other).await?;
    assert!(!result.ok && !recorded, "{result:?}");
    assert_eq!(last(&f, rule.id), failed);
    // 改了格式或代理也一样
    let mut wecom = blank.clone();
    wecom.format = ForwardFormat::Wecom;
    wecom.target = Some(WECOM_HOOK.into());
    assert!(!f.core.forward_test(Some(rule.id), wecom).await?.1);
    let mut proxied = blank.clone();
    proxied.proxy_id = Some(42);
    let (gone, recorded) = f.core.forward_test(Some(rule.id), proxied).await?;
    assert!(!gone.ok && gone.attempts == 0 && !recorded, "{gone:?}");
    assert_eq!(last(&f, rule.id), failed);
    // 把已保存的地址原样再填一遍：和保存的一样，照样记
    let mut same = blank;
    same.target = Some(format!(" {HOOKS}in?token={SECRET} "));
    let (passed, recorded) = f.core.forward_test(Some(rule.id), same).await?;
    assert!(passed.ok && recorded);
    assert_eq!(last(&f, rule.id), passed);
    Ok(())
}

/// 一个假的 HTTP 代理：记下收到的请求行，回 200。返回端口、记录和它的任务。
async fn http_proxy() -> (u16, Arc<std::sync::Mutex<Vec<String>>>, tokio::task::JoinHandle<()>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    let task = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                match socket.read_u8().await {
                    Ok(byte) => head.push(byte),
                    Err(_) => break,
                }
            }
            let first = String::from_utf8_lossy(&head).lines().next().unwrap_or_default().to_owned();
            log.lock().unwrap().push(first);
            let _ = socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
        }
    });
    (port, seen, task)
}

#[tokio::test]
async fn 规则指定的代理经代理发出代理不通时报错且不直连() -> Result<()> {
    use crate::proxy::ProxyScheme;
    let http: Arc<dyn crate::http::HttpClient> = Arc::new(crate::http::ReqwestClient::new()?);
    let core = Core::with_parts(Arc::new(crate::store::tests::memory_store()), http, Arc::new(crate::probe::tests::FakeTester::default()));
    // 转发目标：只数有没有人直接连进来
    let target = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let target_port = target.local_addr().unwrap().port();
    let direct = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = direct.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = target.accept().await {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            drop(socket);
        }
    });
    let (proxy_port, seen, proxy_task) = http_proxy().await;
    core.proxy_import(&format!("http://127.0.0.1:{proxy_port}"), ProxyScheme::Http, false)?;
    let proxy_id = core.proxy_list()?[0].id;

    let mut input = hook_rule("经代理", ForwardScope::All);
    input.target = Some(format!("http://127.0.0.1:{target_port}/hook"));
    input.proxy_id = Some(proxy_id);
    let rule = core.forward_rule_save(None, input.clone())?;
    let mut keep = input.clone();
    keep.target = None;

    let (passed, _) = core.forward_test(Some(rule.id), keep.clone()).await?;
    assert!(passed.ok, "{passed:?}");
    assert_eq!(*seen.lock().unwrap(), [format!("POST http://127.0.0.1:{target_port}/hook HTTP/1.1")]);
    assert_eq!(direct.load(std::sync::atomic::Ordering::SeqCst), 0, "经代理发的，目标不该被直接连");

    // 代理关了：失败，不改走直连
    proxy_task.abort();
    let _ = proxy_task.await;
    let (refused, _) = core.forward_test(Some(rule.id), keep.clone()).await?;
    assert!(!refused.ok && refused.attempts == 2, "连不上代理算没发出去，重试一次：{refused:?}");
    assert!(refused.detail.as_deref().is_some_and(|detail| detail.starts_with("经代理发送失败")), "{refused:?}");
    assert_eq!(direct.load(std::sync::atomic::Ordering::SeqCst), 0);

    // 指定的代理已经不在了：不发
    keep.proxy_id = Some(proxy_id + 100);
    let (gone, _) = core.forward_test(None, ForwardRuleInput { target: input.target.clone(), ..keep }).await?;
    assert!(!gone.ok && gone.attempts == 0 && gone.detail.as_deref().is_some_and(|d| d.contains("指定的代理已不存在")), "{gone:?}");
    assert_eq!(direct.load(std::sync::atomic::Ordering::SeqCst), 0);
    Ok(())
}
