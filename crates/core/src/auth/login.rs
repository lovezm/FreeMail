//! 用系统浏览器登录微软账号（授权码 + PKCE）。
//!
//! 流程：在本机开一个临时端口等着 → 让用户在浏览器里登录 → 微软把浏览器跳回
//! `http://localhost:端口/?code=…` → 读出授权码 → 换成令牌。全程不经手用户的密码。

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::auth::microsoft::{self, LoginMode, TokenFailure, TokenSet};
use crate::auth::pkce::{Pkce, random_token};
use crate::error::{Error, Result};
use crate::http::HttpClient;

/// 请求头的长度上限。授权码不长，超过这个数的一定不是我们要等的请求。
const MAX_REQUEST_BYTES: usize = 16 * 1024;
const REQUEST_READ_TIMEOUT: Duration = Duration::from_secs(5);

/// 一次进行中的登录。持有它期间本机端口保持监听。
pub struct PendingLogin {
    /// 需要在浏览器里打开的地址
    pub auth_url: String,
    client_id: String,
    scope: String,
    redirect_uri: String,
    state: String,
    pkce: Pkce,
    listeners: Vec<TcpListener>,
}

impl PendingLogin {
    /// 开始监听并生成登录地址。
    pub async fn begin(client_id: &str, mode: LoginMode, login_hint: Option<&str>) -> Result<Self> {
        let listen_error =
            |e: std::io::Error| Error::Network(format!("无法在本机开启登录回调端口：{e}"));

        // 端口由系统分配。微软对 localhost 回调地址只比对路径，不比对端口
        let v4 = TcpListener::bind(("127.0.0.1", 0)).await.map_err(listen_error)?;
        let port = v4.local_addr().map_err(listen_error)?.port();
        let mut listeners = vec![v4];
        // 浏览器可能把 localhost 解析成 IPv6 地址，能绑上就一起监听
        if let Ok(v6) = TcpListener::bind(("::1", port)).await {
            listeners.push(v6);
        }

        // 应用注册的回调地址是不带路径的 http://localhost，这里必须保持一致
        let redirect_uri = format!("http://localhost:{port}");
        let state = random_token(16);
        let pkce = Pkce::generate();
        let scope = mode.scope();
        let auth_url = microsoft::authorize_url(
            client_id,
            &redirect_uri,
            &scope,
            &state,
            &pkce.challenge,
            login_hint,
        );

        Ok(Self {
            auth_url,
            client_id: client_id.to_string(),
            scope,
            redirect_uri,
            state,
            pkce,
            listeners,
        })
    }

    /// 等浏览器跳回来，返回授权码。超过 `timeout` 仍未完成则报错。
    pub async fn wait_for_code(&self, timeout: Duration) -> Result<String> {
        tokio::time::timeout(timeout, self.accept_until_code())
            .await
            .map_err(|_| Error::Auth("等待登录超时，请重新开始".into()))?
    }

    /// 用授权码换令牌。
    pub async fn exchange(
        &self,
        http: &dyn HttpClient,
        code: &str,
    ) -> std::result::Result<TokenSet, TokenFailure> {
        microsoft::exchange_code(
            http,
            &self.client_id,
            code,
            &self.redirect_uri,
            &self.pkce.verifier,
            &self.scope,
        )
        .await
    }

    async fn accept_until_code(&self) -> Result<String> {
        loop {
            let mut socket = self.accept().await?;
            let target = match read_request_target(&mut socket).await {
                Some(target) => target,
                None => {
                    respond(&mut socket, 400, "无法识别的请求").await;
                    continue;
                }
            };

            match self.interpret(&target) {
                Callback::Code(code) => {
                    respond(&mut socket, 200, "登录完成，可以关闭这个页面，回到 FreeMail。").await;
                    return Ok(code);
                }
                Callback::Denied(error) => {
                    respond(&mut socket, 200, "登录没有完成，可以关闭这个页面，回到 FreeMail 重试。")
                        .await;
                    return Err(error);
                }
                // 浏览器顺带请求的图标，或者来路不明的请求：不理会，继续等
                Callback::Unrelated => respond(&mut socket, 404, "这里没有内容").await,
            }
        }
    }

