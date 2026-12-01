//! 分页收取指定文件夹，保留服务器返回的 HTML 和可读纯文本；写操作只提交一次。
mod inline;
use std::{collections::HashSet, time::Duration};

use chrono::DateTime;
use serde::{Deserialize, de::DeserializeOwned};
use url::Url;

use crate::{
    Error, Result,
    http::HttpClient,
    receive::{FetchedMail, FolderKind, ReceiveFolders},
};

const BASE: &str = "https://graph.microsoft.com/v1.0/";
const SELECT: &str = "?$top=8&$select=id,subject,from,receivedDateTime,isRead,body";
const MAX_RETRIES: usize = 3;

fn graph_url(raw: &str) -> Result<Url> {
    // nextLink 由服务端返回。只向 Graph 的同源 HTTPS 接口附加令牌。
    Url::parse(raw)
        .ok()
        .filter(|u| {
            u.scheme() == "https"
                && u.host_str() == Some("graph.microsoft.com")
                && u.port().is_none()
                && u.username().is_empty()
                && u.password().is_none()
                && u.fragment().is_none()
                && u.path().starts_with("/v1.0/")
        })
        .ok_or_else(|| Error::Protocol("Graph 返回了无效的翻页地址".into()))
}

async fn get<T: DeserializeOwned>(http: &dyn HttpClient, token: &str, raw: &str) -> Result<T> {
    graph_url(raw)?;
    for attempt in 0..=MAX_RETRIES {
        let r = http.get_bearer(raw, token).await?;
        match r.status {
            200 => {
                return serde_json::from_str(&r.body)
                    .map_err(|_| Error::Protocol("Graph 返回的邮件或文件夹数据格式有误".into()));
            }
            401 | 403 => {
                return Err(Error::Auth(format!(
                    "Graph 收信授权无效或缺少读取权限（{}）",
                    r.status
                )));
            }
            429 | 503 if attempt < MAX_RETRIES => {
                let delay = r.retry_after.unwrap_or(1 << attempt);
                if delay > 60 {
                    return Err(Error::Network("Graph 要求稍后再试，请稍后重新收信".into()));
                }
                tokio::time::sleep(Duration::from_secs(delay)).await;
            }
            status => {
                return Err(Error::Protocol(format!(
                    "Graph 收信请求失败（HTTP {status}）"
                )));
            }
        }
    }
    unreachable!()
}

