//! 本地 API 的网络部分：监听端口，把每个请求交给核心库处理。
//!
//! 谁能读什么、怎么验证令牌，都在核心库的 `local_api` 里；这里只管连接的建立、限量和关闭，
//! 以及告诉核心库「有没有请求体」「哪些账号正在检测」，领取和标记以后限频通知界面。

use std::collections::HashSet;
use std::convert::Infallible;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use freemail_core::local_api::{
    self, ApiFile, ApiRequest, ApiResponse, LocalApi, LocalApiSettings, MailRefresher,
};
use freemail_core::model::Account;
use freemail_core::receive::{ReceiveFolders, ReceiveMode};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::{Body, Bytes, Frame, Incoming, SizeHint};
use hyper::header::{self, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;

use crate::dto::AppError;
use crate::state::{AppState, EVENT_ACCOUNTS_CHANGED};

/// 同时保持的连接数上限，超过的连接直接关掉。
const MAX_CONNECTIONS: usize = 64;
/// 连上之后这么久还没把请求头发完，就断开。
const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
/// 一个连接从连上到应答发完最多占这么久。带 `wait` 的请求最多等 60 秒新邮件，
/// 带 `refresh=1` 的还要先等最多 20 秒的收取，这里留足余量；
/// 没有它的话，收了大应答却不读的客户端能一直占着名额。
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(100);
/// 下载附件的连接最多占这么久：附件按需从邮箱服务器取回，再发给调用方。
const ATTACHMENT_CONNECTION_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// 取回以后发给调用方的时限按文件大小算：至少这么久……
const SEND_TIME_MIN: Duration = Duration::from_secs(60);
/// ……按每秒至少发这么多字节估算。发送期间一直占着下载附件的名额，慢到这个速度以下的客户端不再等它。
const SEND_RATE_MIN: u64 = 256 * 1024;
/// 发附件时每次从临时文件读这么多。
const FILE_CHUNK: usize = 64 * 1024;
/// 停止监听时，给正在处理的请求留的收尾时间。保存设置要等它，所以不能长。
const DRAIN_TIMEOUT: Duration = Duration::from_secs(2);
/// 领取、标记改了已用标记以后通知界面，最多这么久一次：脚本连续领取时界面不至于一直在刷新。
const ACCOUNTS_NOTICE_GAP: Duration = Duration::from_millis(300);

type ReplyBody = BoxBody<Bytes, std::io::Error>;

type CommandResult<T> = Result<T, AppError>;
/// 有邮件因为接口触发的收取而变化时调用，用来通知界面刷新。
pub type Changed = Arc<dyn Fn() + Send + Sync>;

/// 界面上显示的运行状态。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalApiStatus {
    pub running: bool,
    /// 实际监听的地址，例如 `0.0.0.0:18765`
    pub address: Option<String>,
    /// 开启了却没能监听时的原因
    pub error: Option<String>,
}

