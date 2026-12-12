//! 等验证码的外壳：同一时间只等一个、把进度推给界面、等到以后在 macOS 上直接复制并按设置发通知。
//! 等到的可以是验证码，也可以是只有验证链接的邮件；有验证码时复制验证码，只有链接时复制链接。
//! 什么时候收、怎么判断等到了在核心库的 `service/watch.rs`。
//!
//! 验证码和链接不写进日志；事件只发给自己的界面，内容和列表里本来显示的一样。系统通知不写链接。

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use freemail_core::model::{Account, AccountState, now_ms};
use freemail_core::receive::{FolderView, MailFilter, MailPage, MailRow, MailScope};
use freemail_core::service::watch::{
    Halt, WATCH_ACCOUNTS, WATCH_SECONDS, WATCH_SKIP_LIMIT, WatchFailure, WatchOutcome, WatchPlan, WatchProgress,
    WatchSource, WatchWant, watch_code,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use tokio::sync::watch as signal;

use crate::dto::AppError;
use crate::state::{AppState, EVENT_ACCOUNTS_CHANGED, EVENT_MAIL_WATCH};

type Shared<'a> = State<'a, Arc<AppState>>;
type CommandResult<T> = Result<T, AppError>;

/// 收件地址最长多少个字。
const RECIPIENT_MAX: usize = 320;

/// 等验证码在应用里的那一份状态。
#[derive(Default)]
pub struct WatchState {
    slot: Mutex<Option<Watching>>,
    /// 等验证码发出去、还没收完的收取。等待停下以后它们照样跑完，恢复备份要等它们，和手动、自动收取一样。
    fetching: AtomicUsize,
}

/// 登记一次在跑的收取，丢掉时注销。
struct Fetching(Arc<AppState>);

impl Fetching {
    fn enter(state: &Arc<AppState>) -> Self {
        state.code_watch.fetching.fetch_add(1, Ordering::SeqCst);
        Self(Arc::clone(state))
    }
}

impl Drop for Fetching {
    fn drop(&mut self) {
        self.0.code_watch.fetching.fetch_sub(1, Ordering::SeqCst);
    }
}

/// 还有等验证码发出的收取没结束。恢复备份排空时和 `receive::is_running` 一起看。
pub(crate) fn is_fetching(state: &AppState) -> bool {
    state.code_watch.fetching.load(Ordering::SeqCst) > 0
}

/// 账号上界面看得到的几项：状态灯、检测写的原因、上次收取失败的原因（侧栏的小三角和中栏横幅看它）。
/// 收取和检测的时刻不算：成功又没有新邮件时变的只有收取时刻，为它每 5 秒刷新一次界面不值得。
type Shown = (AccountState, Option<String>, Option<String>);

fn shown(account: Account) -> Shown {
    (account.state, account.last_error, account.last_receive_error)
}

/// 一次收取的结果。
struct Received {
    result: freemail_core::Result<bool>,
    /// 这次存下了几封
    saved: usize,
    /// 收取记到账号上以后，界面看得到的那几项变了（比如成功以后清掉了上次的失败原因、状态灯改回可用）
    changed: bool,
}

/// 收一个邮箱。先同步登记、再看恢复标记：恢复那边先设标记、再看登记数，两边不会错过对方。
fn receive(state: Arc<AppState>, account: Account) -> impl Future<Output = Received> + Send {
    let guard = Fetching::enter(&state);
    async move {
        let _guard = guard;
        if state.backup.restoring() {
            return Received { result: Ok(false), saved: 0, changed: false };
        }
        let read = |id| state.core.get_account(id).ok().map(shown);
        let before = read(account.id);
        let mut saved = 0;
        let result = state.core.receive_account_watch(&account, |n| saved += n).await;
        let changed = read(account.id) != before;
        Received { result, saved, changed }
    }
}

struct Watching {
    status: WatchStatus,
    stop: signal::Sender<Option<Halt>>,
}

/// 正在等的那一次。界面刷新以后用它恢复等待条。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchStatus {
    pub id: String,
    /// 盯着的邮箱
    pub ids: Vec<i64>,
    pub recipient: Option<String>,
    /// 一共等多少秒
    pub seconds: u64,
    /// 还剩多少秒（向上取整）
    pub left: u64,
    /// 等什么："code" 只要验证码，"any" 验证码或验证链接都行
    pub want: WatchWant,
    /// 收不了、已经不再等的邮箱
    pub dropped: Vec<WatchFailure>,
}

