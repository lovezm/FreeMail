//! 暴露给界面的命令。命令名和参数与 `src/ipc/tauri.ts` 一一对应。

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use freemail_core::Error;
use freemail_core::alias::{AliasInput, DiscoverOptions, Discovery, MailAlias};
use freemail_core::auth::microsoft::LoginMode;
use freemail_core::model::{Account, MailServer};
use freemail_core::proxy::{ProxyEntry, ProxyImportReport, ProxyRoute, ProxyScheme, ProxyTestReport};
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use tokio::sync::oneshot;

use crate::dto::{
    AccountDto, AccountEditDto, AccountSecretsDto, AccountUpdateResult, AppError,
    ConnTestReportDto, ExportSaveDto, ExportTextDto, FlowStarted, GroupDto, ImapConfigDto,
    ImapPresetDto, ImportChoiceDto, ImportOptionsDto, ImportPreviewDto, ImportRunResultDto, JobStarted,
    MailProtocol, MsLoginFinishedEvent, MsLoginModeDto, MsLoginOptions, ServerDto, ServerInputDto,
    ServerSaveResult, skipped,
};
use crate::state::{
    AppState, EVENT_ACCOUNTS_CHANGED, EVENT_GROUPS_CHANGED, EVENT_MS_LOGIN_FINISHED,
    EVENT_RECEIVE_CHANGED, EVENT_SERVERS_CHANGED, start_probe_job,
};

type Shared<'a> = State<'a, Arc<AppState>>;
type CommandResult<T> = Result<T, AppError>;

// ---------- 数据目录 ----------

/// 正常运行时在访达或资源管理器里显示数据目录（有 freemail.db 时选中它，见 `startup::reveal_target`）。
/// 只打开，不改名、不删除任何东西；删除账号确认框里的副本提醒用它，排查问题时也可以用。
/// 启动失败时说明页用的是 `startup_reveal_data_dir`。
#[tauri::command]
pub fn data_dir_reveal(app: AppHandle, state: Shared<'_>) -> CommandResult<()> {
    let dir = state.core.data_dir()?;
    crate::startup::reveal_data_dir(&app, &dir)
}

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
    let unread = state.core.mail_unread_counts()?.get(&account.id).copied().unwrap_or(0);
    let fresh = state.core.mail_fresh_counts()?.get(&account.id).copied().unwrap_or(0);
    let token = state.core.token_refresh_times()?.get(&account.id).copied();
    Ok(AccountDto::new(account, probing, &servers_by_id(state)?, unread, fresh, token))
}

// ---------- 别名簿（本机的对应关系，不在服务商那里创建或修改别名） ----------
// 不另发事件：别名列表由界面自己刷新；删邮箱时数据库级联删掉别名和忽略记录，界面靠 accounts://changed 刷新。

#[tauri::command]
pub async fn alias_list(state: Shared<'_>) -> CommandResult<Vec<MailAlias>> {
    Ok(state.core.alias_list()?)
}

#[tauri::command]
pub async fn alias_save(state: Shared<'_>, input: AliasInput, allow_move: bool) -> CommandResult<MailAlias> {
    Ok(state.core.alias_save(&input, allow_move)?)
}

#[tauri::command]
pub async fn alias_remove(state: Shared<'_>, address: String) -> CommandResult<()> {
    Ok(state.core.alias_remove(&address)?)
}

#[tauri::command]
pub async fn alias_discover(state: Shared<'_>, account_id: Option<i64>, show: DiscoverOptions) -> CommandResult<Discovery> {
    Ok(state.core.alias_discover(account_id, show)?)
}

#[tauri::command]
pub async fn alias_dismiss(state: Shared<'_>, account_id: i64, address: String, dismissed: bool) -> CommandResult<()> {
    Ok(state.core.alias_dismiss(account_id, &address, dismissed)?)
}

// ---------- 账号 ----------

#[tauri::command]
pub async fn account_list(state: Shared<'_>) -> CommandResult<Vec<AccountDto>> {
    let servers = servers_by_id(&state)?;
    let unreads = state.core.mail_unread_counts()?;
    let fresh = state.core.mail_fresh_counts()?;
    let refreshed = state.core.token_refresh_times()?;
    Ok(state
        .core
        .list_accounts()?
        .into_iter()
        .map(|account| {
            let probing = state.is_probing(account.id);
            let unread = unreads.get(&account.id).copied().unwrap_or(0);
            let new = fresh.get(&account.id).copied().unwrap_or(0);
            let token = refreshed.get(&account.id).copied();
            AccountDto::new(account, probing, &servers, unread, new, token)
        })
        .collect())
}