    async fn accept(&self) -> Result<TcpStream> {
        let accepts = self.listeners.iter().map(|listener| Box::pin(listener.accept()));
        let (accepted, _, _) = futures::future::select_all(accepts).await;
        let (socket, _) =
            accepted.map_err(|e| Error::Network(format!("登录回调端口出错：{e}")))?;
        Ok(socket)
    }

    fn interpret(&self, target: &str) -> Callback {
        let Ok(url) = url::Url::parse(&format!("http://localhost{target}")) else {
            return Callback::Unrelated;
        };
        if url.path() != "/" {
            return Callback::Unrelated;
        }
        let param = |name: &str| {
            url.query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
        };

        // state 对不上说明这个请求不是本次登录发起的，直接忽略
        if param("state").as_deref() != Some(self.state.as_str()) {
            return Callback::Unrelated;
        }
        if let Some(error) = param("error") {
            return Callback::Denied(if error == "access_denied" {
                Error::Cancelled
            } else {
                let detail = param("error_description").unwrap_or(error);
                let first_line = detail.lines().next().unwrap_or_default().trim().to_string();
                Error::Auth(format!("微软没有通过授权：{first_line}"))
            });
        }
        match param("code") {
            Some(code) if !code.is_empty() => Callback::Code(code),
            _ => Callback::Unrelated,
        }
    }
}

enum Callback {
    Code(String),
    Denied(Error),
    Unrelated,
}

/// 读出请求行里的路径和参数部分，例如 `/?code=abc&state=xyz`。
async fn read_request_target(socket: &mut TcpStream) -> Option<String> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 2048];
    let read_head = async {
        loop {
            let n = socket.read(&mut chunk).await.ok()?;
            if n == 0 {
                return None;
            }
            buffer.extend_from_slice(&chunk[..n]);
            if buffer.windows(2).any(|w| w == b"\r\n") {
                return Some(());
            }
            if buffer.len() > MAX_REQUEST_BYTES {
                return None;
            }
        }
    };
    tokio::time::timeout(REQUEST_READ_TIMEOUT, read_head).await.ok()??;

    let head = String::from_utf8_lossy(&buffer);
    let mut parts = head.lines().next()?.split_whitespace();
    match (parts.next()?, parts.next()?) {
        ("GET", target) if target.starts_with('/') => Some(target.to_string()),
        _ => None,
    }
}

