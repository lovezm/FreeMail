//! 已读回写：服务器端记录每封邮件的已读状态，走真实的环回字节流。
use super::*;
use crate::imap::receive::seen::SeenReport;
use std::sync::{Arc, Mutex};

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum Case {
    Normal,
    ReadOnly,
    /// 可永久保存的标记里没有已读
    NoSeenFlag,
    /// 服务器没有给出可永久保存的标记列表
    NoPermanentFlags,
    NotSticky,
    StoreDenied,
    /// 写命令发出后连接断开
    DropOnStore,
    /// 命令被确认，但回报的标记没有变化
    NoEffect,
    /// 命令被确认，但服务器不回报改后的标记
    NoEcho,
}

/// 收件箱和一个中文名的垃圾箱，编号空间都是 7。键是 (文件夹原始名, 邮件编号)。
type Flags = BTreeMap<(&'static str, u32), bool>;
const JUNK_RAW: &str = "&V4NXPpCuTvY-";

fn request(mail_id: i64, folder: &str, kind: FolderKind, remote_id: &str, seen: bool) -> SeenRequest {
    SeenRequest { mail_id, folder: folder.into(), kind, remote_id: remote_id.into(), seen }
}
fn inbox(mail_id: i64, uid: u32, seen: bool) -> SeenRequest {
    request(mail_id, "INBOX", FolderKind::Inbox, &format!("imap:7:{uid}"), seen)
}
fn junk(mail_id: i64, uid: u32, seen: bool) -> SeenRequest {
    request(mail_id, "垃圾邮件", FolderKind::Junk, &format!("imap:7:{uid}"), seen)
}

async fn run(case: Case, requests: &[SeenRequest]) -> (Result<SeenReport>, Vec<String>, Flags) {
    let flags = Arc::new(Mutex::new(Flags::from([
        (("INBOX", 1), false),
        (("INBOX", 2), false),
        (("INBOX", 3), true),
        ((JUNK_RAW, 5), false),
    ])));
    let in_server = flags.clone();
    let mut selected = "";
    let (ep, auth, server) = fixture(move |cmd| {
        let mut flags = in_server.lock().unwrap();
        let mut out = String::new();
        if cmd == "CAPABILITY" {
            out += "* CAPABILITY IMAP4rev1\r\n";
        } else if cmd == r#"LIST "" "*""# {
            out += "* LIST () \"/\" INBOX\r\n";
            out += &format!("* LIST (\\Junk) \"/\" {JUNK_RAW}\r\n");
            out += "* LIST (\\Sent) \"/\" Sent\r\n";
        } else if let Some(name) = cmd.strip_prefix("SELECT ") {
            selected = if name == "\"INBOX\"" { "INBOX" } else { JUNK_RAW };
            out += "* OK [UIDVALIDITY 7] valid\r\n";
            match case {
                Case::NoSeenFlag => out += "* OK [PERMANENTFLAGS (\\Deleted \\*)] limited\r\n",
                Case::NoPermanentFlags => {}
                Case::NotSticky => out += "* NO [UIDNOTSTICKY] unstable\r\n",
                _ => out += "* OK [PERMANENTFLAGS (\\Seen \\Deleted)] allowed\r\n",
            }
            out += if case == Case::ReadOnly { "OK [READ-ONLY]" } else { "OK [READ-WRITE]" };
            return Some(out);
        } else if let Some(arg) = cmd.strip_prefix("UID STORE ") {
            match case {
                Case::StoreDenied => return Some("NO".into()),
                Case::DropOnStore => return None,
                _ => {}
            }
            let (uids, change) = arg.split_once(' ').unwrap();
            let seen = match change {
                r"+FLAGS (\Seen)" => true,
                r"-FLAGS (\Seen)" => false,
                other => panic!("意外的标记修改：{other}"),
            };
            for uid in uids.split(',') {
                let uid: u32 = uid.parse().unwrap();
                let Some(current) = flags.get_mut(&(selected, uid)) else {
                    continue;
                };
                if case != Case::NoEffect {
                    *current = seen;
                }
                if case != Case::NoEcho {
                    let shown = if *current { r"\Seen" } else { "" };
                    out += &format!("* 1 FETCH (UID {uid} FLAGS ({shown}))\r\n");
                }
            }
        } else {
            panic!("不应发送此命令：{cmd}");
        }
        out += "OK";
        Some(out)
    })
    .await;
    let result = store_seen(&ep, &auth, requests).await;
    let commands = server.await.unwrap();
    let flags = flags.lock().unwrap().clone();
    (result, commands, flags)
}