struct Running {
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

/// 本地 API 服务在应用里的那一份状态。
#[derive(Default)]
pub struct Server {
    /// 换端口重启监听时沿用同一份，这样"刚收取过"的记录不会丢
    api: Arc<LocalApi>,
    /// 启停要排队：先等旧的监听停干净，再绑新的端口
    running: tokio::sync::Mutex<Option<Running>>,
    status: Mutex<LocalApiStatus>,
}

impl Server {
    pub fn status(&self) -> LocalApiStatus {
        self.status.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// 等正在进行的启停做完再读状态：程序刚启动时界面就会来问，不能把"还没绑好端口"当成"没运行"。
    async fn settled_status(&self) -> LocalApiStatus {
        let _settled = self.running.lock().await;
        self.status()
    }
}

/// 按已保存的设置启动、重启或停止监听，返回之后的状态。失败只记在状态里，不向上抛。
pub async fn apply(state: &Arc<AppState>, changed: Changed) -> LocalApiStatus {
    let server = &state.local_api;
    let mut running = server.running.lock().await;
    if let Some(old) = running.take() {
        let _ = old.stop.send(true);
        let _ = old.task.await;
    }
    let status = match state.core.local_api_settings() {
        Err(error) => LocalApiStatus { error: Some(error.to_string()), ..Default::default() },
        // 正在恢复备份时不开：恢复成功后要重启，失败时恢复流程会再调一次
        Ok(settings) if !settings.enabled || state.backup.restoring() => LocalApiStatus::default(),
        Ok(settings) => match listen(&settings).await {
            Err(error) => LocalApiStatus { error: Some(error), ..Default::default() },
            Ok(listeners) => {
                let address = listeners.first().and_then(|l| l.local_addr().ok()).map(|a| a.to_string());
                let (stop, stopped) = watch::channel(false);
                let context = Arc::new(Context {
                    api: server.api.clone(),
                    refresher: Refresher {
                        state: state.clone(),
                        accounts: Throttle::new(changed.clone(), ACCOUNTS_NOTICE_GAP),
                        changed,
                    },
                    state: state.clone(),
                    settings,
                });
                // 所有监听共用同一批连接名额
                let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
                let task = tokio::spawn(async move {
                    let mut serving = JoinSet::new();
                    for listener in listeners {
                        serving.spawn(serve(listener, context.clone(), slots.clone(), stopped.clone()));
                    }
                    while serving.join_next().await.is_some() {}
                });
                *running = Some(Running { stop, task });
                LocalApiStatus { running: true, address, error: None }
            }
        },
    };
    *server.status.lock().unwrap_or_else(|e| e.into_inner()) = status.clone();
    status
}

/// 绑定设置里的地址。第一个是设置里写的那个，后面是顺带占住的回环地址。
async fn listen(settings: &LocalApiSettings) -> Result<Vec<TcpListener>, String> {
    let address = settings.addr().map_err(|e| e.to_string())?;
    let main = TcpListener::bind(address).await.map_err(|error| match error.kind() {
        std::io::ErrorKind::AddrInUse => format!("端口 {} 已被别的程序占用，请换一个端口", address.port()),
        std::io::ErrorKind::AddrNotAvailable => format!("这台电脑上没有 {} 这个地址", address.ip()),
        std::io::ErrorKind::PermissionDenied => format!("系统不允许监听端口 {}，请换一个 1024 以上的端口", address.port()),
        _ => format!("无法监听 {address}：{error}"),
    })?;
    let mut listeners = vec![main];
    // 监听所有网卡时，有的系统（macOS）仍允许别的程序单独绑定 127.0.0.1 的同一个端口，
    // 把发往本机的请求连同令牌一起截走。自己把回环地址也占上就抢不走了。
    // 在不允许这样重复绑定的系统上这一步会失败，那里本来就抢不走，忽略即可。
    if address.ip().is_unspecified() {
        let port = listeners[0].local_addr().map_or(address.port(), |a| a.port());
        let mut loopbacks = vec![IpAddr::V4(Ipv4Addr::LOCALHOST)];
        if address.is_ipv6() {
            loopbacks.insert(0, IpAddr::V6(Ipv6Addr::LOCALHOST));
        }
        for loopback in loopbacks {
            if let Ok(extra) = TcpListener::bind(SocketAddr::new(loopback, port)).await {
                listeners.push(extra);
            }
        }
    }
    Ok(listeners)
}

struct Context {
    api: Arc<LocalApi>,
    state: Arc<AppState>,
    settings: LocalApiSettings,
    refresher: Refresher,
}

/// 限频的通知：`gap` 内最多发一次，期间再来的合并成窗口结束时的一次，最后一次改动一定通知到。
struct Throttle {
    changed: Changed,
    gap: Duration,
    /// 冷却到什么时候，以及冷却期内是不是已经排好了窗口结束时的那一次
    gate: Mutex<(Option<tokio::time::Instant>, bool)>,
}

impl Throttle {
    fn new(changed: Changed, gap: Duration) -> Arc<Self> {
        Arc::new(Self { changed, gap, gate: Mutex::new((None, false)) })
    }

