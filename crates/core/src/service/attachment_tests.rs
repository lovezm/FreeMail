//! 附件在服务层：清单补全、单个保存、全部保存、取到临时文件、补内嵌图片。
//! 邮箱是 `sync_tests.rs` 里的假 Graph 服务器，附件表和内容可以在测试里改。
use super::receiving::ReceiveRoute;
use super::receiving::sync_tests::Fixture;
use super::*;
use crate::attachment::{AttachmentInfo, AttachmentKind, DownloadControl, DownloadProgress, DownloadStage, Manifest};
use crate::receive::{FetchedMail, FolderKind, FolderView, InlineImage, MailScope, ReceiveMode};
use base64::Engine;
use std::sync::atomic::AtomicBool;

const XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

fn file(id: &str, name: &str, mime: &str, size: u64) -> serde_json::Value {
    serde_json::json!({"id": id, "@odata.type": "#microsoft.graph.fileAttachment", "name": name, "contentType": mime, "size": size, "isInline": false})
}

/// m1 带三个附件（第三个在服务器上取不到），m2 没有附件。
fn fixture() -> Fixture {
    let f = Fixture::new(&[("m1", false), ("m2", false)]);
    {
        let mut server = f.server.lock().unwrap();
        server.attachments.insert(
            "m1".into(),
            vec![file("a1", "报告.pdf", "application/pdf", 11), file("a2", "数据.xlsx", XLSX, 5), file("a3", "坏的.bin", "application/octet-stream", 3)],
        );
        server.contents.insert("a1".into(), b"PDF-content".to_vec());
        server.contents.insert("a2".into(), b"sheet".to_vec());
    }
    f
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

/// 取消开关、进度记录和用它们拼成的控制。
struct Control {
    cancel: AtomicBool,
    seen: Vec<DownloadProgress>,
}

impl Control {
    fn new() -> Self {
        Self { cancel: AtomicBool::new(false), seen: Vec::new() }
    }
}

macro_rules! ctl {
    ($c:expr) => {{
        let seen = &mut $c.seen;
        let record = move |p: DownloadProgress| seen.push(p);
        (&$c.cancel, record)
    }};
}

#[tokio::test]
async fn 收取时列好清单而清单未知时联网补一次() -> Result<()> {
    let f = fixture();
    f.receive(ReceiveMode::Full).await?;
    let m1 = f.id_of("m1");
    let rows = f.core.mail_list(&MailScope::All, FolderView::All, 0, 10)?.items;
    let count = |id: i64| rows.iter().find(|r| r.id == id).unwrap().attachment_count;
    assert_eq!(count(m1), Some(3));
    assert_eq!(count(f.id_of("m2")), None, "接口没说有没有附件的邮件：还不知道");
    let list = f.core.mail_attachments(m1).await?;
    assert_eq!((list.state, list.count, list.filled), (ListState::Known, 3, false));
    assert_eq!(list.items.iter().map(|i| i.file_name.as_str()).collect::<Vec<_>>(), ["报告.pdf", "数据.xlsx", "坏的.bin"]);

    // 升级前的旧缓存：清单未知，打开时联网补一次，第二次不再访问网络
    f.store.execute_for_test(&format!("UPDATE received_mail SET attachment_count=NULL, attachments=NULL WHERE id={m1}"))?;
    assert!(f.core.cached_attachments(m1)?.is_none());
    let before = f.http.calls().len();
    let filled = f.core.mail_attachments(m1).await?;
    assert!(filled.filled && filled.items.len() == 3);
    let calls: Vec<_> = f.http.calls().into_iter().skip(before).filter(|c| c.form.is_empty()).collect();
    assert_eq!(calls.len(), 1, "只列一次附件");
    assert!(calls[0].url.contains("/me/messages/m1/attachments?"));
    let before = f.http.calls().len();
    assert!(!f.core.mail_attachments(m1).await?.filled);
    assert_eq!(f.http.calls().len(), before);
    assert_eq!(f.core.mail_list(&MailScope::All, FolderView::All, 0, 10)?.items.iter().find(|r| r.id == m1).unwrap().attachment_count, Some(3));
    Ok(())
}

#[tokio::test]
async fn 旧版缓存和收取来源变了时不去猜() -> Result<()> {
    let f = fixture();
    f.receive(ReceiveMode::Full).await?;
    let m1 = f.id_of("m1");
    f.store.execute_for_test(&format!("UPDATE received_mail SET source_key=NULL WHERE id={m1}"))?;
    assert_eq!(f.core.mail_attachments(m1).await?.state, ListState::Legacy);
    let mut c = Control::new();
    let (cancel, mut record) = ctl!(c);
    let dir = tempfile::tempdir()?;
    let mut control = DownloadControl { cancel, progress: &mut record };
    assert!(matches!(f.core.save_attachment(m1, "a1", &dir.path().join("x.pdf"), &mut control).await, Err(Error::Invalid(_))));

    // 来源（服务器、登录名、通道）变了的缓存：报错，不发请求
    let manifest = f.core.store.attachment_state(f.id_of("m2"))?;
    assert_eq!(manifest, crate::store::AttachmentState::Unknown);
    let other = FetchedMail {
        folder: "收件箱".into(),
        kind: FolderKind::Inbox,
        remote_id: "elsewhere".into(),
        subject: "另一处".into(),
        sender: String::new(),
        recipients: vec![],
        received_at: 1,
        seen: true,
        body: "正文".into(),
        html: None,
        complete: true,
        inline_images: vec![],
        attachments: None,
    };
    f.store.save_mail_page(&f.account, "r", "different-endpoint", &[other])?;
    let before = f.http.calls().len();
    let error = f.core.mail_attachments(f.id_of("elsewhere")).await.unwrap_err();
    assert!(error.to_string().contains("已变化"), "{error}");
    assert_eq!(f.http.calls().len(), before);
    Ok(())
}

#[tokio::test]
async fn 单个保存写到选定位置而全部保存重名加序号且一项失败其他照存() -> Result<()> {
    let f = fixture();
    f.receive(ReceiveMode::Full).await?;
    let m1 = f.id_of("m1");
    let dir = tempfile::tempdir()?;
    let target = dir.path().join("选定的名字.pdf");
    std::fs::write(&target, "用户确认过覆盖")?;
    let mut c = Control::new();
    {
        let (cancel, mut record) = ctl!(c);
        let mut control = DownloadControl { cancel, progress: &mut record };
        let saved = f.core.save_attachment(m1, "a1", &target, &mut control).await?;
        assert_eq!((saved.file_name.as_str(), saved.bytes), ("选定的名字.pdf", 11));
    }
    assert_eq!(std::fs::read(&target)?, b"PDF-content");
    assert!(c.seen.last().is_some_and(|p| p.done == 11 && p.count == 1));
    assert_eq!(names(dir.path()), ["选定的名字.pdf"], "不留临时文件");
    assert!(f.http.calls().iter().all(|c| c.method != "PATCH"), "保存附件不会把邮件标成已读");

    let all = tempfile::tempdir()?;
    std::fs::write(all.path().join("数据.xlsx"), "原来的")?;
    let mut c = Control::new();
    let report = {
        let (cancel, mut record) = ctl!(c);
        let mut control = DownloadControl { cancel, progress: &mut record };
        f.core.save_attachments_into(m1, all.path(), &mut control).await?
    };
    assert_eq!(report.saved.iter().map(|s| s.file_name.as_str()).collect::<Vec<_>>(), ["报告.pdf", "数据 (1).xlsx"]);
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].name, "坏的.bin");
    assert!(report.failed[0].message.contains("已不在服务器上"), "{}", report.failed[0].message);
    assert!(!report.cancelled);
    assert_eq!(std::fs::read_to_string(all.path().join("数据.xlsx"))?, "原来的", "已有文件不被覆盖");
    assert_eq!(std::fs::read(all.path().join("数据 (1).xlsx"))?, b"sheet");
    assert_eq!(names(all.path()), ["报告.pdf", "数据 (1).xlsx", "数据.xlsx"]);
    assert!(c.seen.iter().any(|p| p.index == 1 && p.count == 3), "进度按第几个、共几个报");

    // 取消：一个也不存，也不留临时文件
    let empty = tempfile::tempdir()?;
    let mut c = Control::new();
    c.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
    let report = {
        let (cancel, mut record) = ctl!(c);
        let mut control = DownloadControl { cancel, progress: &mut record };
        f.core.save_attachments_into(m1, empty.path(), &mut control).await?
    };
    assert!(report.cancelled && report.saved.is_empty());
    assert!(names(empty.path()).is_empty());
    Ok(())
}

