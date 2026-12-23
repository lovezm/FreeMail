//! 手动收信作业的应用级进度。重新打开窗口仍能查看；重复点击不会启动第二批网络任务。
//! 收取中途可以叫停：还没开始的邮箱不再收，正在收的收完。
use crate::{
    dto::AppError,
    state::{AppState, EVENT_ACCOUNTS_CHANGED, EVENT_RECEIVE_CHANGED},
};
use freemail_core::model::{Account, now_ms};
use freemail_core::receive::{
    self, FolderView, MailContent, MailPage, MailQuery, MailScope, ReceiveFolders, ReceiveMode,
    ReceiveSettings,
};
use freemail_core::service::SeenOutcome;
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, MutexGuard};
use tauri::{AppHandle, Emitter, State};

type Shared<'a> = State<'a, Arc<AppState>>;
type CommandResult<T> = Result<T, AppError>;

/// 补识别旧邮件时一批处理多少封。每批之间放开数据库，界面照常读写。
const BACKFILL_BATCH: usize = 20;
/// 第一批补完就通知界面，之后每隔这么多批再通知一次：邮件多的时候列表不用等全部补完才出现标签。
const BACKFILL_NOTIFY_EVERY: usize = 10;

/// 程序启动时调用：给升级前收下来的旧邮件补上验证码和验证链接的识别结果。在后台分批做。
pub fn backfill_verifications(app: AppHandle, state: Arc<AppState>) {
    tauri::async_runtime::spawn_blocking(move || {
        let mut batches = 0usize;
        loop {
            // 正在恢复备份：等着。恢复完成会重启，重启后接着补；恢复失败或取消不会重启，这里接着补
            if !state.backup.wait_out_restore() {
                break;
            }
            match state.core.scan_verifications(BACKFILL_BATCH) {
                Ok(0) => break,
                Ok(_) => {
                    batches += 1;
                    if batches % BACKFILL_NOTIFY_EVERY == 1 {
                        let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
                    }
                }
                Err(error) => {
                    eprintln!("给旧邮件补识别验证码时出错：{error}");
                    break;
                }
            }
        }
        // 最后一批补完以后再通知一次；什么都没补就不打扰界面
        if batches > 0 {
            let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
        }
    });
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiveFailure {
    account_id: i64,
    email: String,
    /// 错误类别（`Error::code`），界面据此把失败的邮箱分组
    code: &'static str,
    message: String,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiveJob {
    id: String,
    /// 这次是增量同步还是全量收取
    mode: ReceiveMode,
    /// 收的是来信还是已发送。只重收失败的邮箱时照这一次的来
    folders: ReceiveFolders,
    /// 是后台自动收取发起的，不是在界面上点的
    auto: bool,
    total: usize,
    done: usize,
    failed: usize,
    /// 正在收的邮箱数：开工加一，汇报减一，结束时清零
    active: usize,
    /// 叫停时还没开工、这一轮不再收的邮箱数
    stopped: usize,
    /// 已经叫停：还在跑时表示在等正在收的收完
    stopping: bool,
    messages: usize,
    running: bool,
    /// 结束的时刻（毫秒时间戳）；还在跑时为空
    finished_at: Option<i64>,
    errors: Vec<ReceiveFailure>,
    /// 这一轮各邮箱结果的计数，自动收取据此决定下一轮（见 `RoundSummary`）。和 `done`、`failed` 不同，
    /// 删掉账号时不跟着变：收取中途删掉一个失败的邮箱，不能让这一轮看起来像有邮箱收成功了。不交给界面
    #[serde(skip)]
    tally: RoundSummary,
}

/// 收取任务在应用里的那一份状态。
#[derive(Default)]
pub(crate) struct ReceiveSlot {
    /// 当前的（或者最近结束的那一次）收取任务
    current: Option<ReceiveJob>,
    /// 当前任务的叫停开关。每次占位都换一个新的；任务在跑时别人占不了位，所以不会取错
    cancel: Arc<AtomicBool>,
    /// 上次手动收取的失败名单。结束了、有失败的手动任务被下一次收取（手动或自动）换下来时并进这里，
    /// 不被之后的收取冲掉。之后的手动收取真正收过的邮箱（成功或再失败，叫停没开工的不算）、删掉的账号
    /// 从名单里去掉，去空了就清掉；自动收取不动它。这里只有失败名单、编号、文件夹、收取方式和结束时刻有用，
    /// 进度数字不再对得上。只在本次运行内保留，不落盘
    last_manual: Option<ReceiveJob>,
}

/// 交给界面的收取状态：顶层是当前任务，另带上次手动收取的失败名单。
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiveStatus {
    #[serde(flatten)]
    job: ReceiveJob,
    last_manual: Option<ReceiveJob>,
}

fn lock(state: &AppState) -> MutexGuard<'_, ReceiveSlot> {
    state.receive.lock().unwrap_or_else(|e| e.into_inner())
}

/// 有收取任务正在跑。恢复备份前据此等这一轮结束。
pub(crate) fn is_running(state: &AppState) -> bool {
    lock(state).current.as_ref().is_some_and(|j| j.running)
}

/// 占住收取任务的位置。同一时间只跑一批：已有任务在跑时不占，返回 `busy`，什么都不改。恢复备份期间也不占。
pub(crate) fn claim(
    state: &AppState,
    total: usize,
    mode: ReceiveMode,
    folders: ReceiveFolders,
    auto: bool,
) -> CommandResult<ReceiveJob> {
    let mut slot = lock(state);
    // 在锁里查恢复标记：恢复那边先设标记、再在同一把锁里叫停（见 `stop`），两边不会错过对方
    if state.backup.restoring() {
        return Err(AppError::new("busy", "正在恢复备份，请等恢复完成"));
    }
    if slot.current.as_ref().is_some_and(|j| j.running) {
        return Err(AppError::new("busy", "已有收取任务正在运行"));
    }
    let job = ReceiveJob {
        id: state.next_id("receive"),
        mode,
        folders,
        auto,
        total,
        done: 0,
        failed: 0,
        active: 0,
        stopped: 0,
        stopping: false,
        messages: 0,
        running: true,
        finished_at: None,
        errors: Vec::new(),
        tally: RoundSummary::default(),
    };
    let replaced = slot.current.replace(job.clone());
    // 换下来的是有失败的手动任务：名单并进上次手动收取，不管这次是手动还是自动。
    // 这次要收的邮箱不在这里去掉：真正收过才去掉（见 `record`），叫停后没开工的仍留在名单里。
    // 换下来的是自动收取的就不动，接着留着更早的
    if let Some(manual) = replaced.filter(|old| !old.auto && !old.running && old.failed > 0) {
        slot.last_manual = Some(match slot.last_manual.take() {
            Some(kept) => merge_failures(kept, manual),
            None => manual,
        });
    }
    slot.cancel = Arc::new(AtomicBool::new(false));
    Ok(job)
}

/// 把较新的手动任务并进留着的失败名单：同一个邮箱以新记录为准，其余的旧记录排在前面。
/// 合并后用新任务的编号、文件夹和收取方式（「只重收这些」照它来），失败数等于名单长度。
fn merge_failures(kept: ReceiveJob, mut newer: ReceiveJob) -> ReceiveJob {
    let mut errors: Vec<ReceiveFailure> = kept
        .errors
        .into_iter()
        .filter(|old| !newer.errors.iter().any(|e| e.account_id == old.account_id))
        .collect();
    errors.append(&mut newer.errors);
    newer.failed = errors.len();
    newer.errors = errors;
    newer
}

/// 从一个任务的失败名单里去掉 `gone` 认出的账号，失败数跟着变（每次失败正好记一条，两者一致）。
/// 返回去掉了没有。
fn drop_failures(job: &mut ReceiveJob, gone: impl Fn(i64) -> bool) -> bool {
    let before = job.errors.len();
    job.errors.retain(|e| !gone(e.account_id));
    job.failed = job.errors.len();
    job.errors.len() != before
}

/// 从上次手动收取的名单里去掉 `gone` 认出的账号，去空了就清掉。返回去掉了没有。
fn drop_last_manual(last_manual: &mut Option<ReceiveJob>, gone: impl Fn(i64) -> bool) -> bool {
    let Some(job) = last_manual.as_mut() else { return false };
    let changed = drop_failures(job, gone);
    if job.errors.is_empty() {
        *last_manual = None;
    }
    changed
}

/// 删掉了这些账号：从当前任务和上次手动收取的失败名单里去掉它们。账号编号会被之后新加的账号重复使用，
/// 留着的话名单会把新账号当成失败的那个，重收和选中都会落到它身上。返回名单变了没有，据此决定要不要通知界面。
pub(crate) fn forget_accounts(state: &AppState, ids: &[i64]) -> bool {
    let mut slot = lock(state);
    let ReceiveSlot { current, last_manual, .. } = &mut *slot;
    let gone = |id: i64| ids.contains(&id);
    let in_current = current.as_mut().is_some_and(|job| drop_failures(job, gone));
    let in_last = drop_last_manual(last_manual, gone);
    in_current || in_last
}

/// 叫停当前的收取：还没开工的邮箱不再收，正在收的收完再停。
/// `id` 给了就只停编号对得上的那一次（`None` 不看编号，恢复备份用）。只对在跑、还没叫停过的任务起作用；
/// 返回是不是真的叫停了，据此决定要不要通知界面，重复点不会重复发事件。
pub(crate) fn stop(state: &AppState, id: Option<&str>) -> bool {
    let mut slot = lock(state);
    let ReceiveSlot { current, cancel, .. } = &mut *slot;
    let Some(job) = current.as_mut() else { return false };
    if !job.running || job.stopping || id.is_some_and(|id| id != job.id) {
        return false;
    }
    job.stopping = true;
    cancel.store(true, Ordering::SeqCst);
    true
}

/// 一个邮箱开工了。
fn started(state: &AppState) {
    if let Some(job) = lock(state).current.as_mut() {
        job.active += 1;
    }
}

/// 记下一个邮箱的结果。叫停时还没开工的只算进 `stopped`，不算完成也不算失败。
/// 手动收取真正收过的邮箱从上次手动收取的名单里去掉：成功了就不再算失败，再失败的记在这一次上。
fn record(state: &AppState, account_id: i64, email: String, result: freemail_core::Result<()>) {
    let mut slot = lock(state);
    let ReceiveSlot { current, last_manual, .. } = &mut *slot;
    let Some(job) = current.as_mut() else { return };
    if matches!(result, Err(freemail_core::Error::Cancelled)) {
        job.stopped += 1;
        return;
    }
    job.active = job.active.saturating_sub(1);
    job.done += 1;
    match result {
        Ok(()) => job.tally.ok += 1,
        Err(error) => {
            let code = error.code();
            job.failed += 1;
            job.tally.failed += 1;
            job.tally.network += usize::from(code == "network");
            job.errors.push(ReceiveFailure { account_id, email, code, message: error.to_string() });
        }
    }
    if !job.auto {
        drop_last_manual(last_manual, |id| id == account_id);
    }
}

/// 一轮收取的汇总。计数在 `record` 里随每个邮箱的结果累加，删掉账号时不跟着变；
/// 叫停与否在 `finish` 的同一把锁里补上：结束以后马上可能有新的一轮占位把当前任务换掉。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct RoundSummary {
    /// 收成功的邮箱数
    pub ok: usize,
    /// 开工了但失败的邮箱数（叫停时没开工的不算）
    pub failed: usize,
    /// 失败里网络类（`Error::code` 是 network）的个数
    pub network: usize,
    /// 叫停过（点了停止、恢复备份），或者有邮箱没开工
    pub halted: bool,
}