    fn notify(self: &Arc<Self>) {
        let now = tokio::time::Instant::now();
        let mut gate = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        match *gate {
            // 冷却期内：还没排上就排一次，到期时发；已经排上了就并进那一次
            (Some(until), queued) if now < until => {
                if !queued {
                    gate.1 = true;
                    let this = Arc::clone(self);
                    tokio::spawn(async move {
                        tokio::time::sleep_until(until).await;
                        *this.gate.lock().unwrap_or_else(|e| e.into_inner()) =
                            (Some(tokio::time::Instant::now() + this.gap), false);
                        (this.changed)();
                    });
                }
            }
            _ => {
                *gate = (Some(now + self.gap), false);
                drop(gate);
                (self.changed)();
            }
        }
    }
}

/// 接口带 `refresh=1` 时由它去收取：按这个邮箱自己的代理设置做一次增量收取，结束后通知界面。
/// 领取和标记也经它拿到正在检测的账号、通知界面账号变了。
struct Refresher {
    state: Arc<AppState>,
    changed: Changed,
    /// 领取、标记以后的通知，限频
    accounts: Arc<Throttle>,
}

impl MailRefresher for Refresher {
    fn refresh(
        &self,
        account: Account,
        folders: ReceiveFolders,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send>> {
        let state = self.state.clone();
        let changed = self.changed.clone();
        Box::pin(async move {
            let result = state
                .core
                .receive_account_with(&account, folders, ReceiveMode::Sync, |_| {})
                .await;
            changed();
            result.map_err(|e| e.to_string())
        })
    }

    fn probing(&self) -> HashSet<i64> {
        self.state.probing_ids()
    }

    fn accounts_changed(&self) {
        self.accounts.notify();
    }
}

async fn serve(
    listener: TcpListener,
    context: Arc<Context>,
    slots: Arc<Semaphore>,
    mut stopped: watch::Receiver<bool>,
) {
    let mut connections = JoinSet::new();
    loop {
        let accepted = tokio::select! {
            _ = stopped.changed() => break,
            accepted = listener.accept() => accepted,
        };
        // 顺手清掉已经结束的连接任务
        while connections.try_join_next().is_some() {}
        let Ok((stream, _)) = accepted else {
            // 例如文件描述符用完了：稍等再接，不要空转
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            continue;
        };
        let context = context.clone();
        let mut stopped = stopped.clone();
        connections.spawn(async move {
            let _slot = slot;
            // 连接的截止时间：下载附件的请求会把它往后延
            let (deadline, mut expires) = watch::channel(tokio::time::Instant::now() + CONNECTION_TIMEOUT);
            let deadline = Arc::new(deadline);
            let service = service_fn(move |request| {
                let context = context.clone();
                let deadline = deadline.clone();
                async move { Ok::<_, Infallible>(answer(&context, request, &deadline).await) }
            });
            // 每个连接只处理一个请求：闲置的长连接会一直占着名额
            let connection = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(HEADER_TIMEOUT)
                .keep_alive(false)
                .serve_connection(TokioIo::new(stream), service);
            tokio::pin!(connection);
            let expired = async move {
                loop {
                    let at = *expires.borrow_and_update();
                    tokio::select! {
                        _ = tokio::time::sleep_until(at) => break,
                        changed = expires.changed() => if changed.is_err() {
                            tokio::time::sleep_until(at).await;
                            break;
                        },
                    }
                }
            };
            tokio::select! {
                _ = connection.as_mut() => {}
                _ = expired => {}
                _ = stopped.changed() => {
                    connection.as_mut().graceful_shutdown();
                    let _ = tokio::time::timeout(DRAIN_TIMEOUT, connection).await;
                }
            }
        });
    }
    // 先放开端口，再等手上的请求收尾
    drop(listener);
    let drained = async { while connections.join_next().await.is_some() {} };
    let _ = tokio::time::timeout(DRAIN_TIMEOUT + Duration::from_secs(1), drained).await;
}

async fn answer(
    context: &Context,
    request: Request<Incoming>,
    deadline: &watch::Sender<tokio::time::Instant>,
) -> Response<ReplyBody> {
    let text = |name: header::HeaderName| {
        request.headers().get(name).and_then(|value| value.to_str().ok()).map(str::to_owned)
    };
    // 带了请求体：写接口据此回 400（参数要写在地址里），读接口不看它
    let has_body = text(header::CONTENT_LENGTH).and_then(|length| length.trim().parse::<u64>().ok()).is_some_and(|length| length > 0)
        || request.headers().contains_key(header::TRANSFER_ENCODING);
    let call = ApiRequest {
        method: request.method().as_str().to_owned(),
        path: request.uri().path().to_owned(),
        query: request.uri().query().map(str::to_owned),
        authorization: text(header::AUTHORIZATION),
        host: text(header::HOST),
        origin: text(header::ORIGIN),
        fetch_site: text(header::HeaderName::from_static("sec-fetch-site")),
        has_body,
    };
    if call.path == "/api/attachment" {
        // 附件要先从邮箱服务器取回，再发给调用方：这个连接可以多占一会儿
        let fetch_by = tokio::time::Instant::now() + ATTACHMENT_CONNECTION_TIMEOUT;
        deadline.send_replace(fetch_by);
        return match context.api.attachment(&context.state.core, &context.settings, &call).await {
            Ok(file) => {
                // 取回了，开始发：发送期间占着下载名额，时限按大小重算，不读应答的客户端占不了太久
                deadline.send_replace(fetch_by.min(tokio::time::Instant::now() + send_time(file.len)));
                match file_response(file).await {
                    Ok(response) => response,
                    Err(_) => json_response(
                        ApiResponse {
                            status: 500,
                            body: serde_json::json!({ "ok": false, "error": { "code": "internal", "message": "读取临时文件失败" } }),
                        },
                        "GET",
                    ),
                }
            }
            Err(response) => json_response(response, "GET"),
        };
    }
    let reply = context
        .api
        .handle(&context.state.core, &context.settings, &call, &context.refresher)
        .await;
    json_response(reply, local_api::allowed_method(&call.path))
}

/// 发 `len` 字节最多给多久：至少 60 秒，按每秒 256 KiB 估算。
fn send_time(len: u64) -> Duration {
    SEND_TIME_MIN.max(Duration::from_secs(len / SEND_RATE_MIN))
}

/// JSON 应答。`allow` 是这个路径该用的请求方法，405 时写进 Allow 头（见 `local_api::allowed_method`）。
fn json_response(ApiResponse { status, body }: ApiResponse, allow: &'static str) -> Response<ReplyBody> {
    let full = Full::new(Bytes::from(body.to_string())).map_err(|never| match never {}).boxed();
    let mut response = Response::new(full);
    *response.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json; charset=utf-8"));
    // 邮件内容不该留在任何缓存里；也不发任何允许跨域的响应头，网页脚本读不到应答
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    match status {
        401 => drop(headers.insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"))),
        405 => drop(headers.insert(header::ALLOW, HeaderValue::from_static(allow))),
        _ => {}
    }
    response
}

/// 附件的应答体：从临时文件每次读 64 KiB。它拿着临时文件的路径和下载附件的名额，
/// 应答发完或连接断开时被丢掉，临时文件随之删除，名额随之放开。
struct FileBody {
    file: tokio::fs::File,
    left: u64,
    buf: Box<[u8]>,
    _path: tempfile::TempPath,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

impl Body for FileBody {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<Frame<Bytes>, std::io::Error>>> {
        use std::task::Poll;
        let this = self.get_mut();
        if this.left == 0 {
            return Poll::Ready(None);
        }
        let want = this.buf.len().min(usize::try_from(this.left).unwrap_or(usize::MAX));
        let mut read = tokio::io::ReadBuf::new(&mut this.buf[..want]);
        match tokio::io::AsyncRead::poll_read(Pin::new(&mut this.file), cx, &mut read) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Err(error)) => Poll::Ready(Some(Err(error))),
            Poll::Ready(Ok(())) if read.filled().is_empty() => {
                Poll::Ready(Some(Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "临时文件比预计的短"))))
            }
            Poll::Ready(Ok(())) => {
                let chunk = Bytes::copy_from_slice(read.filled());
                this.left -= chunk.len() as u64;
                Poll::Ready(Some(Ok(Frame::data(chunk))))
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.left == 0
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.left)
    }
}

/// 把取到的附件发出去：一律按附件下载，不让浏览器当网页打开。
async fn file_response(file: ApiFile) -> std::io::Result<Response<ReplyBody>> {
    let handle = tokio::fs::File::open(&file.path).await?;
    let body = FileBody {
        file: handle,
        left: file.len,
        buf: vec![0; FILE_CHUNK].into_boxed_slice(),
        _path: file.path,
        _permit: file.permit,
    };
    let mut response = Response::new(body.boxed());
    let headers = response.headers_mut();
    let value = |text: &str, fallback: &'static str| HeaderValue::from_str(text).unwrap_or(HeaderValue::from_static(fallback));
    headers.insert(header::CONTENT_TYPE, value(&file.content_type, "application/octet-stream"));
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(file.len));
    headers.insert(header::CONTENT_DISPOSITION, value(&file.content_disposition, "attachment"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("sandbox; default-src 'none'"));
    Ok(response)
}

/// 停止监听，等监听任务退出，状态记为未运行。设置不动。恢复备份前调用。
pub async fn stop(state: &Arc<AppState>) {
    let server = &state.local_api;
    let mut running = server.running.lock().await;
    if let Some(old) = running.take() {
        let _ = old.stop.send(true);
        let _ = old.task.await;
    }
    *server.status.lock().unwrap_or_else(|e| e.into_inner()) = LocalApiStatus::default();
}

/// 通知界面：账号的未读数和邮件列表可能变了。
pub(crate) fn notifier(app: &AppHandle) -> Changed {
    let app = app.clone();
    Arc::new(move || {
        let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
    })
}

/// 程序启动时调用：设置里开着就开始监听。
pub fn start(app: &AppHandle, state: Arc<AppState>) {
    let changed = notifier(app);
    tauri::async_runtime::spawn(async move {
        let status = apply(&state, changed).await;
        if let Some(error) = status.error {
            eprintln!("本地 API 服务没有启动：{error}");
        }
    });
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalApiState {
    settings: LocalApiSettings,
    status: LocalApiStatus,
}

/// 读取设置和当前的运行状态。第一次读取时会生成一把访问密钥并保存下来。
#[tauri::command]
pub async fn local_api_state(state: State<'_, Arc<AppState>>) -> CommandResult<LocalApiState> {
    let status = state.local_api.settled_status().await;
    Ok(LocalApiState { settings: state.core.local_api_settings()?, status })
}

/// 保存设置并立即按新设置重启监听。设置不合法时不保存，原来的服务不受影响。
#[tauri::command]
pub async fn local_api_save(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    settings: LocalApiSettings,
) -> CommandResult<LocalApiState> {
    let settings = state.core.save_local_api_settings(settings)?;
    let status = apply(state.inner(), notifier(&app)).await;
    Ok(LocalApiState { settings, status })
}

/// 随机生成一把新的访问密钥。只是生成，保存设置之后才生效。
#[tauri::command]
pub async fn local_api_new_key() -> CommandResult<String> {
    Ok(local_api::generate_key()?)
}

/// 按给定的访问密钥算出某个邮箱的单独令牌。
#[tauri::command]
pub async fn local_api_token(key: String, email: String) -> CommandResult<String> {
    Ok(local_api::mailbox_token(&key, &email))
}

#[cfg(test)]
mod tests {
    //! 起真的监听，用原始的 HTTP 请求走一遍。谁能读什么由核心库的测试覆盖，这里看连接这一层。
    use super::*;
    use freemail_core::local_api::{LocalApiAuth, mailbox_token};
    use freemail_core::model::{ImapSecurity, MailServerInput};
    use freemail_core::service::ImportOptions;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    const KEY: &str = "freemail-demo-key-0001";
    const EMAIL: &str = "user@api.test";

    struct Fixture {
        state: Arc<AppState>,
        changed: Arc<AtomicUsize>,
        _dir: tempfile::TempDir,
    }

    impl Fixture {
        /// 一个密码登录的账号，邮局指向本机一个没人监听的端口：收取会立刻失败，不出本机。
        fn new() -> Self {
            Self::with_mail_port(1)
        }

        fn with_mail_port(mail_port: u16) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let state = AppState::open(dir.path(), "freemail-local-api-test").unwrap();
            state
                .core
                .save_server(&MailServerInput {
                    smtp: None,
                    id: None,
                    name: "测试邮局".into(),
                    host: "127.0.0.1".into(),
                    port: mail_port,
                    security: ImapSecurity::Tls,
                    accept_invalid_certs: false,
                    domains: vec!["api.test".into()],
                })
                .unwrap();
            state.core.import_insert(&format!("{EMAIL}----password"), &ImportOptions::default()).unwrap();
            Self { state, changed: Arc::default(), _dir: dir }
        }

        /// 保存设置并按它启停监听。
        async fn apply(&self, enabled: bool, port: u16, auth: LocalApiAuth) -> LocalApiStatus {
            self.apply_on("127.0.0.1", enabled, port, auth).await
        }

        async fn apply_on(&self, host: &str, enabled: bool, port: u16, auth: LocalApiAuth) -> LocalApiStatus {
            self.apply_with(host, enabled, port, auth, false).await
        }

        /// 同上，另外指定领取和标记的开关。
        async fn apply_claim(&self, enabled: bool, port: u16, auth: LocalApiAuth, allow_claim: bool) -> LocalApiStatus {
            self.apply_with("127.0.0.1", enabled, port, auth, allow_claim).await
        }

        async fn apply_with(&self, host: &str, enabled: bool, port: u16, auth: LocalApiAuth, allow_claim: bool) -> LocalApiStatus {
            let settings = LocalApiSettings { enabled, host: host.into(), port, auth, key: KEY.into(), allow_claim };
            self.state.core.save_local_api_settings(settings).unwrap();
            let counter = self.changed.clone();
            let changed: Changed = Arc::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            });
            apply(&self.state, changed).await
        }
    }