#[tokio::test]
async fn 内嵌图片从缓存直接取而缓存里没有的联网补上() -> Result<()> {
    let f = fixture();
    let png = base64::engine::general_purpose::STANDARD.decode(crate::imap::inline::PNG).unwrap();
    f.server.lock().unwrap().contents.insert("chart".into(), png.clone());
    let inline = |part: &str, cid: &str| AttachmentInfo {
        part: part.into(),
        name: String::new(),
        mime: "image/png".into(),
        size: png.len() as u64,
        approx: true,
        inline: true,
        kind: AttachmentKind::File,
        cid: Some(cid.into()),
    };
    let mail = FetchedMail {
        folder: "收件箱".into(),
        kind: FolderKind::Inbox,
        remote_id: "m1".into(),
        subject: "内嵌".into(),
        sender: String::new(),
        recipients: vec![],
        received_at: 1,
        seen: true,
        body: "正文".into(),
        html: Some("<img src=cid:logo@x><img src=cid:chart@x>".into()),
        complete: true,
        inline_images: vec![InlineImage { cid: "logo@x".into(), data_url: format!("data:image/png;base64,{}", crate::imap::inline::PNG) }],
        attachments: Some(Manifest { items: vec![inline("logo", "logo@x"), inline("chart", "chart@x")], count: 0, truncated: false, small: false }),
    };
    f.store.save_mail_page(&f.account, "r", &ReceiveRoute::Graph.source(&f.account), &[mail])?;
    let id = f.id_of("m1");
    let dir = tempfile::tempdir()?;
    let before = f.http.calls().len();
    let mut c = Control::new();
    {
        let (cancel, mut record) = ctl!(c);
        let mut control = DownloadControl { cancel, progress: &mut record };
        f.core.save_attachment(id, "logo", &dir.path().join("logo.png"), &mut control).await?;
    }
    assert_eq!(std::fs::read(dir.path().join("logo.png"))?, png);
    assert_eq!(f.http.calls().len(), before, "缓存里有的内嵌图片不联网");

    // 缓存里没有的：按值下载不被支持时退回 contentBytes，验证过是位图才给
    let images = f.core.inline_images(id, &["chart@x".into(), "<nothing@x>".into(), "bad id".into()]).await?;
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].cid, "chart@x");
    assert_eq!(images[0].data_url, format!("data:image/png;base64,{}", crate::imap::inline::PNG));
    assert!(f.core.inline_images(id, &[]).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn 取到临时文件丢掉时删除且超出上限时停止() -> Result<()> {
    let f = fixture();
    f.receive(ReceiveMode::Full).await?;
    let m1 = f.id_of("m1");
    let temp = f.core.attachment_to_temp(m1, "a1", 1024).await?;
    assert_eq!((temp.view.file_name.as_str(), temp.bytes), ("报告.pdf", 11));
    let path = temp.path.to_path_buf();
    assert_eq!(std::fs::read(&path)?, b"PDF-content");
    drop(temp);
    assert!(!path.exists());
    assert!(f.core.attachment_to_temp(m1, "a1", 4).await.is_err(), "超出上限");
    assert!(matches!(f.core.attachment_to_temp(m1, "nope", 1024).await, Err(Error::NotFound)));
    Ok(())
}

#[tokio::test]
async fn graph令牌中途过期时重新取一次再试这一项() -> Result<()> {
    let f = fixture();
    f.receive(ReceiveMode::Full).await?;
    let m1 = f.id_of("m1");
    let tokens = |f: &Fixture| f.http.calls().iter().filter(|c| !c.form.is_empty()).count();
    let before = tokens(&f);
    // 第一个附件下载时令牌已经失效
    f.server.lock().unwrap().attachment_denials = 1;
    let all = tempfile::tempdir()?;
    let mut c = Control::new();
    let report = {
        let (cancel, mut record) = ctl!(c);
        let mut control = DownloadControl { cancel, progress: &mut record };
        f.core.save_attachments_into(m1, all.path(), &mut control).await?
    };
    assert_eq!(report.saved.iter().map(|s| s.file_name.as_str()).collect::<Vec<_>>(), ["报告.pdf", "数据.xlsx"]);
    assert_eq!(report.failed.len(), 1, "只有服务器上本来就没有的那一项失败：{:?}", report.failed);
    assert_eq!(tokens(&f), before + 1, "重新取了一次令牌");

    // 新令牌也不行：这才是真的没有权限，剩下的不再逐个去试
    f.server.lock().unwrap().attachment_denials = 10;
    let again = tempfile::tempdir()?;
    let mut c = Control::new();
    let report = {
        let (cancel, mut record) = ctl!(c);
        let mut control = DownloadControl { cancel, progress: &mut record };
        f.core.save_attachments_into(m1, again.path(), &mut control).await?
    };
    assert!(report.saved.is_empty());
    assert_eq!(report.failed.len(), 3);
    assert!(report.failed.iter().all(|i| i.message.contains("401")), "{:?}", report.failed);
    Ok(())
}

#[tokio::test]
async fn 排队等名额时点取消马上停下也不联网() -> Result<()> {
    let f = fixture();
    f.receive(ReceiveMode::Full).await?;
    let m1 = f.id_of("m1");
    // 同一邮箱已经有两个附件在下载
    let busy = (f.core.download_permits(f.account.id).await, f.core.download_permits(f.account.id).await);
    let before = f.http.calls().len();
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    let mut seen = Vec::new();
    let mut record = |p: DownloadProgress| seen.push(p);
    let mut control = DownloadControl { cancel: &cancel, progress: &mut record };
    let dir = tempfile::tempdir()?;
    let started = std::time::Instant::now();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), f.core.save_attachment(m1, "a1", &dir.path().join("x.pdf"), &mut control))
        .await
        .expect("取消以后不该一直等名额");
    assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    assert_eq!(seen.iter().map(|p| p.stage).collect::<Vec<_>>(), [DownloadStage::Queued], "界面知道在排队");
    assert_eq!(f.http.calls().len(), before, "没去连服务器");
    assert!(names(dir.path()).is_empty());
    drop(busy);

    // 名额空出来以后照常保存，先报正在连接，再报接收进度
    let cancel = AtomicBool::new(false);
    let mut seen = Vec::new();
    let mut record = |p: DownloadProgress| seen.push(p);
    let mut control = DownloadControl { cancel: &cancel, progress: &mut record };
    f.core.save_attachment(m1, "a1", &dir.path().join("x.pdf"), &mut control).await?;
    assert_eq!(seen.first().map(|p| p.stage), Some(DownloadStage::Connecting));
    assert_eq!(seen.last().map(|p| (p.stage, p.done)), Some((DownloadStage::Receiving, 11)));
    Ok(())
}

