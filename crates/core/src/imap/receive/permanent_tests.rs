//! 真实环回字节流；99 模拟另一客户端已标记为删除的邮件。
use super::*;
use std::sync::{Arc, Mutex};

const STORE: &str = r"UID STORE 42 +FLAGS.SILENT (\Deleted)";
const EXPUNGE: &str = "UID EXPUNGE 42";

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
enum Case {
    Uidplus,
    Rev2,
    Rev2NotEnabled,
    Missing,
    Gmail,
    WrongFolder,
    Reset,
    NotSticky,
    ReadOnly,
    NoDeletedFlag,
    Gone,
    WrongUid,
    StoreDenied,
    LostStore,
    ExpungeDenied,
    LostExpunge,
    NoEffect,
    NoExpungeReport,
    LostCheck,
}
type Contents = BTreeMap<u32, bool>;
async fn run(case: Case) -> (Result<()>, Vec<String>, Contents) {
    use Case::*;
    let data = Arc::new(Mutex::new(Contents::from([(42, false), (99, true)])));
    let in_server = data.clone();
    let mut attempted = false;
    let (ep, auth, server) = fixture(move |cmd| {
        let mut data = in_server.lock().unwrap();
        let out = match cmd {
            "CAPABILITY" => match case {
                Rev2 | Rev2NotEnabled => "* CAPABILITY IMAP4rev1 IMAP4rev2\r\nOK",
                Missing => "* CAPABILITY IMAP4rev1 MOVE\r\nOK",
                Gmail => "* CAPABILITY IMAP4rev1 UIDPLUS x-gm-ext-1\r\nOK",
                _ => "* CAPABILITY IMAP4rev1 uidplus\r\nOK",
            },
            "ENABLE IMAP4rev2" if case == Rev2 => "* ENABLED IMAP4rev2\r\nOK",
            "ENABLE IMAP4rev2" if case == Rev2NotEnabled => "* ENABLED\r\nOK",
            r#"LIST "" "*""# => if case == WrongFolder { "* LIST (\\Sent) \"/\" Junk\r\nOK" } else { "* LIST (\\Junk) \"/\" Junk\r\nOK" },
            r#"SELECT "Junk""# => match case {
                Reset => "* OK [UIDVALIDITY 123] reset\r\nOK [READ-WRITE]",
                NotSticky => "* OK [UIDVALIDITY 7] valid\r\n* NO [UIDNOTSTICKY] unstable\r\nOK [READ-WRITE]",
                ReadOnly => "* OK [UIDVALIDITY 7] valid\r\nOK [READ-ONLY]",
                NoDeletedFlag => "* OK [UIDVALIDITY 7] valid\r\n* OK [PERMANENTFLAGS (\\Seen \\*)] allowed\r\nOK [READ-WRITE]",
                _ => "* OK [UIDVALIDITY 7] valid\r\n* OK [PERMANENTFLAGS (\\Deleted \\Seen)] allowed\r\nOK [READ-WRITE]",
            },
            "UID FETCH 42 (UID)" if case == Rev2 => {
                if data.contains_key(&42) { "* 1 FETCH (UID 42)\r\nOK" } else { "OK" }
            }
            "UID SEARCH UID 42" if case != Rev2 => {
                if case == LostCheck && attempted { return None; }
                if case == Gone || !data.contains_key(&42) { "* SEARCH\r\nOK" }
                else if case == WrongUid { "* SEARCH 99\r\nOK" }
                else { "* SEARCH 42\r\nOK" }
            }
            STORE => {
                if case == StoreDenied { return Some("NO".into()); }
                assert!(!data.insert(42, true).unwrap(), "不重发标记");
                if case == LostStore { return None; }
                "OK"
            }
            EXPUNGE => {
                assert!(!attempted, "不重发定向清除");
                attempted = true;
                if case == ExpungeDenied { "NO" }
                else if case == NoEffect { "* 1 EXPUNGE\r\nOK" }
                else {
                    assert_eq!(data.remove(&42), Some(true));
                    if case == LostExpunge { return None; }
                    if case == NoExpungeReport { "OK" } else { "* 1 EXPUNGE\r\nOK" }
                }
            }
            other => panic!("不应发送的命令：{other}"),
        };
        Some(out.to_string())
    }).await;
    let res = permanent_delete(&ep, &auth, "Junk", FolderKind::Junk, "imap:7:42").await;
    let cmds = server.await.unwrap();
    let data = Arc::try_unwrap(data).unwrap().into_inner().unwrap();
    assert_eq!(data.get(&99), Some(&true), "另一封已标记邮件应原样保留");
    (res, cmds, data)
}

#[tokio::test]
async fn 永久删除精确一封且不清理其他客户端的已标记项() {
    for case in [Case::Uidplus, Case::Rev2] {
        let (result, cmds, data) = run(case).await;
        result.unwrap();
        assert!(!data.contains_key(&42));
        let writes: Vec<_> = cmds
            .iter()
            .filter(|s| s.starts_with("UID STORE") || s.starts_with("UID EXPUNGE"))
            .collect();
        assert_eq!(writes, [STORE, EXPUNGE]);
    }
}

#[tokio::test]
async fn 永久删除能力来源或编号未核对时零写入() {
    use Case::*;
    for case in [
        Missing,
        Gmail,
        Rev2NotEnabled,
        WrongFolder,
        Reset,
        NotSticky,
        ReadOnly,
        NoDeletedFlag,
        Gone,
        WrongUid,
    ] {
        let (result, cmds, data) = run(case).await;
        assert!(result.is_err(), "{case:?}");
        assert_eq!(data.get(&42), Some(&false));
        assert!(!cmds.iter().any(|s| s == STORE || s == EXPUNGE));
        if matches!(case, Missing | Gmail) {
            assert_eq!(cmds, ["CAPABILITY"]);
        }
    }
}

#[tokio::test]
async fn 永久删除未确认时不向上层报成功不重发() {
    use Case::*;
    for case in [
        StoreDenied,
        LostStore,
        ExpungeDenied,
        LostExpunge,
        NoEffect,
        NoExpungeReport,
        LostCheck,
    ] {
        let (result, cmds, data) = run(case).await;
        assert!(
            result.unwrap_err().to_string().contains("未确定"),
            "{case:?}"
        );
        assert_eq!(cmds.iter().filter(|s| *s == STORE).count(), 1);
        assert_eq!(
            cmds.iter().filter(|s| *s == EXPUNGE).count(),
            usize::from(!matches!(case, StoreDenied | LostStore))
        );
        assert_eq!(
            data.get(&42).copied(),
            match case {
                StoreDenied => Some(false),
                LostStore | ExpungeDenied | NoEffect => Some(true),
                _ => None,
            }
        );
    }
}