impl RoundSummary {
    /// 没有邮箱收成功、至少一个因网络失败、没被叫停：多半是网络还没通（比如刚睡醒）。
    /// 同一轮里别的邮箱因为本机配置、微软邮箱还没定下通道之类的原因失败也算：这类邮箱每一轮都会失败，
    /// 不能让它们挡住重试
    pub fn outage(&self) -> bool {
        self.ok == 0 && self.network > 0 && !self.halted
    }

    /// 有邮箱收成功了
    pub fn any_ok(&self) -> bool {
        self.ok > 0
    }
}

/// 这一批收完了（或者叫停后正在收的都收完了）。返回这一轮的汇总；没有任务时是空的。
fn finish(state: &AppState) -> RoundSummary {
    let mut slot = lock(state);
    let Some(job) = slot.current.as_mut() else { return RoundSummary::default() };
    job.running = false;
    job.active = 0;
    job.finished_at = Some(now_ms());
    RoundSummary { halted: job.stopping || job.stopped > 0, ..job.tally }
}

/// 现在的收取状态；从没收取过时为空。
fn status(state: &AppState) -> Option<ReceiveStatus> {
    let slot = lock(state);
    let job = slot.current.clone()?;
    Some(ReceiveStatus { job, last_manual: slot.last_manual.clone() })
}