/// IMAP 邮箱：本机的脚本化服务器可以先后接多个连接，`reply` 收到除登录、退出以外的每条命令。
async fn imap_mailbox(
    manifest: Manifest,
    reply: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
) -> (Core, i64, Arc<std::sync::Mutex<Vec<String>>>) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let cmds = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (log, reply) = (cmds.clone(), Arc::new(reply));
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let (log, reply) = (log.clone(), reply.clone());
            tokio::spawn(async move {
                let (r, mut w) = socket.into_split();
                let mut lines = BufReader::new(r).lines();
                w.write_all(b"* OK loopback\r\n").await.unwrap();
                while let Ok(Some(line)) = lines.next_line().await {
                    let (tag, cmd) = line.split_once(' ').unwrap();
                    let response = match cmd {
                        c if c.starts_with("LOGIN") => "OK".to_owned(),
                        "LOGOUT" => "* BYE\r\nOK".to_owned(),
                        _ => {
                            log.lock().unwrap().push(cmd.to_owned());
                            let fixed = match cmd {
                                "CAPABILITY" => Some("* CAPABILITY IMAP4rev1\r\nOK".to_owned()),
                                r#"LIST "" "*""# => Some("* LIST () \"/\" INBOX\r\nOK".to_owned()),
                                r#"EXAMINE "INBOX""# => Some("* OK [UIDVALIDITY 7] current\r\nOK".to_owned()),
                                _ => None,
                            };
                            match fixed.or_else(|| reply(cmd)) {
                                Some(response) => response,
                                None => break,
                            }
                        }
                    };
                    let (untagged, status) = response.rsplit_once("\r\n").unwrap_or(("", &response));
                    if !untagged.is_empty() {
                        w.write_all(format!("{untagged}\r\n").as_bytes()).await.unwrap();
                    }
                    w.write_all(format!("{tag} {status} fixture\r\n").as_bytes()).await.unwrap();
                    if cmd == "LOGOUT" {
                        break;
                    }
                }
            });
        }
    });
    let store = Arc::new(crate::store::tests::memory_store());
    let server = store
        .save_server(&crate::model::MailServerInput {
            id: None,
            name: "本机邮局".into(),
            host: "127.0.0.1".into(),
            port,
            security: crate::model::ImapSecurity::None,
            accept_invalid_certs: false,
            smtp: None,
            domains: vec![],
        })
        .unwrap();
    let id = store
        .insert_account(&crate::model::NewAccount::password("box@example.com", server.id, crate::model::AccountState::Ok), &[(crate::model::SecretKind::Password, "pw")])
        .unwrap();
    let http = Arc::new(crate::http::fake::FakeHttp::new(|call| panic!("IMAP 邮箱不该发 HTTP 请求：{}", call.url)));
    let core = Core::with_parts(store.clone(), http, Arc::new(crate::probe::tests::FakeTester::default()));
    let account = core.get_account(id).unwrap();
    let source = core.receive_route(&account).await.unwrap().source(&account);
    let mail = FetchedMail {
        folder: "INBOX".into(),
        kind: FolderKind::Inbox,
        remote_id: "imap:7:42".into(),
        subject: "三个附件".into(),
        sender: String::new(),
        recipients: vec![],
        received_at: 1,
        seen: true,
        body: "正文".into(),
        html: None,
        complete: true,
        inline_images: vec![],
        attachments: Some(manifest),
    };
    store.save_mail_page(&account, "r", &source, &[mail]).unwrap();
    let mail_id = core.mail_list(&MailScope::All, FolderView::All, 0, 10).unwrap().items[0].id;
    (core, mail_id, cmds)
}