    /// 找一个这会儿空着的端口。
    async fn free_port() -> u16 {
        TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port()
    }

    struct Reply {
        status: u16,
        head: String,
        body: serde_json::Value,
    }

    /// 发一个原始请求，读到对方关闭连接为止。
    async fn send(port: u16, request: &str) -> Reply {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.expect("连不上本地 API");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await.unwrap();
        let text = String::from_utf8(raw).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").expect("应答不完整");
        Reply {
            status: head.split(' ').nth(1).unwrap().parse().unwrap(),
            head: head.to_ascii_lowercase(),
            body: serde_json::from_str(body).unwrap_or(serde_json::Value::Null),
        }
    }

    async fn get(port: u16, target: &str) -> Reply {
        send(port, &format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n")).await
    }

    #[tokio::test]
    async fn 开启后能用真实的请求读取并带上不让缓存和跨域的响应头() {
        let f = Fixture::new();
        let port = free_port().await;
        let status = f.apply(true, port, LocalApiAuth::Token).await;
        assert_eq!(status, LocalApiStatus { running: true, address: Some(format!("127.0.0.1:{port}")), error: None });
        assert_eq!(f.state.local_api.status(), status);

        let health = get(port, "/api/health").await;
        assert_eq!(health.status, 200);
        assert_eq!(health.body["name"], "FreeMail");
        assert!(health.head.contains("content-type: application/json; charset=utf-8"));
        assert!(health.head.contains("cache-control: no-store"));
        assert!(health.head.contains("x-content-type-options: nosniff"));
        assert!(!health.head.contains("access-control-"), "不能发任何允许跨域的响应头");

        // 邮箱的单独令牌、请求头里的访问密钥都能读
        let token = mailbox_token(KEY, EMAIL);
        let list = get(port, &format!("/api/mails?email={EMAIL}&token={token}")).await;
        assert_eq!((list.status, &list.body["total"], &list.body["account"]), (200, &serde_json::json!(0), &serde_json::json!(EMAIL)));
        let with_header = send(
            port,
            &format!("GET /api/accounts HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {KEY}\r\n\r\n"),
        )
        .await;
        assert_eq!(with_header.body["accounts"][0]["email"], EMAIL);

        // 各种拒绝
        let denied = get(port, &format!("/api/mails?email={EMAIL}")).await;
        assert_eq!(denied.status, 401);
        assert!(denied.head.contains("www-authenticate: bearer"));
        let post = send(port, "POST /api/health HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\n\r\n").await;
        assert_eq!(post.status, 405);
        assert!(post.head.contains("allow: get"));
        let scripted = send(
            port,
            &format!("GET /api/mails?email={EMAIL}&token={KEY} HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: https://example.com\r\n\r\n"),
        )
        .await;
        assert_eq!(scripted.status, 403);
        assert_eq!(get(port, "/nothing").await.status, 404);
    }

    #[tokio::test]
    async fn 领取和标记只认带访问密钥的post且写成以后通知界面() {
        let f = Fixture::new();
        let port = free_port().await;
        assert!(f.apply_claim(true, port, LocalApiAuth::Token, true).await.running);
        let claim = format!("/api/accounts/claim?token={KEY}");
        // 用 GET 调：405，Allow 写明该用 POST
        let wrong = get(port, &claim).await;
        assert_eq!(wrong.status, 405);
        assert!(wrong.head.contains("allow: post"), "{}", wrong.head);
        // 参数放进请求体（curl -d、requests.post(data=…)）：400，不悄悄从全部邮箱里领
        let form = send(
            port,
            &format!("POST {claim} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: 7\r\n\r\ngroup=x"),
        )
        .await;
        assert_eq!((form.status, form.body["error"]["code"].as_str()), (400, Some("bad_request")));
        let chunked = send(
            port,
            &format!("POST {claim} HTTP/1.1\r\nHost: 127.0.0.1\r\nTransfer-Encoding: chunked\r\n\r\n7\r\ngroup=x\r\n0\r\n\r\n"),
        )
        .await;
        assert_eq!(chunked.status, 400);
        // 唯一的邮箱刚导入、还没检测：领不到，说明原因，不通知界面
        let empty_post = |target: String| format!("POST {target} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\n\r\n");
        let none = send(port, &empty_post(claim.clone())).await;
        assert_eq!((none.status, none.body["reason"].as_str()), (409, Some("notReady")), "{}", none.body);
        assert_eq!(f.changed.load(Ordering::SeqCst), 0);
        // 标为已用：写库、通知界面
        let marked = send(port, &empty_post(format!("/api/accounts/used?email={EMAIL}&used=1&token={KEY}"))).await;
        assert_eq!(marked.status, 200, "{}", marked.body);
        assert_eq!(marked.body, serde_json::json!({ "ok": true, "email": EMAIL, "used": true }));
        assert_eq!(f.changed.load(Ordering::SeqCst), 1, "写成以后通知界面");
        let account = f.state.core.find_account_by_email(EMAIL).unwrap().unwrap();
        assert!(account.used_at.is_some());
        // 开关关着时：带着访问密钥才告诉他没打开
        assert!(f.apply_claim(true, port, LocalApiAuth::Token, false).await.running);
        assert_eq!(send(port, &empty_post(claim.clone())).await.status, 403);
        assert_eq!(send(port, &empty_post("/api/accounts/claim".into())).await.status, 401);
    }

    #[tokio::test(start_paused = true)]
    async fn 账号变了的通知三百毫秒内合并() {
        let count = Arc::new(AtomicUsize::new(0));
        let counter = count.clone();
        let throttle = Throttle::new(
            Arc::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            }),
            ACCOUNTS_NOTICE_GAP,
        );
        for _ in 0..5 {
            throttle.notify();
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(count.load(Ordering::SeqCst), 1, "第一次立刻发，其余的先攒着");
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(count.load(Ordering::SeqCst), 2, "窗口结束时把攒着的合并成一次");
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(count.load(Ordering::SeqCst), 2, "没有新的改动就不再发");
        throttle.notify();
        assert_eq!(count.load(Ordering::SeqCst), 3, "冷却过了立刻发");
    }

