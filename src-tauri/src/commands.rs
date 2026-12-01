//! 暴露给界面的命令。命令名和参数与 `src/ipc/tauri.ts` 一一对应。

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use freemail_core::Error;
use freemail_core::auth::microsoft::LoginMode;
use freemail_core::model::{Account, MailServer};
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use tokio::sync::oneshot;

use crate::dto::{
    AccountDto, AccountEditDto, AccountSecretsDto, AccountUpdateResult, AppError,
    ConnTestReportDto, ExportSaveDto, ExportTextDto, FlowStarted, GroupDto, ImapConfigDto,
    ImapPresetDto, ImportOptionsDto, ImportPreviewDto, ImportRunResultDto, JobStarted,
    MailProtocol, MsLoginFinishedEvent, MsLoginModeDto, MsLoginOptions, ServerDto, ServerInputDto,
    ServerSaveResult, skipped,
};
use crate::state::{
    AppState, EVENT_ACCOUNTS_CHANGED, EVENT_GROUPS_CHANGED, EVENT_MS_LOGIN_FINISHED,
    EVENT_SERVERS_CHANGED, start_probe_job,
};

type Shared<'a> = State<'a, Arc<AppState>>;
type CommandResult<T> = Result<T, AppError>;

/// 邮局按编号索引，用来把账号引用的邮局展开成名称和地址。
fn servers_by_id(state: &AppState) -> freemail_core::Result<HashMap<i64, MailServer>> {
    Ok(state
        .core
        .list_servers()?
        .into_iter()
        .map(|(server, _)| (server.id, server))
        .collect())
}

fn account_dto(state: &AppState, account: Account) -> freemail_core::Result<AccountDto> {
    let probing = state.is_probing(account.id);
    let unread=state.core.mail_unread_counts()?.get(&account.id).copied().unwrap_or(0);
    Ok(AccountDto::new(account, probing, &servers_by_id(state)?,unread))
}

// ---------- Apple 隐藏邮件地址（本机目录，不更改苹果转发设置） ----------

#[tauri::command]
pub async fn apple_alias_list(state: Shared<'_>) -> CommandResult<Vec<freemail_core::model::AppleMailAlias>> {
    Ok(state.core.apple_alias_list()?)
}

#[tauri::command]
pub async fn apple_alias_save(state: Shared<'_>, address: String, account_id: i64) -> CommandResult<()> {
    Ok(state.core.apple_alias_save(&address, account_id)?)
}

#[tauri::command]
pub async fn apple_alias_remove(state: Shared<'_>, address: String) -> CommandResult<()> {
    Ok(state.core.apple_alias_remove(&address)?)
}

// ---------- 账号 ----------

#[tauri::command]
pub async fn account_list(state: Shared<'_>) -> CommandResult<Vec<AccountDto>> {
    let servers = servers_by_id(&state)?;
    let unreads=state.core.mail_unread_counts()?;
    Ok(state
        .core
        .list_accounts()?
        .into_iter()
        .map(|account| {
            let probing = state.is_probing(account.id);
            let unread=unreads.get(&account.id).copied().unwrap_or(0);
            AccountDto::new(account, probing, &servers,unread)
        })
        .collect())
}

