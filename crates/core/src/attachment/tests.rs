use super::*;
use crate::Error;
use decode::decoded_len;
use std::sync::atomic::AtomicBool;

fn kinds(name: &str) -> String {
    safe_file_name(name, "application/pdf", AttachmentKind::File, 1)
}

#[test]
fn 文件名清洗挡住路径和设备名并保留扩展名() {
    assert_eq!(kinds("../../etc/passwd"), "_.._etc_passwd");
    assert_eq!(kinds("a\\b/c:d*e?f\"g<h>i|j.pdf"), "a_b_c_d_e_f_g_h_i_j.pdf");
    assert_eq!(kinds("报\u{0}告\u{7}\u{1b}.pdf"), "报告.pdf", "控制字符去掉");
    // 方向控制符能把 exe 伪装成 pdf：去掉之后露出真实的扩展名
    assert_eq!(kinds("invoice\u{202e}fdp.exe"), "invoicefdp.exe");
    assert!(is_risky(&kinds("invoice\u{202e}fdp.exe"), "application/pdf"));
    assert_eq!(kinds("零\u{200b}宽\u{feff}.pdf"), "零宽.pdf");
    assert_eq!(kinds(".hidden"), "hidden", "开头的点去掉");
    assert_eq!(kinds(".."), "附件-1.pdf");
    assert_eq!(kinds("  ..报告.pdf. . "), "报告.pdf", "首尾的点和空白去掉");
    assert_eq!(kinds("CON"), "_CON");
    assert_eq!(kinds("nul.txt"), "_nul.txt");
    assert_eq!(kinds("COM1.tar.gz"), "_COM1.tar.gz");
    assert_eq!(kinds("LPT9"), "_LPT9");
    assert_eq!(kinds("com¹.txt"), "_com¹.txt");
    assert_eq!(kinds("CONSOLE.txt"), "CONSOLE.txt", "只认完整的设备名");
    assert_eq!(kinds("COM10"), "COM10");
    // 300 个汉字截到 200 字节以内，扩展名保留
    let long = format!("{}.pdf", "报".repeat(300));
    let cut = kinds(&long);
    assert!(cut.len() <= 200 && cut.ends_with(".pdf") && cut.starts_with("报报"), "{cut}");
    // 太长的"扩展名"不当扩展名
    let odd = format!("名字.{}", "x".repeat(400));
    let cut = kinds(&odd);
    assert!(cut.len() <= 200 && cut.starts_with("名字.x"), "{cut}");
    // 没有名字时按类型生成
    assert_eq!(safe_file_name("", "application/pdf", AttachmentKind::File, 1), "附件-1.pdf");
    assert_eq!(safe_file_name("___", "application/x-unknown", AttachmentKind::File, 3), "附件-3.bin");
    assert_eq!(safe_file_name("", "image/png", AttachmentKind::File, 2), "附件-2.png");
    assert_eq!(safe_file_name("", "message/rfc822", AttachmentKind::Message, 4), "附件-4.eml");
    // 被转发的邮件补上 .eml
    assert_eq!(safe_file_name("会议纪要", "message/rfc822", AttachmentKind::Message, 1), "会议纪要.eml");
    assert_eq!(safe_file_name("会议纪要.EML", "message/rfc822", AttachmentKind::Message, 1), "会议纪要.EML");
    assert_eq!(safe_file_name("回复: 报价.pdf", "message/rfc822", AttachmentKind::Message, 1), "回复_ 报价.pdf.eml");
    assert_eq!(display_name("  名字\u{2066}x\u{2069}  "), "名字x");
    assert_eq!(display_name(&"字".repeat(400)).chars().count(), 255);
}

#[test]
fn 重名加序号且截短后序号仍在() {
    assert_eq!(numbered("报告.pdf", 2), "报告 (2).pdf");
    assert_eq!(numbered("README", 1), "README (1)");
    assert_eq!(numbered("archive.tar.gz", 1), "archive.tar (1).gz");
    let long = format!("{}.pdf", "报".repeat(66));
    let named = numbered(&long, 12);
    assert!(named.len() <= 200 && named.ends_with(" (12).pdf"), "{named}");
}