/// 把一批邮箱收完，进度记在 `claim` 占住的任务上。调用前必须先 `claim`。
/// 中途被叫停（`stop`）时，还没开工的不再收，正在收的收完。
///
/// `auto` 是后台自动收取的一轮：只收收件箱和垃圾箱的新邮件，最近对过账的邮箱不再对账
/// （见 `Core::receive_account_auto`），这时 `folders`、`mode` 不起作用。返回这一轮的汇总，自动收取据此决定下一轮。
pub(crate) async fn run(
    app: &AppHandle,
    state: &Arc<AppState>,
    targets: Vec<Account>,
    settings: &ReceiveSettings,
    folders: ReceiveFolders,
    mode: ReceiveMode,
    auto: bool,
) -> RoundSummary {
    // 刚占的位，开关就是这一次的
    let cancel = Arc::clone(&lock(state).cancel);
    receive::run_accounts(
        targets,
        settings.concurrency,
        &cancel,
        |target| {
            // 只有真正开工时才会调到这里
            started(state);
            let state = state.clone();
            async move {
                let progress = |n| {
                    if let Some(j) = lock(&state).current.as_mut() {
                        j.messages += n;
                    }
                };
                if auto {
                    state.core.receive_account_auto(&target, progress).await
                } else {
                    state.core.receive_account_with(&target, folders, mode, progress).await
                }
            }
        },
        |account, result| record(state, account.id, account.email, result),
    )
    .await;
    let summary = finish(state);
    let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
    let _ = app.emit(EVENT_RECEIVE_CHANGED, ());
    summary
}

