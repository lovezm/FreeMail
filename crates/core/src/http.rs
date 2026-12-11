//! 对外发 HTTP 请求的最小抽象。授权和 Graph 的逻辑只依赖这个接口，
//! 测试时可以换成按脚本应答的假实现。

use std::time::Duration;

use futures::future::BoxFuture;

use crate::error::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
    pub retry_after: Option<u64>,
}

impl HttpResponse {
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// 流式下载的结果：只有 200 时内容才写进了调用方给的去处。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamedResponse {
    pub status: u16,
    pub retry_after: Option<u64>,
    /// 写进去的字节数
    pub bytes: u64,
}

/// 流式下载的总时限，覆盖客户端默认的 45 秒；每读一块另有空闲时限。
const STREAM_TOTAL: Duration = Duration::from_secs(3600);
const STREAM_IDLE: Duration = Duration::from_secs(60);

/// `post_json` 没拿到完整应答时，请求到没到对方。说明里不带地址。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PostError {
    /// 没连上（含连接阶段超时、代理不通）：对方肯定没收到，可以放心再发一次
    Unsent(String),
    /// 请求可能已经到了对方：等应答超时、读应答时断开。再发可能让对方收到两条
    Uncertain(String),
}

pub trait HttpClient: Send + Sync {
    /// 以表单形式 POST。
    fn post_form<'a>(
        &'a self,
        url: &'a str,
        form: &'a [(&'a str, &'a str)],
    ) -> BoxFuture<'a, Result<HttpResponse>>;

    /// 单次提交，无自动重试。
    fn post_bearer<'a>(
        &'a self,
        url: &'a str,
        token: &'a str,
        body: Option<&'a serde_json::Value>,
    ) -> BoxFuture<'a, Result<HttpResponse>>;

    /// 带访问令牌的 GET。
    fn get_bearer<'a>(
        &'a self,
        url: &'a str,
        token: &'a str,
    ) -> BoxFuture<'a, Result<HttpResponse>>;

    /// 带访问令牌的 PATCH，用来修改已有资源的个别属性。本身不重试，是否重试由调用方决定。
    fn patch_bearer<'a>(
        &'a self,
        url: &'a str,
        token: &'a str,
        body: &'a serde_json::Value,
    ) -> BoxFuture<'a, Result<HttpResponse>>;

    /// 带访问令牌的流式 GET（下载附件用）：200 时边收边写进 `sink`，不受单页 16 MiB 的上限；
    /// 别的状态码只读最多 64 KiB 的应答就丢掉。本身不重试。
    fn get_bearer_stream<'a>(
        &'a self,
        url: &'a str,
        token: &'a str,
        sink: &'a mut dyn crate::attachment::AttachmentSink,
    ) -> BoxFuture<'a, Result<StreamedResponse>>;

    /// 以 JSON POST 到用户给的地址（转发规则用）。不带令牌，不跟随跳转，本身不重试。
    /// 对方的应答不是 UTF-8 时按有损方式解码，状态码照常交回：别人的服务回什么编码由不得我们，
    /// 成败看状态码和机器人的字段就够了。正文只留前 64 KiB。
    fn post_json<'a>(
        &'a self,
        url: &'a str,
        body: &'a serde_json::Value,
    ) -> BoxFuture<'a, std::result::Result<HttpResponse, PostError>>;
}

/// 基于 reqwest 的真实实现。
pub struct ReqwestClient {
    inner: reqwest::Client,
}

impl ReqwestClient {
    pub fn new() -> Result<Self> {
        Ok(Self {
            inner: build_client(None)?,
        })
    }
}