#[tauri::command]
pub async fn account_remove(app: AppHandle, state: Shared<'_>, ids: Vec<i64>) -> CommandResult<()> {
    state.core.remove_accounts(&ids)?;
    // 收取失败名单里不再留着删掉的账号：编号会被新加的账号重复使用
    if crate::receive::forget_accounts(&state, &ids) {
        let _ = app.emit(EVENT_RECEIVE_CHANGED, ());
    }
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

/// 叫停一个通道检测任务：还没开始测的账号不再测，正在测的测完。没测的账号状态不变；新导入的账号仍是新账号，
/// 下次启动会自动补测。编号不认识时什么也不做。
#[tauri::command]
pub async fn probe_cancel(state: Shared<'_>, job_id: String) -> CommandResult<()> {
    state.cancel_probe(&job_id);
    Ok(())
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

/// 账号编辑窗口按单个编号读取本地凭据；此命令不验证或刷新令牌。
#[tauri::command]
pub async fn account_secrets(state: Shared<'_>, id: i64) -> CommandResult<AccountSecretsDto> {
    Ok(state.core.account_secrets(id)?.into())
}

/// 只查本机已观测到的时间；状态面板不访问微软、不回传凭据。
#[tauri::command]
pub async fn account_token_status(state: Shared<'_>, id: i64) -> CommandResult<freemail_core::service::TokenStatus> {
    Ok(state.core.account_token_status(id)?)
}

/// 用户在单账号编辑窗显式触发。与收信共用凭据、轮换保护及网络设置。
#[tauri::command]
pub async fn account_token_refresh(state: Shared<'_>, id: i64) -> CommandResult<freemail_core::service::TokenStatus> {
    Ok(state.core.account_token_refresh(id).await?)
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

/// 给一批邮箱打开或关掉后台自动收取。
#[tauri::command]
pub async fn account_set_auto_receive(
    app: AppHandle,
    state: Shared<'_>,
    ids: Vec<i64>,
    on: bool,
) -> CommandResult<usize> {
    let count = state.core.set_accounts_auto_receive(&ids, on)?;
    let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
    Ok(count)
}

/// 把一批邮箱标为已用或取消已用。
#[tauri::command]
pub async fn account_set_used(
    app: AppHandle,
    state: Shared<'_>,
    ids: Vec<i64>,
    used: bool,
) -> CommandResult<usize> {
    let count = state.core.set_accounts_used(&ids, used)?;
    let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
    Ok(count)
}

/// 按 N 取号：只在这个邮箱仍未用时标上。返回假表示刚被别处（本地 API 的脚本）领走；邮箱不在了报 not_found。
/// 成败都让界面刷新侧栏：领走的那一方的标记也要显示出来。
#[tauri::command]
pub async fn account_take(app: AppHandle, state: Shared<'_>, id: i64) -> CommandResult<bool> {
    let taken = state.core.take_account(id);
    let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
    Ok(taken?)
}

/// 给一批邮箱设置联网走哪条路。
#[tauri::command]
pub async fn account_set_proxy(
    app: AppHandle,
    state: Shared<'_>,
    ids: Vec<i64>,
    route: ProxyRoute,
) -> CommandResult<usize> {
    let count = state.core.set_accounts_proxy(&ids, route)?;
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
    // 命令运行在后台线程上，可以阻塞等待用户选择
    let chosen = app
        .dialog()
        .file()
        .set_title("导出账号")
        .set_file_name("FreeMail-账号导出.txt")
        .add_filter("文本文件", &["txt"])
        .blocking_save_file();
    let path = chosen.map(|choice| choice.into_path())
        .transpose().map_err(|e| AppError::new("io", format!("无法使用所选的位置：{e}")))?;
    save_chosen_export(path.as_deref(), || state.core.export(ids.as_deref()))
}

/// 先选文件，再读取每个账号当下的凭据；取消或全部被跳过时不碰目标文件。
fn save_chosen_export(
    path: Option<&Path>,
    read: impl FnOnce() -> freemail_core::Result<freemail_core::export::Exported>,
) -> CommandResult<ExportSaveDto> {
    let Some(path) = path else {
        return Ok(ExportSaveDto { saved: false, path: None, exported: 0, skipped: vec![] });
    };
    let exported = read()?;
    if exported.exported == 0 {
        return Ok(ExportSaveDto {
            saved: false, path: None, exported: 0, skipped: skipped(exported.skipped),
        });
    }
    write_private(path, &exported.text)
        .map_err(|e| AppError::new("io", format!("写入文件失败：{e}")))?;
    Ok(ExportSaveDto {
        saved: true,
        path: Some(path.display().to_string()),
        exported: exported.exported,
        skipped: skipped(exported.skipped),
    })
}

/// 同目录写齐再替换，不截断旧文件、不跟随目标符号链接。临时文件在 Unix 创建时即为 0600。
fn write_private(path: &Path, content: &str) -> std::io::Result<()> {
    use std::io::Write;
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(content.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod export_save_tests {
    use super::*;
    use freemail_core::export::{Exported, Skipped};

    #[test]
    fn 取消不读取凭据而全跳过不会覆盖原文件() {
        let cancelled = save_chosen_export(None, || panic!("取消不应读取凭据")).unwrap();
        assert!(!cancelled.saved && cancelled.skipped.is_empty());
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("选定文件.txt");
        std::fs::write(&target, "原有内容").unwrap();
        let saved = save_chosen_export(Some(&target), || Ok(Exported {
            skipped: vec![Skipped { email: "账号 #1".into(), reason: "账号已不存在".into() }],
            ..Default::default()
        })).unwrap();
        assert!(!saved.saved && saved.path.is_none());
        assert_eq!(saved.skipped.len(), 1);
        assert_eq!(std::fs::read_to_string(target).unwrap(), "原有内容");
    }

    #[cfg(unix)]
    #[test]
    fn 替换公开旧文件后权限为私有且不会写穿目标符号链接() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("导出.txt");
        std::fs::write(&path, "旧内容").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_private(&path, "新内容").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "新内容");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);

        let link = dir.path().join("链接");
        symlink(&path, &link).unwrap();
        write_private(&link, "另一份内容").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "新内容");
        assert_eq!(std::fs::read_to_string(&link).unwrap(), "另一份内容");
        assert!(!std::fs::symlink_metadata(&link).unwrap().is_symlink());
    }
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

/// 给分组设置联网走哪条路：组里跟随分组的邮箱都用它。
#[tauri::command]
pub async fn group_set_proxy(app: AppHandle, state: Shared<'_>, id: i64, route: ProxyRoute) -> CommandResult<()> {
    state.core.set_group_proxy(id, route)?;
    let _ = app.emit(EVENT_GROUPS_CHANGED, ());
    Ok(())
}

// ---------- 代理池 ----------

#[tauri::command]
pub async fn proxy_list(state: Shared<'_>) -> CommandResult<Vec<ProxyEntry>> {
    Ok(state.core.proxy_list()?)
}

/// 批量添加代理，一行一个。`scheme` 是没写协议的那些行按哪种协议算。
#[tauri::command]
pub async fn proxy_import(
    state: Shared<'_>,
    text: String,
    scheme: ProxyScheme,
    in_pool: bool,
) -> CommandResult<ProxyImportReport> {
    Ok(state.core.proxy_import(&text, scheme, in_pool)?)
}

#[tauri::command]
pub async fn proxy_update(state: Shared<'_>, id: i64, note: Option<String>, in_pool: bool) -> CommandResult<()> {
    Ok(state.core.proxy_update(id, note.as_deref(), in_pool)?)
}

/// 删除一批代理。还被邮箱或分组指定着的不能删。
#[tauri::command]
pub async fn proxy_remove(state: Shared<'_>, ids: Vec<i64>) -> CommandResult<usize> {
    Ok(state.core.proxy_remove(&ids)?)
}

/// 让代理池把所有邮箱重新分一遍，各邮箱下次联网时生效。
#[tauri::command]
pub async fn proxy_pool_reset(state: Shared<'_>) -> CommandResult<usize> {
    Ok(state.core.proxy_pool_reset()?)
}

/// 经一个代理连一次微软邮箱的收信端口，看通不通。
#[tauri::command]
pub async fn proxy_test(state: Shared<'_>, id: i64) -> CommandResult<ProxyTestReport> {
    Ok(state.core.proxy_test(id).await?)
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

/// 按预检时的选择导入。`choice` 不传时导入全部新行、跳过已存在的，并立即测试连接。
#[tauri::command]
pub async fn import_run(
    app: AppHandle,
    state: Shared<'_>,
    text: String,
    options: ImportOptionsDto,
    choice: Option<ImportChoiceDto>,
) -> CommandResult<ImportRunResultDto> {
    let choice = choice.unwrap_or_default();
    let probe = choice.probe.unwrap_or(true);
    let result = state.core.import_apply(&text, &options.into(), &choice.into())?;
    let written: Vec<i64> = result.added.iter().chain(&result.updated).copied().collect();
    let job_id = (probe && !written.is_empty())
        .then(|| start_probe_job(app.clone(), state.inner().clone(), written.clone()));
    // 探测任务会通知列表刷新；不测试、或者只换了存档密码时自己通知
    if job_id.is_none() && !(written.is_empty() && result.archived.is_empty()) {
        let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
    }
    // 导入内置预设对应的邮箱时可能自动保存了新的邮局
    let _ = app.emit(EVENT_SERVERS_CHANGED, ());
    Ok(ImportRunResultDto {
        added: result.added,
        updated: result.updated,
        archived: result.archived,
        skipped_existing: result.skipped_existing,
        skipped_same: result.skipped_same,
        unselected: result.unselected,
        invalid: result.invalid,
        unmatched: result.unmatched,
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