#[test]
fn 会执行代码的文件给出提示() {
    for name in [
        "setup.exe", "run.BAT", "a.ps1", "page.html", "x.svg", "Installer.dmg", "b.js", "c.lnk", "d.jar", "e.app",
        // 终端打开就执行的脚本和配置、位置文件、帮助文件、Java 启动文件、Excel 加载项
        "说明.tool", "启动.terminal", "会话.term", "报价.fileloc", "官网.webloc", "x.inetloc", "帮助.chm", "x.jnlp", "插件.xll",
        "控制台.msc", "x.wsc", "x.sct", "x.cab", "x.scf", "x.appinstaller", "x.scpt", "x.applescript", "x.workflow",
        // 带连字符的扩展名
        "设置.settingcontent-ms", "库.Library-MS",
    ] {
        assert!(is_risky(name, "application/octet-stream"), "{name}");
    }
    for name in ["报告.pdf", "数据.xlsx", "图.png", "说明.txt", "archive.zip", "noext", ".tool", "工具"] {
        assert!(!is_risky(name, "application/octet-stream"), "{name}");
    }
    assert!(is_risky("noext", "application/x-msdownload"));
    assert!(is_risky("page", "text/html"));
    assert!(is_risky("启动", "application/x-java-jnlp-file"));
    assert!(is_risky("帮助", "Application/vnd.ms-htmlhelp"));
}

fn decode_all(transfer: Transfer, input: &[u8]) -> Vec<u8> {
    let mut decoder = TransferDecoder::new(transfer);
    let mut out = Vec::new();
    decoder.push(input, &mut out);
    decoder.finish(&mut out);
    out
}

/// 在每一个位置切成两段喂进去，结果都要和整段一样。
fn every_split(transfer: Transfer, input: &[u8], expected: &[u8]) {
    assert_eq!(decode_all(transfer, input), expected, "整段");
    for cut in 0..=input.len() {
        let mut decoder = TransferDecoder::new(transfer);
        let mut out = Vec::new();
        decoder.push(&input[..cut], &mut out);
        decoder.push(&input[cut..], &mut out);
        decoder.finish(&mut out);
        assert_eq!(out, expected, "在第 {cut} 字节处切开：{:?}", String::from_utf8_lossy(input));
    }
    // 一个字节一个字节地喂
    let mut decoder = TransferDecoder::new(transfer);
    let mut out = Vec::new();
    for b in input {
        decoder.push(std::slice::from_ref(b), &mut out);
    }
    decoder.finish(&mut out);
    assert_eq!(out, expected, "逐字节");
}

#[test]
fn base64在任何位置切开结果都一样() {
    use base64::Engine;
    let data: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
    let encoded = base64::engine::general_purpose::STANDARD.encode(&data);
    let wrapped: String = encoded.as_bytes().chunks(76).map(|line| format!("{}\r\n", String::from_utf8_lossy(line))).collect();
    every_split(Transfer::Base64, wrapped.as_bytes(), &data);
    // 缺少补位符、夹杂字母表以外的字节
    every_split(Transfer::Base64, b"5oql5ZGKLnBkZg", "报告.pdf".as_bytes());
    every_split(Transfer::Base64, b"5o ql\t5Z!GK*Ln\nBk\r\nZg==", "报告.pdf".as_bytes());
    every_split(Transfer::Base64, b"QQ==QkM=", b"ABC");
    assert_eq!(decoded_len(wrapped.as_bytes(), Transfer::Base64), data.len() as u64);
}

#[test]
fn quoted_printable的软换行和转义被切开也照常解码() {
    every_split(Transfer::QuotedPrintable, b"abc=\r\ndef=3D=E4=BD=A0\r\nnext", "abcdef=你\r\nnext".as_bytes());
    every_split(Transfer::QuotedPrintable, b"soft=\nline", b"softline");
    // 行尾空白删掉，行中的保留；软换行前允许有空白
    every_split(Transfer::QuotedPrintable, b"a b  \r\nc\t\r\nd= \r\ne", b"a b\r\nc\r\nde");
    // 非法转义原样保留
    every_split(Transfer::QuotedPrintable, b"=G1 =4X =", b"=G1 =4X ");
    every_split(Transfer::QuotedPrintable, b"x= y", b"x= y");
    every_split(Transfer::QuotedPrintable, b"end=4", b"end=4");
    // 结尾的 `=` 是软换行：分隔线前的换行不属于部件内容
    every_split(Transfer::QuotedPrintable, b"tail=", b"tail");
    every_split(Transfer::QuotedPrintable, b"tail   ", b"tail");
    assert_eq!(decoded_len(b"=E4=BD=A0", Transfer::QuotedPrintable), 3);
    every_split(Transfer::Identity, b"=E4 \r\n", b"=E4 \r\n");
}