#[tauri::command]
pub async fn receive_start(
    app: AppHandle,
    state: Shared<'_>,
    scope: MailScope,
    folders: ReceiveFolders,
    // 旧界面不传这个参数，沿用全量
    mode: Option<ReceiveMode>,
) -> CommandResult<ReceiveStatus> {
    let mode = mode.unwrap_or_default();
    let targets = state.core.receive_targets(&scope)?;
    let settings = state.core.receive_settings()?;
    let job = claim(&state, targets.len(), mode, folders, false)?;
    // 交给界面的是占位以后的整份状态：被换下来的手动任务可能刚并进上次手动收取
    let snapshot = ReceiveStatus { job, last_manual: lock(&state).last_manual.clone() };
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn(async move {
        run(&app, &state, targets, &settings, folders, mode, false).await;
    });
    Ok(snapshot)
}
#[tauri::command]
pub async fn receive_status(state: Shared<'_>) -> CommandResult<Option<ReceiveStatus>> {
    Ok(status(&state))
}
/// 叫停编号是 `job_id` 的那次收取：还没开始的邮箱不再收，正在收的收完。编号对不上（已经换了一轮）、
/// 已经结束或已经在停时什么也不做。返回最新的状态。
#[tauri::command]
pub async fn receive_cancel(app: AppHandle, state: Shared<'_>, job_id: String) -> CommandResult<Option<ReceiveStatus>> {
    if stop(&state, Some(&job_id)) {
        let _ = app.emit(EVENT_RECEIVE_CHANGED, ());
    }
    Ok(status(&state))
}
#[tauri::command]
pub async fn receive_settings(state: Shared<'_>) -> CommandResult<ReceiveSettings> {
    Ok(state.core.receive_settings()?)
}
#[tauri::command]
pub async fn receive_settings_save(
    app: AppHandle,
    state: Shared<'_>,
    settings: ReceiveSettings,
) -> CommandResult<ReceiveSettings> {
    let saved = state.core.save_receive_settings(settings)?;
    // 间隔、托盘这些马上按新设置来，不等下一轮
    crate::auto_receive::settings_changed(&app, &state, &saved);
    Ok(saved)
}
#[tauri::command]
pub async fn mail_list(
    state: Shared<'_>,
    scope: MailScope,
    folder: FolderView,
    offset: usize,
    limit: usize,
    recipient: Option<String>,
    query: Option<MailQuery>,
) -> CommandResult<MailPage> {
    let query = query.unwrap_or_default();
    let filter = query.filter(recipient.as_deref());
    Ok(state.core.mail_search(&scope, folder, &filter, offset, limit)?)
}
/// 取码表：`ids` 这些邮箱各自最新的一封验证码（或验证链接）邮件，从新到旧，没有的邮箱不返回。
/// `since` 是邮件时间的起点（毫秒，不早于 7 天前），`want` 是 "code"、"link" 或 "any"。只查本机，不联网；
/// 编号最多 5000 个。报错不回显传入的值
#[tauri::command]
pub async fn mail_latest_verifications(
    state: Shared<'_>,
    ids: Vec<i64>,
    since: i64,
    want: String,
) -> CommandResult<Vec<receive::MailRow>> {
    let want = receive::Wanted::parse(&want)?;
    Ok(state.core.latest_verifications(&ids, since, want)?)
}
#[tauri::command]
pub async fn mail_body(state: Shared<'_>, id: i64) -> CommandResult<String> {
    Ok(state.core.mail_body(id)?)
}
#[tauri::command]
pub async fn mail_content(state: Shared<'_>, id: i64) -> CommandResult<MailContent> {
    Ok(state.core.mail_content(id)?)
}
/// 把一批邮件标为已读或未读，并写回各自的邮箱服务器。
///
/// 本机的状态立即生效并通知界面刷新；写服务器的结果随后返回。写不成不算失败：
/// 修改留在本机，下次收取这个账号时会再试，返回值里说明还有几封没同步以及原因。
#[tauri::command]
pub async fn mail_set_seen(
    app: AppHandle,
    state: Shared<'_>,
    ids: Vec<i64>,
    seen: bool,
) -> CommandResult<SeenOutcome> {
    let accounts = state.core.mark_mail_seen(&ids, seen)?;
    // 未读数和列表先按本机的新状态刷新，不等网络
    let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
    Ok(state.core.write_back_seen(&accounts).await?)
}

/// 点开了这些邮箱：到现在为止收下来的都不再算新邮件，侧栏数字清零。
#[tauri::command]
pub async fn account_mark_viewed(app: AppHandle, state: Shared<'_>, ids: Vec<i64>) -> CommandResult<()> {
    if state.core.mark_accounts_viewed(&ids)? > 0 {
        let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
    }
    Ok(())
}

/// 全部标为已读的结果：标了几封，以及写回服务器的情况。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadAllOutcome {
    pub marked: usize,
    #[serde(flatten)]
    pub seen: SeenOutcome,
}

/// 把范围和文件夹里的未读邮件全部标为已读，并写回各自的邮箱服务器。
/// 和 `mail_set_seen` 一样，本机先改好并通知界面，写不成的留到下次收取时再试。
#[tauri::command]
pub async fn mail_mark_all_read(
    app: AppHandle,
    state: Shared<'_>,
    scope: MailScope,
    folder: FolderView,
) -> CommandResult<ReadAllOutcome> {
    let (marked, accounts) = state.core.mark_all_read(&scope, folder)?;
    if marked == 0 {
        return Ok(ReadAllOutcome { marked, seen: SeenOutcome::default() });
    }
    let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
    let seen = state.core.write_back_seen(&accounts).await?;
    Ok(ReadAllOutcome { marked, seen })
}

#[tauri::command]
pub async fn mail_delete_local(app: AppHandle, state: Shared<'_>, id: i64) -> CommandResult<()> {
    state.core.delete_mail_local(id).await?;
    let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
    Ok(())
}
#[tauri::command]
pub async fn mail_purge(app: AppHandle, state: Shared<'_>, id: i64) -> CommandResult<()> {
    state.core.purge_mail(id).await?;
    let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
    Ok(())
}
#[tauri::command]
pub async fn mail_send(
    state: Shared<'_>,
    account_id: i64,
    expected_from: String,
    to: String,
    subject: String,
    body: String,
) -> CommandResult<()> {
    Ok(state
        .core
        .send_mail(account_id, &expected_from, &to, &subject, &body)
        .await?)
}

// 邮件内的链接不直接交给网页视图；只接受工具栏中经用户点选的 HTTP(S) 目标。
pub(crate) fn external_mail_url(raw: &str) -> CommandResult<tauri::Url> {
    let invalid = || AppError::new("invalid", "只支持不含登录信息的完整网页地址");
    let (scheme, rest) = raw.split_once("://").ok_or_else(invalid)?;
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        || rest.is_empty()
        || rest.starts_with('/')
        || rest
            .split(['/', '?', '#'])
            .next()
            .is_some_and(|authority| authority.contains('@'))
        || raw.len() > 8192
        || raw.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || c == '\\'
                || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return Err(invalid());
    }
    let url = tauri::Url::parse(raw).map_err(|_| invalid())?;
    if !url.has_host() || !url.username().is_empty() || url.password().is_some() {
        return Err(invalid());
    }
    Ok(url)
}