#[tauri::command]
pub async fn account_remove(app: AppHandle, state: Shared<'_>, ids: Vec<i64>) -> CommandResult<()> {
    state.core.remove_accounts(&ids)?;
    let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
    // 邮局的"被多少账号使用"跟着变了
    let _ = app.emit(EVENT_SERVERS_CHANGED, ());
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

#[tauri::command]
pub async fn account_update(
    app: AppHandle,
    state: Shared<'_>,
    id: i64,
    edit: AccountEditDto,
) -> CommandResult<AccountUpdateResult> {
    let (account, needs_probe) = state.core.edit_account(id, &edit.into())?;
    // 改了凭据、应用标识或邮局：马上重新验证一次
    let job_id = needs_probe.then(|| start_probe_job(app.clone(), state.inner().clone(), vec![id]));
    let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
    let _ = app.emit(EVENT_SERVERS_CHANGED, ());
    Ok(AccountUpdateResult {
        account: account_dto(&state, account)?,
        job_id,
    })
}

/// 取出账号的凭据明文。只在用户点击"查看"或"复制"时调用。
#[tauri::command]
pub async fn account_secrets(state: Shared<'_>, id: i64) -> CommandResult<AccountSecretsDto> {
    Ok(state.core.account_secrets(id)?.into())
}

#[tauri::command]
pub async fn account_set_group(
    app: AppHandle,
    state: Shared<'_>,
    ids: Vec<i64>,
    group_id: Option<i64>,
) -> CommandResult<()> {
    state.core.set_accounts_group(&ids, group_id)?;
    let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
    Ok(())
}

#[tauri::command]
pub async fn account_set_note(
    app: AppHandle,
    state: Shared<'_>,
    ids: Vec<i64>,
    note: Option<String>,
) -> CommandResult<usize> {
    let count = state.core.set_accounts_note(&ids, note.as_deref())?;
    let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
    Ok(count)
}

/// 导出账号文本，交给界面复制到剪贴板。`ids` 为 null 表示全部。
#[tauri::command]
pub async fn account_export(
    state: Shared<'_>,
    ids: Option<Vec<i64>>,
) -> CommandResult<ExportTextDto> {
    Ok(state.core.export(ids.as_deref())?.into())
}

/// 导出账号到文件：弹出系统的保存对话框，由用户选位置。
#[tauri::command]
pub async fn account_export_save(
    app: AppHandle,
    state: Shared<'_>,
    ids: Option<Vec<i64>>,
) -> CommandResult<ExportSaveDto> {
    let exported = state.core.export(ids.as_deref())?;
    if exported.exported == 0 {
        return Err(AppError::new("invalid", "没有可以导出的账号"));
    }

    // 命令运行在后台线程上，可以阻塞等待用户选择
    let chosen = app
        .dialog()
        .file()
        .set_title("导出账号")
        .set_file_name("FreeMail-账号导出.txt")
        .add_filter("文本文件", &["txt"])
        .blocking_save_file();
    let Some(chosen) = chosen else {
        return Ok(ExportSaveDto {
            saved: false,
            path: None,
            exported: 0,
            skipped: Vec::new(),
        });
    };
    let path = chosen
        .into_path()
        .map_err(|e| AppError::new("io", format!("无法使用所选的位置：{e}")))?;
    write_private(&path, &exported.text)
        .map_err(|e| AppError::new("io", format!("写入文件失败：{e}")))?;

    Ok(ExportSaveDto {
        saved: true,
        path: Some(path.display().to_string()),
        exported: exported.exported,
        skipped: skipped(exported.skipped),
    })
}

/// 写出只有当前用户可读写的文件。导出的内容是明文密码和令牌。
fn write_private(path: &Path, content: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(content.as_bytes())
}

// ---------- 分组 ----------

#[tauri::command]
pub async fn group_list(state: Shared<'_>) -> CommandResult<Vec<GroupDto>> {
    Ok(state.core.list_groups()?.into_iter().map(Into::into).collect())
}

#[tauri::command]
pub async fn group_create(app: AppHandle, state: Shared<'_>, name: String) -> CommandResult<GroupDto> {
    let group = state.core.create_group(&name)?;
    let _ = app.emit(EVENT_GROUPS_CHANGED, ());
    Ok(group.into())
}

#[tauri::command]
pub async fn group_rename(
    app: AppHandle,
    state: Shared<'_>,
    id: i64,
    name: String,
) -> CommandResult<GroupDto> {
    let group = state.core.rename_group(id, &name)?;
    let _ = app.emit(EVENT_GROUPS_CHANGED, ());
    Ok(group.into())
}

#[tauri::command]
pub async fn group_remove(app: AppHandle, state: Shared<'_>, id: i64) -> CommandResult<()> {
    state.core.delete_group(id)?;
    let _ = app.emit(EVENT_GROUPS_CHANGED, ());
    // 组里的账号回到了未分组
    let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
    Ok(())
}

// ---------- 邮局 ----------

#[tauri::command]
pub async fn server_list(state: Shared<'_>) -> CommandResult<Vec<ServerDto>> {
    Ok(state
        .core
        .list_servers()?
        .into_iter()
        .map(|(server, count)| ServerDto::new(server, count))
        .collect())
}

#[tauri::command]
pub async fn server_save(
    app: AppHandle,
    state: Shared<'_>,
    input: ServerInputDto,
) -> CommandResult<ServerSaveResult> {
    let (server, affected) = state.core.save_server(&input.into())?;
    let account_count = state
        .core
        .list_servers()?
        .into_iter()
        .find(|(candidate, _)| candidate.id == server.id)
        .map_or(0, |(_, count)| count);
    // 连接参数变了：使用它的账号都重新验证一次
    let job_id = (!affected.is_empty())
        .then(|| start_probe_job(app.clone(), state.inner().clone(), affected));
    let _ = app.emit(EVENT_SERVERS_CHANGED, ());
    let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
    Ok(ServerSaveResult {
        server: ServerDto::new(server, account_count),
        job_id,
    })
}

#[tauri::command]
pub async fn server_remove(app: AppHandle, state: Shared<'_>, id: i64) -> CommandResult<()> {
    state.core.delete_server(id)?;
    let _ = app.emit(EVENT_SERVERS_CHANGED, ());
    Ok(())
}

/// 检查一份邮局配置能否连通，不需要账号。
#[tauri::command]
pub async fn server_test(
    state: Shared<'_>,
    input: ServerInputDto,
    protocol: Option<MailProtocol>,
) -> CommandResult<ConnTestReportDto> {
    let report = match protocol.unwrap_or_default() {
        MailProtocol::Imap => state.core.test_server(&input.into()).await?,
        MailProtocol::Smtp => {
            let smtp = input.smtp.as_ref().ok_or_else(|| Error::Invalid("尚未配置 SMTP 发信服务器".into()))?;
            freemail_core::smtp::run_handshake(smtp, input.accept_invalid_certs).await?
        }
    };
    Ok(report.into())
}

// ---------- 导入 ----------

#[tauri::command]
pub async fn import_preview(
    state: Shared<'_>,
    text: String,
    options: ImportOptionsDto,
) -> CommandResult<ImportPreviewDto> {
    Ok(state.core.import_preview(&text, &options.into())?.into())
}

#[tauri::command]
pub async fn import_run(
    app: AppHandle,
    state: Shared<'_>,
    text: String,
    options: ImportOptionsDto,
) -> CommandResult<ImportRunResultDto> {
    let inserted = state.core.import_insert(&text, &options.into())?;
    let job_id = (!inserted.added.is_empty())
        .then(|| start_probe_job(app.clone(), state.inner().clone(), inserted.added.clone()));
    // 导入内置预设对应的邮箱时可能自动保存了新的邮局
    let _ = app.emit(EVENT_SERVERS_CHANGED, ());
    Ok(ImportRunResultDto {
        added: inserted.added,
        skipped_existing: inserted.skipped_existing,
        invalid: inserted.invalid,
        unmatched: inserted.unmatched,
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

        let event = match result.and_then(|account| account_dto(&state, account)) {
            Ok(account) => MsLoginFinishedEvent {
                flow_id: flow,
                ok: true,
                cancelled: false,
                account: Some(account),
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

// ---------- 单个自定义账号 ----------

#[tauri::command]
pub async fn imap_preset(state: Shared<'_>, email: String) -> CommandResult<Option<ImapPresetDto>> {
    Ok(state.core.imap_preset(&email)?.map(Into::into))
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
    // 填写的服务器可能被保存成了新的邮局
    let _ = app.emit(EVENT_SERVERS_CHANGED, ());
    Ok(account_dto(&state, account)?)
}