fn control<'a>(cancel: &'a AtomicBool, progress: &'a mut (dyn FnMut(DownloadProgress) + Send)) -> DownloadControl<'a> {
    DownloadControl { cancel, progress }
}

fn parts(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> =
        std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

#[test]
fn 落盘不覆盖已有文件且不留半截临时文件() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.pdf"), "原来的").unwrap();
    std::fs::write(dir.path().join("a (1).pdf"), "原来的 1").unwrap();
    let cancel = AtomicBool::new(false);
    let mut seen = Vec::new();
    let mut progress = |p: DownloadProgress| seen.push(p.done);
    let save = |name: &str, content: &[u8], progress: &mut (dyn FnMut(DownloadProgress) + Send)| {
        let mut target = TempTarget::new_in(dir.path()).unwrap();
        let mut ctl = control(&cancel, progress);
        let mut sink = target.sink(1024, &mut ctl, 0, 1, content.len() as u64);
        sink.write(content).unwrap();
        target.persist_unique(dir.path(), name).unwrap()
    };
    let path = save("a.pdf", b"new", &mut progress);
    assert_eq!(path.file_name().unwrap(), "a (2).pdf");
    assert_eq!(std::fs::read(&path).unwrap(), b"new");
    assert_eq!(std::fs::read_to_string(dir.path().join("a.pdf")).unwrap(), "原来的");
    assert_eq!(std::fs::read_to_string(dir.path().join("a (1).pdf")).unwrap(), "原来的 1");
    let plain = save("README", b"x", &mut progress);
    assert_eq!(plain.file_name().unwrap(), "README");
    let again = save("README", b"y", &mut progress);
    assert_eq!(again.file_name().unwrap(), "README (1)");
    assert_eq!(seen, [3, 1, 1]);
    assert!(parts(dir.path()).iter().all(|name| !name.ends_with(".part")));
}

#[cfg(unix)]
#[test]
fn 同名符号链接不被写穿() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let victim = outside.path().join("victim.txt");
    std::fs::write(&victim, "不能被改").unwrap();
    std::os::unix::fs::symlink(&victim, dir.path().join("说明.txt")).unwrap();
    let cancel = AtomicBool::new(false);
    let mut progress = |_: DownloadProgress| {};
    let mut target = TempTarget::new_in(dir.path()).unwrap();
    let mut ctl = control(&cancel, &mut progress);
    target.sink(100, &mut ctl, 0, 1, 3).write(b"new").unwrap();
    let path = target.persist_unique(dir.path(), "说明.txt").unwrap();
    assert_eq!(path.file_name().unwrap(), "说明 (1).txt");
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "不能被改");
    // 悬空的符号链接也不写穿
    std::os::unix::fs::symlink(outside.path().join("nothing"), dir.path().join("空.txt")).unwrap();
    let mut target = TempTarget::new_in(dir.path()).unwrap();
    let mut ctl = control(&cancel, &mut progress);
    target.sink(100, &mut ctl, 0, 1, 3).write(b"new").unwrap();
    assert_eq!(target.persist_unique(dir.path(), "空.txt").unwrap().file_name().unwrap(), "空 (1).txt");
    assert!(!outside.path().join("nothing").exists());
}

#[test]
fn 出错取消或超出上限时不留下临时文件() {
    let dir = tempfile::tempdir().unwrap();
    let cancel = AtomicBool::new(false);
    let mut progress = |_: DownloadProgress| {};
    {
        let mut target = TempTarget::new_in(dir.path()).unwrap();
        let mut ctl = control(&cancel, &mut progress);
        let mut sink = target.sink(4, &mut ctl, 0, 1, 4);
        sink.write(b"1234").unwrap();
        assert!(matches!(sink.write(b"5"), Err(Error::Protocol(_))), "超出上限就停");
        assert_eq!(parts(dir.path()).len(), 1, "写的过程中临时文件在目标目录里");
        assert!(parts(dir.path())[0].starts_with(".freemail-") && parts(dir.path())[0].ends_with(".part"));
    }
    assert!(parts(dir.path()).is_empty(), "丢掉时删除");
    cancel.store(true, std::sync::atomic::Ordering::SeqCst);
    {
        let mut target = TempTarget::new_in(dir.path()).unwrap();
        let mut ctl = control(&cancel, &mut progress);
        assert!(matches!(target.sink(100, &mut ctl, 0, 1, 1).write(b"x"), Err(Error::Cancelled)));
    }
    assert!(parts(dir.path()).is_empty());
}

