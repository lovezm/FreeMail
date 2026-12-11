use super::*;
use crate::attachment::VecSink;
use crate::http::HttpResponse;
use crate::http::fake::{FakeHttp, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

fn listing() -> serde_json::Value {
    serde_json::json!({
        "value": [
            {"id":"file-1","@odata.type":"#microsoft.graph.fileAttachment","name":"报告.pdf","contentType":"application/pdf","size":1200,"isInline":false},
            {"id":"logo","@odata.type":"#microsoft.graph.fileAttachment","name":"logo.png","contentType":"image/png","size":90,"isInline":true,"contentId":"<logo@x>"},
            {"id":"spare","@odata.type":"#microsoft.graph.fileAttachment","name":"spare.png","contentType":"image/png","size":90,"isInline":true,"contentId":"spare@x"},
            {"id":"item-1","@odata.type":"#microsoft.graph.itemAttachment","name":"会议纪要","contentType":null,"size":5000,"isInline":false},
            {"id":"ref-1","@odata.type":"#microsoft.graph.referenceAttachment","name":"共享文档","contentType":null,"size":10,"isInline":false},
            {"id":"bad\u{1}id","@odata.type":"#microsoft.graph.fileAttachment","name":"x","size":1},
            {"id":"odd","@odata.type":"#microsoft.graph.somethingNew","name":"y","size":1}
        ],
        "@odata.nextLink": "https://graph.microsoft.com/v1.0/me/messages/mail%2F1/attachments?$skip=50"
    })
}

#[tokio::test]
async fn 列附件不带内容并跟着翻页() {
    let http = FakeHttp::new(|c| {
        assert_eq!(c.method, "GET");
        assert!(!c.url.contains("contentBytes"), "列附件不能取内容：{}", c.url);
        if c.url.contains("$skip=50") {
            return json(200, r##"{"value":[{"id":"file-2","@odata.type":"#microsoft.graph.fileAttachment","name":"数据.xlsx","contentType":"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet","size":300}]}"##);
        }
        assert!(c.url.contains("/me/messages/mail%2F1/attachments?"), "{}", c.url);
        assert!(c.url.contains("%24select=id%2Cname%2CcontentType%2Csize%2CisInline%2CcontentId"), "{}", c.url);
        json(200, &listing().to_string())
    });
    let manifest = structure(&http, "token", "mail/1", Some("<img src=cid:logo@x>")).await.unwrap();
    let got: Vec<(&str, &str, &str, bool, AttachmentKind)> =
        manifest.items.iter().map(|i| (i.part.as_str(), i.name.as_str(), i.mime.as_str(), i.inline, i.kind)).collect();
    assert_eq!(
        got,
        [
            ("file-1", "报告.pdf", "application/pdf", false, AttachmentKind::File),
            ("logo", "logo.png", "image/png", true, AttachmentKind::File),
            ("spare", "spare.png", "image/png", false, AttachmentKind::File),
            ("item-1", "会议纪要.eml", "message/rfc822", false, AttachmentKind::Message),
            ("ref-1", "共享文档", "application/octet-stream", false, AttachmentKind::Link),
            ("file-2", "数据.xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", false, AttachmentKind::File),
        ],
        "isInline 又被正文引用的才算内嵌；编号含控制字符的、不认识的类型都不列"
    );
    assert_eq!(manifest.count, 5);
    assert!(manifest.items.iter().all(|i| i.approx));
    assert_eq!(http.calls().len(), 2);
}

#[tokio::test]
async fn 翻页地址换了邮件或重复时报错() {
    let http = FakeHttp::new(|_| {
        json(200, r#"{"value":[],"@odata.nextLink":"https://graph.microsoft.com/v1.0/me/messages/other/attachments?$skip=1"}"#)
    });
    assert!(structure(&http, "t", "mail", None).await.is_err());
    let http = FakeHttp::new(|_| {
        json(200, r#"{"value":[],"@odata.nextLink":"https://graph.microsoft.com/v1.0/me/messages/mail/attachments?$select=id%2Cname%2CcontentType%2Csize%2CisInline%2CcontentId&$top=50"}"#)
    });
    assert!(structure(&http, "t", "mail", None).await.is_err());
}

#[tokio::test]
async fn 没有附件也没引用内嵌图片时收信不多发请求() {
    let http = FakeHttp::new(|c| panic!("不应发请求：{}", c.url));
    assert_eq!(collect(&http, "t", "m", Some("<p>正文</p>"), Some(false)).await, (Some(Manifest::default()), vec![]));
    assert_eq!(collect(&http, "t", "m", None, None).await, (None, vec![]), "接口没说有没有附件：不知道");
    // 列附件失败：清单记为不知道，不影响收信
    let failing = FakeHttp::new(|_| json(500, ""));
    assert_eq!(collect(&failing, "t", "m", None, Some(true)).await, (None, vec![]));
}

fn item(part: &str, size: u64, kind: AttachmentKind) -> AttachmentInfo {
    AttachmentInfo { part: part.into(), name: "a.bin".into(), mime: "application/octet-stream".into(), size, approx: true, inline: false, kind, cid: None }
}

#[tokio::test]
async fn 按值流式下载并处理找不到无权限和限流() {
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let http = FakeHttp::new(move |c| {
        assert_eq!(c.method, "GET", "下载只发 GET");
        let n = counter.fetch_add(1, Ordering::SeqCst);
        if c.url.ends_with("/attachments/limited/$value") && n == 0 {
            return Ok(HttpResponse { status: 429, body: String::new(), retry_after: Some(0) });
        }
        match c.url.rsplit("/attachments/").next().unwrap() {
            "file%2F1/$value" | "limited/$value" => json(200, "0123456789abcdef"),
            "gone/$value" => json(404, ""),
            "denied/$value" => json(403, ""),
            other => panic!("意外的地址：{other}"),
        }
    });
    let mut sink = VecSink::new(1024);
    assert_eq!(download(&http, "t", "mail/1", &item("file/1", 16, AttachmentKind::File), &mut sink).await.unwrap(), 16);
    assert_eq!(sink.bytes, b"0123456789abcdef", "按每块 3 字节写出后照样完整");
    assert!(http.calls()[0].url.ends_with("/me/messages/mail%2F1/attachments/file%2F1/$value"), "{}", http.calls()[0].url);
    let gone = download(&http, "t", "mail/1", &item("gone", 1, AttachmentKind::File), &mut VecSink::new(1024)).await.unwrap_err();
    assert!(gone.to_string().contains("已不在服务器上"), "{gone}");
    assert!(matches!(download(&http, "t", "mail/1", &item("denied", 1, AttachmentKind::File), &mut VecSink::new(1024)).await, Err(Error::Auth(_))));
    calls.store(0, Ordering::SeqCst);
    let mut sink = VecSink::new(1024);
    assert_eq!(download(&http, "t", "mail/1", &item("limited", 16, AttachmentKind::File), &mut sink).await.unwrap(), 16, "限流后重试成功");
    assert!(matches!(
        download(&http, "t", "mail/1", &item("ref", 1, AttachmentKind::Link), &mut VecSink::new(1)).await,
        Err(Error::Invalid(message)) if message.contains("云端附件")
    ));
    assert!(http.calls().iter().all(|c| c.method == "GET"), "从头到尾没有 PATCH");
}

#[tokio::test]
async fn 超出清单大小太多时停止() {
    let big = "x".repeat(70 * 1024);
    let http = FakeHttp::new(move |_| json(200, &big));
    let error = download(&http, "t", "m", &item("f", 10, AttachmentKind::File), &mut VecSink::new(1 << 20)).await.unwrap_err();
    assert!(error.to_string().contains("大很多"), "{error}");
}

#[tokio::test]
async fn 不支持按值下载时小文件退回取内容() {
    let http = FakeHttp::new(|c| {
        if c.url.ends_with("/$value") {
            return json(400, r#"{"error":{"code":"ErrorInvalidRequest"}}"#);
        }
        assert!(c.url.ends_with("/attachments/f?%24select=contentBytes"), "{}", c.url);
        json(200, r#"{"contentBytes":"5L2g5aW9"}"#)
    });
    let mut sink = VecSink::new(1024);
    assert_eq!(download(&http, "t", "m", &item("f", 6, AttachmentKind::File), &mut sink).await.unwrap(), 6);
    assert_eq!(sink.bytes, "你好".as_bytes());
    // 太大的文件不退回
    let big = download(&http, "t", "m", &item("f", 20 * 1024 * 1024, AttachmentKind::File), &mut VecSink::new(1)).await;
    assert!(matches!(big, Err(Error::Protocol(_))));
}