#[tauri::command]
pub async fn mail_open_link(app: AppHandle, url: String) -> CommandResult<()> {
    use tauri_plugin_opener::OpenerExt;
    let target = external_mail_url(&url)?;
    app.opener()
        .open_url(target.as_str(), None::<&str>)
        .map_err(|_| AppError::new("open_url", "系统浏览器未能打开这个地址"))
}

#[tauri::command]
pub async fn mail_image(
    state: Shared<'_>,
    url: String,
    public_dns: Option<bool>,
    mail_id: Option<i64>,
) -> CommandResult<String> {
    // 图片是直连下载的。这封邮件的邮箱走代理时不下载；不知道是哪封邮件时按全局设置从严判断
    let proxied = match mail_id {
        Some(id) => state.core.mail_uses_proxy(id)?,
        None => {
            let settings = state.core.receive_settings()?;
            settings.proxy_pool || settings.proxy_url.is_some()
        }
    };
    if proxied {
        return Err(AppError::new(
            "image_proxy",
            "这个邮箱设置了走代理，本次不会绕过代理直连图片服务器。内嵌图片不受影响。",
        ));
    }
    let image_url = external_mail_url(&url)?;
    Ok(freemail_core::mail_images::load(image_url, public_dns.unwrap_or(false)).await?)
}

#[tauri::command]
pub async fn mail_translate_local(state: Shared<'_>, id: i64) -> CommandResult<String> {
    let body = state.core.mail_body(id)?;
    Ok(freemail_core::local_translate::english_to_chinese(&body).await?)
}

#[cfg(test)]
mod link_tests {
    use super::*;

    #[test]
    fn 仅将有明确主机且不含凭据的网页地址交给浏览器() {
        assert_eq!(
            external_mail_url("HTTPS://EXAMPLE.invalid/demo?a=1#b")
                .unwrap()
                .as_str(),
            "https://example.invalid/demo?a=1#b"
        );
        for raw in [
            "file:///tmp/test",
            "data:text/plain,example",
            "mailto:example@example.invalid",
            "//example.invalid",
            "https:example.invalid",
            "http:///wrong",
            "https://user@example.invalid",
            "https://@example.invalid",
            "https://example.invalid/\n",
            "https://example.invalid\\test",
            "https://example.invalid/\u{202e}text",
        ] {
            assert!(external_mail_url(raw).is_err(), "{raw:?}");
        }
    }
}

#[cfg(test)]
mod job_tests {
    use super::*;
    use freemail_core::Error;

    fn app() -> (tempfile::TempDir, Arc<AppState>) {
        let dir = tempfile::tempdir().unwrap();
        let app = AppState::open(dir.path(), "freemail-receive-test").unwrap();
        (dir, app)
    }
    fn current(state: &AppState) -> ReceiveJob {
        lock(state).current.clone().expect("应当有任务")
    }
    fn flag(state: &AppState) -> Arc<AtomicBool> {
        Arc::clone(&lock(state).cancel)
    }
    fn last_manual(state: &AppState) -> Option<String> {
        lock(state).last_manual.as_ref().map(|job| job.id.clone())
    }
    /// 收完一批：一个成功；`failing` 为真时另有一个授权失效
    fn run_through(state: &AppState, failing: bool) {
        started(state);
        record(state, 1, "ok@example.com".into(), Ok(()));
        if failing {
            started(state);
            record(state, 2, "expired@example.com".into(), Err(Error::Auth("授权已失效，请重新登录".into())));
        }
        finish(state);
    }
    const SYNC: ReceiveMode = ReceiveMode::Sync;
    const INCOMING: ReceiveFolders = ReceiveFolders::Incoming;

    #[test]
    fn 停止只认编号对得上在跑没在停止中的任务() {
        let (_dir, app) = app();
        assert!(status(&app).is_none(), "没收取过时状态为空");
        assert!(!stop(&app, None), "没有任务时什么也不做");
        let job = claim(&app, 3, SYNC, INCOMING, false).unwrap();
        let cancel = flag(&app);
        assert!(!stop(&app, Some("receive-999")), "编号对不上（已经换了一轮）不停");
        assert!(!cancel.load(Ordering::SeqCst) && !current(&app).stopping);
        assert!(stop(&app, Some(&job.id)));
        assert!(cancel.load(Ordering::SeqCst) && current(&app).stopping);
        assert!(!stop(&app, Some(&job.id)), "已经在停止中，不重复通知");
        assert!(!stop(&app, None));
        finish(&app);

        let done = claim(&app, 1, SYNC, INCOMING, false).unwrap();
        finish(&app);
        assert!(!stop(&app, Some(&done.id)), "已经结束的不停");
        assert!(!current(&app).stopping && !flag(&app).load(Ordering::SeqCst));
    }

