use super::*;
use crate::imap::inline::PNG;
use crate::model::ImapSecurity;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Complete,
    RefusePage,
    DropBeforeTag,
    MissMessage,
    ConcurrentExpunge,
}

const RAW: &str = concat!(
    "From: =?UTF-8?B?5rWL6K+V?= <sender@example.org>\r\n",
    "Subject: =?UTF-8?B?5L2g5aW9?=\r\n",
    "Content-Type: text/html; charset=utf-8\r\n",
    "Content-Transfer-Encoding: quoted-printable\r\n",
    "\r\n<p>=E4=BD=A0=E5=A5=BD &amp; mail</p><script>bad()</script>",
);

/// 用独立环回服务器模拟真实 IMAP 字节流，不要求 Docker、账号或数据库。
async fn run(
    mode: Mode,
    validity: u32,
    scope: ReceiveFolders,
) -> (Result<()>, Vec<FetchedMail>, Vec<String>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let (read, mut write) = socket.into_split();
        let mut read = BufReader::new(read).lines();
        write.write_all(b"* OK local test\r\n").await.unwrap();
        let mut cmds = Vec::new();
        let mut in_inbox = false;
        while let Some(line) = read.next_line().await.unwrap() {
            let (tag, cmd) = line.split_once(' ').unwrap();
            cmds.push(cmd.into());
            let mut out = String::new();
            if cmd.starts_with("LOGIN ") {
                // 仅模拟凭据接受。
            } else if cmd == "CAPABILITY" {
                out += "* CAPABILITY IMAP4rev1 ID SPECIAL-USE LIST-EXTENDED\r\n";
            } else if cmd.starts_with("ID ") {
                out += "* ID NIL\r\n";
            } else if cmd == r#"LIST "" "*" RETURN (SPECIAL-USE)"# {
                out += "* LIST () \"/\" inbox\r\n* LIST (\\Noselect) \"/\" Parent\r\n* LIST (\\Junk) \"/\" &V4NXPpCuTvY-\r\n";
                out += "* LIST (\\Archive) \"/\" Archive\r\n* LIST (\\Sent) \"/\" \"Sent Items\"\r\n* LIST () \"/\" Spam\r\n* LIST () \"/\" \"Archive/Sent\"\r\n";
            } else if cmd.starts_with("EXAMINE ") {
                assert!(!cmd.contains("Parent"));
                in_inbox = cmd == "EXAMINE \"INBOX\"";
                out += &format!("* OK [UIDVALIDITY {validity}] valid\r\n");
            } else if cmd == "UID SEARCH ALL" {
                let ids = if in_inbox {
                    (1..=PAGE + 2)
                        .map(|i| (i * 701).to_string())
                        .collect::<Vec<_>>()
                        .join(" ")
                } else {
                    "701".into()
                };
                out += &format!("* SEARCH {ids}\r\n");
            } else if let Some(arg) = cmd.strip_prefix("UID SEARCH UID ") {
                if mode == Mode::ConcurrentExpunge {
                    out += "* SEARCH\r\n"
                } else {
                    out += &format!("* SEARCH {arg}\r\n")
                }
            } else if let Some(arg) = cmd.strip_prefix("UID FETCH ") {
                let (uids, fields) = arg.split_once(' ').unwrap();
                assert_eq!(
                    fields,
                    format!("(UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[]<0.{RAW_LIMIT}>)")
                );
                let uids = uids.split(',').collect::<Vec<_>>();
                assert!(uids.len() <= PAGE);
                if in_inbox && uids.len() == 2 && mode == Mode::RefusePage {
                    write
                        .write_all(format!("{tag} NO read failure\r\n").as_bytes())
                        .await
                        .unwrap();
                    break;
                }
                for uid in uids {
                    if mode == Mode::DropBeforeTag {
                        break;
                    }
                    if uid == "1402" && matches!(mode, Mode::MissMessage | Mode::ConcurrentExpunge)
                    {
                        continue;
                    }
                    let len = RAW.len();
                    out += &format!(
                        "* 1 FETCH (UID {uid} FLAGS (\\Seen) INTERNALDATE \"01-Jan-2025 00:00:00 +0000\" RFC822.SIZE {len} BODY[]<0> {{{len}}}\r\n{RAW})\r\n"
                    );
                }
                if mode == Mode::DropBeforeTag {
                    break;
                }
            } else if cmd == "LOGOUT" {
                out += "* BYE closing\r\n";
            } else {
                panic!("不应发送此命令：{cmd}");
            }
            out += &format!("{tag} OK complete\r\n");
            write.write_all(out.as_bytes()).await.unwrap();
            if cmd == "LOGOUT" {
                break;
            }
        }
        cmds
    });
    let ep = ImapEndpoint {
        host: "127.0.0.1".into(),
        port,
        security: ImapSecurity::None,
        accept_invalid_certs: false,
    };
    let auth = ImapAuth::Password {
        user: "test".into(),
        password: "fixture".into(),
    };
    let mut mails = Vec::new();
    let done = fetch(&ep, &auth, scope, None, |rows| {
        mails.extend_from_slice(rows);
        Ok(())
    })
    .await;
    (done, mails, server.await.unwrap())
}