/// 推给界面的 `mail://watch` 事件。
#[derive(Clone, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
enum WatchEvent {
    Running(WatchStatus),
    /// 等到了。`code` 为空表示只等到验证链接，链接在 `mail.link` 里。
    /// `copied` 表示已经在后台复制好（只有 macOS 会这样做）：有验证码复制验证码，没有就复制链接
    Found { id: String, mail: MailRow, code: Option<String>, copied: bool, earlier: bool },
    Timeout { id: String, skipped: usize },
    Cancelled { id: String },
    Failed { id: String, reason: String, errors: Vec<WatchFailure> },
}

/// 核对过的开始参数。
#[derive(Debug, PartialEq, Eq)]
struct Request {
    ids: Vec<i64>,
    seconds: u64,
    recipient: Option<String>,
    skip: Vec<i64>,
    want: WatchWant,
}

fn lock(state: &AppState) -> MutexGuard<'_, Option<Watching>> {
    state.code_watch.slot.lock().unwrap_or_else(|e| e.into_inner())
}

fn check_request(
    mut ids: Vec<i64>,
    seconds: u64,
    recipient: Option<String>,
    skip: Vec<i64>,
    want: Option<String>,
) -> CommandResult<Request> {
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Err(AppError::new("invalid", "请先选中要等的邮箱"));
    }
    if ids.len() > WATCH_ACCOUNTS {
        return Err(AppError::new("invalid", format!("等验证码一次最多 {WATCH_ACCOUNTS} 个邮箱")));
    }
    if !WATCH_SECONDS.contains(&seconds) {
        return Err(AppError::new("invalid", "等待时长只能是 1、3 或 5 分钟"));
    }
    if skip.len() > WATCH_SKIP_LIMIT {
        return Err(AppError::new("invalid", format!("要跳过的邮件最多 {WATCH_SKIP_LIMIT} 封")));
    }
    let recipient = recipient.map(|text| text.trim().to_owned()).filter(|text| !text.is_empty());
    if recipient.as_ref().is_some_and(|text| text.chars().count() > RECIPIENT_MAX) {
        return Err(AppError::new("invalid", format!("收件地址最多 {RECIPIENT_MAX} 个字")));
    }
    let want = match want.as_deref() {
        None => WatchWant::Any,
        Some(text) => WatchWant::parse(text).ok_or_else(|| AppError::new("invalid", "等待目标只能是 code 或 any"))?,
    };
    Ok(Request { ids, seconds, recipient, skip, want })
}

/// 占住等验证码的位置。整个过程拿着锁：恢复备份那边先设标记、再拿这把锁发停止信号，两边不会错过对方。
fn claim(state: &AppState, request: &Request) -> CommandResult<(WatchStatus, signal::Receiver<Option<Halt>>)> {
    let mut slot = lock(state);
    if state.backup.restoring() {
        return Err(AppError::new("busy", "正在恢复备份，请等恢复完成"));
    }
    if slot.is_some() {
        return Err(AppError::new("busy", "已经在等验证码了，先取消再重新开始"));
    }
    let (stop, halted) = signal::channel(None);
    let status = WatchStatus {
        id: state.next_id("watch"),
        ids: request.ids.clone(),
        recipient: request.recipient.clone(),
        seconds: request.seconds,
        left: request.seconds,
        want: request.want,
        dropped: Vec::new(),
    };
    *slot = Some(Watching { status: status.clone(), stop });
    Ok((status, halted))
}

/// 等完了：只清掉编号相同的那一个。
fn finish(state: &AppState, id: &str) {
    let mut slot = lock(state);
    if slot.as_ref().is_some_and(|watching| watching.status.id == id) {
        *slot = None;
    }
}

/// 有正在等的就叫它停下。开始恢复备份时调用。
pub(crate) fn halt(state: &AppState, why: Halt) {
    if let Some(watching) = lock(state).as_ref() {
        let _ = watching.stop.send(Some(why));
    }
}

/// 取消编号对得上的那一次；对不上（比如已经自然结束）不算错。
fn cancel(state: &AppState, id: &str) {
    if let Some(watching) = lock(state).as_ref().filter(|watching| watching.status.id == id) {
        let _ = watching.stop.send(Some(Halt::Cancelled));
    }
}