    #[test]
    fn 叫停后没开工的只计入未收且新一轮拿到新开关() {
        let (_dir, app) = app();
        let job = claim(&app, 5, ReceiveMode::Full, ReceiveFolders::Sent, false).unwrap();
        for _ in 0..3 {
            started(&app);
        }
        assert_eq!(current(&app).active, 3);
        assert!(stop(&app, Some(&job.id)));
        record(&app, 1, "a@example.com".into(), Ok(()));
        record(&app, 2, "b@example.com".into(), Err(Error::Auth("授权已失效".into())));
        record(&app, 4, "d@example.com".into(), Err(Error::Cancelled));
        record(&app, 5, "e@example.com".into(), Err(Error::Cancelled));
        let mid = current(&app);
        assert_eq!((mid.active, mid.done, mid.failed, mid.stopped), (1, 2, 1, 2), "还有一个在收");
        assert!(mid.running);
        record(&app, 3, "c@example.com".into(), Err(Error::Network("连接超时".into())));
        finish(&app);
        let end = current(&app);
        assert_eq!((end.active, end.done, end.failed, end.stopped, end.running), (0, 3, 2, 2, false));
        assert_eq!(end.done + end.stopped, end.total, "收完的加没收的正好是总数");
        assert_eq!(end.errors.iter().map(|e| (e.account_id, e.code)).collect::<Vec<_>>(), [(2, "auth"), (3, "network")]);
        assert!(end.errors.iter().all(|e| e.code != "cancelled"), "叫停不算失败");
        assert!(end.finished_at.is_some());

        let old = flag(&app);
        claim(&app, 1, SYNC, INCOMING, false).unwrap();
        let new = flag(&app);
        assert!(old.load(Ordering::SeqCst) && !new.load(Ordering::SeqCst) && !Arc::ptr_eq(&old, &new), "新一轮不被上一轮的叫停影响");
    }

    #[test]
    fn 自动收取替换带失败的手动任务时保留名单() {
        let (_dir, app) = app();
        let manual = claim(&app, 2, SYNC, ReceiveFolders::Sent, false).unwrap();
        run_through(&app, true);
        let auto = claim(&app, 1, SYNC, INCOMING, true).unwrap();
        let value = serde_json::to_value(status(&app).unwrap()).unwrap();
        // 顶层还是当前任务，和原来的字段一样，只多一个 lastManual
        assert_eq!(value["id"], auto.id.as_str());
        assert_eq!((value["running"].clone(), value["auto"].clone(), value["folders"].clone()), (true.into(), true.into(), "incoming".into()));
        assert_eq!((value["active"].clone(), value["stopped"].clone(), value["stopping"].clone()), (0.into(), 0.into(), false.into()));
        let kept = &value["lastManual"];
        assert_eq!(kept["id"], manual.id.as_str());
        assert_eq!((kept["folders"].clone(), kept["mode"].clone(), kept["failed"].clone()), ("sent".into(), "sync".into(), 1.into()));
        assert_eq!(kept["errors"][0]["accountId"], 2);
        assert_eq!(kept["errors"][0]["code"], "auth");
        assert_eq!(kept["errors"][0]["email"], "expired@example.com");

        // 接下来几轮自动收取（有没有失败都一样）都留着它
        run_through(&app, true);
        claim(&app, 1, SYNC, INCOMING, true).unwrap();
        run_through(&app, false);
        claim(&app, 1, SYNC, INCOMING, true).unwrap();
        assert_eq!(last_manual(&app), Some(manual.id));
    }

    /// 上次手动收取名单里的（账号编号, 失败数）
    fn kept(state: &AppState) -> Option<(Vec<i64>, usize)> {
        lock(state).last_manual.as_ref().map(|job| (job.errors.iter().map(|e| e.account_id).collect(), job.failed))
    }
    fn fail(state: &AppState, account_id: i64, error: Error) {
        started(state);
        record(state, account_id, format!("user{account_id}@example.com"), Err(error));
    }
    fn ok(state: &AppState, account_id: i64) {
        started(state);
        record(state, account_id, format!("user{account_id}@example.com"), Ok(()));
    }
    fn auth() -> Error {
        Error::Auth("授权已失效".into())
    }

    #[test]
    fn 没有失败的手动任务不保留() {
        let (_dir, app) = app();
        claim(&app, 1, SYNC, INCOMING, false).unwrap();
        run_through(&app, false);
        claim(&app, 1, SYNC, INCOMING, true).unwrap();
        assert_eq!(last_manual(&app), None, "全部成功的手动收取没有名单可留");
        assert!(serde_json::to_value(status(&app).unwrap()).unwrap()["lastManual"].is_null());
        run_through(&app, false);
        claim(&app, 1, SYNC, INCOMING, false).unwrap();
        assert_eq!(last_manual(&app), None, "换下来的是自动收取的，不留");
    }

