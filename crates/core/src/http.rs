//! 对外发 HTTP 请求的最小抽象。授权和 Graph 的逻辑只依赖这个接口，
//! 测试时可以换成按脚本应答的假实现。

use std::time::Duration;

use futures::future::BoxFuture;

use crate::error::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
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

    /// 带访问令牌的 GET。
    fn get_bearer<'a>(&'a self, url: &'a str, token: &'a str)
    -> BoxFuture<'a, Result<HttpResponse>>;
}

/// 基于 reqwest 的真实实现。
pub struct ReqwestClient {
    inner: reqwest::Client,
}

impl ReqwestClient {
    pub fn new() -> Result<Self> {
        let inner = reqwest::Client::builder()
            .user_agent(concat!("FreeMail/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| Error::Network(e.to_string()))?;
        Ok(Self { inner })
    }
}

impl HttpClient for ReqwestClient {
    fn post_form<'a>(
        &'a self,
        url: &'a str,
        form: &'a [(&'a str, &'a str)],
    ) -> BoxFuture<'a, Result<HttpResponse>> {
        Box::pin(async move { read(self.inner.post(url).form(form).send().await).await })
    }

    fn get_bearer<'a>(
        &'a self,
        url: &'a str,
        token: &'a str,
    ) -> BoxFuture<'a, Result<HttpResponse>> {
        Box::pin(async move { read(self.inner.get(url).bearer_auth(token).send().await).await })
    }
}

async fn read(sent: reqwest::Result<reqwest::Response>) -> Result<HttpResponse> {
    let response = sent.map_err(describe)?;
    let status = response.status().as_u16();
    let body = response.text().await.map_err(describe)?;
    Ok(HttpResponse { status, body })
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
pub(crate) mod fake {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use super::*;

    /// 记录下来的一次请求。
    #[derive(Debug, Clone)]
    pub(crate) struct Call {
        pub url: String,
        pub form: HashMap<String, String>,
        pub bearer: Option<String>,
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
        })
    }

    impl HttpClient for FakeHttp {
        fn post_form<'a>(
            &'a self,
            url: &'a str,
            form: &'a [(&'a str, &'a str)],
        ) -> BoxFuture<'a, Result<HttpResponse>> {
            let call = Call {
                url: url.to_string(),
                form: form.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
                bearer: None,
            };
            Box::pin(async move { self.handle(call) })
        }

        fn get_bearer<'a>(
            &'a self,
            url: &'a str,
            token: &'a str,
        ) -> BoxFuture<'a, Result<HttpResponse>> {
            let call = Call {
                url: url.to_string(),
                form: HashMap::new(),
                bearer: Some(token.to_string()),
            };
            Box::pin(async move { self.handle(call) })
        }
    }
}