#[test]
fn 单个保存原子替换用户确认过的文件() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("选定.pdf");
    std::fs::write(&path, "旧内容").unwrap();
    let cancel = AtomicBool::new(false);
    let mut progress = |_: DownloadProgress| {};
    let mut target = TempTarget::new_in(dir.path()).unwrap();
    let mut ctl = control(&cancel, &mut progress);
    target.sink(100, &mut ctl, 0, 1, 6).write("新内容".as_bytes()).unwrap();
    assert_eq!(target.persist_replace(&path).unwrap(), path);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "新内容");
    assert_eq!(parts(dir.path()), ["选定.pdf"]);
    // 系统临时目录里的临时文件：路径丢掉时删除
    let mut target = TempTarget::new_system().unwrap();
    let mut ctl = control(&cancel, &mut progress);
    target.sink(100, &mut ctl, 0, 1, 2).write(b"ok").unwrap();
    let temp = target.into_temp_path().unwrap();
    let kept = temp.to_path_buf();
    assert_eq!(std::fs::read(&kept).unwrap(), b"ok");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&kept).unwrap().permissions().mode() & 0o777, 0o600);
    }
    drop(temp);
    assert!(!kept.exists());
}

fn manifest(raw: &str, html_refs: &[&str]) -> Manifest {
    let message = MessageParser::default().parse(raw.as_bytes()).expect("能解析");
    let refs = html_refs.iter().map(|s| s.to_string()).collect();
    classify(outline_message(&message), &refs, true)
}

fn summary(m: &Manifest) -> Vec<(String, String, String, bool)> {
    m.items.iter().map(|i| (i.part.clone(), i.name.clone(), i.mime.clone(), i.inline)).collect()
}

fn item(part: &str, name: &str, mime: &str, inline: bool) -> (String, String, String, bool) {
    (part.into(), name.into(), mime.into(), inline)
}

#[test]
fn 正文加附件和纯正文邮件() {
    let mixed = "Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\n正文\r\n--b\r\nContent-Type: application/pdf; name=\"report.pdf\"\r\nContent-Disposition: attachment; filename=\"report.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\nJVBERi0=\r\n--b--\r\n";
    let m = manifest(mixed, &[]);
    assert_eq!(summary(&m), [item("2", "report.pdf", "application/pdf", false)]);
    assert_eq!((m.count, m.truncated, m.small), (1, false, true));
    assert_eq!(m.items[0].size, 5, "base64 解码后的准确大小");
    assert!(!m.items[0].approx);

    let alternative = "Content-Type: multipart/alternative; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\n正文\r\n--b\r\nContent-Type: text/enriched\r\n\r\n<b>正文</b>\r\n--b\r\nContent-Type: text/html\r\n\r\n<p>正文</p>\r\n--b--\r\n";
    let m = manifest(alternative, &[]);
    assert!(m.items.is_empty() && m.count == 0, "{:?}", m.items);
    // 单部件的正文邮件
    assert!(manifest("Subject: x\r\n\r\nhello", &[]).items.is_empty());
    // 整封就是一个文件：部件号是 1
    let single = "Content-Type: application/pdf; name=a.pdf\r\nContent-Transfer-Encoding: base64\r\n\r\nJVBERi0=";
    assert_eq!(summary(&manifest(single, &[])), [item("1", "a.pdf", "application/pdf", false)]);
}

#[test]
fn 被引用的cid图片算内嵌而没被引用的算附件() {
    let png = crate::imap::inline::PNG;
    let related = format!(
        "Content-Type: multipart/related; boundary=r\r\n\r\n--r\r\nContent-Type: text/html\r\n\r\n<img src=cid:logo@x>\r\n\
         --r\r\nContent-Type: image/png\r\nContent-ID: <logo@x>\r\nContent-Transfer-Encoding: base64\r\n\r\n{png}\r\n\
         --r\r\nContent-Type: image/png; name=extra.png\r\nContent-ID: <extra@x>\r\nContent-Disposition: inline; filename=extra.png\r\nContent-Transfer-Encoding: base64\r\n\r\n{png}\r\n\
         --r\r\nContent-Type: image/png; name=att.png\r\nContent-ID: <att@x>\r\nContent-Disposition: attachment; filename=att.png\r\nContent-Transfer-Encoding: base64\r\n\r\n{png}\r\n--r--\r\n"
    );
    let m = manifest(&related, &["logo@x", "att@x"]);
    assert_eq!(
        summary(&m),
        [item("2", "", "image/png", true), item("3", "extra.png", "image/png", false), item("4", "att.png", "image/png", false)],
        "被引用但处置是 attachment 的仍算附件"
    );
    assert_eq!(m.count, 2, "内嵌的不计数");
    assert_eq!(m.items[0].cid.as_deref(), Some("logo@x"));
}