#[tokio::test]
async fn 分页遍历稀疏编号和可选文件夹且保留稳定身份() {
    let (done, mails, cmds) = run(Mode::Complete, 27, ReceiveFolders::Incoming).await;
    done.unwrap();
    assert_eq!(mails.len(), PAGE + 3);
    assert_eq!(
        cmds.iter().filter(|c| c.starts_with("UID FETCH ")).count(),
        3
    );
    assert!(cmds.iter().any(|c| c.starts_with("ID ")));
    assert!(mails.iter().any(|m| m.folder == "垃圾邮件"));
    let mail = &mails[0];
    assert_eq!(mail.sender, "测试 <sender@example.org>");
    assert_eq!(mail.subject, "你好");
    assert_eq!(mail.body.trim(), "你好 & mail");
    assert_eq!(
        mail.html.as_deref(),
        Some("<p>你好 &amp; mail</p><script>bad()</script>")
    );
    assert!(mail.complete);
    assert_eq!(mail.received_at, 1735689600000);
    assert!(mail.seen);
    let (again, same, _) = run(Mode::Complete, 27, ReceiveFolders::Incoming).await;
    again.unwrap();
    let (_, reset, _) = run(Mode::Complete, 28, ReceiveFolders::Incoming).await;
    for ((m, m2), m3) in mails.iter().zip(&same).zip(&reset) {
        assert_eq!((&m.folder, &m.remote_id), (&m2.folder, &m2.remote_id));
        assert_ne!(m.remote_id, m3.remote_id);
    }
}

#[tokio::test]
async fn 已发送独立获取而普通收信排除已发送与归档() {
    let (done, sent, cmds) = run(Mode::Complete, 27, ReceiveFolders::Sent).await;
    done.unwrap();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].kind, FolderKind::Sent);
    assert_eq!(sent[0].folder, "Sent Items");
    assert_eq!(cmds.iter().filter(|c| c.starts_with("EXAMINE ")).count(), 1);
    let (done, incoming, cmds) = run(Mode::Complete, 27, ReceiveFolders::Incoming).await;
    done.unwrap();
    assert!(
        incoming
            .iter()
            .all(|m| matches!(m.kind, FolderKind::Inbox | FolderKind::Junk))
    );
    assert_eq!(cmds.iter().filter(|c| c.starts_with("EXAMINE ")).count(), 2);
}

#[tokio::test]
async fn 部分分页失败或连接丢失不应成为完整快照() {
    let (done, partial, _) = run(Mode::RefusePage, 27, ReceiveFolders::Incoming).await;
    assert!(done.is_err());
    assert!(partial.len() > 1 && partial.len() < PAGE + 3);
    assert!(
        run(Mode::DropBeforeTag, 27, ReceiveFolders::Incoming)
            .await
            .0
            .is_err()
    );
}

#[tokio::test]
async fn 区分并发删除与漏回正文() {
    assert!(
        run(Mode::MissMessage, 27, ReceiveFolders::Incoming)
            .await
            .0
            .is_err()
    );
    let (done, mails, _) = run(Mode::ConcurrentExpunge, 27, ReceiveFolders::Incoming).await;
    done.unwrap();
    assert_eq!(mails.len(), PAGE + 2);
}