fn writes(commands: &[String]) -> Vec<&String> {
    commands.iter().filter(|c| c.starts_with("UID STORE")).collect()
}

#[tokio::test]
async fn 同一文件夹的标已读和标未读各合成一条命令() {
    let (result, commands, flags) =
        run(Case::Normal, &[inbox(10, 1, true), inbox(11, 2, true), inbox(12, 3, false)]).await;

    let report = result.unwrap();
    assert_eq!(report.stored, vec![(12, false), (10, true), (11, true)]);
    assert!(report.abandoned.is_empty() && report.failed.is_empty());
    assert_eq!(
        writes(&commands),
        vec![r"UID STORE 3 -FLAGS (\Seen)", r"UID STORE 1,2 +FLAGS (\Seen)"]
    );
    // 以可写方式打开，而且只打开一次
    assert_eq!(commands.iter().filter(|c| c.starts_with("SELECT")).count(), 1);
    assert!(commands.contains(&"SELECT \"INBOX\"".to_string()));
    // 服务器上的状态确实变了
    assert!(flags[&("INBOX", 1)]);
    assert!(flags[&("INBOX", 2)]);
    assert!(!flags[&("INBOX", 3)]);
    // 没点名的邮件不受影响
    assert!(!flags[&(JUNK_RAW, 5)]);
}

#[tokio::test]
async fn 多个文件夹分别打开并使用服务器的原始文件夹名() {
    let (result, commands, flags) = run(Case::Normal, &[junk(20, 5, true), inbox(10, 1, true)]).await;

    assert_eq!(result.unwrap().stored, vec![(10, true), (20, true)]);
    // 缓存里是解码后的"垃圾邮件"，发给服务器的必须是原始编码
    assert!(commands.contains(&format!("SELECT \"{JUNK_RAW}\"")));
    assert!(flags[&(JUNK_RAW, 5)] && flags[&("INBOX", 1)]);
}

#[tokio::test]
async fn 编号空间对不上的邮件放弃回写且不发写命令() {
    let stale = request(10, "INBOX", FolderKind::Inbox, "imap:999:1", true);
    let broken = request(11, "INBOX", FolderKind::Inbox, "不是合法标识", true);
    let (result, commands, flags) = run(Case::Normal, &[stale, broken]).await;

    let report = result.unwrap();
    assert!(report.stored.is_empty() && report.failed.is_empty());
    assert_eq!(report.abandoned.iter().map(|(id, _)| *id).collect::<Vec<_>>(), vec![10, 11]);
    assert!(report.abandoned[0].1.contains("编号已重置"));
    assert!(writes(&commands).is_empty());
    assert!(!flags[&("INBOX", 1)]);
}

#[tokio::test]
async fn 邮件编号不稳定的文件夹同样放弃() {
    let (result, commands, _) = run(Case::NotSticky, &[inbox(10, 1, true)]).await;
    assert_eq!(result.unwrap().abandoned.len(), 1);
    assert!(writes(&commands).is_empty());
}

#[tokio::test]
async fn 只读或不能保存已读标记的文件夹放弃且说明原因() {
    let (result, commands, _) = run(Case::ReadOnly, &[inbox(10, 1, true)]).await;
    let report = result.unwrap();
    assert!(report.abandoned[0].1.contains("只读"));
    assert!(writes(&commands).is_empty());

    let (result, commands, _) = run(Case::NoSeenFlag, &[inbox(10, 1, true)]).await;
    let report = result.unwrap();
    assert!(report.abandoned[0].1.contains("不支持"));
    assert!(writes(&commands).is_empty());
}