#[test]
fn 嵌套结构的部件号() {
    let raw = "Content-Type: multipart/mixed; boundary=m\r\n\r\n--m\r\nContent-Type: multipart/alternative; boundary=a\r\n\r\n\
        --a\r\nContent-Type: text/plain\r\n\r\n正文\r\n--a\r\nContent-Type: multipart/related; boundary=r\r\n\r\n\
        --r\r\nContent-Type: text/html\r\n\r\n<img src=cid:img1>\r\n--r\r\nContent-Type: image/gif\r\nContent-ID: <img1>\r\n\r\nGIF89a;\r\n--r--\r\n\
        --a--\r\n--m\r\nContent-Type: application/pdf; name=r.pdf\r\n\r\n%PDF\r\n--m--\r\n";
    let m = manifest(raw, &["img1"]);
    assert_eq!(summary(&m), [item("1.2.2", "", "image/gif", true), item("2", "r.pdf", "application/pdf", false)]);
    assert_eq!(m.items[1].size, 4, "7bit 内容的准确大小");
}

#[test]
fn 两种编码写法的中文文件名() {
    let with = |disposition: &str| {
        format!(
            "Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nx\r\n--b\r\nContent-Type: application/pdf\r\nContent-Disposition: {disposition}\r\n\r\n%PDF\r\n--b--\r\n"
        )
    };
    let name = |disposition: &str| manifest(&with(disposition), &[]).items[0].name.clone();
    assert_eq!(name("attachment; filename=\"=?UTF-8?Q?=E6=8A=A5=E5=91=8A.pdf?=\""), "报告.pdf");
    assert_eq!(name("attachment; filename=\"=?UTF-8?B?5oql5ZGKLnBkZg==?=\""), "报告.pdf");
    assert_eq!(name("attachment; filename=\"=?GBK?B?sai45i5wZGY=?=\""), "报告.pdf");
    assert_eq!(name("attachment; filename*=UTF-8''%E6%8A%A5%E5%91%8A.pdf"), "报告.pdf");
    assert_eq!(name("attachment;\r\n filename*0*=gb18030''%B1%A8;\r\n filename*1*=%B8%E6.pdf"), "报告.pdf");
    // 参数重新拼过一遍也一样：IMAP 的 BODYSTRUCTURE 只给参数
    let p = |k: &str, v: &str| (k.to_string(), v.to_string());
    assert_eq!(decode_name(&[p("FILENAME*0*", "gb18030''%B1%A8"), p("FILENAME*1*", "%B8%E6.pdf")], &[]).as_deref(), Some("报告.pdf"));
    assert_eq!(decode_name(&[], &[p("NAME", "=?GBK?B?sai45i5wZGY=?=")]).as_deref(), Some("报告.pdf"));
    assert_eq!(decode_name(&[p("filename", "a\"b\\c.txt")], &[]).as_deref(), Some("a\"b\\c.txt"));
    assert_eq!(decode_name(&[p("filename", "bad\r\nX: y")], &[]), None, "带换行的参数丢掉");
    assert_eq!(decode_name(&[], &[]), None);
}

#[test]
fn 没按规范编码的gbk文件名按gb18030再解一次() {
    let mut raw = b"Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nx\r\n--b\r\nContent-Type: text/plain; charset=gbk\r\nContent-Disposition: attachment; filename=\"".to_vec();
    raw.extend_from_slice(b"\xcb\xb5\xc3\xf7.txt");
    raw.extend_from_slice(b"\"\r\n\r\nabc\r\n--b--\r\n");
    let message = MessageParser::default().parse(&raw).unwrap();
    let m = classify(outline_message(&message), &BTreeSet::new(), true);
    assert_eq!(m.items[0].name, "说明.txt");
}