    #[test]
    fn 手动收取只去掉真正收过的邮箱且换下来的手动任务并进名单() {
        let (_dir, app) = app();
        // 手动收取全部：2、3 授权失效
        let first = claim(&app, 3, SYNC, INCOMING, false).unwrap();
        ok(&app, 1);
        fail(&app, 2, auth());
        fail(&app, 3, auth());
        finish(&app);
        // 只有 4 开着自动收取：这一轮 4 失败，2、3 留在上次手动收取里
        claim(&app, 1, SYNC, INCOMING, true).unwrap();
        assert_eq!(kept(&app), Some((vec![2, 3], 2)));
        fail(&app, 4, Error::Network("连接超时".into()));
        finish(&app);
        assert_eq!(kept(&app), Some((vec![2, 3], 2)), "自动收取不动名单");

        // 在自动收取那一条上只重收 4：2、3 从没重收过，仍然留着
        let retry = claim(&app, 1, SYNC, INCOMING, false).unwrap();
        assert_eq!(last_manual(&app), Some(first.id.clone()), "开始时不清名单");
        fail(&app, 4, Error::Network("连接超时".into()));
        finish(&app);
        assert_eq!(kept(&app), Some((vec![2, 3], 2)), "重收 4 以后 2、3 仍然留着");

        // 下一轮自动收取换下了这次重收：4 并进名单，名单换成这次重收的编号
        claim(&app, 1, SYNC, INCOMING, true).unwrap();
        assert_eq!(kept(&app), Some((vec![2, 3, 4], 3)));
        assert_eq!(last_manual(&app), Some(retry.id.clone()));
        finish(&app);

        // 再手动收取全部：2 收好了就去掉；收到一半叫停，3、4 没开工，仍留着
        let all = claim(&app, 4, ReceiveMode::Full, ReceiveFolders::Sent, false).unwrap();
        ok(&app, 2);
        assert_eq!(kept(&app), Some((vec![3, 4], 2)), "收好的去掉，失败数跟着变");
        started(&app);
        assert!(stop(&app, Some(&all.id)));
        record(&app, 1, "user1@example.com".into(), Ok(()));
        record(&app, 3, "user3@example.com".into(), Err(Error::Cancelled));
        record(&app, 4, "user4@example.com".into(), Err(Error::Cancelled));
        finish(&app);
        assert_eq!(kept(&app), Some((vec![3, 4], 2)), "叫停没收的仍留在名单里");
        let value = serde_json::to_value(status(&app).unwrap()).unwrap();
        assert_eq!((value["lastManual"]["id"].clone(), value["lastManual"]["failed"].clone()), (retry.id.as_str().into(), 2.into()));
        assert_eq!(value["lastManual"]["errors"].as_array().unwrap().len(), 2);

        // 再收一次：3 又失败（记在这一次上），4 收好了，名单去空就清掉
        claim(&app, 2, SYNC, INCOMING, false).unwrap();
        fail(&app, 3, Error::Protocol("服务器拒绝".into()));
        assert_eq!(kept(&app), Some((vec![4], 1)));
        ok(&app, 4);
        assert_eq!(kept(&app), None, "去空了就清掉");
        finish(&app);
        assert_eq!(current(&app).errors.iter().map(|e| (e.account_id, e.code)).collect::<Vec<_>>(), [(3, "protocol")]);

        // 在当前邮箱点收取（手动换下手动）：上一次的失败也并进名单，不会丢
        let last = current(&app).id;
        claim(&app, 1, SYNC, INCOMING, false).unwrap();
        assert_eq!(kept(&app), Some((vec![3], 1)));
        assert_eq!(last_manual(&app), Some(last));
    }

    #[test]
    fn 合并名单时同一个邮箱以新记录为准() {
        let (_dir, app) = app();
        claim(&app, 2, SYNC, INCOMING, false).unwrap();
        fail(&app, 2, auth());
        fail(&app, 3, auth());
        finish(&app);
        let older = current(&app);
        let newer = claim(&app, 2, ReceiveMode::Full, ReceiveFolders::Sent, false).unwrap();
        fail(&app, 5, Error::Network("连接超时".into()));
        fail(&app, 2, Error::Network("代理拒绝连接".into()));
        finish(&app);
        let merged = merge_failures(older, current(&app));
        assert_eq!(merged.id, newer.id, "用新任务的编号");
        assert_eq!((merged.folders, merged.mode), (ReceiveFolders::Sent, ReceiveMode::Full), "照新任务的文件夹和收取方式重收");
        assert_eq!(merged.errors.iter().map(|e| (e.account_id, e.code)).collect::<Vec<_>>(), [(3, "auth"), (5, "network"), (2, "network")]);
        assert_eq!(merged.failed, 3, "失败数等于名单长度");
    }

    #[test]
    fn 删掉的账号从两份失败名单里去掉() {
        let (_dir, app) = app();
        claim(&app, 3, SYNC, INCOMING, false).unwrap();
        fail(&app, 2, auth());
        fail(&app, 3, auth());
        finish(&app);
        claim(&app, 2, SYNC, INCOMING, true).unwrap();
        fail(&app, 2, auth());
        fail(&app, 5, Error::Network("连接超时".into()));
        assert!(!forget_accounts(&app, &[9]), "名单里没有的账号不算变了");
        assert!(forget_accounts(&app, &[2]));
        let job = current(&app);
        assert_eq!((job.errors.iter().map(|e| e.account_id).collect::<Vec<_>>(), job.failed), (vec![5], 1), "当前任务里去掉，失败数跟着变");
        assert_eq!((job.done, job.running), (2, true), "进度不动");
        assert_eq!(kept(&app), Some((vec![3], 1)), "上次手动收取里也去掉");
        assert!(forget_accounts(&app, &[3, 5]));
        assert_eq!(kept(&app), None, "名单去空就清掉");
        assert_eq!((current(&app).failed, current(&app).errors.len()), (0, 0));
        assert!(serde_json::to_value(status(&app).unwrap()).unwrap()["lastManual"].is_null());
        assert!(!forget_accounts(&app, &[2, 3, 5]), "再删一次什么也不变");
    }

