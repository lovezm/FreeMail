//! 微软身份平台：端点、权限范围、换令牌请求与应答解析。

use std::time::{Duration, Instant};

use base64::Engine;
use serde::Deserialize;

use crate::error::Error;
use crate::http::HttpClient;

/// FreeMail 内置的公共客户端应用。公共客户端没有密钥，标识本身不是秘密。
pub const BUILTIN_CLIENT_ID: &str = "fa05a68f-4057-45a8-9320-20615a858c2a";

pub const AUTHORIZE_URL: &str =
    "https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize";
pub const TOKEN_URL_CONSUMERS: &str =
    "https://login.microsoftonline.com/consumers/oauth2/v2.0/token";
/// 旧版个人账号端点。部分导入的令牌只在这里能刷新。
pub const TOKEN_URL_LIVE: &str = "https://login.live.com/oauth20_token.srf";

pub const SCOPE_IMAP: &str = "https://outlook.office.com/IMAP.AccessAsUser.All";
pub const SCOPE_SMTP: &str = "https://outlook.office.com/SMTP.Send";
pub const SCOPE_GRAPH_MAIL_READWRITE: &str = "https://graph.microsoft.com/Mail.ReadWrite";
pub const SCOPE_GRAPH_MAIL_READ: &str = "https://graph.microsoft.com/Mail.Read";
pub const SCOPE_GRAPH_MAIL_SEND: &str = "https://graph.microsoft.com/Mail.Send";
pub const SCOPE_GRAPH_DEFAULT: &str = "https://graph.microsoft.com/.default";
pub const SCOPE_OFFLINE: &str = "offline_access";

pub const IMAP_HOST: &str = "outlook.office365.com";
pub const IMAP_PORT: u16 = 993;

/// 访问令牌面向的资源。一个访问令牌只能用于一个资源。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Resource {
    /// outlook.office.com：IMAP 与 SMTP
    Outlook,
    /// graph.microsoft.com
    Graph,
    SmtpSend,
    GraphSend,
    /// 移动邮件需要明确的读写权限，不复用只读的 Graph 缓存。
    GraphWrite,
}

impl Resource {
    /// 刷新令牌时依次尝试的权限范围。`None` 表示不带 scope 参数，
    /// 由服务器返回令牌原本被授予的权限。
    pub fn scope_candidates(self) -> Vec<Option<String>> {
        let with_offline = |scope: &str| Some(format!("{scope} {SCOPE_OFFLINE}"));
        match self {
            Resource::SmtpSend => vec![with_offline(SCOPE_SMTP), None],
            Resource::GraphSend => vec![with_offline(SCOPE_GRAPH_MAIL_SEND), None],
            Resource::GraphWrite => vec![with_offline(SCOPE_GRAPH_MAIL_READWRITE), None],
            Resource::Outlook => vec![with_offline(SCOPE_IMAP), None],
            Resource::Graph => vec![
                with_offline(SCOPE_GRAPH_MAIL_READWRITE),
                with_offline(SCOPE_GRAPH_MAIL_READ),
                Some(SCOPE_GRAPH_DEFAULT.to_string()),
                None,
            ],
        }
    }

    /// 服务器返回的权限范围里是否包含这个资源需要的权限。
    pub fn is_granted_by(self, scope: &str) -> bool {
        let scope = scope.to_ascii_lowercase();
        match self {
            Resource::SmtpSend => scope.split_whitespace().any(|s| s == "smtp.send" || s == "https://outlook.office.com/smtp.send"),
            Resource::GraphSend => scope.split_whitespace().any(|s| s == "mail.send" || s == "https://graph.microsoft.com/mail.send"),
            Resource::GraphWrite => scope.split_whitespace().any(|s| s == "mail.readwrite" || s == "https://graph.microsoft.com/mail.readwrite"),
            Resource::Outlook => scope.contains("imap.accessasuser.all"),
            Resource::Graph => {
                scope.split_whitespace().any(|s| matches!(s.strip_prefix("https://graph.microsoft.com/").unwrap_or(s), "mail.read" | "mail.readwrite"))
            }
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Resource::Outlook => "IMAP",
            Resource::SmtpSend => "SMTP.Send",
            Resource::GraphSend => "Mail.Send",
            Resource::GraphWrite => "Mail.ReadWrite",
            Resource::Graph => "Graph",
        }
    }
}