#[test]
fn 没有文件名和内联带文件名的情况() {
    let raw = "Content-Type: multipart/related; boundary=r\r\n\r\n--r\r\nContent-Type: text/html\r\n\r\n<img src=cid:ref@x>\r\n\
        --r\r\nContent-Type: application/octet-stream\r\n\r\nBIN\r\n\
        --r\r\nContent-Type: application/pdf; name=a.pdf\r\nContent-Disposition: inline; filename=a.pdf\r\n\r\n%PDF\r\n\
        --r\r\nContent-Type: application/pdf; name=b.pdf\r\nContent-ID: <ref@x>\r\nContent-Disposition: inline; filename=b.pdf\r\n\r\n%PDF\r\n--r--\r\n";
    let m = manifest(raw, &["ref@x"]);
    assert_eq!(
        summary(&m),
        [item("2", "", "application/octet-stream", false), item("3", "a.pdf", "application/pdf", false), item("4", "b.pdf", "application/pdf", true)]
    );
    assert_eq!(safe_file_name(&m.items[0].name, &m.items[0].mime, m.items[0].kind, 1), "附件-1.bin");
}

#[test]
fn 转发的邮件整封算一个附件() {
    let raw = "Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\n见附件\r\n\
        --b\r\nContent-Type: message/rfc822\r\n\r\nSubject: =?UTF-8?B?5Lya6K6u57qq6KaB?=\r\nFrom: a@example.com\r\n\r\ninner body\r\n\
        --b\r\nContent-Type: message/rfc822; name=\"named.eml\"\r\n\r\nSubject: other\r\n\r\nx\r\n--b--\r\n";
    let m = manifest(raw, &[]);
    assert_eq!(
        m.items.iter().map(|i| (i.part.as_str(), i.name.as_str(), i.kind)).collect::<Vec<_>>(),
        [("2", "会议纪要.eml", AttachmentKind::Message), ("3", "named.eml", AttachmentKind::Message)]
    );
    let inner = "Subject: =?UTF-8?B?5Lya6K6u57qq6KaB?=\r\nFrom: a@example.com\r\n\r\ninner body";
    assert_eq!(m.items[0].size, inner.len() as u64, "整封原文的大小");
}

#[test]
fn quoted_printable附件和文本类附件() {
    let raw = "Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\n正文\r\n\
        --b\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Disposition: attachment; filename=note.txt\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n=E4=BD=A0=\r\n=E5=A5=BD\r\n\
        --b\r\nContent-Type: text/calendar; method=REQUEST\r\nContent-Disposition: attachment; filename=invite.ics\r\n\r\nBEGIN:VCALENDAR\r\n--b--\r\n";
    let m = manifest(raw, &[]);
    assert_eq!(summary(&m), [item("2", "note.txt", "text/plain", false), item("3", "invite.ics", "text/calendar", false)]);
    assert_eq!(m.items[0].size, 6, "quoted-printable 解码后的准确大小");
}

#[test]
fn 签名部件跳过而超过上限时截断() {
    let raw = "Content-Type: multipart/signed; boundary=s; protocol=\"application/pkcs7-signature\"\r\n\r\n--s\r\nContent-Type: text/plain\r\n\r\n正文\r\n\
        --s\r\nContent-Type: application/pkcs7-signature; name=smime.p7s\r\nContent-Disposition: attachment; filename=smime.p7s\r\n\r\nSIG\r\n--s--\r\n";
    assert!(manifest(raw, &[]).items.is_empty(), "签名不列");
    // 加密邮件的 smime.p7m 照常列出
    let encrypted = "Content-Type: application/pkcs7-mime; name=smime.p7m\r\nContent-Disposition: attachment; filename=smime.p7m\r\n\r\nENC";
    assert_eq!(manifest(encrypted, &[]).items[0].name, "smime.p7m");

    let mut many = String::from("Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nx\r\n");
    for i in 0..300 {
        many.push_str(&format!("--b\r\nContent-Type: application/octet-stream; name=f{i}.bin\r\n\r\n{i}\r\n"));
    }
    many.push_str("--b--\r\n");
    let m = manifest(&many, &[]);
    assert_eq!((m.items.len(), m.count, m.truncated), (MAX_ITEMS, 300, true));
}

#[test]
fn 部件号的写法要规范() {
    assert_eq!(parse_part("2.1.3"), Some(vec![2, 1, 3]));
    for bad in ["", "0", "1.", ".1", "1..2", "01", "1.a", "-1", "1 2", "4294967296"] {
        assert_eq!(parse_part(bad), None, "{bad}");
    }
    assert_eq!(part_id(&[1, 2]), "1.2");
    assert_eq!(normalize_mime("Application", "PDF"), "application/pdf");
    assert_eq!(normalize_mime("bad type", "x"), "application/octet-stream");
    assert_eq!(normalize_mime("text", ""), "application/octet-stream");
}