/// 记下这一拍的进度，返回要推给界面的状态；已经不是这一次了就不推。
fn update(state: &AppState, id: &str, progress: &WatchProgress<'_>) -> Option<WatchStatus> {
    let mut slot = lock(state);
    let watching = slot.as_mut().filter(|watching| watching.status.id == id)?;
    watching.status.left = progress.left.as_millis().div_ceil(1000) as u64;
    watching.status.dropped = progress.dropped.to_vec();
    Some(watching.status.clone())
}

/// 收取和查本机都交给核心库；收下了新邮件就让界面刷新列表和侧栏。
struct Source {
    app: AppHandle,
    state: Arc<AppState>,
}

impl WatchSource for Source {
    fn last_mail_id(&self) -> freemail_core::Result<i64> {
        self.state.core.last_mail_id()
    }

    fn search(&self, scope: &MailScope, filter: &MailFilter<'_>, limit: usize) -> freemail_core::Result<MailPage> {
        self.state.core.mail_search(scope, FolderView::All, filter, 0, limit)
    }

    fn fetch(&self, account: Account) -> Pin<Box<dyn Future<Output = freemail_core::Result<bool>> + Send>> {
        let app = self.app.clone();
        let run = receive(self.state.clone(), account);
        Box::pin(async move {
            let Received { result, saved, changed } = run.await;
            // 中途出错时已经存下的那几页也要让界面看到；收取失败会记到账号上，状态灯可能变了；
            // 成功又没有新邮件时只在界面看得到的那几项变了才发（比如之前失败过、这次成功了），每 5 秒一次的平常结果不发
            if saved > 0 || result.is_err() || changed {
                let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
            }
            result
        })
    }

    fn restoring(&self) -> bool {
        self.state.backup.restoring()
    }
}

/// 在后台把验证码或链接写进剪贴板。只在 macOS 上做（带敏感标记）；别的平台的网页视图只认用户的点击，界面上给「复制」按钮。
fn copy_in_background(text: &str) -> bool {
    crate::mail_clipboard::write_sensitive(text).is_ok()
}

/// 等到以后后台复制什么：有验证码复制验证码，只有链接时复制链接。链接最长 2048，在敏感复制的上限以内。
fn copied_text(mail: &MailRow) -> Option<&str> {
    mail.code.as_deref().or(mail.link.as_deref())
}

async fn run(app: AppHandle, state: Arc<AppState>, id: String, plan: WatchPlan, halted: signal::Receiver<Option<Halt>>) {
    let source = Source { app: app.clone(), state: state.clone() };
    let outcome = watch_code(&plan, &source, halted, now_ms, |progress| {
        if let Some(status) = update(&state, &id, &progress) {
            let _ = app.emit(EVENT_MAIL_WATCH, WatchEvent::Running(status));
        }
    })
    .await;
    // 先放开位置再发结束事件：界面收到以后马上重新开始，也不会撞上"已经在等"
    finish(&state, &id);
    let event = match outcome {
        WatchOutcome::Found { mail, earlier } => {
            let copied = copied_text(&mail).is_some_and(copy_in_background);
            let event = WatchEvent::Found { id, mail: mail.clone(), code: mail.code.clone(), copied, earlier };
            let _ = app.emit(EVENT_MAIL_WATCH, event);
            crate::auto_receive::notify_mail(&app, &state, &mail);
            return;
        }
        WatchOutcome::Timeout { skipped } => WatchEvent::Timeout { id, skipped },
        WatchOutcome::Halted(Halt::Cancelled) => WatchEvent::Cancelled { id },
        WatchOutcome::Halted(Halt::Restoring) => {
            WatchEvent::Failed { id, reason: "正在恢复备份，已停止等验证码".into(), errors: Vec::new() }
        }
        WatchOutcome::Failed { reason, errors } => {
            eprintln!("等验证码停下了（{} 个邮箱收不了）", errors.len());
            WatchEvent::Failed { id, reason, errors }
        }
    };
    let _ = app.emit(EVENT_MAIL_WATCH, event);
}