/// 交互登录时申请的权限组合。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginMode {
    /// IMAP 与 SMTP
    Imap,
    /// Graph 邮件读写与发送
    Graph,
}

impl LoginMode {
    /// 授权请求里的 scope 参数。`openid email` 用来在应答里拿到邮箱地址。
    pub fn scope(self) -> String {
        let resource = match self {
            LoginMode::Imap => format!("{SCOPE_IMAP} {SCOPE_SMTP}"),
            LoginMode::Graph => format!("{SCOPE_GRAPH_MAIL_READWRITE} {SCOPE_GRAPH_MAIL_SEND}"),
        };
        format!("{resource} {SCOPE_OFFLINE} openid email")
    }
}

/// 一次成功的换令牌结果。
#[derive(Debug, Clone)]
pub struct TokenSet {
    pub access_token: String,
    /// 微软每次刷新通常都会给一个新的刷新令牌，调用方必须保存它
    pub refresh_token: Option<String>,
    pub expires_at: Instant,
    /// 只记录服务端明确给出的访问令牌期限。缓存用的缺省值不用于展示。
    pub reported_expiry_ms: Option<i64>,
    /// 实际授予的权限范围；旧端点可能不返回
    pub scope: Option<String>,
    pub id_token: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenFailureKind {
    /// 刷新令牌本身失效：过期、被撤销、与应用不匹配
    Grant,
    /// 令牌有效，但没有被授予所请求的权限
    Scope,
    /// 应用标识在这个端点不被认可
    Client,
    /// 网络问题，没有拿到服务器的答复
    Network,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenFailure {
    pub kind: TokenFailureKind,
    /// 给用户看的说明
    pub message: String,
}

impl TokenFailure {
    pub fn new(kind: TokenFailureKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

impl From<TokenFailure> for Error {
    fn from(failure: TokenFailure) -> Self {
        match failure.kind {
            TokenFailureKind::Network => Error::Network(failure.message),
            TokenFailureKind::Grant | TokenFailureKind::Scope | TokenFailureKind::Client => {
                Error::Auth(failure.message)
            }
            TokenFailureKind::Other => Error::Protocol(failure.message),
        }
    }
}

#[derive(Deserialize)]
struct TokenOk {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<serde_json::Value>,
    scope: Option<String>,
    id_token: Option<String>,
}

#[derive(Deserialize)]
struct TokenErr {
    error: String,
    error_description: Option<String>,
}

/// 用刷新令牌换访问令牌。
pub async fn refresh(
    http: &dyn HttpClient,
    endpoint: &str,
    client_id: &str,
    refresh_token: &str,
    scope: Option<&str>,
) -> Result<TokenSet, TokenFailure> {
    let mut form = vec![
        ("client_id", client_id),
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
    ];
    if let Some(scope) = scope {
        form.push(("scope", scope));
    }
    request(http, endpoint, &form).await
}

/// 用授权码换令牌（交互登录的最后一步）。
pub async fn exchange_code(
    http: &dyn HttpClient,
    client_id: &str,
    code: &str,
    redirect_uri: &str,
    code_verifier: &str,
    scope: &str,
) -> Result<TokenSet, TokenFailure> {
    let form = [
        ("client_id", client_id),
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect_uri),
        ("code_verifier", code_verifier),
        ("scope", scope),
    ];
    request(http, TOKEN_URL_CONSUMERS, &form).await
}

async fn request(
    http: &dyn HttpClient,
    endpoint: &str,
    form: &[(&str, &str)],
) -> Result<TokenSet, TokenFailure> {
    let response = http
        .post_form(endpoint, form)
        .await
        .map_err(|e| TokenFailure::new(TokenFailureKind::Network, e.to_string()))?;

    if response.is_success() {
        let ok: TokenOk = serde_json::from_str(&response.body).map_err(|_| {
            TokenFailure::new(TokenFailureKind::Other, "微软返回了无法识别的令牌应答")
        })?;
        if ok.access_token.trim().is_empty() {
            return Err(TokenFailure::new(TokenFailureKind::Other, "微软未返回有效的访问令牌"));
        }
        // 个人账号的旧端点也可能把秒数编码成字符串；异常/缺省值不冒充已知期限。
        let seconds = ok.expires_in.as_ref().and_then(|v| {
            v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
        });
        let instant = Instant::now();
        let reported = seconds.and_then(|s| {
            let expiry = instant.checked_add(Duration::from_secs(s))?;
            let millis = i64::try_from(s).ok()?.checked_mul(1000)?;
            Some((expiry, crate::model::now_ms().checked_add(millis)?))
        });
        return Ok(TokenSet {
            access_token: ok.access_token,
            refresh_token: ok.refresh_token.filter(|t| !t.is_empty()),
            expires_at: reported.map(|(expiry, _)| expiry)
                .unwrap_or_else(|| instant + Duration::from_secs(3600)),
            reported_expiry_ms: reported.map(|(_, ms)| ms),
            scope: ok.scope,
            id_token: ok.id_token,
        });
    }

    match serde_json::from_str::<TokenErr>(&response.body) {
        Ok(err) => Err(classify(&err.error, err.error_description.as_deref())),
        Err(_) => Err(TokenFailure::new(
            TokenFailureKind::Other,
            format!("微软令牌服务返回了 HTTP {}", response.status),
        )),
    }
}

/// 把微软的错误码归类，并生成给用户看的说明。
fn classify(error: &str, description: Option<&str>) -> TokenFailure {
    // 说明文字的第一行是正文，后面跟着追踪编号和时间戳，不必给用户看
    let detail = description
        .and_then(|d| d.lines().next())
        .map(str::trim)
        .unwrap_or(error);
    let lower = detail.to_ascii_lowercase();

    // AADSTS70000 / AADSTS65001：令牌有效但没有所请求的权限
    let scope_problem = error == "invalid_scope"
        || lower.contains("aadsts70000:")
        || lower.contains("aadsts65001")
        || lower.contains("aadsts70011");

    let (kind, summary) = if scope_problem {
        (TokenFailureKind::Scope, "令牌没有被授予所需的权限")
    } else {
        match error {
            "invalid_grant" | "interaction_required" | "consent_required" => {
                (TokenFailureKind::Grant, "刷新令牌已失效或被撤销，需要重新授权")
            }
            "invalid_client" | "unauthorized_client" => {
                (TokenFailureKind::Client, "应用标识（client_id）不被认可")
            }
            _ => (TokenFailureKind::Other, "微软拒绝了换令牌请求"),
        }
    };
    TokenFailure::new(kind, format!("{summary}（{detail}）"))
}

/// 从身份令牌里读出邮箱地址。
///
/// 令牌是刚从微软的令牌端点通过加密连接直接拿到的，这里只读取内容，不需要再验签。
pub fn email_from_id_token(id_token: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Claims {
        email: Option<String>,
        preferred_username: Option<String>,
    }

    let payload = id_token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    let claims: Claims = serde_json::from_slice(&bytes).ok()?;
    claims
        .email
        .or(claims.preferred_username)
        .map(|e| e.trim().to_string())
        .filter(|e| e.contains('@'))
}

/// 拼出授权页地址。
pub fn authorize_url(
    client_id: &str,
    redirect_uri: &str,
    scope: &str,
    state: &str,
    code_challenge: &str,
    login_hint: Option<&str>,
) -> String {
    let mut url = url::Url::parse(AUTHORIZE_URL).expect("授权地址是合法的常量");
    {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("client_id", client_id)
            .append_pair("response_type", "code")
            .append_pair("response_mode", "query")
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("scope", scope)
            .append_pair("state", state)
            .append_pair("code_challenge", code_challenge)
            .append_pair("code_challenge_method", "S256")
            // 系统浏览器会记住上一个登录的账号；连续添加多个账号时必须让用户重新选
            .append_pair("prompt", "select_account");
        if let Some(hint) = login_hint {
            query.append_pair("login_hint", hint);
        }
    }
    url.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::fake::{FakeHttp, json};

    #[tokio::test]
    async fn 刷新成功时解析出各个字段() {
        let http = FakeHttp::new(|_| {
            json(
                200,
                r#"{"access_token":"AT","refresh_token":"RT2","expires_in":3599,
                    "scope":"https://outlook.office.com/IMAP.AccessAsUser.All","token_type":"Bearer"}"#,
            )
        });
        let set = refresh(&http, TOKEN_URL_CONSUMERS, "cid", "RT1", Some("s"))
            .await
            .unwrap();
        assert_eq!(set.access_token, "AT");
        assert_eq!(set.refresh_token.as_deref(), Some("RT2"));
        assert!(set.expires_at > Instant::now() + Duration::from_secs(3000));

        let call = &http.calls()[0];
        assert_eq!(call.url, TOKEN_URL_CONSUMERS);
        assert_eq!(call.form["grant_type"], "refresh_token");
        assert_eq!(call.form["client_id"], "cid");
        assert_eq!(call.form["refresh_token"], "RT1");
        assert_eq!(call.form["scope"], "s");
        // 公共客户端不发送密钥
        assert!(!call.form.contains_key("client_secret"));
    }

    #[tokio::test]
    async fn 不指定权限范围时不发送该参数() {
        let http = FakeHttp::new(|_| json(200, r#"{"access_token":"AT"}"#));
        let set = refresh(&http, TOKEN_URL_LIVE, "cid", "RT", None).await.unwrap();
        assert!(!http.calls()[0].form.contains_key("scope"));
        assert_eq!(set.refresh_token, None);
    }

    #[tokio::test]
    async fn 各类错误被正确归类() {
        let cases = [
            (
                r#"{"error":"invalid_grant","error_description":"AADSTS70008: The refresh token has expired due to inactivity.\r\nTrace ID: abc"}"#,
                TokenFailureKind::Grant,
            ),
            (
                r#"{"error":"invalid_grant","error_description":"AADSTS70000: The request was denied because one or more scopes requested are unauthorized or expired."}"#,
                TokenFailureKind::Scope,
            ),
            (
                r#"{"error":"invalid_scope","error_description":"The scope is not valid."}"#,
                TokenFailureKind::Scope,
            ),
            (
                r#"{"error":"unauthorized_client","error_description":"AADSTS700016: Application not found."}"#,
                TokenFailureKind::Client,
            ),
            (r#"{"error":"server_error"}"#, TokenFailureKind::Other),
        ];
        for (body, expected) in cases {
            let http = FakeHttp::new(move |_| json(400, body));
            let failure = refresh(&http, TOKEN_URL_CONSUMERS, "c", "r", None)
                .await
                .unwrap_err();
            assert_eq!(failure.kind, expected, "应答：{body}");
        }
    }

    #[tokio::test]
    async fn 错误说明只保留第一行() {
        let http = FakeHttp::new(|_| {
            json(
                400,
                r#"{"error":"invalid_grant","error_description":"AADSTS70008: expired.\r\nTrace ID: 123\r\nTimestamp: now"}"#,
            )
        });
        let failure = refresh(&http, TOKEN_URL_CONSUMERS, "c", "r", None)
            .await
            .unwrap_err();
        assert!(failure.message.contains("AADSTS70008"));
        assert!(!failure.message.contains("Trace ID"));
    }

    #[tokio::test]
    async fn 网络故障与非预期应答() {
        let http = FakeHttp::new(|_| Err(Error::Network("请求超时".into())));
        let failure = refresh(&http, TOKEN_URL_CONSUMERS, "c", "r", None)
            .await
            .unwrap_err();
        assert_eq!(failure.kind, TokenFailureKind::Network);

        let http = FakeHttp::new(|_| json(502, "<html>Bad Gateway</html>"));
        let failure = refresh(&http, TOKEN_URL_CONSUMERS, "c", "r", None)
            .await
            .unwrap_err();
        assert_eq!(failure.kind, TokenFailureKind::Other);
        assert!(failure.message.contains("502"));
    }

    #[tokio::test]
    async fn 授权码换令牌带上校验串和回调地址() {
        let http = FakeHttp::new(|_| json(200, r#"{"access_token":"AT","refresh_token":"RT"}"#));
        exchange_code(&http, "cid", "CODE", "http://localhost:5000", "VERIFIER", "scope")
            .await
            .unwrap();
        let call = &http.calls()[0];
        assert_eq!(call.url, TOKEN_URL_CONSUMERS);
        assert_eq!(call.form["grant_type"], "authorization_code");
        assert_eq!(call.form["code"], "CODE");
        assert_eq!(call.form["code_verifier"], "VERIFIER");
        assert_eq!(call.form["redirect_uri"], "http://localhost:5000");
    }

    #[test]
    fn 从身份令牌读出邮箱() {
        let encode = |json: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json);
        let token = format!("{}.{}.sig", encode("{}"), encode(r#"{"email":"A@Outlook.com"}"#));
        assert_eq!(email_from_id_token(&token).as_deref(), Some("A@Outlook.com"));

        let token = format!(
            "{}.{}.sig",
            encode("{}"),
            encode(r#"{"preferred_username":"b@hotmail.com"}"#)
        );
        assert_eq!(email_from_id_token(&token).as_deref(), Some("b@hotmail.com"));

        let token = format!("{}.{}.sig", encode("{}"), encode(r#"{"sub":"x"}"#));
        assert_eq!(email_from_id_token(&token), None);
        assert_eq!(email_from_id_token("not-a-token"), None);
    }

    #[test]
    fn 授权地址包含必要参数() {
        let url = authorize_url(
            "cid",
            "http://localhost:5000",
            &LoginMode::Imap.scope(),
            "STATE",
            "CHALLENGE",
            Some("a@outlook.com"),
        );
        let parsed = url::Url::parse(&url).unwrap();
        let query: std::collections::HashMap<_, _> = parsed.query_pairs().into_owned().collect();
        assert!(url.starts_with(AUTHORIZE_URL));
        assert_eq!(query["client_id"], "cid");
        assert_eq!(query["response_type"], "code");
        assert_eq!(query["redirect_uri"], "http://localhost:5000");
        assert_eq!(query["code_challenge_method"], "S256");
        assert_eq!(query["code_challenge"], "CHALLENGE");
        assert_eq!(query["state"], "STATE");
        assert_eq!(query["prompt"], "select_account");
        assert_eq!(query["login_hint"], "a@outlook.com");
        assert!(query["scope"].contains("IMAP.AccessAsUser.All"));
        assert!(query["scope"].contains("offline_access"));
    }

    #[test]
    fn 两种登录方式各申请一个资源的权限() {
        let imap = LoginMode::Imap.scope();
        assert!(imap.contains("outlook.office.com") && !imap.contains("graph.microsoft.com"));
        let graph = LoginMode::Graph.scope();
        assert!(graph.contains("graph.microsoft.com") && !graph.contains("outlook.office.com"));
    }

    #[test]
    fn 判断返回的权限是否覆盖资源() {
        assert!(Resource::Outlook.is_granted_by(
            "https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send"
        ));
        assert!(!Resource::Outlook.is_granted_by("https://graph.microsoft.com/Mail.Read"));
        assert!(Resource::Graph.is_granted_by("Mail.ReadWrite Mail.Send"));
        assert!(Resource::GraphWrite.is_granted_by("Mail.ReadWrite Mail.Send"));
        assert!(Resource::GraphWrite.is_granted_by(SCOPE_GRAPH_MAIL_READWRITE));
        assert!(!Resource::GraphWrite.is_granted_by("Mail.Read Mail.Send"));
        assert!(!Resource::GraphWrite.is_granted_by("https://example.invalid/Mail.ReadWrite"));
        assert!(!Resource::Graph.is_granted_by("https://outlook.office.com/IMAP.AccessAsUser.All"));
    }
}