#[test]
fn 大邮件有限截取且识别中文编码与附件() {
    let mut raw = b"Content-Type: text/plain; charset=utf-8\r\n\r\n".to_vec();
    raw.extend("越".repeat(TEXT_LIMIT / 3 + 2).as_bytes());
    let m = parse_message(
        &raw,
        false,
        None,
        false,
        "INBOX",
        FolderKind::Inbox,
        "test".into(),
    );
    assert!(!m.complete);
    assert!(m.body.len() <= TEXT_LIMIT);
    assert!(m.html.is_none());
    let p = parse_message(
        RAW.as_bytes(),
        true,
        None,
        false,
        "INBOX",
        FolderKind::Inbox,
        "test".into(),
    );
    assert!(!p.complete);

    // 项目启用完整字符集以读取老式中文邮局的 GBK/GB2312 编码。
    let gbk = b"Content-Type: text/plain; charset=gbk\r\n\r\n\xc4\xe3\xba\xc3";
    assert_eq!(
        parse_message(gbk, false, None, false, "", FolderKind::Inbox, "".into()).body,
        "你好"
    );

    let mixed = b"Content-Type: multipart/mixed; boundary=edge\r\n\r\n--edge\r\nContent-Type: text/plain\r\n\r\nletter\r\n--edge\r\nContent-Type: text/plain\r\nContent-Disposition: attachment; filename=test.txt\r\n\r\nprivate attachment\r\n--edge--\r\n";
    let parsed = parse_message(mixed, false, None, false, "", FolderKind::Inbox, "".into());
    assert_eq!(parsed.body.trim(), "letter");
    // 整封都在手里：附件清单随之算出，部件号对得上
    let manifest = parsed.attachments.expect("小邮件应有清单");
    let items: Vec<(&str, &str, u64)> = manifest.items.iter().map(|i| (i.part.as_str(), i.name.as_str(), i.size)).collect();
    assert_eq!(items, [("2", "test.txt", 18)]);
    assert!(manifest.small && !manifest.items[0].approx);
    // 只解析了邮件头的大邮件不知道附件
    assert!(p.attachments.is_none());
    assert!(m.attachments.is_some(), "正文被截断但原文完整的邮件照样有清单");
}

#[test]
fn 协议文件夹名拒绝换行并正确引用反斜线() {
    assert!(quote_folder("INBOX\r\nSELECT").is_err());
    assert_eq!(quote_folder("a\\b\"c").unwrap(), r#""a\\b\"c""#);
}

/// 简单的脚本化协议端。除固定的登录、退出外，测试决定每一条命令的合法响应。
async fn fixture(
    mut reply: impl FnMut(&str) -> Option<String> + Send + 'static,
) -> (ImapEndpoint, ImapAuth, tokio::task::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (r, mut w) = listener.accept().await.unwrap().0.into_split();
        let mut cmds = vec![];
        let mut lines = BufReader::new(r).lines();
        w.write_all(b"* OK loopback\r\n").await.unwrap();
        while let Ok(Some(line)) = lines.next_line().await {
            let (tag, cmd) = line.split_once(' ').unwrap();
            let response = if cmd.starts_with("LOGIN") {
                Some("OK".into())
            } else if cmd == "LOGOUT" {
                Some("* BYE\r\nOK".into())
            } else {
                cmds.push(cmd.to_owned());
                reply(cmd)
            };
            let Some(response) = response else { break };
            let (untagged, status) = response.rsplit_once("\r\n").unwrap_or(("", &response));
            if !untagged.is_empty() {
                w.write_all(format!("{untagged}\r\n").as_bytes())
                    .await
                    .unwrap();
            }
            w.write_all(format!("{tag} {status} fixture\r\n").as_bytes())
                .await
                .unwrap();
            if cmd == "LOGOUT" {
                break;
            }
        }
        cmds
    });
    (
        ImapEndpoint {
            host: "127.0.0.1".into(),
            port,
            security: ImapSecurity::None,
            accept_invalid_certs: false,
        },
        ImapAuth::Password {
            user: "local".into(),
            password: "fixture".into(),
        },
        server,
    )
}

