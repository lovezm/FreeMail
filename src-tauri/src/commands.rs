//! 暴露给界面的命令。命令名和参数与 `src/ipc/tauri.ts` 一一对应。

use std::sync::Arc;

use freemail_core::Error;
use freemail_core::auth::microsoft::LoginMode;
use freemail_core::imap::presets;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::oneshot;

use crate::dto::{
    AccountDto, AppError, ConnTestReportDto, FlowStarted, ImapConfigDto, ImapPresetDto,
    ImportPreviewDto, ImportRunResultDto, JobStarted, MsLoginFinishedEvent, MsLoginModeDto,
    MsLoginOptions,
};
use crate::state::{
    AppState, EVENT_ACCOUNTS_CHANGED, EVENT_MS_LOGIN_FINISHED, start_probe_job,
};

type Shared<'a> = State<'a, Arc<AppState>>;
type CommandResult<T> = Result<T, AppError>;

// ---------- 账号 ----------

#[tauri::command]
pub async fn account_list(state: Shared<'_>) -> CommandResult<Vec<AccountDto>> {
    Ok(state
        .core
        .list_accounts()?
        .into_iter()
        .map(|account| {
            let probing = state.is_probing(account.id);
            AccountDto::new(account, probing)
        })
        .collect())
}

#[tauri::command]
pub async fn account_remove(app: AppHandle, state: Shared<'_>, ids: Vec<i64>) -> CommandResult<()> {
    state.core.remove_accounts(&ids)?;
    let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
    Ok(())
}

#[tauri::command]
pub async fn account_reprobe(
    app: AppHandle,
    state: Shared<'_>,
    ids: Vec<i64>,
) -> CommandResult<JobStarted> {
    if ids.is_empty() {
        return Err(AppError::new("invalid", "没有选中任何账号"));
    }
    let job_id = start_probe_job(app, state.inner().clone(), ids);
    Ok(JobStarted { job_id })
}

// ---------- 四段式导入 ----------

#[tauri::command]
pub async fn import_preview(state: Shared<'_>, text: String) -> CommandResult<ImportPreviewDto> {
    Ok(state.core.import_preview(&text)?.into())
}

#[tauri::command]
pub async fn import_run(
    app: AppHandle,
    state: Shared<'_>,
    text: String,
) -> CommandResult<ImportRunResultDto> {
    let inserted = state.core.import_insert(&text)?;
    let job_id = (!inserted.added.is_empty())
        .then(|| start_probe_job(app, state.inner().clone(), inserted.added.clone()));
    Ok(ImportRunResultDto {
        added: inserted.added,
        skipped_existing: inserted.skipped_existing,
        invalid: inserted.invalid,
        job_id,
    })
}

// ---------- 微软登录 ----------

#[tauri::command]
pub async fn ms_login_start(
    app: AppHandle,
    state: Shared<'_>,
    options: MsLoginOptions,
) -> CommandResult<FlowStarted> {
    let mode = match options.mode.unwrap_or_default() {
        MsLoginModeDto::Imap => LoginMode::Imap,
        MsLoginModeDto::Graph => LoginMode::Graph,
    };
    let login_hint = options
        .login_hint
        .as_deref()
        .map(str::trim)
        .filter(|hint| !hint.is_empty());

    let pending = state.core.begin_ms_login(mode, login_hint).await?;
    app.opener()
        .open_url(&pending.auth_url, None::<&str>)
        .map_err(|e| AppError::new("io", format!("无法打开系统浏览器：{e}")))?;

    let flow_id = state.next_id("login");
    let (cancel, cancelled) = oneshot::channel();
    state.register_login(&flow_id, cancel);

    let state = state.inner().clone();
    let flow = flow_id.clone();
    tauri::async_runtime::spawn(async move {
        // 用户取消时，等待中的登录被直接丢弃，本机的回调端口随之关闭
        let result = tokio::select! {
            result = state.core.finish_ms_login(pending) => result,
            _ = cancelled => Err(Error::Cancelled),
        };
        state.take_login(&flow);

        let event = match result {
            Ok(account) => MsLoginFinishedEvent {
                flow_id: flow,
                ok: true,
                cancelled: false,
                account: Some(AccountDto::new(account, false)),
                error: None,
            },
            Err(error) => MsLoginFinishedEvent {
                flow_id: flow,
                ok: false,
                cancelled: matches!(error, Error::Cancelled),
                account: None,
                error: Some(error.to_string()),
            },
        };
        if event.ok {
            let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
        }
        let _ = app.emit(EVENT_MS_LOGIN_FINISHED, event);
    });

    Ok(FlowStarted { flow_id })
}

#[tauri::command]
pub async fn ms_login_cancel(state: Shared<'_>, flow_id: String) -> CommandResult<()> {
    // 找不到说明这次登录已经结束，不算错误
    if let Some(cancel) = state.take_login(&flow_id) {
        let _ = cancel.send(());
    }
    Ok(())
}

// ---------- 自定义 IMAP ----------

#[tauri::command]
pub async fn imap_preset(email: String) -> CommandResult<Option<ImapPresetDto>> {
    Ok(presets::lookup(&email).map(Into::into))
}

#[tauri::command]
pub async fn imap_test(state: Shared<'_>, config: ImapConfigDto) -> CommandResult<ConnTestReportDto> {
    Ok(state.core.test_imap(&config.into()).await?.into())
}

#[tauri::command]
pub async fn imap_add(
    app: AppHandle,
    state: Shared<'_>,
    config: ImapConfigDto,
) -> CommandResult<AccountDto> {
    let account = state.core.add_imap(&config.into()).await?;
    let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
    Ok(AccountDto::new(account, false))
}
