//! 附件按部件分段下载：走真实的环回字节流，服务器由测试按命令脚本应答。
use super::*;
use crate::attachment::{AttachmentInfo, VecSink};
use crate::imap::receive::attachment::{PartReader, RemoteMail, structure};
use base64::Engine;
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};

type Reply = Arc<Mutex<dyn FnMut(&str) -> Option<Vec<u8>> + Send>>;

/// 和 `fixture` 一样的脚本化服务器，但能先后接 `connections` 个连接（退路要重新连接）。
async fn server(
    connections: usize,
    mut reply: impl FnMut(&str) -> Option<String> + Send + 'static,
) -> (ImapEndpoint, ImapAuth, tokio::task::JoinHandle<Vec<String>>) {
    byte_server(connections, move |cmd| reply(cmd).map(String::into_bytes)).await
}

/// 应答可以带任意字节（例如头里直接写着 GBK 字节的整封原文）。
async fn byte_server(
    connections: usize,
    reply: impl FnMut(&str) -> Option<Vec<u8>> + Send + 'static,
) -> (ImapEndpoint, ImapAuth, tokio::task::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let reply: Reply = Arc::new(Mutex::new(reply));
    let task = tokio::spawn(async move {
        let mut cmds = vec![];
        for _ in 0..connections {
            let Ok((socket, _)) = listener.accept().await else { break };
            let (r, mut w) = socket.into_split();
            let mut lines = BufReader::new(r).lines();
            w.write_all(b"* OK loopback\r\n").await.unwrap();
            while let Ok(Some(line)) = lines.next_line().await {
                let (tag, cmd) = line.split_once(' ').unwrap();
                let response = if cmd.starts_with("LOGIN") {
                    Some(b"OK".to_vec())
                } else if cmd == "LOGOUT" {
                    Some(b"* BYE\r\nOK".to_vec())
                } else {
                    cmds.push(cmd.to_owned());
                    (reply.lock().unwrap())(cmd)
                };
                let Some(response) = response else { break };
                let split = response.windows(2).rposition(|w| w == b"\r\n");
                let (untagged, status) = match split {
                    Some(at) => (&response[..at], &response[at + 2..]),
                    None => (&[][..], &response[..]),
                };
                if !untagged.is_empty() {
                    w.write_all(untagged).await.unwrap();
                    w.write_all(b"\r\n").await.unwrap();
                }
                w.write_all(format!("{tag} {} fixture\r\n", String::from_utf8_lossy(status)).as_bytes()).await.unwrap();
                if cmd == "LOGOUT" {
                    break;
                }
            }
        }
        cmds
    });
    let ep = ImapEndpoint { host: "127.0.0.1".into(), port, security: ImapSecurity::None, accept_invalid_certs: false };
    (ep, ImapAuth::Password { user: "local".into(), password: "fixture".into() }, task)
}

const MAIL: RemoteMail<'static> = RemoteMail { folder: "INBOX", kind: FolderKind::Inbox, remote_id: "imap:7:42" };

/// 文件夹相关的固定应答；`validity` 是 EXAMINE 报的编号空间。
fn common(cmd: &str, validity: u32) -> Option<String> {
    Some(match cmd {
        "CAPABILITY" => "* CAPABILITY IMAP4rev1\r\nOK".into(),
        r#"LIST "" "*""# => "* LIST () \"/\" INBOX\r\nOK".into(),
        r#"EXAMINE "INBOX""# => format!("* OK [UIDVALIDITY {validity}] current\r\nOK"),
        _ => return None,
    })
}

/// 服务器按 `BODY.PEEK[部件]<偏移.长度>` 切出内容。`short_at` 给出时，从这个偏移起故意少给。
fn section(cmd: &str, path: &str, data: &[u8], short_at: Option<usize>) -> Option<String> {
    let rest = cmd.strip_prefix(&format!("UID FETCH 42 (UID BODY.PEEK[{path}]<"))?.strip_suffix(">)")?;
    let (offset, len) = rest.split_once('.')?;
    let (offset, len): (usize, usize) = (offset.parse().ok()?, len.parse().ok()?);
    let end = (offset + len).min(data.len());
    let end = match short_at {
        Some(at) if offset >= at => (offset + 1).min(end),
        _ => end,
    };
    let piece = String::from_utf8_lossy(&data[offset.min(end)..end]).into_owned();
    Some(format!("* 5 FETCH (UID 42 BODY[{path}]<{offset}> {{{}}}\r\n{piece})\r\nOK", piece.len()))
}