pub(crate) fn build_client(proxy: Option<&url::Url>) -> Result<reqwest::Client> {
    // 默认忽略系统代理；每个任务使用独立代理客户端，不修改进程环境。
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .retry(reqwest::retry::never())
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("FreeMail/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(45));
    if let Some(url) = proxy {
        builder = builder.proxy(
            reqwest::Proxy::all(url.as_str())
                .map_err(|_| Error::Invalid("代理地址格式错误".into()))?,
        );
    }
    builder
        .build()
        .map_err(|_| Error::Network("初始化网络客户端失败".into()))
}

impl HttpClient for ReqwestClient {
    fn post_form<'a>(
        &'a self,
        url: &'a str,
        form: &'a [(&'a str, &'a str)],
    ) -> BoxFuture<'a, Result<HttpResponse>> {
        Box::pin(async move {
            read(
                crate::netroute::http_client(&self.inner)
                    .post(url)
                    .form(form)
                    .send()
                    .await,
            )
            .await
        })
    }

    fn post_bearer<'a>(
        &'a self,
        url: &'a str,
        token: &'a str,
        body: Option<&'a serde_json::Value>,
    ) -> BoxFuture<'a, Result<HttpResponse>> {
        Box::pin(async move {
            let request = crate::netroute::http_client(&self.inner)
                .post(url)
                .bearer_auth(token)
                .header("Prefer", r#"IdType="ImmutableId""#);
            let request = if let Some(json) = body { request.json(json) } else { request };
            read(request.send().await).await
        })
    }

    fn get_bearer<'a>(
        &'a self,
        url: &'a str,
        token: &'a str,
    ) -> BoxFuture<'a, Result<HttpResponse>> {
        Box::pin(async move {
            read(
                crate::netroute::http_client(&self.inner)
                    .get(url)
                    .bearer_auth(token)
                    .header(
                        "Prefer",
                        // 将原文作为不可信数据交给隔离阅读器；纯文本仍在本地生成。
                        r#"IdType="ImmutableId", outlook.body-content-type="html", outlook.allow-unsafe-html"#,
                    )
                    .send()
                    .await,
            )
            .await
        })
    }

    fn patch_bearer<'a>(
        &'a self,
        url: &'a str,
        token: &'a str,
        body: &'a serde_json::Value,
    ) -> BoxFuture<'a, Result<HttpResponse>> {
        Box::pin(async move {
            read(
                crate::netroute::http_client(&self.inner)
                    .patch(url)
                    .bearer_auth(token)
                    .header("Prefer", r#"IdType="ImmutableId""#)
                    .json(body)
                    .send()
                    .await,
            )
            .await
        })
    }

    fn get_bearer_stream<'a>(
        &'a self,
        url: &'a str,
        token: &'a str,
        sink: &'a mut dyn crate::attachment::AttachmentSink,
    ) -> BoxFuture<'a, Result<StreamedResponse>> {
        Box::pin(async move {
            // 走当前邮箱的代理作用域；附件可能很大，总时限放宽到一小时，另按每块的空闲时间判断断流
            let mut response = crate::netroute::http_client(&self.inner)
                .get(url)
                .bearer_auth(token)
                .header("Prefer", r#"IdType="ImmutableId""#)
                .timeout(STREAM_TOTAL)
                .send()
                .await
                .map_err(describe)?;
            let status = response.status().as_u16();
            let retry_after = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse().ok());
            let stalled = |_| Error::Network("下载附件时很久没有收到数据，请稍后再试".into());
            let mut bytes = 0u64;
            if status == 200 {
                while let Some(chunk) = tokio::time::timeout(STREAM_IDLE, response.chunk()).await.map_err(stalled)?.map_err(describe)? {
                    sink.write(&chunk)?;
                    bytes += chunk.len() as u64;
                }
            } else {
                let mut drained = 0;
                while drained < 64 * 1024 {
                    match tokio::time::timeout(STREAM_IDLE, response.chunk()).await {
                        Ok(Ok(Some(chunk))) => drained += chunk.len(),
                        _ => break,
                    }
                }
            }
            Ok(StreamedResponse { status, retry_after, bytes })
        })
    }

    fn post_json<'a>(
        &'a self,
        url: &'a str,
        body: &'a serde_json::Value,
    ) -> BoxFuture<'a, std::result::Result<HttpResponse, PostError>> {
        Box::pin(async move {
            let sent = crate::netroute::http_client(&self.inner).post(url).json(body).send().await;
            let mut response = sent.map_err(|error| {
                // 连接阶段的超时也算没连上：这时请求还没发出去
                if error.is_connect() {
                    PostError::Unsent(if error.is_timeout() {
                        "连接超时，请检查网络或代理设置".into()
                    } else {
                        "无法连接到服务器，请检查网络或代理设置".into()
                    })
                } else if error.is_timeout() {
                    PostError::Uncertain("请求已发出，对方没有及时应答".into())
                } else {
                    PostError::Uncertain(error.without_url().to_string())
                }
            })?;
            let status = response.status().as_u16();
            let retry_after = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse().ok());
            const LIMIT: usize = 64 * 1024;
            let mut bytes = Vec::new();
            while bytes.len() < LIMIT {
                match response.chunk().await {
                    Ok(Some(chunk)) => bytes.extend_from_slice(&chunk[..chunk.len().min(LIMIT - bytes.len())]),
                    Ok(None) => break,
                    Err(_) => {
                        return Err(PostError::Uncertain(format!("对方已应答 HTTP {status}，读取内容时连接断开")));
                    }
                }
            }
            Ok(HttpResponse { status, body: String::from_utf8_lossy(&bytes).into_owned(), retry_after })
        })
    }
}