#[tokio::test]
async fn 大邮件跨过旧前缀从嵌套部件读取两个版本而不下载大附件() {
    let html = format!(
        "<table>{}</table><img src=cid:logo%40test><img src=cid:huge><img src=cid:att><img src=cid:svg>\r\n<!-- 完整尾部 -->",
        "x".repeat(RAW_LIMIT + 73)
    );
    let expected = html.clone();
    let (ep, auth, server) = fixture(move |cmd| {
        let answer = match cmd {
            "CAPABILITY" => "* CAPABILITY IMAP4rev1\r\nOK".into(),
            r#"LIST "" "*""# => "* LIST () \"/\" INBOX\r\nOK".into(),
            r#"EXAMINE "INBOX""# => "* OK [UIDVALIDITY 7] current\r\nOK".into(),
            "UID SEARCH ALL" => "* SEARCH 42\r\nOK".into(),
            s if s == format!("UID FETCH 42 (UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[]<0.{RAW_LIMIT}>)") => {
                let mut prefix = "Subject: 长邮件\r\nFrom: local@fixture.invalid\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n--x\r\nContent-Type: application/octet-stream\r\n\r\n".to_owned();
                prefix.push_str(&"A".repeat(RAW_LIMIT-prefix.len()));
                format!("* 5 FETCH (UID 42 RFC822.SIZE 50000000 BODY[]<0> {{{RAW_LIMIT}}}\r\n{prefix})\r\nOK")
            }
            "UID FETCH 42 (UID BODYSTRUCTURE)" => format!("* 5 FETCH (UID 42 BODYSTRUCTURE ((\"APPLICATION\" \"OCTET-STREAM\" NIL NIL NIL \"BASE64\" 48000000)((\"TEXT\" \"PLAIN\" (\"CHARSET\" \"GBK\") NIL NIL \"BASE64\" 8 1)(\"TEXT\" \"HTML\" (\"CHARSET\" \"UTF-8\") NIL NIL \"8BIT\" {} 3) \"ALTERNATIVE\")(\"TEXT\" \"HTML\" NIL NIL NIL \"7BIT\" 1000 1 NIL (\"ATTACHMENT\" NIL))(\"IMAGE\" \"PNG\" NIL \"<logo@test>\" NIL \"BASE64\" {} NIL (\"INLINE\" NIL))(\"IMAGE\" \"PNG\" NIL \"<unreferenced>\" NIL \"BASE64\" 100)(\"IMAGE\" \"PNG\" NIL \"<huge>\" NIL \"BASE64\" 20000000)(\"IMAGE\" \"PNG\" NIL \"<att>\" NIL \"BASE64\" 100 NIL (\"ATTACHMENT\" NIL))(\"IMAGE\" \"SVG+XML\" NIL \"<svg>\" NIL \"8BIT\" 100)(\"APPLICATION\" \"PDF\" NIL NIL NIL \"BASE64\" 100 NIL (\"ATTACHMENT\" (\"FILENAME*0*\" \"gb18030''%B1%A8\" \"FILENAME*1*\" \"%B8%E6.pdf\"))) \"MIXED\"))\r\nOK", html.len(), PNG.len()),
            s if s == format!("UID FETCH 42 (UID BODY.PEEK[4]<0.{}>)", PNG.len()) => format!("* 5 FETCH (UID 42 BODY[4]<0> {{{}}}\r\n{PNG})\r\nOK", PNG.len()),
            "UID FETCH 42 (UID BODY.PEEK[2.1]<0.8>)" => "* 5 FETCH (UID 42 BODY[2.1]<0> {8}\r\nxOO6ww==)\r\nOK".into(),
            s if s == format!("UID FETCH 42 (UID BODY.PEEK[2.2]<0.{}>)", html.len()) => format!("* 5 FETCH (UID 42 BODY[2.2]<0> {{{}}}\r\n{html})\r\nOK", html.len()),
            other => panic!("意外的命令：{other}"),
        };
        Some(answer)
    }).await;
    let mut result = vec![];
    fetch(&ep, &auth, ReceiveFolders::Incoming, None, |page| {
        result.extend_from_slice(page);
        Ok(())
    })
    .await
    .unwrap();
    server.await.unwrap();
    assert_eq!(result.len(), 1);
    assert!(result[0].complete);
    assert_eq!(result[0].body, "你好");
    assert_eq!(result[0].html.as_deref(), Some(expected.as_str()));
    assert_eq!(result[0].subject, "长邮件");
    assert_eq!(result[0].inline_images.len(), 1);
    assert_eq!(result[0].inline_images[0].cid, "logo@test");
    assert_eq!(
        result[0].inline_images[0].data_url,
        format!("data:image/png;base64,{PNG}")
    );
    // 附件清单按结构算出，大附件一个字节也没下载
    let manifest = result[0].attachments.as_ref().expect("大邮件按结构算出清单");
    let items: Vec<(&str, &str, &str, bool, bool)> = manifest
        .items
        .iter()
        .map(|i| (i.part.as_str(), i.name.as_str(), i.mime.as_str(), i.inline, i.approx))
        .collect();
    assert_eq!(
        items,
        [
            ("1", "", "application/octet-stream", false, true),
            ("3", "", "text/html", false, false),
            ("4", "", "image/png", true, true),
            ("5", "", "image/png", false, true),
            ("6", "", "image/png", true, true),
            ("7", "", "image/png", false, true),
            ("8", "", "image/svg+xml", true, false),
            ("9", "报告.pdf", "application/pdf", false, true),
        ],
        "处置为 attachment 的 HTML 和被引用却标成附件的图片都算附件；被引用的 logo 算内嵌"
    );
    assert_eq!((manifest.count, manifest.small), (5, false));
    assert!(manifest.items[0].size > 30_000_000 && manifest.items[0].size < 48_000_000, "base64 按编码长度估算");
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum MoveCase {
    Ok,
    NoMove,
    Ambiguous,
    Reset,
    ReadOnly,
    Gone,
    Denied,
    Disconnected,
    NoEffect,
}
async fn move_case(case: MoveCase) -> (Result<()>, Vec<String>) {
    let mut moved = false;
    let (ep, auth, server) = fixture(move |cmd| {
        let out = match cmd {
            "CAPABILITY" => if case == MoveCase::NoMove { "* CAPABILITY IMAP4rev1\r\nOK" } else { "* CAPABILITY IMAP4rev1 move\r\nOK" },
            r#"LIST "" "*""# => if case == MoveCase::Ambiguous { "* LIST (\\Trash) \"/\" Bin\r\n* LIST (\\Trash) \"/\" Other\r\n* LIST (\\Junk) \"/\" &V4NXPpCuTvY-\r\nOK" } else { "* LIST () \"/\" Trash\r\n* LIST (\\Trash) \"/\" \"Real Trash\"\r\n* LIST (\\Junk) \"/\" &V4NXPpCuTvY-\r\nOK" },
            r#"SELECT "&V4NXPpCuTvY-""# => if case == MoveCase::Reset { "* OK [UIDVALIDITY 95] different\r\nOK" } else if case==MoveCase::ReadOnly { "* OK [UIDVALIDITY 7] valid\r\nOK [READ-ONLY]" } else { "* OK [UIDVALIDITY 7] valid\r\nOK [READ-WRITE]" },
            "UID SEARCH UID 42" => if case == MoveCase::Gone || (moved && case != MoveCase::NoEffect) { "* SEARCH\r\nOK" } else { "* SEARCH 42\r\nOK" },
            r#"UID MOVE 42 "Real Trash""# => {
                assert!(!moved);
                moved = true;
                if case == MoveCase::Disconnected { return None; }
                if case == MoveCase::Denied { "NO" } else { "OK" }
            }
            other => panic!("意外的命令：{other}"),
        };
        Some(out.to_string())
    }).await;
    let res = trash(&ep, &auth, "垃圾邮件", FolderKind::Junk, "imap:7:42").await;
    (res, server.await.unwrap())
}