#[tokio::test]
async fn 服务器没有列出可保存的标记时按可以保存处理() {
    let (result, _, flags) = run(Case::NoPermanentFlags, &[inbox(10, 1, true)]).await;
    assert_eq!(result.unwrap().stored, vec![(10, true)]);
    assert!(flags[&("INBOX", 1)]);
}

#[tokio::test]
async fn 服务器拒绝写入时留待下次并继续处理其他文件夹() {
    let (result, commands, flags) = run(Case::StoreDenied, &[inbox(10, 1, true), junk(20, 5, true)]).await;

    let report = result.unwrap();
    assert!(report.stored.is_empty() && report.abandoned.is_empty());
    assert_eq!(report.failed.iter().map(|(id, _)| *id).collect::<Vec<_>>(), vec![10, 20]);
    // 拒绝不等于断线：第二个文件夹照样尝试
    assert_eq!(writes(&commands).len(), 2);
    assert!(!flags[&("INBOX", 1)]);
}

#[tokio::test]
async fn 写入时断线则后面的文件夹不再尝试且全部留待下次() {
    let (result, commands, _) = run(Case::DropOnStore, &[inbox(10, 1, true), junk(20, 5, true)]).await;

    let report = result.unwrap();
    assert_eq!(report.failed.iter().map(|(id, _)| *id).collect::<Vec<_>>(), vec![10, 20]);
    assert!(report.failed[0].1.contains("断开"), "{}", report.failed[0].1);
    assert_eq!(writes(&commands).len(), 1);
    assert_eq!(commands.iter().filter(|c| c.starts_with("SELECT")).count(), 1);
}

#[tokio::test]
async fn 服务器确认了命令但状态没变时不算成功() {
    let (result, _, _) = run(Case::NoEffect, &[inbox(10, 1, true)]).await;
    let report = result.unwrap();
    assert!(report.stored.is_empty());
    assert!(report.failed[0].1.contains("没有变化"));
}

#[tokio::test]
async fn 服务器不回报标记时以命令被确认为准() {
    let (result, _, flags) = run(Case::NoEcho, &[inbox(10, 1, true)]).await;
    assert_eq!(result.unwrap().stored, vec![(10, true)]);
    assert!(flags[&("INBOX", 1)]);
}

#[tokio::test]
async fn 文件夹在服务器上找不到时留待下次且不影响其他文件夹() {
    let missing = request(30, "已改名的文件夹", FolderKind::Junk, "imap:7:5", true);
    let (result, commands, flags) = run(Case::Normal, &[missing, inbox(10, 1, true)]).await;

    let report = result.unwrap();
    assert_eq!(report.stored, vec![(10, true)]);
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].0, 30);
    assert!(report.failed[0].1.contains("文件夹已变化"));
    assert_eq!(commands.iter().filter(|c| c.starts_with("SELECT")).count(), 1);
    assert!(!flags[&(JUNK_RAW, 5)]);
}

#[tokio::test]
async fn 没有要写的内容时不建立连接() {
    // 这个端口上没有服务；如果去连接就会报错
    let port = TcpListener::bind(("127.0.0.1", 0)).await.unwrap().local_addr().unwrap().port();
    let ep = ImapEndpoint {
        host: "127.0.0.1".into(),
        port,
        security: ImapSecurity::None,
        accept_invalid_certs: false,
    };
    let auth = ImapAuth::Password { user: "u".into(), password: "p".into() };
    assert_eq!(store_seen(&ep, &auth, &[]).await.unwrap(), SeenReport::default());
    // 有内容要写而连不上时，整体报错，由调用方把全部修改留到下次
    assert!(store_seen(&ep, &auth, &[inbox(10, 1, true)]).await.is_err());
}