/// 给浏览器回一个简单的页面。写失败无所谓：授权码已经拿到（或本来就不是我们要的请求）。
async fn respond(socket: &mut TcpStream, status: u16, message: &str) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        _ => "Not Found",
    };
    let body = format!(
        "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>FreeMail</title>\
         <style>body{{font-family:system-ui,sans-serif;display:flex;align-items:center;\
         justify-content:center;height:100vh;margin:0;background:#f6f6f7;color:#1f2328}}\
         @media(prefers-color-scheme:dark){{body{{background:#17181a;color:#e6e6e6}}}}\
         main{{text-align:center}}h1{{font-size:20px;margin:0 0 8px}}p{{margin:0;opacity:.75}}</style>\
         </head><body><main><h1>FreeMail</h1><p>{message}</p></main></body></html>"
    );
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = socket.write_all(response.as_bytes()).await;
    let _ = socket.shutdown().await;
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::auth::microsoft::BUILTIN_CLIENT_ID;
    use crate::http::fake::{FakeHttp, json};

    async fn begin() -> PendingLogin {
        PendingLogin::begin(BUILTIN_CLIENT_ID, LoginMode::Imap, Some("a@outlook.com"))
            .await
            .unwrap()
    }

    fn query(login: &PendingLogin) -> HashMap<String, String> {
        url::Url::parse(&login.auth_url)
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect()
    }

    /// 模拟浏览器访问回调地址，返回收到的应答。
    async fn browser_get(login: &PendingLogin, target: &str) -> String {
        let port = url::Url::parse(&login.redirect_uri).unwrap().port().unwrap();
        let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        socket
            .write_all(format!("GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).await.unwrap();
        response
    }

    #[tokio::test]
    async fn 登录地址与回调地址相互对应() {
        let login = begin().await;
        let q = query(&login);

        assert!(login.redirect_uri.starts_with("http://localhost:"));
        // 回调地址不能带路径，否则和应用注册的地址对不上
        assert_eq!(url::Url::parse(&login.redirect_uri).unwrap().path(), "/");
        assert!(!login.redirect_uri.ends_with('/'));
        assert_eq!(q["redirect_uri"], login.redirect_uri);
        assert_eq!(q["client_id"], BUILTIN_CLIENT_ID);
        assert_eq!(q["state"], login.state);
        assert_eq!(q["code_challenge"], login.pkce.challenge);
        assert_eq!(q["login_hint"], "a@outlook.com");
    }

    #[tokio::test]
    async fn 浏览器跳回后拿到授权码并显示完成页面() {
        let login = begin().await;
        let state = login.state.clone();

        let target = format!("/?code=M.C123%2Babc&state={state}");
        let (code, page) = tokio::join!(
            login.wait_for_code(Duration::from_secs(5)),
            browser_get(&login, &target),
        );
        // 参数里的转义字符会被还原
        assert_eq!(code.unwrap(), "M.C123+abc");
        assert!(page.starts_with("HTTP/1.1 200 OK"));
        assert!(page.contains("登录完成"));
    }

    #[tokio::test]
    async fn 无关的请求被忽略后继续等待() {
        let login = begin().await;
        let state = login.state.clone();

        let browser = async {
            let favicon = browser_get(&login, "/favicon.ico").await;
            let forged = browser_get(&login, "/?code=EVIL&state=wrong").await;
            let no_state = browser_get(&login, "/?code=EVIL").await;
            let target = format!("/?code=GOOD&state={state}");
            let real = browser_get(&login, &target).await;
            (favicon, forged, no_state, real)
        };
        let (code, (favicon, forged, no_state, real)) =
            tokio::join!(login.wait_for_code(Duration::from_secs(5)), browser);

        assert_eq!(code.unwrap(), "GOOD");
        assert!(favicon.starts_with("HTTP/1.1 404"));
        assert!(forged.starts_with("HTTP/1.1 404"));
        assert!(no_state.starts_with("HTTP/1.1 404"));
        assert!(real.starts_with("HTTP/1.1 200"));
    }

    #[tokio::test]
    async fn 用户拒绝授权算作取消() {
        let login = begin().await;
        let target = format!("/?error=access_denied&error_description=denied&state={}", login.state);
        let (result, _) =
            tokio::join!(login.wait_for_code(Duration::from_secs(5)), browser_get(&login, &target));
        assert!(matches!(result, Err(Error::Cancelled)));
    }

    #[tokio::test]
    async fn 微软返回的其他错误原样告知() {
        let login = begin().await;
        let target = format!(
            "/?error=invalid_scope&error_description=AADSTS70011%3A+bad+scope%0D%0ATrace+ID%3A+1&state={}",
            login.state
        );
        let (result, _) =
            tokio::join!(login.wait_for_code(Duration::from_secs(5)), browser_get(&login, &target));
        let message = result.unwrap_err().to_string();
        assert!(message.contains("AADSTS70011: bad scope"), "{message}");
        assert!(!message.contains("Trace ID"));
    }

    #[tokio::test]
    async fn 超时后报错() {
        let login = begin().await;
        let result = login.wait_for_code(Duration::from_millis(50)).await;
        assert!(matches!(result, Err(Error::Auth(m)) if m.contains("超时")));
    }

    #[tokio::test]
    async fn 换令牌时带上本次登录的参数() {
        let login = begin().await;
        let http = FakeHttp::new(|_| json(200, r#"{"access_token":"AT","refresh_token":"RT"}"#));
        let tokens = login.exchange(&http, "CODE").await.unwrap();
        assert_eq!(tokens.refresh_token.as_deref(), Some("RT"));

        let call = &http.calls()[0];
        assert_eq!(call.form["code"], "CODE");
        assert_eq!(call.form["redirect_uri"], login.redirect_uri);
        assert_eq!(call.form["code_verifier"], login.pkce.verifier);
        assert_eq!(call.form["client_id"], BUILTIN_CLIENT_ID);
        assert_eq!(call.form["scope"], LoginMode::Imap.scope());
    }
}