#[tokio::test]
async fn 只移动明确选中的编号到唯一废纸篓且不使用永久清除() {
    let (ok, cmds) = move_case(MoveCase::Ok).await;
    ok.unwrap();
    assert_eq!(cmds.iter().filter(|c| c.starts_with("UID MOVE")).count(), 1);
    for case in [
        MoveCase::NoMove,
        MoveCase::Ambiguous,
        MoveCase::Reset,
        MoveCase::ReadOnly,
        MoveCase::Gone,
    ] {
        let (res, cmds) = move_case(case).await;
        if case == MoveCase::Ambiguous {
            assert!(res.unwrap_err().to_string().contains("唯一"));
        } else {
            assert!(res.is_err());
        }
        assert!(!cmds.iter().any(|c| c.starts_with("UID MOVE")));
    }
    for case in [MoveCase::Denied, MoveCase::Disconnected, MoveCase::NoEffect] {
        let (res, cmds) = move_case(case).await;
        assert!(res.is_err());
        assert_eq!(cmds.iter().filter(|c| c.starts_with("UID MOVE")).count(), 1);
    }
}

#[test]
fn 小邮件仅恢复正文引用的同封位图且不改原文() {
    let html = "<img src='CID:Logo%40test'><img src='cid:att'><img src=cid:dup><img src=cid:svg><img src=cid:wrong>";
    let mut raw = format!(
        "From: fixture@example.invalid\r\nContent-Type: multipart/related; boundary=mini\r\n\r\n--mini\r\nContent-Type: text/html; charset=utf-8\r\n\r\n{html}\r\n"
    );
    for (cid, ty, disposition) in [
        ("Logo@test", "png", "inline"),
        ("logo@test", "png", "inline"),
        ("unrelated", "png", "inline"),
        ("att", "png", "attachment"),
        ("dup", "png", "inline"),
        ("dup", "png", "inline"),
        ("svg", "svg+xml", "inline"),
        ("wrong", "jpeg", "inline"),
    ] {
        raw.push_str(&format!("--mini\r\nContent-Type: image/{ty}; name=logo.png\r\nContent-ID: <{cid}>\r\nContent-Disposition: {disposition}; filename=logo.png\r\nContent-Transfer-Encoding: base64\r\n\r\n{PNG}\r\n"));
    }
    raw.push_str("--mini--\r\n");
    let mail = parse_message(
        raw.as_bytes(),
        false,
        None,
        false,
        "INBOX",
        FolderKind::Inbox,
        "imap:1:1".into(),
    );
    assert!(mail.complete);
    assert_eq!(mail.html.as_deref(), Some(html));
    // 声明成 jpeg、内容其实是 png 的（wrong）也恢复，按内容给出 image/png
    let png_url = format!("data:image/png;base64,{PNG}");
    let images: Vec<(&str, &str)> = mail.inline_images.iter().map(|i| (i.cid.as_str(), i.data_url.as_str())).collect();
    assert_eq!(images, [("Logo@test", png_url.as_str()), ("wrong", png_url.as_str())]);
    // 清单：被正文引用、又不是 attachment 处置的算内嵌；Content-ID 大小写不同的不算被引用
    let manifest = mail.attachments.as_ref().unwrap();
    let inline: Vec<(&str, bool)> = manifest.items.iter().map(|i| (i.cid.as_deref().unwrap(), i.inline)).collect();
    assert_eq!(
        inline,
        [("Logo@test", true), ("logo@test", false), ("unrelated", false), ("att", false), ("dup", true), ("dup", true), ("svg", true), ("wrong", true)]
    );
    assert_eq!(manifest.count, 3);
    assert!(manifest.items.iter().all(|i| i.name == "logo.png"));
}