/// 开始等验证码：盯着 1 到 10 个邮箱，等 60、180 或 300 秒。`skip` 是这次运行里已经复制过验证码、
/// 复制或打开过验证链接的邮件，开始前查到它们不算等到。`want` 是 "code"（只要验证码）或 "any"（默认，
/// 验证码或验证链接都行）。立即返回状态，进度和结果走 `mail://watch` 事件。
#[tauri::command]
pub async fn mail_watch_start(
    app: AppHandle,
    state: Shared<'_>,
    ids: Vec<i64>,
    seconds: u64,
    recipient: Option<String>,
    skip: Option<Vec<i64>>,
    want: Option<String>,
) -> CommandResult<WatchStatus> {
    let request = check_request(ids, seconds, recipient, skip.unwrap_or_default(), want)?;
    // 顺带核对这些邮箱都还在
    let targets = state.core.receive_targets(&MailScope::Accounts { ids: request.ids.clone() })?;
    let (status, halted) = claim(&state, &request)?;
    let plan = WatchPlan {
        targets,
        recipient: request.recipient,
        skip: request.skip,
        want: request.want,
        deadline: tokio::time::Instant::now() + Duration::from_secs(request.seconds),
    };
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn(run(app, state, status.id.clone(), plan, halted));
    Ok(status)
}

#[tauri::command]
pub async fn mail_watch_cancel(state: Shared<'_>, id: String) -> CommandResult<()> {
    cancel(&state, &id);
    Ok(())
}