#[derive(Deserialize)]
struct Page {
    value: Vec<Message>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Message {
    id: String,
    subject: Option<String>,
    from: Option<Recipient>,
    received_date_time: String,
    is_read: bool,
    body: Option<Body>,
}
#[derive(Deserialize)]
struct Recipient {
    #[serde(rename = "emailAddress")]
    address: Address,
}
#[derive(Deserialize)]
struct Address {
    name: Option<String>,
    address: Option<String>,
}
#[derive(Deserialize)]
struct Body {
    #[serde(rename = "contentType")]
    kind: String,
    content: String,
}
/// 普通收信不扫描已发送、草稿或已删除文件夹；“已发送”也不触碰收件箱。
pub async fn fetch(
    http: &dyn HttpClient,
    access_token: &str,
    folders: ReceiveFolders,
    save: impl FnMut(&[FetchedMail]) -> Result<()> + Send,
) -> Result<()> {
    fetch_refreshing(
        http,
        || std::future::ready(Ok(access_token.to_owned())),
        folders,
        save,
    )
    .await
}

/// 每页从令牌管理器获取有效令牌，支持耗时超过令牌有效期的大邮箱。
pub async fn fetch_refreshing<F>(
    http: &dyn HttpClient,
    token: impl Fn() -> F + Send,
    folders: ReceiveFolders,
    mut save: impl FnMut(&[FetchedMail]) -> Result<()> + Send,
) -> Result<()>
where
    F: std::future::Future<Output = Result<String>> + Send,
{
    let wanted: &[(&str, &str, FolderKind)] = match folders {
        ReceiveFolders::Incoming => &[
            ("inbox", "收件箱", FolderKind::Inbox),
            ("junkemail", "垃圾邮件", FolderKind::Junk),
        ],
        ReceiveFolders::Sent => &[("sentitems", "已发送", FolderKind::Sent)],
    };
    for (well_known, label, kind) in wanted {
        let mut next = Some(format!(
            "{BASE}me/mailFolders/{well_known}/messages{SELECT}"
        ));
        let mut visited = HashSet::new();
        while let Some(raw) = next {
            if !visited.insert(graph_url(&raw)?) {
                return Err(Error::Protocol("Graph 返回了重复的翻页地址".into()));
            }
            let page_token = token().await?;
            let page: Page = get(http, &page_token, &raw).await?;
            let mut batch = Vec::with_capacity(page.value.len());
            for msg in page.value {
                if msg.id.is_empty() {
                    return Err(Error::Protocol("Graph 未返回有效邮件标识".into()));
                }
                let sender = msg
                    .from
                    .map(|r| {
                        match (
                            r.address.name.unwrap_or_default(),
                            r.address.address.unwrap_or_default(),
                        ) {
                            (name, addr)
                                if !name.is_empty() && !addr.is_empty() && name != addr =>
                            {
                                format!("{name} <{addr}>")
                            }
                            (name, addr) => {
                                if addr.is_empty() {
                                    name
                                } else {
                                    addr
                                }
                            }
                        }
                    })
                    .unwrap_or_default();
                let (body, html, complete) = match msg.body {
                    None => (String::new(), None, false),
                    Some(b) if b.kind.eq_ignore_ascii_case("html") => (
                        mail_parser::decoders::html::html_to_text(&b.content),
                        Some(b.content),
                        true,
                    ),
                    Some(b) if b.kind.eq_ignore_ascii_case("text") => (b.content, None, true),
                    _ => return Err(Error::Protocol("Graph 返回了未知的正文类型".into())),
                };
                let received_at = DateTime::parse_from_rfc3339(&msg.received_date_time)
                    .map_err(|_| Error::Protocol("Graph 邮件日期格式有误".into()))?
                    .timestamp_millis();
                let inline_images = inline::images(http, &page_token, &msg.id, html.as_deref()).await;
                batch.push(FetchedMail {
                    folder: (*label).to_owned(),
                    kind: *kind,
                    remote_id: msg.id,
                    subject: msg.subject.unwrap_or_default(),
                    sender,
                    received_at,
                    seen: msg.is_read,
                    body,
                    html,
                    complete,
                    inline_images,
                });
            }
            if !batch.is_empty() {
                save(&batch)?;
            }
            next = page.next;
        }
    }
    Ok(())
}

fn scoped_action(kind: FolderKind, remote_id: &str, action: &str) -> Result<Url> {
    let folder = match kind {
        FolderKind::Inbox => "inbox",
        FolderKind::Junk => "junkemail",
        FolderKind::Sent => "sentitems",
    };
    if remote_id.trim().is_empty()
        || matches!(remote_id, "." | "..")
        || remote_id.chars().any(char::is_control)
    {
        return Err(Error::Invalid("邮件标识无效，请重新收取".into()));
    }
    let mut url = Url::parse(BASE).expect("固定的 Graph 基址");
    url.path_segments_mut()
        .expect("HTTPS 地址")
        .pop_if_empty()
        .extend(["me", "mailFolders", folder, "messages", remote_id, action]);
    Ok(url)
}

/// https://learn.microsoft.com/graph/api/message-permanentdelete — 单封、源文件夹限定、无请求体。
pub async fn permanent_delete(
    http: &dyn HttpClient, token: &str, kind: FolderKind, remote_id: &str,
) -> Result<()> {
    let url = scoped_action(kind, remote_id, "permanentDelete")?;
    let response = http.post_bearer(url.as_str(), token, None).await
        .map_err(|_| Error::Network("永久删除结果未知，请先重新收取核对；未自动重试".into()))?;
    match response.status {
        204 => Ok(()),
        401 | 403 => Err(Error::Auth("服务器未授权永久删除，请核对邮箱权限 Mail.ReadWrite".into())),
        404 | 410 => Err(Error::Protocol("邮件可能已离开原文件夹，请重新收取核对".into())),
        405 | 501 => Err(Error::Protocol("该服务器不支持永久删除，本机邮件已保留".into())),
        429 => Err(Error::Network("微软限制了请求频率，请稍后重新收取核对".into())),
        status => Err(Error::Protocol(format!("服务器未确认永久删除（HTTP {status}），请先重新收取核对"))),
    }
}

/// 仅移动到废纸篓，和永久删除是不同的接口。
pub async fn trash(http: &dyn HttpClient, token: &str, kind: FolderKind, remote_id: &str) -> Result<()> {
    let url = scoped_action(kind, remote_id, "move")?;
    let response = http
        .post_bearer(
            url.as_str(),
            token,
            Some(&serde_json::json!({"destinationId":"deleteditems"})),
        )
        .await
        .map_err(|_| {
            Error::Network("移动结果未知，请先重新收取并检查废纸篓，避免重复操作".into())
        })?;
    match response.status {
        201 => {
            #[derive(Deserialize)]
            struct Moved {
                id: String,
            }
            // 请求与响应均使用不可变 ID；只在服务端确认同一封邮件后清理本地缓存。
            if serde_json::from_str::<Moved>(&response.body).is_ok_and(|m| m.id == remote_id) {
                Ok(())
            } else {
                Err(Error::Protocol(
                    "服务器已处理移动，但返回的邮件标识不匹配；请重新收取并检查废纸篓".into(),
                ))
            }
        }
        401 | 403 => Err(Error::Auth(
            "移动邮件需要微软邮箱读写权限，请重新授权 Mail.ReadWrite 后再试".into(),
        )),
        404 | 410 => Err(Error::Protocol("邮件已不在原文件夹，请重新收取".into())),
        429 => Err(Error::Network("微软限制了请求频率，请稍后再试".into())),
        status if status >= 500 => Err(Error::Network(format!(
            "微软服务异常（HTTP {status}），请重新收取并检查废纸篓"
        ))),
        status => Err(Error::Protocol(format!(
            "微软未确认移动邮件（HTTP {status}），请重新收取后核对"
        ))),
    }
}

/// 返回 Ok 表示微软已受理（202），不等同于收件人已收到。超时/断线也绝不自动重发。
pub async fn send(
    http: &dyn HttpClient,
    token: &str,
    from: &str,
    to: &str,
    subject: &str,
    body: &str,
) -> Result<()> {
    let payload = serde_json::json!({
        "message": {
            "from": {"emailAddress": {"address":from}},
            "subject": subject,
            "body": {"contentType":"Text", "content":body},
            "toRecipients":[{"emailAddress":{"address":to}}]
        },
        "saveToSentItems": true
    });
    let response = http
        .post_bearer(
            "https://graph.microsoft.com/v1.0/me/sendMail",
            token,
            Some(&payload),
        )
        .await
        .map_err(|_| Error::Network("发送结果未知，请先检查已发送邮件，避免重复发送".into()))?;
    match response.status {
        202 => Ok(()),
        401 | 403 => Err(Error::Auth(
            "请核对确认的发件邮箱与登录的微软账号，并重新授权 Mail.Send".into(),
        )),
        429 => Err(Error::Network("微软限制了发信频率，请稍后再试".into())),
        status if status >= 500 => Err(Error::Network(format!(
            "微软服务异常（HTTP {status}），请先检查已发送邮件，避免重复发送"
        ))),
        status => Err(Error::Protocol(format!(
            "微软未接受发信请求（HTTP {status}）"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{
        HttpResponse,
        fake::{FakeHttp, json},
    };
    use serde_json::json as value;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn mail(id: &str) -> serde_json::Value {
        value!({"id":id,"subject":"例信","from":{"emailAddress":{"name":"发件人","address":"mail@example.test"}},
            "receivedDateTime":"2025-01-01T00:00:00.012Z","isRead":false,
            "body":{"contentType":"HTML","content":"<p>你好 &amp; 👋</p><script>evil()</script>"}})
    }

    #[tokio::test]
    async fn incoming_pages_and_empty_junk_have_independent_requests() {
        let next = format!("{BASE}me/mailFolders/inbox/messages?$skiptoken=a%2Bb");
        let http = FakeHttp::new(move |call| {
            if call.url == next {
                json(200, &value!({"value":[mail("2")]}).to_string())
            } else if call.url.contains("/inbox/") {
                json(
                    200,
                    &value!({"value":[mail("1")],"@odata.nextLink":next}).to_string(),
                )
            } else {
                assert!(call.url.contains("/junkemail/"));
                json(200, r#"{"value":[]}"#)
            }
        });
        let mut rows = Vec::new();
        let count = AtomicUsize::new(0);
        fetch_refreshing(
            &http,
            || std::future::ready(Ok(count.fetch_add(1, Ordering::SeqCst).to_string())),
            ReceiveFolders::Incoming,
            |page| {
                assert_eq!(page.len(), 1);
                rows.extend_from_slice(page);
                Ok(())
            },
        )
        .await
        .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].remote_id, "2");
        assert_eq!(rows[0].kind, FolderKind::Inbox);
        assert_eq!(rows[0].body.trim(), "你好 & 👋");
        assert_eq!(
            rows[0].html.as_deref(),
            Some("<p>你好 &amp; 👋</p><script>evil()</script>")
        );
        assert!(rows[0].complete);
        assert_eq!(rows[0].received_at, 1_735_689_600_012);
        assert_eq!(rows[0].sender, "发件人 <mail@example.test>");
        assert_eq!(
            http.calls()
                .iter()
                .map(|c| c.bearer.clone().unwrap())
                .collect::<Vec<_>>(),
            ["0", "1", "2"]
        );
    }

    #[tokio::test]
    async fn preserves_native_text_without_inventing_html_or_recoding_literals() {
        let http = FakeHttp::new(|_| {
            let mut text = mail("text-id");
            text["body"] = value!({"contentType":"TeXt","content":"<literal>　普通正文\n&amp;"});
            let mut missing = mail("missing-body-id");
            missing["body"] = value!(null);
            json(200, &value!({"value":[text,missing]}).to_string())
        });
        fetch(&http, "test", ReceiveFolders::Sent, |p| {
            assert_eq!(p[0].body, "<literal>　普通正文\n&amp;");
            assert!(p[0].html.is_none() && p[0].complete);
            assert!(p[1].html.is_none() && !p[1].complete);
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn move_is_folder_scoped_encodes_one_id_segment_and_confirms_exact_immutable_id() {
        let id = "A/B+%?#=";
        for (folder, path) in [
            (FolderKind::Inbox, "inbox"),
            (FolderKind::Junk, "junkemail"),
            (FolderKind::Sent, "sentitems"),
        ] {
            let http = FakeHttp::new(move |c| {
                assert_eq!(
                    c.url,
                    format!("{BASE}me/mailFolders/{path}/messages/A%2FB+%25%3F%23=/move")
                );
                assert_eq!(c.bearer.as_deref(), Some("write-token"));
                assert_eq!(c.json, Some(value!({"destinationId":"deleteditems"})));
                json(201, &value!({"id":id}).to_string())
            });
            trash(&http, "write-token", folder, id).await.unwrap();
            assert_eq!(http.calls().len(), 1);
        }
        let http = FakeHttp::new(|_| panic!("不应对无效标识发出网络请求"));
        for id in ["", " ", ".", "..", "bad\rid"] {
            assert!(
                trash(&http, "write-token", FolderKind::Inbox, id)
                    .await
                    .is_err()
            );
        }
    }

    #[tokio::test]
    async fn permanent_delete_exact_source_and_id_requires_explicit_confirmation() {
        let id = "A/B+%?#=";
        for (kind, folder) in [(FolderKind::Inbox, "inbox"), (FolderKind::Junk, "junkemail"), (FolderKind::Sent, "sentitems")] {
            for status in [204, 200, 201, 202, 401, 403, 404, 405, 410, 429, 501, 503] {
                let http = FakeHttp::new(move |call| {
                    assert_eq!(call.url, format!("{BASE}me/mailFolders/{folder}/messages/A%2FB+%25%3F%23=/permanentDelete"));
                    assert!(call.json.is_none() && call.form.is_empty());
                    assert_eq!(call.bearer.as_deref(), Some("write"));
                    json(status, "")
                });
                assert_eq!(permanent_delete(&http, "write", kind, id).await.is_ok(), status == 204);
                assert_eq!(http.calls().len(), 1);
            }
        }
        let http = FakeHttp::new(|_| Err(Error::Network("断线".into())));
        for invalid in ["", " ", ".", "..", "a\rb"] {
            assert!(permanent_delete(&http, "write", FolderKind::Inbox, invalid).await.is_err());
        }
        assert!(http.calls().is_empty());
        assert!(permanent_delete(&http, "write", FolderKind::Inbox, "id").await.unwrap_err().to_string().contains("未知"));
        assert_eq!(http.calls().len(), 1);
    }

    #[tokio::test]
    async fn move_never_repeats_ambiguous_writes_and_does_not_treat_disappeared_item_as_success() {
        for (status, body, hint) in [
            (201, r#"{"id":"other"}"#, "标识"),
            (204, "", "核对"),
            (403, "", "Mail.ReadWrite"),
            (404, "", "重新收取"),
            (429, "", "频率"),
            (503, "", "废纸篓"),
        ] {
            let http = FakeHttp::new(move |_| json(status, body));
            let err = trash(&http, "token", FolderKind::Inbox, "id")
                .await
                .unwrap_err()
                .to_string();
            assert!(err.contains(hint), "{err}");
            assert_eq!(http.calls().len(), 1);
        }
        let http = FakeHttp::new(|_| Err(Error::Network("连接中断".into())));
        let err = trash(&http, "token", FolderKind::Sent, "id")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("结果未知"));
        assert_eq!(http.calls().len(), 1);
    }
    #[tokio::test]
    async fn sent_history_is_separate() {
        let http = FakeHttp::new(|c| {
            assert!(c.url.contains("/sentitems/messages"));
            json(200, &value!({"value":[mail("s")]}).to_string())
        });
        fetch(&http, "test", ReceiveFolders::Sent, |p| {
            assert_eq!(p[0].kind, FolderKind::Sent);
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(http.calls().len(), 1);
    }

    #[tokio::test]
    async fn rejects_foreign_insecure_and_cyclic_next_links_before_next_http_request() {
        for next in [
            "http://graph.microsoft.com/v1.0/x",
            "https://graph.microsoft.com:8443/v1.0/x",
            "https://graph.microsoft.com@fake.test/v1.0/x",
            "/v1.0/x",
            "cycle",
        ] {
            let http = FakeHttp::new(move |c| {
                json(
                    200,
                    &value!({"value":[],"@odata.nextLink":if next=="cycle"{&c.url}else{next}})
                        .to_string(),
                )
            });
            assert!(
                fetch(&http, "test", ReceiveFolders::Sent, |_| Ok(()))
                    .await
                    .is_err()
            );
            assert_eq!(http.calls().len(), 1);
        }
    }
    #[tokio::test(start_paused = true)]
    async fn throttling_honors_retry_after_but_bounds_attempts_and_delay() {
        for (wait, expected_calls) in [(5, 4), (90, 1)] {
            let http = FakeHttp::new(move |_| {
                Ok(HttpResponse {
                    status: 429,
                    body: "".into(),
                    retry_after: Some(wait),
                })
            });
            let start = tokio::time::Instant::now();
            assert!(
                fetch(&http, "test", ReceiveFolders::Sent, |_| Ok(()))
                    .await
                    .is_err()
            );
            assert_eq!(http.calls().len(), expected_calls);
            assert_eq!(
                start.elapsed(),
                Duration::from_secs(wait * (expected_calls as u64 - 1))
            );
        }
    }

    #[tokio::test]
    async fn send_posts_one_text_request_saves_copy_and_does_not_retry_on_error() {
        for status in [202, 200, 403, 429, 503] {
            let http = FakeHttp::new(move |c| {
                assert_eq!(c.url, "https://graph.microsoft.com/v1.0/me/sendMail");
                assert_eq!(c.bearer.as_deref(), Some("test"));
                let payload = c.json.as_ref().unwrap();
                assert_eq!(
                    payload["message"]["body"],
                    value!({"contentType":"Text","content":"<例文>"})
                );
                assert_eq!(payload["message"]["subject"], "标题");
                assert_eq!(
                    payload["message"]["from"]["emailAddress"]["address"],
                    "from@example.test"
                );
                assert_eq!(
                    payload["message"]["toRecipients"][0]["emailAddress"]["address"],
                    "to@example.test"
                );
                assert_eq!(payload["saveToSentItems"], true);
                json(status, "")
            });
            let result = send(
                &http,
                "test",
                "from@example.test",
                "to@example.test",
                "标题",
                "<例文>",
            )
            .await;
            assert_eq!(result.is_ok(), status == 202);
            if status == 403 {
                assert!(result.unwrap_err().to_string().contains("Mail.Send"));
            }
            assert_eq!(http.calls().len(), 1);
        }
    }
}