#[path = "attachment_tests.rs"]
mod attachment_tests;
#[path = "permanent_tests.rs"]
mod permanent_tests;
#[path = "seen_tests.rs"]
mod seen_tests;
#[path = "sync_tests.rs"]
mod sync_tests;

fn parse(raw: &str, clipped: bool) -> FetchedMail {
    parse_message(raw.as_bytes(), clipped, None, false, "INBOX", FolderKind::Inbox, "imap:1:1".into())
}

#[test]
fn 名字里写的地址和拆坏的地址都不会被认成发件地址() -> crate::Result<()> {
    use crate::receive::{FolderView, MailFilter, MailScope, sender_address};
    let froms = [
        // 只有名字、名字本身写成「名字 <地址>」：带引号的写法和编码字的写法
        "\"Support <no-reply@example.org>\"",
        "=?utf-8?b?U3VwcG9ydCA8bm8tcmVwbHlAZXhhbXBsZS5vcmc+?= <>",
        // 地址里又套着一个地址
        "Name <a@evil.example <no-reply@example.org>>",
        "\"Name\" <a@evil.example <no-reply@example.org>>",
        "<a@evil.example <no-reply@example.org>>",
    ];
    let mut mails = Vec::new();
    for (n, from) in froms.iter().enumerate() {
        let mut mail = parse(&format!("From: {from}\r\nSubject: spoof-{n}\r\n\r\nbody"), false);
        mail.remote_id = format!("imap:1:{n}");
        // 存下来的发件人里不再有「 <…>」，界面和本地 API 都拆不出地址
        assert!(!mail.sender.contains('<') && !mail.sender.contains('>'), "{from} 存成了 {}", mail.sender);
        assert_eq!(sender_address(&mail.sender), None, "{from} 存成了 {}", mail.sender);
        mails.push(mail);
    }
    // 真从这个地址发来的照样认得，名字里冒充别的地址也不影响
    for (n, from) in ["Support <no-reply@example.org>", "\"other@example.org\" <No-Reply@Example.org>"].iter().enumerate() {
        let mut mail = parse(&format!("From: {from}\r\nSubject: real-{n}\r\n\r\nbody"), false);
        mail.remote_id = format!("imap:2:{n}");
        assert_eq!(sender_address(&mail.sender).as_deref(), Some("no-reply@example.org"), "{}", mail.sender);
        mails.push(mail);
    }
    let db = crate::store::tests::memory_store();
    let id = db.insert_account(&crate::model::NewAccount::microsoft("owner@example.test", None), &[])?;
    let account = db.get_account(id)?;
    db.save_mail_page(&account, "r", "fixture", &mails)?;
    let filter = MailFilter { sender_address: Some("no-reply@example.org"), ..Default::default() };
    let mut found: Vec<String> = db.mail_search(&MailScope::All, FolderView::All, &filter, 0, 20)?.items.into_iter().map(|r| r.subject).collect();
    found.sort();
    assert_eq!(found, ["real-0", "real-1"]);
    Ok(())
}