#[tauri::command]
pub async fn mail_watch_status(state: Shared<'_>) -> CommandResult<Option<WatchStatus>> {
    Ok(lock(&state).as_ref().map(|watching| watching.status.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> (tempfile::TempDir, Arc<AppState>) {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::open(dir.path(), "freemail-watch-test").unwrap();
        (dir, state)
    }

    fn request(ids: &[i64]) -> Request {
        check_request(ids.to_vec(), 180, None, vec![], None).unwrap()
    }

    #[test]
    fn 开始参数要核对() {
        let ok = check_request(vec![3, 1, 3, 2], 60, Some("  shop@example.com ".into()), vec![7], None).unwrap();
        assert_eq!(
            ok,
            Request {
                ids: vec![1, 2, 3],
                seconds: 60,
                recipient: Some("shop@example.com".into()),
                skip: vec![7],
                want: WatchWant::Any
            }
        );
        assert_eq!(check_request(vec![1], 300, Some("   ".into()), vec![], None).unwrap().recipient, None, "空白当作没给");
        let code = |r: CommandResult<Request>| r.unwrap_err().message;
        assert_eq!(code(check_request(vec![], 60, None, vec![], None)), "请先选中要等的邮箱");
        assert_eq!(code(check_request((1..=11).collect(), 60, None, vec![], None)), "等验证码一次最多 10 个邮箱");
        assert!(check_request((1..=10).collect(), 60, None, vec![], None).is_ok());
        assert!(check_request([1; 30].to_vec(), 60, None, vec![], None).is_ok(), "去重以后只剩一个");
        for seconds in [0, 59, 61, 120, 600] {
            assert_eq!(code(check_request(vec![1], seconds, None, vec![], None)), "等待时长只能是 1、3 或 5 分钟", "{seconds}");
        }
        assert!(check_request(vec![1], 180, None, vec![0; 200], None).is_ok());
        assert_eq!(code(check_request(vec![1], 180, None, vec![0; 201], None)), "要跳过的邮件最多 200 封");
        let long = format!("{}@example.com", "a".repeat(320));
        assert_eq!(code(check_request(vec![1], 180, Some(long), vec![], None)), "收件地址最多 320 个字");
        // 等待目标：不给时验证码或链接都行
        let want = |text: Option<&str>| check_request(vec![1], 60, None, vec![], text.map(str::to_owned));
        assert_eq!(want(None).unwrap().want, WatchWant::Any);
        assert_eq!(want(Some("code")).unwrap().want, WatchWant::Code);
        assert_eq!(want(Some("any")).unwrap().want, WatchWant::Any);
        for text in ["link", "CODE", ""] {
            assert_eq!(code(want(Some(text))), "等待目标只能是 code 或 any", "{text:?}");
        }
    }

    #[test]
    fn 同一时间只等一个且结束后放开() {
        let (_dir, state) = app();
        let (first, _halted) = claim(&state, &request(&[1])).unwrap();
        assert_eq!((first.seconds, first.left, first.ids.as_slice(), first.want), (180, 180, &[1][..], WatchWant::Any));
        let busy = claim(&state, &request(&[2])).unwrap_err();
        assert_eq!((busy.code.as_str(), busy.message.as_str()), ("busy", "已经在等验证码了，先取消再重新开始"));
        // 编号不对的结束不清掉正在等的
        finish(&state, "watch-0");
        assert!(lock(&state).is_some());
        finish(&state, &first.id);
        assert!(lock(&state).is_none());
        let (second, _halted) = claim(&state, &request(&[2])).unwrap();
        assert_ne!(second.id, first.id, "每次的编号都是新的");
    }

    #[test]
    fn 恢复备份期间不能开始且开始恢复时停下正在等的() {
        let (_dir, state) = app();
        let (_status, halted) = claim(&state, &request(&[1])).unwrap();
        assert_eq!(*halted.borrow(), None);
        state.backup.force_restoring(true);
        halt(&state, Halt::Restoring);
        assert_eq!(*halted.borrow(), Some(Halt::Restoring));

        let (_dir, state) = app();
        state.backup.force_restoring(true);
        let refused = claim(&state, &request(&[1])).unwrap_err();
        assert_eq!((refused.code.as_str(), refused.message.as_str()), ("busy", "正在恢复备份，请等恢复完成"));
        assert!(lock(&state).is_none());
        // 没有在等的时候叫停什么也不做
        halt(&state, Halt::Restoring);
    }

    fn account(id: i64) -> Account {
        use freemail_core::model::{AuthKind, Provider};
        Account {
            id,
            email: format!("user{id}@example.com"),
            display_name: None,
            provider: Provider::Imap,
            channel: None,
            auth_kind: AuthKind::Password,
            login_name: None,
            server_id: None,
            group_id: None,
            note: None,
            oauth_client_id: None,
            oauth_token_endpoint: None,
            state: AccountState::Ok,
            last_error: None,
            last_probe_at: None,
            last_receive_at: None,
            last_receive_ok_at: None,
            last_receive_error: None,
            created_at: 0,
            auto_receive: true,
            proxy: Default::default(),
            used_at: None,
        }
    }

    #[tokio::test]
    async fn 等验证码发出的收取恢复备份时看得见() {
        let (_dir, state) = app();
        assert!(!is_fetching(&state));
        let first = Fetching::enter(&state);
        let second = Fetching::enter(&state);
        drop(first);
        assert!(is_fetching(&state), "还有一个没结束");
        drop(second);
        assert!(!is_fetching(&state));

        // 一建好就算在跑（还没开始执行也算），恢复备份期间开始执行的直接跳过、不碰数据库
        state.backup.force_restoring(true);
        let run = receive(state.clone(), account(1));
        assert!(is_fetching(&state));
        let Received { result, saved, changed } = run.await;
        assert!(matches!(result, Ok(false)), "{result:?}");
        assert_eq!((saved, changed), (0, false));
        assert!(!is_fetching(&state), "结束以后注销");

        // 没执行就被丢掉的也注销
        drop(receive(state.clone(), account(2)));
        assert!(!is_fetching(&state));
    }

    #[test]
    fn 只有界面看得到的几项变了才算变了() {
        let base = account(1);
        let same = Account { last_receive_at: Some(5), last_receive_ok_at: Some(5), last_probe_at: Some(3), ..base.clone() };
        assert_eq!(shown(same), shown(base.clone()), "只是收取和检测的时刻变了");
        let changes = [
            Account { state: AccountState::AuthRequired, ..base.clone() },
            Account { last_error: Some("登录被拒绝".into()), ..base.clone() },
            Account { last_receive_error: Some("连接超时".into()), ..base.clone() },
        ];
        for changed in changes {
            assert_ne!(shown(changed.clone()), shown(base.clone()), "{changed:?}");
        }
    }

    #[tokio::test]
    async fn 收取结果记到账号上以后界面看得到的变了才算变了() {
        use freemail_core::model::{ImapSecurity, MailServerInput};
        use freemail_core::service::{ImportChoice, ImportOptions};
        let (_dir, state) = app();
        // 本机一个刚放开的端口：连不上，算网络错误，不出本机
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let server = MailServerInput {
            id: None,
            name: "测试邮局".into(),
            host: "127.0.0.1".into(),
            port,
            security: ImapSecurity::Tls,
            accept_invalid_certs: false,
            smtp: None,
            domains: vec!["example.com".into()],
        };
        let (server, _) = state.core.save_server(&server).unwrap();
        let options = ImportOptions { server_id: Some(server.id), group_id: None };
        let added = state.core.import_apply("box@example.com----fixture-pw", &options, &ImportChoice::default()).unwrap().added;
        let account = state.core.get_account(added[0]).unwrap();
        assert_eq!(account.last_receive_error, None);

        let first = receive(state.clone(), account.clone()).await;
        assert!(first.result.is_err(), "{:?}", first.result);
        assert!(first.changed, "第一次失败记下了原因，侧栏要出小三角");
        assert!(state.core.get_account(account.id).unwrap().last_receive_error.is_some());
        // 同样的原因再失败一次：只有收取的时刻变了
        let second = receive(state.clone(), account).await;
        assert!(second.result.is_err());
        assert!(!second.changed, "界面看得到的没变");
    }

    #[test]
    fn 取消只认自己的编号() {
        let (_dir, state) = app();
        let (status, halted) = claim(&state, &request(&[1, 2])).unwrap();
        cancel(&state, "watch-999");
        assert_eq!(*halted.borrow(), None);
        cancel(&state, &status.id);
        assert_eq!(*halted.borrow(), Some(Halt::Cancelled));
    }

    #[test]
    fn 进度只记在同一次上() {
        let (_dir, state) = app();
        let (status, _halted) = claim(&state, &request(&[1])).unwrap();
        let dropped = [WatchFailure { account_id: 1, email: "a@example.com".into(), message: "授权已失效".into() }];
        let progress = WatchProgress { left: Duration::from_millis(41_200), dropped: &dropped };
        assert!(update(&state, "watch-999", &progress).is_none());
        let updated = update(&state, &status.id, &progress).unwrap();
        assert_eq!((updated.left, updated.dropped.len()), (42, 1), "剩余秒数向上取整");
        assert_eq!(lock(&state).as_ref().unwrap().status.left, 42);
    }

    #[test]
    fn 事件的写法和界面约定的一致() {
        let status = WatchStatus {
            id: "watch-1".into(),
            ids: vec![1],
            recipient: None,
            seconds: 60,
            left: 59,
            want: WatchWant::Code,
            dropped: vec![],
        };
        let running = serde_json::to_value(WatchEvent::Running(status)).unwrap();
        assert_eq!(running["state"], "running");
        assert_eq!(running["left"], 59);
        assert_eq!(running["want"], "code");
        // 只等到链接：code 是 null，链接在 mail.link 里
        let found = serde_json::to_value(WatchEvent::Found {
            id: "watch-1".into(),
            mail: mail(None, Some("https://example.com/verify?t=1")),
            code: None,
            copied: false,
            earlier: true,
        })
        .unwrap();
        assert_eq!(found["state"], "found");
        assert_eq!(found["code"], serde_json::Value::Null);
        assert_eq!(found["mail"]["link"], "https://example.com/verify?t=1");
        assert_eq!(found["earlier"], true);
        let timeout = serde_json::to_value(WatchEvent::Timeout { id: "watch-1".into(), skipped: 2 }).unwrap();
        assert_eq!(timeout, serde_json::json!({ "state": "timeout", "id": "watch-1", "skipped": 2 }));
        let failed = serde_json::to_value(WatchEvent::Failed {
            id: "watch-1".into(),
            reason: "这个邮箱收不了".into(),
            errors: vec![WatchFailure { account_id: 3, email: "a@example.com".into(), message: "授权已失效".into() }],
        })
        .unwrap();
        assert_eq!(failed["errors"][0]["accountId"], 3);
    }

    fn mail(code: Option<&str>, link: Option<&str>) -> MailRow {
        use freemail_core::receive::FolderKind;
        MailRow {
            id: 9,
            account_id: 1,
            email: "user1@example.com".into(),
            folder: "INBOX".into(),
            kind: FolderKind::Inbox,
            subject: "请确认你的邮箱地址".into(),
            sender: "no-reply@example.com".into(),
            recipients: None,
            received_at: 0,
            seen: false,
            code: code.map(str::to_owned),
            link: link.map(str::to_owned),
            attachment_count: Some(0),
        }
    }

    #[test]
    fn 后台复制有验证码时复制验证码只有链接时复制链接() {
        let link = "https://example.com/verify?t=1";
        assert_eq!(copied_text(&mail(Some("482913"), Some(link))), Some("482913"));
        assert_eq!(copied_text(&mail(None, Some(link))), Some(link));
        assert_eq!(copied_text(&mail(None, None)), None);
    }
}