    /// 像别的程序那样，带着"允许重复使用地址"的选项去绑回环地址上的同一个端口。
    #[cfg(unix)]
    fn grab_loopback(port: u16) -> std::io::Result<()> {
        let socket = tokio::net::TcpSocket::new_v4()?;
        socket.set_reuseaddr(true)?;
        socket.bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn 监听所有网卡时别的程序抢不走回环地址上的端口() {
        let f = Fixture::new();
        let port = free_port().await;
        let status = f.apply_on("0.0.0.0", true, port, LocalApiAuth::Token).await;
        assert_eq!(status.address.as_deref(), Some(format!("0.0.0.0:{port}").as_str()), "{:?}", status.error);
        // 抢得走的话，发往 127.0.0.1 的请求连同令牌都会落到那个程序手里
        assert!(grab_loopback(port).is_err(), "回环地址上的同一个端口不应还能被绑定");
        assert_eq!(get(port, "/api/health").await.status, 200);
        let token = mailbox_token(KEY, EMAIL);
        assert_eq!(get(port, &format!("/api/mails?email={EMAIL}&token={token}")).await.status, 200);

        // 关掉之后，顺带占住的回环地址也一起放开
        assert!(!f.apply_on("0.0.0.0", false, port, LocalApiAuth::Token).await.running);
        grab_loopback(port).expect("关闭后端口应已全部放开");
        // 只监听回环地址时不多占别的地址，照常工作
        assert!(f.apply(true, port, LocalApiAuth::Token).await.running);
        assert_eq!(get(port, "/api/health").await.status, 200);
    }

    #[tokio::test]
    async fn 网页里的跨站请求被拒绝而且不触发收取() {
        let f = Fixture::new();
        let port = free_port().await;
        assert!(f.apply(true, port, LocalApiAuth::None).await.running);
        let target = format!("/api/mails?email={EMAIL}&refresh=1");
        // 网页里的一张图片：不带 Origin，但浏览器注明了它来自别的站点
        let image = send(port, &format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nSec-Fetch-Site: cross-site\r\nSec-Fetch-Dest: image\r\n\r\n")).await;
        assert_eq!((image.status, image.body["error"]["code"].as_str()), (403, Some("forbidden")));
        assert_eq!(f.changed.load(Ordering::SeqCst), 0, "被拒绝的请求不应触发收取");
        // 直接在地址栏里打开不受影响
        let typed = send(port, &format!("GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nSec-Fetch-Site: none\r\n\r\n")).await;
        assert_eq!(typed.status, 200);
    }

    #[tokio::test]
    async fn 不验证时用域名访问会被拒绝() {
        let f = Fixture::new();
        let port = free_port().await;
        assert!(f.apply(true, port, LocalApiAuth::None).await.running);
        assert_eq!(get(port, &format!("/api/mails?email={EMAIL}")).await.status, 200);
        let rebound = send(port, &format!("GET /api/mails?email={EMAIL} HTTP/1.1\r\nHost: evil.example.com\r\n\r\n")).await;
        assert_eq!(rebound.status, 403);
        assert_eq!(get(port, "/api/accounts").await.status, 403);
    }

    #[tokio::test]
    async fn 带刷新参数的请求真的去收取并在结束后通知界面() {
        let f = Fixture::new();
        let port = free_port().await;
        assert!(f.apply(true, port, LocalApiAuth::Token).await.running);
        // 邮局端口没人监听：收取失败，但请求照常返回本机已有的邮件
        let reply = get(port, &format!("/api/mails/latest?email={EMAIL}&refresh=1&token={KEY}")).await;
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body["refresh"]["status"], "failed", "{}", reply.body);
        assert!(reply.body["refresh"]["error"].as_str().is_some_and(|e| !e.is_empty()));
        assert_eq!(reply.body["mail"], serde_json::Value::Null);
        assert_eq!(f.changed.load(Ordering::SeqCst), 1, "收取结束后应通知界面刷新");

        // 等新邮件：没带 refresh 也会自己去收取，收取失败时不干等，立刻返回并说明原因。
        // 换一个文件夹来等：收件箱刚才那次失败还记着，再问只会拿到那次的结果，走不到这里的收取。
        let started = std::time::Instant::now();
        let token = mailbox_token(KEY, EMAIL);
        let code = get(port, &format!("/api/code?email={EMAIL}&folder=sent&wait=30&token={token}")).await;
        assert_eq!(code.status, 200);
        assert_eq!((&code.body["code"], &code.body["link"], &code.body["mail"]), (&serde_json::Value::Null, &serde_json::Value::Null, &serde_json::Value::Null));
        assert_eq!(code.body["refresh"]["status"], "failed", "{}", code.body);
        assert!(started.elapsed() < Duration::from_secs(10), "收取失败后不应继续等");
        assert_eq!(f.changed.load(Ordering::SeqCst), 2, "等待期间确实又收取了一次");
    }

    #[tokio::test]
    async fn 有请求在等新邮件时停止服务不会被拖住() {
        // 邮局接了连接却一直不说话：收取迟迟不结束，请求就一直等着
        let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mail_port = silent.local_addr().unwrap().port();
        let holding = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((stream, _)) = silent.accept().await {
                held.push(stream);
            }
        });
        let f = Fixture::with_mail_port(mail_port);
        let port = free_port().await;
        assert!(f.apply(true, port, LocalApiAuth::Token).await.running);