fn bodystructure(attachment: &str) -> String {
    format!("* 5 FETCH (UID 42 RFC822.SIZE 900000 BODYSTRUCTURE ((\"TEXT\" \"PLAIN\" (\"CHARSET\" \"UTF-8\") NIL NIL \"7BIT\" 5 1){attachment} \"MIXED\"))\r\nOK")
}

fn digest(bytes: &[u8]) -> Vec<u8> {
    Sha256::digest(bytes).to_vec()
}

async fn read_all(reader: &mut PartReader, item: &AttachmentInfo, chunk: usize) -> Result<Vec<u8>> {
    let mut sink = VecSink::new(1 << 24);
    let n = reader.read(item, &mut sink, chunk).await?;
    assert_eq!(n as usize, sink.bytes.len());
    Ok(sink.bytes)
}

#[tokio::test]
async fn 按部件分段取回后内容一致且只用只读命令() {
    let original: Vec<u8> = (0..1000u32).map(|i| (i * 7919 % 251) as u8).collect();
    let encoded = base64::engine::general_purpose::STANDARD.encode(&original);
    let wire: String = encoded.as_bytes().chunks(76).map(|l| format!("{}\r\n", String::from_utf8_lossy(l))).collect();
    let wire = wire.trim_end().to_owned();
    let structure_line = bodystructure(&format!(
        "(\"APPLICATION\" \"OCTET-STREAM\" (\"NAME\" \"data.bin\") NIL NIL \"BASE64\" {} NIL (\"ATTACHMENT\" (\"FILENAME\" \"data.bin\")))",
        wire.len()
    ));
    let served = wire.clone();
    let (ep, auth, task) = server(1, move |cmd| {
        common(cmd, 7).or_else(|| match cmd {
            "UID FETCH 42 (UID RFC822.SIZE BODYSTRUCTURE)" => Some(structure_line.clone()),
            _ => section(cmd, "2", served.as_bytes(), None).or_else(|| panic!("意外的命令：{cmd}")),
        })
    })
    .await;
    let mut reader = PartReader::open(&ep, &auth, &MAIL, false).await.unwrap();
    let manifest = reader.manifest(None);
    assert_eq!(manifest.items.len(), 1);
    let item = manifest.items[0].clone();
    assert_eq!((item.part.as_str(), item.name.as_str(), item.approx, manifest.small), ("2", "data.bin", true, false));
    // 每段 10 字节：段的边界落在 base64 的四字符组中间、也落在行中间
    let got = read_all(&mut reader, &item, 10).await.unwrap();
    reader.close().await;
    assert_eq!(digest(&got), digest(&original));
    let cmds = task.await.unwrap();
    assert!(cmds.iter().any(|c| c == r#"EXAMINE "INBOX""#));
    let fetches: Vec<&String> = cmds.iter().filter(|c| c.starts_with("UID FETCH")).collect();
    assert_eq!(fetches.len(), 1 + wire.len().div_ceil(10));
    assert!(fetches.iter().all(|c| c.contains("BODYSTRUCTURE") || c.contains("BODY.PEEK[")), "{fetches:?}");
    assert!(!cmds.iter().any(|c| c.starts_with("SELECT") || c.contains("STORE") || c.contains("BODY[")), "{cmds:?}");
}

#[tokio::test]
async fn quoted_printable的软换行跨段也能还原() {
    let wire = "=E4=BD=A0=\r\n=E5=A5=BD =3D end=\r\n";
    let structure_line = bodystructure(&format!(
        "(\"TEXT\" \"PLAIN\" (\"CHARSET\" \"UTF-8\") NIL NIL \"QUOTED-PRINTABLE\" {} 2 NIL (\"ATTACHMENT\" (\"FILENAME\" \"note.txt\")))",
        wire.len()
    ));
    let (ep, auth, task) = server(1, move |cmd| {
        common(cmd, 7).or_else(|| match cmd {
            "UID FETCH 42 (UID RFC822.SIZE BODYSTRUCTURE)" => Some(structure_line.clone()),
            _ => section(cmd, "2", wire.as_bytes(), None),
        })
    })
    .await;
    let mut reader = PartReader::open(&ep, &auth, &MAIL, false).await.unwrap();
    let item = reader.manifest(None).items[0].clone();
    assert_eq!(item.name, "note.txt");
    for chunk in [1, 3, 4, 7] {
        assert_eq!(read_all(&mut reader, &item, chunk).await.unwrap(), "你好 = end".as_bytes(), "每段 {chunk} 字节");
    }
    reader.close().await;
    task.await.unwrap();
}

#[tokio::test]
async fn 文件夹编号空间变了就不取() {
    let (ep, auth, task) = server(1, |cmd| common(cmd, 8).or_else(|| panic!("编号空间变了不应再发：{cmd}"))).await;
    let error = PartReader::open(&ep, &auth, &MAIL, true).await.err().unwrap();
    assert!(error.to_string().contains("重新收取"), "{error}");
    let cmds = task.await.unwrap();
    assert!(!cmds.iter().any(|c| c.starts_with("UID FETCH")), "{cmds:?}");
}

#[tokio::test]
async fn 部件号对不上时按唯一的名字和类型找而找不到唯一就报错() {
    let wire = "SGVsbG8=";
    let pdf = |name: &str| {
        format!("(\"APPLICATION\" \"PDF\" (\"NAME\" \"{name}\") NIL NIL \"BASE64\" {} NIL (\"ATTACHMENT\" (\"FILENAME\" \"{name}\")))", wire.len())
    };
    let one = bodystructure(&pdf("a.pdf"));
    let (ep, auth, task) = server(1, move |cmd| {
        common(cmd, 7).or_else(|| match cmd {
            "UID FETCH 42 (UID RFC822.SIZE BODYSTRUCTURE)" => Some(one.clone()),
            _ => section(cmd, "2", wire.as_bytes(), None),
        })
    })
    .await;
    let mut reader = PartReader::open(&ep, &auth, &MAIL, false).await.unwrap();
    // 收取时记下的部件号是 3（之后服务器上的结构变了），名字和类型对得上唯一一项
    let mut moved = reader.manifest(None).items[0].clone();
    moved.part = "3".into();
    assert_eq!(read_all(&mut reader, &moved, 1024).await.unwrap(), b"Hello");
    // 名字对不上：不猜
    let mut other = moved.clone();
    other.name = "b.pdf".into();
    assert!(read_all(&mut reader, &other, 1024).await.unwrap_err().to_string().contains("对不上"));
    reader.close().await;
    task.await.unwrap();

    // 两项名字类型都一样，部件号又对不上：不知道是哪一个
    let two = bodystructure(&format!("{}{}", pdf("a.pdf"), pdf("a.pdf")));
    let (ep, auth, task) = server(1, move |cmd| {
        common(cmd, 7).or_else(|| match cmd {
            "UID FETCH 42 (UID RFC822.SIZE BODYSTRUCTURE)" => Some(two.clone()),
            other => panic!("不应去取内容：{other}"),
        })
    })
    .await;
    let mut reader = PartReader::open(&ep, &auth, &MAIL, false).await.unwrap();
    let mut ghost = reader.manifest(None).items[0].clone();
    ghost.part = "9".into();
    assert!(read_all(&mut reader, &ghost, 1024).await.is_err());
    reader.close().await;
    task.await.unwrap();
}

#[tokio::test]
async fn 某段比结构里写的短时报错() {
    let wire = "QUJDREVGR0hJSktMTU5PUA==";
    let structure_line = bodystructure(&format!(
        "(\"APPLICATION\" \"OCTET-STREAM\" NIL NIL NIL \"BASE64\" {} NIL (\"ATTACHMENT\" (\"FILENAME\" \"x.bin\")))",
        wire.len()
    ));
    let (ep, auth, task) = server(1, move |cmd| {
        common(cmd, 7).or_else(|| match cmd {
            "UID FETCH 42 (UID RFC822.SIZE BODYSTRUCTURE)" => Some(structure_line.clone()),
            _ => section(cmd, "2", wire.as_bytes(), Some(8)),
        })
    })
    .await;
    let mut reader = PartReader::open(&ep, &auth, &MAIL, false).await.unwrap();
    let item = reader.manifest(None).items[0].clone();
    let error = read_all(&mut reader, &item, 8).await.unwrap_err();
    assert!(error.to_string().contains("短"), "{error}");
    reader.close().await;
    task.await.unwrap();
}

#[tokio::test]
async fn 邮件已被移走时给出对应的提示() {
    let (ep, auth, task) = server(1, |cmd| {
        common(cmd, 7).or_else(|| match cmd {
            "UID FETCH 42 (UID RFC822.SIZE BODYSTRUCTURE)" => Some("OK".into()),
            "UID SEARCH UID 42" => Some("* SEARCH\r\nOK".into()),
            other => panic!("意外的命令：{other}"),
        })
    })
    .await;
    let error = PartReader::open(&ep, &auth, &MAIL, false).await.err().unwrap();
    assert!(error.to_string().contains("找不到这封邮件"), "{error}");
    task.await.unwrap();
}

#[tokio::test]
async fn 取不到结构的小邮件整封取回再拆() {
    let raw = "Subject: x\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nbody\r\n--b\r\nContent-Type: text/plain; name=a.txt\r\nContent-Disposition: attachment; filename=a.txt\r\nContent-Transfer-Encoding: base64\r\n\r\n5L2g5aW9\r\n--b--\r\n";
    let (ep, auth, task) = server(2, move |cmd| {
        common(cmd, 7).or_else(|| match cmd {
            // 结构解析不了（服务器拒绝）：退回整封取回
            "UID FETCH 42 (UID RFC822.SIZE BODYSTRUCTURE)" => Some("NO cannot".into()),
            s if s == format!("UID FETCH 42 (UID RFC822.SIZE BODY.PEEK[]<0.{RAW_LIMIT}>)") => {
                Some(format!("* 5 FETCH (UID 42 RFC822.SIZE {len} BODY[]<0> {{{len}}}\r\n{raw})\r\nOK", len = raw.len()))
            }
            other => panic!("意外的命令：{other}"),
        })
    })
    .await;
    // 不是小邮件时不走退路
    let mut reader = PartReader::open(&ep, &auth, &MAIL, true).await.unwrap();
    let item = reader.manifest(None).items[0].clone();
    assert_eq!((item.part.as_str(), item.name.as_str()), ("2", "a.txt"));
    assert_eq!(read_all(&mut reader, &item, 4).await.unwrap(), "你好".as_bytes());
    reader.close().await;
    let cmds = task.await.unwrap();
    assert_eq!(cmds.iter().filter(|c| c.starts_with("EXAMINE")).count(), 2, "重新连接后再只读打开");
}

#[tokio::test]
async fn 给旧缓存补清单只取结构() {
    let structure_line = "* 5 FETCH (UID 42 RFC822.SIZE 4000 BODYSTRUCTURE (((\"TEXT\" \"HTML\" (\"CHARSET\" \"UTF-8\") NIL NIL \"7BIT\" 30 1)(\"IMAGE\" \"PNG\" NIL \"<logo@x>\" NIL \"BASE64\" 100) \"RELATED\")(\"APPLICATION\" \"PDF\" (\"NAME\" \"=?UTF-8?B?5oql5ZGKLnBkZg==?=\") NIL NIL \"BASE64\" 1000) \"MIXED\"))\r\nOK";
    let (ep, auth, task) = server(1, move |cmd| {
        common(cmd, 7).or_else(|| match cmd {
            "UID FETCH 42 (UID RFC822.SIZE BODYSTRUCTURE)" => Some(structure_line.into()),
            other => panic!("补清单不应取内容：{other}"),
        })
    })
    .await;
    let manifest = structure(&ep, &auth, &MAIL, Some("<img src=cid:logo@x>")).await.unwrap();
    let got: Vec<(&str, &str, bool)> = manifest.items.iter().map(|i| (i.part.as_str(), i.name.as_str(), i.inline)).collect();
    assert_eq!(got, [("1.2", "", true), ("2", "报告.pdf", false)]);
    assert_eq!((manifest.count, manifest.small), (1, true));
    task.await.unwrap();
}

/// 收取时整封解析的小邮件，按收取时的路子算清单。
fn received_manifest(raw: &[u8]) -> crate::attachment::Manifest {
    parse_message(raw, false, None, true, "INBOX", FolderKind::Inbox, MAIL.remote_id.into()).attachments.expect("小邮件收取时就有清单")
}

#[tokio::test]
async fn 头里直接写着gbk文件名的小邮件和服务器的结构对不上时整封取回再拆() {
    let gbk_name: &[u8] = b"\xB1\xA8\xB8\xE6.pdf";
    let mut raw = b"Subject: x\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nbody\r\n--b\r\nContent-Type: application/pdf; name=\"".to_vec();
    raw.extend_from_slice(gbk_name);
    raw.extend_from_slice(b"\"\r\nContent-Disposition: attachment; filename=\"");
    raw.extend_from_slice(gbk_name);
    raw.extend_from_slice(b"\"\r\nContent-Transfer-Encoding: base64\r\n\r\nSGVsbG8=\r\n--b--\r\n");
    let manifest = received_manifest(&raw);
    let item = manifest.items[0].clone();
    assert_eq!((item.part.as_str(), item.name.as_str(), manifest.small), ("2", "报告.pdf", true), "收取时按 GB18030 解出名字");

    // 服务器把同样的 8 位字节原样放进结构，解出来是乱码，和清单里的名字对不上
    let mut structure_line = format!("* 5 FETCH (UID 42 RFC822.SIZE {} BODYSTRUCTURE ((\"TEXT\" \"PLAIN\" NIL NIL NIL \"7BIT\" 4 1)(\"APPLICATION\" \"PDF\" (\"NAME\" {{8}}\r\n", raw.len()).into_bytes();
    structure_line.extend_from_slice(gbk_name);
    structure_line.extend_from_slice(b") NIL NIL \"BASE64\" 8 NIL (\"ATTACHMENT\" (\"FILENAME\" {8}\r\n");
    structure_line.extend_from_slice(gbk_name);
    structure_line.extend_from_slice(b"))) \"MIXED\"))\r\nOK");
    let whole = format!("UID FETCH 42 (UID RFC822.SIZE BODY.PEEK[]<0.{RAW_LIMIT}>)");
    let served = raw.clone();
    let (ep, auth, task) = byte_server(1, move |cmd| {
        common(cmd, 7).map(String::into_bytes).or_else(|| match cmd {
            "UID FETCH 42 (UID RFC822.SIZE BODYSTRUCTURE)" => Some(structure_line.clone()),
            s if s == whole => {
                let mut reply = format!("* 5 FETCH (UID 42 RFC822.SIZE {len} BODY[]<0> {{{len}}}\r\n", len = served.len()).into_bytes();
                reply.extend_from_slice(&served);
                reply.extend_from_slice(b")\r\nOK");
                Some(reply)
            }
            other => panic!("意外的命令：{other}"),
        })
    })
    .await;
    let mut reader = PartReader::open(&ep, &auth, &MAIL, true).await.unwrap();
    assert_eq!(read_all(&mut reader, &item, 1024).await.unwrap(), b"Hello");
    // 同一封里再取一次不用再整封取回
    assert_eq!(read_all(&mut reader, &item, 1024).await.unwrap(), b"Hello");
    assert!(!reader.broken());
    reader.close().await;
    let cmds = task.await.unwrap();
    assert_eq!(cmds.iter().filter(|c| c.contains("BODY.PEEK[]")).count(), 1, "在同一条连接上只整封取回一次：{cmds:?}");
    assert_eq!(cmds.iter().filter(|c| c.starts_with("EXAMINE")).count(), 1, "不重新连接");
}

#[tokio::test]
async fn 摘要里没写类型的部件按封装的邮件下载() {
    let inner = "Subject: inner\r\n\r\nhello inner";
    let raw = format!("Subject: d\r\nContent-Type: multipart/mixed; boundary=a\r\n\r\n--a\r\nContent-Type: text/plain\r\n\r\nbody\r\n--a\r\nContent-Type: multipart/digest; boundary=d\r\n\r\n--d\r\n\r\n{inner}\r\n--d--\r\n--a--\r\n");
    let manifest = received_manifest(raw.as_bytes());
    let item = manifest.items[0].clone();
    assert_eq!(
        (item.part.as_str(), item.name.as_str(), item.mime.as_str(), item.kind),
        ("2.1", "inner.eml", "message/rfc822", crate::attachment::AttachmentKind::Message),
        "和服务器给的结构一样按 message/rfc822 算"
    );
    let structure_line = format!(
        "* 5 FETCH (UID 42 RFC822.SIZE {} BODYSTRUCTURE ((\"TEXT\" \"PLAIN\" NIL NIL NIL \"7BIT\" 4 1)((\"MESSAGE\" \"RFC822\" NIL NIL NIL \"7BIT\" {} (NIL \"inner\" NIL NIL NIL NIL NIL NIL NIL NIL) (\"TEXT\" \"PLAIN\" NIL NIL NIL \"7BIT\" 11 0) 2) \"DIGEST\") \"MIXED\"))\r\nOK",
        raw.len(),
        inner.len()
    );
    let (ep, auth, task) = server(1, move |cmd| {
        common(cmd, 7).or_else(|| match cmd {
            "UID FETCH 42 (UID RFC822.SIZE BODYSTRUCTURE)" => Some(structure_line.clone()),
            _ => section(cmd, "2.1", inner.as_bytes(), None).or_else(|| panic!("意外的命令：{cmd}")),
        })
    })
    .await;
    let mut reader = PartReader::open(&ep, &auth, &MAIL, true).await.unwrap();
    assert_eq!(read_all(&mut reader, &item, 1024).await.unwrap(), inner.as_bytes());
    reader.close().await;
    task.await.unwrap();
}
