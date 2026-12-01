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
    }
}