    #[test]
    fn 一轮的汇总在结束时算出并分清叫停和失败类别() {
        let (_dir, app) = app();
        let net = || Error::Network("连接超时".into());
        let summary = |ok, failed, network, halted| RoundSummary { ok, failed, network, halted };
        assert_eq!(finish(&app), RoundSummary::default(), "没有任务时是空的");

        // 两个都因网络失败：多半是网络没通
        claim(&app, 2, SYNC, INCOMING, true).unwrap();
        fail(&app, 1, net());
        fail(&app, 2, net());
        let all_down = finish(&app);
        assert_eq!(all_down, summary(0, 2, 2, false));
        assert!(all_down.outage() && !all_down.any_ok());

        // 一个成功一个网络失败
        claim(&app, 2, SYNC, INCOMING, true).unwrap();
        ok(&app, 1);
        fail(&app, 2, net());
        let partly = finish(&app);
        assert_eq!(partly, summary(1, 1, 1, false));
        assert!(partly.any_ok() && !partly.outage());

        // 网络失败加别的失败（授权失败、本机配置出错、微软邮箱还没定下通道）：没有收成功的，照样算断网
        claim(&app, 3, SYNC, INCOMING, true).unwrap();
        fail(&app, 1, net());
        fail(&app, 2, auth());
        fail(&app, 3, Error::Invalid("没有设置邮局".into()));
        let mixed = finish(&app);
        assert_eq!(mixed, summary(0, 3, 1, false));
        assert!(mixed.outage() && !mixed.any_ok(), "一个坏邮箱不能挡住断网重试");

        // 全是别的失败、没有网络类的：不算断网
        claim(&app, 2, SYNC, INCOMING, true).unwrap();
        fail(&app, 1, auth());
        fail(&app, 2, Error::Protocol("服务器拒绝".into()));
        let other = finish(&app);
        assert_eq!(other, summary(0, 2, 0, false));
        assert!(!other.outage() && !other.any_ok());

        // 开工一个网络失败后叫停，另两个没开工
        let job = claim(&app, 3, SYNC, INCOMING, true).unwrap();
        fail(&app, 1, net());
        assert!(stop(&app, Some(&job.id)));
        record(&app, 2, "user2@example.com".into(), Err(Error::Cancelled));
        record(&app, 3, "user3@example.com".into(), Err(Error::Cancelled));
        let halted = finish(&app);
        assert_eq!(halted, summary(0, 1, 1, true));
        assert!(!halted.outage() && !halted.any_ok(), "叫停的轮次不算断网");

        // 点了停止时都已经开工：没有没收的邮箱，但叫停过
        let job = claim(&app, 1, SYNC, INCOMING, true).unwrap();
        started(&app);
        assert!(stop(&app, Some(&job.id)));
        record(&app, 1, "user1@example.com".into(), Err(net()));
        assert_eq!(finish(&app), summary(0, 1, 1, true));

        // 一个都没开工
        let job = claim(&app, 2, SYNC, INCOMING, true).unwrap();
        assert!(stop(&app, Some(&job.id)));
        record(&app, 1, "user1@example.com".into(), Err(Error::Cancelled));
        record(&app, 2, "user2@example.com".into(), Err(Error::Cancelled));
        let idle = finish(&app);
        assert_eq!(idle, summary(0, 0, 0, true));
        assert!(!idle.outage() && !idle.any_ok());
        assert!(current(&app).finished_at.is_some() && !current(&app).running, "汇总和结束标记在同一次里");
    }

    #[test]
    fn 收取中删掉失败的邮箱不改这一轮的汇总() {
        let (_dir, app) = app();
        let net = || Error::Network("连接超时".into());
        // 睡醒那一轮三个都断网，用户在收取途中删掉了已经失败的一个
        claim(&app, 3, SYNC, INCOMING, true).unwrap();
        fail(&app, 1, net());
        fail(&app, 2, net());
        assert!(forget_accounts(&app, &[1]));
        fail(&app, 3, net());
        let job = current(&app);
        assert_eq!((job.done, job.failed), (3, 2), "界面上的进度不动，失败名单照删掉后的来");
        let summary = finish(&app);
        assert_eq!(summary, RoundSummary { ok: 0, failed: 3, network: 3, halted: false });
        assert!(summary.outage() && !summary.any_ok(), "删掉一个失败的邮箱不会变成有邮箱收成功");
        assert!(serde_json::to_value(status(&app).unwrap()).unwrap().get("tally").is_none(), "计数不交给界面");

        // 一个成功、一个失败后删掉失败的：照样算有收成功的
        claim(&app, 2, SYNC, INCOMING, true).unwrap();
        ok(&app, 1);
        fail(&app, 2, net());
        assert!(forget_accounts(&app, &[2]));
        let summary = finish(&app);
        assert_eq!(summary, RoundSummary { ok: 1, failed: 1, network: 1, halted: false });
        assert!(summary.any_ok() && !summary.outage());
    }

    #[test]
    fn 忙的时候占位什么都不动且恢复备份不看编号叫停() {
        let (_dir, app) = app();
        let manual = claim(&app, 2, SYNC, INCOMING, false).unwrap();
        run_through(&app, true);
        let auto = claim(&app, 1, SYNC, INCOMING, true).unwrap();
        let cancel = flag(&app);
        let Err(busy) = claim(&app, 9, ReceiveMode::Full, ReceiveFolders::Sent, false) else { panic!("在跑时不应占位") };
        assert_eq!(busy.code, "busy");
        assert_eq!(current(&app).id, auto.id, "当前任务不变");
        assert!(Arc::ptr_eq(&cancel, &flag(&app)), "开关不换");
        assert_eq!(last_manual(&app), Some(manual.id.clone()), "忙的时候不清名单");

        assert!(stop(&app, None), "不看编号也能叫停当前任务");
        assert!(cancel.load(Ordering::SeqCst) && current(&app).stopping);
        finish(&app);
        assert!(!stop(&app, None), "结束以后什么也不做");
    }
}
