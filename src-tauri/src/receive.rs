//! 手动收信作业的应用级进度。重新打开窗口仍能查看；重复点击不会启动第二批网络任务。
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
    message: String,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiveJob {
    id: String,
    /// 这次是增量同步还是全量收取
    mode: ReceiveMode,
    /// 是后台自动收取发起的，不是在界面上点的
    auto: bool,
    total: usize,
    done: usize,
    failed: usize,
    messages: usize,
    running: bool,
    /// 结束的时刻（毫秒时间戳）；还在跑时为空
    finished_at: Option<i64>,
    errors: Vec<ReceiveFailure>,
}
fn job(state: &AppState) -> MutexGuard<'_, Option<ReceiveJob>> {
    state.receive_job.lock().unwrap_or_else(|e| e.into_inner())
}

/// 有收取任务正在跑。恢复备份前据此等这一轮结束。
pub(crate) fn is_running(state: &AppState) -> bool {
    job(state).as_ref().is_some_and(|j| j.running)
}

/// 占住收取任务的位置。同一时间只跑一批：已有任务在跑时不占，返回 `busy`。恢复备份期间也不占。
pub(crate) fn claim(state: &AppState, total: usize, mode: ReceiveMode, auto: bool) -> CommandResult<ReceiveJob> {
    if state.backup.restoring() {
        return Err(AppError::new("busy", "正在恢复备份，请等恢复完成"));
    }
    let snapshot = ReceiveJob {
        id: state.next_id("receive"),
        mode,
        auto,
        total,
        done: 0,
        failed: 0,
        messages: 0,
        running: true,
        finished_at: None,
        errors: Vec::new(),
    };
    let mut current = job(state);
    if current.as_ref().is_some_and(|j| j.running) {
        return Err(AppError::new("busy", "已有收取任务正在运行"));
    }
    *current = Some(snapshot.clone());
    Ok(snapshot)
}

/// 把一批邮箱收完，进度记在 `claim` 占住的任务上。调用前必须先 `claim`。
///
/// `auto` 是后台自动收取的一轮：只收收件箱和垃圾箱的新邮件，最近对过账的邮箱不再对账
/// （见 `Core::receive_account_auto`），这时 `folders`、`mode` 不起作用。
pub(crate) async fn run(
    app: &AppHandle,
    state: &Arc<AppState>,
    targets: Vec<Account>,
    settings: &ReceiveSettings,
    folders: ReceiveFolders,
    mode: ReceiveMode,
    auto: bool,
) {
    receive::run_accounts(
        targets,
        settings.concurrency,
        |target| {
            let state = state.clone();
            async move {
                let progress = |n| {
                    if let Some(j) = job(&state).as_mut() {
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
        |account, result| {
            if let Some(j) = job(state).as_mut() {
                j.done += 1;
                if let Err(error) = result {
                    j.failed += 1;
                    j.errors.push(ReceiveFailure {
                        account_id: account.id,
                        email: account.email,
                        message: error.to_string(),
                    });
                }
            }
        },
    )
    .await;
    if let Some(j) = job(state).as_mut() {
        j.running = false;
        j.finished_at = Some(now_ms());
    }
    let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
    let _ = app.emit(EVENT_RECEIVE_CHANGED, ());
}

#[tauri::command]
pub async fn receive_start(
    app: AppHandle,
    state: Shared<'_>,
    scope: MailScope,
    folders: ReceiveFolders,
    // 旧界面不传这个参数，沿用全量
    mode: Option<ReceiveMode>,
) -> CommandResult<ReceiveJob> {
    let mode = mode.unwrap_or_default();
    let targets = state.core.receive_targets(&scope)?;
    let settings = state.core.receive_settings()?;
    let snapshot = claim(&state, targets.len(), mode, false)?;
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn(async move {
        run(&app, &state, targets, &settings, folders, mode, false).await;
    });
    Ok(snapshot)
}
#[tauri::command]
pub async fn receive_status(state: Shared<'_>) -> CommandResult<Option<ReceiveJob>> {
    Ok(job(&state).clone())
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