#[tokio::test]
async fn imap一项在传输途中出错后重新连接而后面各项照常保存() -> Result<()> {
    let item = |part: &str, name: &str| AttachmentInfo {
        part: part.into(),
        name: name.into(),
        mime: "application/octet-stream".into(),
        size: 5,
        approx: false,
        inline: false,
        kind: AttachmentKind::File,
        cid: None,
    };
    // 中间那一项没有名字
    let manifest = Manifest { items: vec![item("2", "a.bin"), item("3", ""), item("4", "c.bin")], count: 3, truncated: false, small: false };
    let leaf = |name: &str| format!("(\"APPLICATION\" \"OCTET-STREAM\" NIL NIL NIL \"7BIT\" 5 NIL (\"ATTACHMENT\" (\"FILENAME\" \"{name}\")))");
    let structure = format!(
        "* 5 FETCH (UID 42 RFC822.SIZE 900000 BODYSTRUCTURE ((\"TEXT\" \"PLAIN\" NIL NIL NIL \"7BIT\" 4 1){}{}{} \"MIXED\"))\r\nOK",
        leaf("a.bin"),
        "(\"APPLICATION\" \"OCTET-STREAM\" NIL NIL NIL \"7BIT\" 5 NIL (\"ATTACHMENT\" NIL))",
        leaf("c.bin")
    );
    let (core, id, cmds) = imap_mailbox(manifest, move |cmd| match cmd {
        "UID FETCH 42 (UID RFC822.SIZE BODYSTRUCTURE)" => Some(structure.clone()),
        "UID FETCH 42 (UID BODY.PEEK[2]<0.5>)" => Some("* 5 FETCH (UID 42 BODY[2]<0> {5}\r\nAAAAA)\r\nOK".into()),
        // 服务器给的比要的多：在读这条命令的应答途中就出错，它的完成应答还留在连接上
        "UID FETCH 42 (UID BODY.PEEK[3]<0.5>)" => Some("* 5 FETCH (UID 42 BODY[3]<0> {9}\r\nBBBBBBBBB)\r\nOK".into()),
        "UID FETCH 42 (UID BODY.PEEK[4]<0.5>)" => Some("* 5 FETCH (UID 42 BODY[4]<0> {5}\r\nCCCCC)\r\nOK".into()),
        other => panic!("意外的命令：{other}"),
    })
    .await;
    let dir = tempfile::tempdir()?;
    let mut c = Control::new();
    let report = {
        let (cancel, mut record) = ctl!(c);
        let mut control = DownloadControl { cancel, progress: &mut record };
        core.save_attachments_into(id, dir.path(), &mut control).await?
    };
    assert_eq!(report.saved.iter().map(|s| s.file_name.as_str()).collect::<Vec<_>>(), ["a.bin", "c.bin"]);
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].name, "附件-2.bin", "没有名字的写成清单里显示的文件名，不是部件号");
    assert!(report.failed[0].message.contains("长度不符"), "{}", report.failed[0].message);
    assert_eq!(std::fs::read(dir.path().join("c.bin"))?, b"CCCCC");
    let examined = cmds.lock().unwrap().iter().filter(|c| c.starts_with("EXAMINE")).count();
    assert_eq!(examined, 2, "出错的那一项之后断开重连");
    Ok(())
}