async fn read(sent: reqwest::Result<reqwest::Response>) -> Result<HttpResponse> {
    let mut response = sent.map_err(describe)?;
    let status = response.status().as_u16();
    let retry_after = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse().ok());
    const LIMIT: usize = 16 * 1024 * 1024;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(describe)? {
        if chunk.len() > LIMIT - bytes.len() {
            return Err(Error::Protocol("服务器单页响应超过 16 MiB".into()));
        }
        bytes.extend_from_slice(&chunk);
    }
    let body = String::from_utf8(bytes)
        .map_err(|_| Error::Protocol("服务器响应不是 UTF-8 文本".into()))?;
    Ok(HttpResponse {
        status,
        body,
        retry_after,
    })
}

/// 把 reqwest 的错误翻译成给用户看的说明，不带出请求地址里的参数。
fn describe(error: reqwest::Error) -> Error {
    let message = if error.is_timeout() {
        "请求超时".to_string()
    } else if error.is_connect() {
        "无法连接到服务器，请检查网络或代理设置".to_string()
    } else {
        error.without_url().to_string()
    };
    Error::Network(message)
}

#[cfg(test)]
mod header_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// 走真实 HTTP 客户端、仅连回环地址，确保偏好确实随请求发送。
    #[tokio::test]
    async fn 原始正文与移动都使用不可变标识() {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = server.local_addr().unwrap();
        let capture = tokio::spawn(async move {
            let mut seen = Vec::new();
            for i in 0..3 {
                let (mut conn, _) = server.accept().await.unwrap();
                let mut data = Vec::new();
                let mut buf = [0; 1024];
                while !data.windows(4).any(|s| s == b"\r\n\r\n") {
                    let n = conn.read(&mut buf).await.unwrap();
                    assert!(n > 0 && data.len() < 8192);
                    data.extend_from_slice(&buf[..n]);
                }
                let head = std::str::from_utf8(&data).unwrap();
                if i == 2 {
                    assert!(head.starts_with("POST "));
                    assert!(!head.lines().any(|s| s.to_lowercase().starts_with("content-type:") || s.to_lowercase().starts_with("transfer-encoding:")));
                    assert!(head.lines().filter(|s| s.to_lowercase().starts_with("content-length:")).all(|s| s.split_once(':').unwrap().1.trim() == "0"));
                    assert!(data.ends_with(b"\r\n\r\n"));
                }
                seen.push(
                    head.lines()
                        .find(|line| line.to_ascii_lowercase().starts_with("prefer:"))
                        .unwrap()
                        .to_owned(),
                );
                conn.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await
                .unwrap();
            }
            seen
        });
        let url = format!("http://{addr}/test");
        let http = ReqwestClient::new().unwrap();
        http.get_bearer(&url, "fixture").await.unwrap();
        http.post_bearer(&url, "fixture", Some(&serde_json::json!({})))
            .await
            .unwrap();
        http.post_bearer(&url, "fixture", None).await.unwrap();
        let seen = capture.await.unwrap();
        assert!(
            seen[0].contains(r#"IdType="ImmutableId""#)
                && seen[0].contains(r#"outlook.body-content-type="html""#)
                && seen[0].contains("outlook.allow-unsafe-html")
        );
        assert!(seen[1].contains(r#"IdType="ImmutableId""#));
    }

    /// 下载附件：20 MiB 的应答分块写出，不受单页 16 MiB 的上限，带着不可变标识的偏好。
    #[tokio::test]
    async fn 流式下载分块写出且不受单页上限() {
        const SIZE: usize = 20 * 1024 * 1024;
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = server.local_addr().unwrap();
        let capture = tokio::spawn(async move {
            let mut heads = Vec::new();
            for status in ["200 OK", "404 Not Found"] {
                let (mut conn, _) = server.accept().await.unwrap();
                let mut data = Vec::new();
                let mut buf = [0; 1024];
                while !data.windows(4).any(|s| s == b"\r\n\r\n") {
                    let n = conn.read(&mut buf).await.unwrap();
                    data.extend_from_slice(&buf[..n]);
                }
                heads.push(String::from_utf8(data).unwrap());
                let body: &[u8] = if status.starts_with("200") { &[] } else { b"{\"error\":\"gone\"}" };
                let len = if status.starts_with("200") { SIZE } else { body.len() };
                conn.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
                if status.starts_with("200") {
                    let block = vec![b'z'; 64 * 1024];
                    for _ in 0..SIZE / block.len() {
                        conn.write_all(&block).await.unwrap();
                    }
                } else {
                    conn.write_all(body).await.unwrap();
                }
            }
            heads
        });
        struct Count(u64, usize);
        impl crate::attachment::AttachmentSink for Count {
            fn write(&mut self, bytes: &[u8]) -> Result<()> {
                assert!(bytes.iter().all(|b| *b == b'z'));
                self.0 += bytes.len() as u64;
                self.1 += 1;
                Ok(())
            }
        }
        let http = ReqwestClient::new().unwrap();
        let mut sink = Count(0, 0);
        let got = http.get_bearer_stream(&format!("http://{addr}/value?x=secret"), "fixture", &mut sink).await.unwrap();
        assert_eq!((got.status, got.bytes, sink.0), (200, SIZE as u64, SIZE as u64));
        assert!(sink.1 > 1, "分多块写出");
        let mut untouched = Count(0, 0);
        let missing = http.get_bearer_stream(&format!("http://{addr}/value"), "fixture", &mut untouched).await.unwrap();
        assert_eq!((missing.status, missing.bytes, untouched.0), (404, 0, 0), "不是 200 时什么也不写");
        let heads = capture.await.unwrap();
        let head = heads[0].to_ascii_lowercase();
        assert!(head.contains("authorization: bearer fixture"), "{head}");
        assert!(heads[0].lines().any(|l| l.eq_ignore_ascii_case(r#"prefer: IdType="ImmutableId""#)), "{}", heads[0]);
    }

    /// 转发规则的 POST：带 JSON 类型，不带令牌和 Prefer，对方要求跳转时原样交回 3xx，不去连第二次。
    #[tokio::test]
    async fn post_json带json类型不带令牌也不跟随跳转() {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = server.local_addr().unwrap();
        let capture = tokio::spawn(async move {
            let (mut conn, _) = server.accept().await.unwrap();
            let mut data = Vec::new();
            let mut buf = [0; 1024];
            while !data.windows(4).any(|s| s == b"\r\n\r\n") || !data.ends_with(b"}") {
                let n = conn.read(&mut buf).await.unwrap();
                assert!(n > 0 && data.len() < 8192);
                data.extend_from_slice(&buf[..n]);
            }
            let reply = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://{addr}/elsewhere\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            conn.write_all(reply.as_bytes()).await.unwrap();
            drop(conn);
            // 跳转目标就是本机这个端口：跟随的话会再连进来一次
            let again = tokio::time::timeout(Duration::from_millis(300), server.accept()).await;
            (String::from_utf8(data).unwrap(), again.is_err())
        });
        let http = ReqwestClient::new().unwrap();
        let body = serde_json::json!({ "text": "你好" });
        let response = http.post_json(&format!("http://{addr}/hook?key=abc"), &body).await.unwrap();
        assert_eq!(response.status, 302);
        let (request, no_second) = capture.await.unwrap();
        let head = request.to_ascii_lowercase();
        assert!(request.starts_with("POST /hook?key=abc HTTP/1.1\r\n"), "{request}");
        assert!(head.contains("content-type: application/json"), "{request}");
        assert!(!head.contains("authorization:") && !head.contains("prefer:"), "{request}");
        assert!(request.ends_with(r#"{"text":"你好"}"#), "{request}");
        assert!(no_second, "跳转不该被跟随");
    }

    /// 应答不是 UTF-8 也照常交回状态码；连不上算没发出去；发出以后对方断开算说不准。
    #[tokio::test]
    async fn post_json分得清没发出去和说不准() {
        let http = ReqwestClient::new().unwrap();
        let body = serde_json::json!({ "text": "你好" });
        let reply = |bytes: &'static [u8]| async move {
            let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = server.local_addr().unwrap();
            let task = tokio::spawn(async move {
                let (mut conn, _) = server.accept().await.unwrap();
                let mut buf = [0; 4096];
                let _ = conn.read(&mut buf).await.unwrap();
                conn.write_all(bytes).await.unwrap();
            });
            (addr, task)
        };

        // GBK 编码的正文：不是 UTF-8，状态码照常拿到
        let (addr, task) = reply(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\n\xb3\xc9\xb9\xa6").await;
        let response = http.post_json(&format!("http://{addr}/in"), &body).await.unwrap();
        task.await.unwrap();
        assert_eq!(response.status, 200);
        assert!(response.body.contains('\u{fffd}'), "解不了的字节换成替换符：{:?}", response.body);

        // 状态行发了、正文没发完就断开：请求肯定到了对方
        let (addr, task) = reply(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\npartial").await;
        let error = http.post_json(&format!("http://{addr}/in"), &body).await.unwrap_err();
        task.await.unwrap();
        assert!(matches!(&error, PostError::Uncertain(message) if message.contains("HTTP 200")), "{error:?}");

        // 端口上没有人：连不上，肯定没发出去
        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = closed.local_addr().unwrap();
        drop(closed);
        let error = http.post_json(&format!("http://{addr}/in?key=secret-value"), &body).await.unwrap_err();
        assert!(matches!(&error, PostError::Unsent(message) if !message.contains("secret-value")), "{error:?}");
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use super::*;

    /// 记录下来的一次请求。
    #[derive(Debug, Clone)]
    pub(crate) struct Call {
        /// 请求方法：POST、GET 或 PATCH
        pub method: &'static str,
        pub url: String,
        pub form: HashMap<String, String>,
        pub bearer: Option<String>,
        pub json: Option<serde_json::Value>,
    }

    type Handler = Box<dyn Fn(&Call) -> Result<HttpResponse> + Send + Sync>;

    /// 按给定函数应答、并记录所有请求的假客户端。
    pub(crate) struct FakeHttp {
        handler: Handler,
        calls: Mutex<Vec<Call>>,
    }

    impl FakeHttp {
        pub(crate) fn new(
            handler: impl Fn(&Call) -> Result<HttpResponse> + Send + Sync + 'static,
        ) -> Self {
            Self {
                handler: Box::new(handler),
                calls: Mutex::new(Vec::new()),
            }
        }

        pub(crate) fn calls(&self) -> Vec<Call> {
            self.calls.lock().unwrap().clone()
        }

        fn handle(&self, call: Call) -> Result<HttpResponse> {
            let result = (self.handler)(&call);
            self.calls.lock().unwrap().push(call);
            result
        }
    }

    pub(crate) fn json(status: u16, body: &str) -> Result<HttpResponse> {
        Ok(HttpResponse {
            status,
            body: body.to_string(),
            retry_after: None,
        })
    }

    impl HttpClient for FakeHttp {
        fn post_form<'a>(
            &'a self,
            url: &'a str,
            form: &'a [(&'a str, &'a str)],
        ) -> BoxFuture<'a, Result<HttpResponse>> {
            let call = Call {
                method: "POST",
                url: url.to_string(),
                form: form
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
                bearer: None,
                json: None,
            };
            Box::pin(async move { self.handle(call) })
        }

        fn post_bearer<'a>(
            &'a self,
            url: &'a str,
            token: &'a str,
            body: Option<&'a serde_json::Value>,
        ) -> BoxFuture<'a, Result<HttpResponse>> {
            let call = Call {
                method: "POST",
                url: url.to_string(),
                form: HashMap::new(),
                bearer: Some(token.to_string()),
                json: body.cloned(),
            };
            Box::pin(async move { self.handle(call) })
        }

        fn get_bearer<'a>(
            &'a self,
            url: &'a str,
            token: &'a str,
        ) -> BoxFuture<'a, Result<HttpResponse>> {
            let call = Call {
                method: "GET",
                url: url.to_string(),
                form: HashMap::new(),
                bearer: Some(token.to_string()),
                json: None,
            };
            Box::pin(async move { self.handle(call) })
        }

        fn patch_bearer<'a>(
            &'a self,
            url: &'a str,
            token: &'a str,
            body: &'a serde_json::Value,
        ) -> BoxFuture<'a, Result<HttpResponse>> {
            let call = Call {
                method: "PATCH",
                url: url.to_string(),
                form: HashMap::new(),
                bearer: Some(token.to_string()),
                json: Some(body.clone()),
            };
            Box::pin(async move { self.handle(call) })
        }

        /// 应答是 200 时把正文按每块 3 字节写进 `sink`，用来测分块边界。
        fn get_bearer_stream<'a>(
            &'a self,
            url: &'a str,
            token: &'a str,
            sink: &'a mut dyn crate::attachment::AttachmentSink,
        ) -> BoxFuture<'a, Result<StreamedResponse>> {
            let call = Call {
                method: "GET",
                url: url.to_string(),
                form: HashMap::new(),
                bearer: Some(token.to_string()),
                json: None,
            };
            Box::pin(async move {
                let response = self.handle(call)?;
                let mut bytes = 0u64;
                if response.status == 200 {
                    for chunk in response.body.as_bytes().chunks(3) {
                        sink.write(chunk)?;
                        bytes += chunk.len() as u64;
                    }
                }
                Ok(StreamedResponse { status: response.status, retry_after: response.retry_after, bytes })
            })
        }

        /// 应答函数报 `Error::Network` 当作没连上，报别的错当作请求发出以后断了。
        fn post_json<'a>(
            &'a self,
            url: &'a str,
            body: &'a serde_json::Value,
        ) -> BoxFuture<'a, std::result::Result<HttpResponse, PostError>> {
            let call = Call {
                method: "POST",
                url: url.to_string(),
                form: HashMap::new(),
                bearer: None,
                json: Some(body.clone()),
            };
            Box::pin(async move {
                self.handle(call).map_err(|error| match error {
                    Error::Network(message) => PostError::Unsent(message),
                    other => PostError::Uncertain(other.to_string()),
                })
            })
        }
    }
}