        let mut waiting = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let request = format!("GET /api/code?email={EMAIL}&wait=30&token={KEY} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n");
        waiting.write_all(request.as_bytes()).await.unwrap();
        let mut raw = Vec::new();
        let early = tokio::time::timeout(Duration::from_millis(1500), waiting.read_to_end(&mut raw)).await;
        assert!(early.is_err(), "请求应当还在等新邮件：{}", String::from_utf8_lossy(&raw));

        let started = std::time::Instant::now();
        assert_eq!(f.apply(false, port, LocalApiAuth::Token).await, LocalApiStatus::default());
        assert!(started.elapsed() < DRAIN_TIMEOUT + Duration::from_secs(3), "停止监听被等待中的请求拖住了：{:?}", started.elapsed());
        // 等着的那个连接被关掉，端口放开
        let closed = tokio::time::timeout(Duration::from_secs(5), waiting.read_to_end(&mut raw)).await;
        assert!(closed.is_ok(), "停止之后连接应当被关闭");
        assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
        holding.abort();
    }

    #[tokio::test]
    async fn 改端口会先停旧的监听而关闭后端口放开() {
        let f = Fixture::new();
        let first = free_port().await;
        assert!(f.apply(true, first, LocalApiAuth::Token).await.running);
        assert_eq!(get(first, "/api/health").await.status, 200);

        let second = free_port().await;
        let moved = f.apply(true, second, LocalApiAuth::Token).await;
        assert_eq!(moved.address.as_deref(), Some(format!("127.0.0.1:{second}").as_str()));
        assert!(TcpStream::connect(("127.0.0.1", first)).await.is_err(), "旧端口应已放开");
        assert_eq!(get(second, "/api/health").await.status, 200);

        // 原样再保存一次：同一个端口要能重新绑上
        assert!(f.apply(true, second, LocalApiAuth::Token).await.running);
        assert_eq!(get(second, "/api/health").await.status, 200);

        let stopped = f.apply(false, second, LocalApiAuth::Token).await;
        assert_eq!(stopped, LocalApiStatus::default());
        assert!(TcpStream::connect(("127.0.0.1", second)).await.is_err());
    }

    #[tokio::test]
    async fn 端口被占用时说明原因而设置照样保存() {
        let f = Fixture::new();
        let taken = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = taken.local_addr().unwrap().port();
        let status = f.apply(true, port, LocalApiAuth::Token).await;
        assert!(!status.running && status.address.is_none());
        assert_eq!(status.error.as_deref(), Some(format!("端口 {port} 已被别的程序占用，请换一个端口").as_str()));
        assert!(f.state.core.local_api_settings().unwrap().enabled, "设置已保存，换个端口再存即可");
        // 端口空出来后再应用一次就能起来
        drop(taken);
        assert!(f.apply(true, port, LocalApiAuth::Token).await.running);
    }

    #[tokio::test]
    async fn 附件应答带下载头而应答体丢掉后临时文件删除() {
        let mut temp = tempfile::NamedTempFile::new().unwrap();
        let content = vec![b'q'; FILE_CHUNK * 2 + 17];
        std::io::Write::write_all(&mut temp, &content).unwrap();
        let path = temp.into_temp_path();
        let kept = path.to_path_buf();
        let slots = Arc::new(Semaphore::new(1));
        let file = ApiFile {
            content_type: "application/pdf".into(),
            content_disposition: local_api::content_disposition("报告.pdf"),
            len: content.len() as u64,
            path,
            permit: slots.clone().try_acquire_owned().unwrap(),
        };
        let response = file_response(file).await.unwrap();
        assert_eq!(slots.available_permits(), 0, "发送期间占着名额");
        let headers = response.headers();
        assert_eq!(headers[header::CONTENT_TYPE], "application/pdf");
        assert_eq!(headers[header::CONTENT_LENGTH], content.len().to_string().as_str());
        assert_eq!(headers[header::CONTENT_DISPOSITION], "attachment; filename=\"attachment.pdf\"; filename*=UTF-8''%E6%8A%A5%E5%91%8A.pdf");
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(headers[header::CONTENT_SECURITY_POLICY], "sandbox; default-src 'none'");
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(body.as_ref(), content.as_slice());
        assert!(!kept.exists(), "发完以后临时文件删掉");
        assert_eq!(slots.available_permits(), 1, "发完以后名额放开");

        // 没发完连接就断了：应答体被丢掉，临时文件同样删掉
        let mut temp = tempfile::NamedTempFile::new().unwrap();
        std::io::Write::write_all(&mut temp, b"partial").unwrap();
        let path = temp.into_temp_path();
        let kept = path.to_path_buf();
        let permit = slots.clone().try_acquire_owned().unwrap();
        let file = ApiFile { content_type: "bad type".into(), content_disposition: "x\ny".into(), len: 7, path, permit };
        let response = file_response(file).await.unwrap();
        assert_eq!(response.headers()[header::CONTENT_DISPOSITION], "attachment", "头里不能有换行");
        drop(response);
        assert!(!kept.exists());
        assert_eq!(slots.available_permits(), 1, "连接断开时名额同样放开");
    }

    #[test]
    fn 发送附件的时限按大小算() {
        assert_eq!(send_time(0), SEND_TIME_MIN);
        assert_eq!(send_time(100 * 1024 * 1024), Duration::from_secs(400));
        assert!(send_time(local_api::API_ATTACHMENT_LIMIT) < ATTACHMENT_CONNECTION_TIMEOUT);
    }

    #[tokio::test]
    async fn 附件请求经过同样的令牌检查() {
        let f = Fixture::new();
        let port = free_port().await;
        assert!(f.apply(true, port, LocalApiAuth::Token).await.running);
        let denied = get(port, &format!("/api/attachment?email={EMAIL}&id=1&part=2")).await;
        assert_eq!(denied.status, 401);
        assert!(denied.head.contains("content-type: application/json"));
        let missing = get(port, &format!("/api/attachment?email={EMAIL}&id=1&part=2&token={KEY}")).await;
        assert_eq!((missing.status, missing.body["error"]["code"].as_str()), (404, Some("not_found")));
    }

    #[tokio::test]
    async fn 迟迟不发完请求头的连接不影响别的请求() {
        let f = Fixture::new();
        let port = free_port().await;
        assert!(f.apply(true, port, LocalApiAuth::Token).await.running);
        let mut slow = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        slow.write_all(b"GET /api/health HTTP/1.1\r\nHost: 127.0").await.unwrap();
        assert_eq!(get(port, "/api/health").await.status, 200);
        // 停止监听不用等这个半截的连接
        let stopped = tokio::time::timeout(Duration::from_secs(5), f.apply(false, port, LocalApiAuth::Token)).await;
        assert_eq!(stopped.expect("停止监听不应被半截的连接拖住"), LocalApiStatus::default());
    }
}