#[test]
fn 邮件头里的收件人抄送和投递地址都被保存() {
    // 苹果隐藏邮件地址转发来的信：收件人是别名，发件人被改写成中转地址
    let raw = concat!(
        "From: Sample Sender <sender_at_example_com_abc123@icloud.com>\r\n",
        "To: Hide My Email <Sample-Alias9x@iCloud.com>, =?UTF-8?B?5byg5LiJ?= <second@example.org>\r\n",
        "Cc: third@example.org, Sample-Alias9x@icloud.com\r\n",
        "Delivered-To: real-owner@icloud.com\r\n",
        "X-Original-To: real-owner@icloud.com\r\n",
        "Subject: code\r\n",
        "\r\n123456",
    );
    let mail = parse(raw, false);
    assert_eq!(mail.sender, "Sample Sender <sender_at_example_com_abc123@icloud.com>");
    let got: Vec<(&str, &str, RecipientKind)> = mail
        .recipients
        .iter()
        .map(|r| (r.name.as_str(), r.address.as_str(), r.kind))
        .collect();
    assert_eq!(
        got,
        [
            ("Hide My Email", "sample-alias9x@icloud.com", RecipientKind::To),
            ("张三", "second@example.org", RecipientKind::To),
            ("", "third@example.org", RecipientKind::Cc),
            ("", "real-owner@icloud.com", RecipientKind::Delivered),
        ]
    );
    assert_eq!(mail.body, "123456");
}

#[test]
fn 只解析邮件头的大邮件同样有收件人而没有收件人头的邮件得到空列表() {
    let raw = "From: a@example.org\r\nTo: alias@icloud.com\r\nSubject: big\r\n\r\npartial";
    let mail = parse(raw, true);
    assert_eq!(mail.recipients.len(), 1);
    assert_eq!(mail.recipients[0].address, "alias@icloud.com");
    assert!(!mail.complete);

    assert!(parse(RAW, false).recipients.is_empty());
    assert!(parse("", false).recipients.is_empty());
}

#[test]
fn 重复的收件人头和只有引号的地址都能读出来() {
    let raw = concat!(
        "From: a@example.org\r\n",
        "To: first@example.org\r\n",
        "To: \"quoted-alias@icloud.com\"\r\n",
        "Cc: c1@example.org\r\n",
        "Cc: c2@example.org\r\n",
        "To: undisclosed-recipients:;\r\n",
        "Subject: twice\r\n\r\nbody",
    );
    let got: Vec<(String, RecipientKind)> =
        parse(raw, false).recipients.into_iter().map(|r| (r.address, r.kind)).collect();
    assert_eq!(
        got,
        [
            ("first@example.org".to_string(), RecipientKind::To),
            ("quoted-alias@icloud.com".to_string(), RecipientKind::To),
            ("c1@example.org".to_string(), RecipientKind::Cc),
            ("c2@example.org".to_string(), RecipientKind::Cc),
        ]
    );
}
