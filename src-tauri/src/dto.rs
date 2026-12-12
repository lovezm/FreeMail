//! 与前端之间传递的数据结构。字段名与 `src/ipc/types.ts` 一一对应。

use std::collections::HashMap;

use freemail_core::backup::BackupSummary;
use freemail_core::export::Exported;
use freemail_core::imap::check::{ConnTestReport, ConnTestStep};
use freemail_core::imap::conn::Stage;
use freemail_core::imap::presets::ImapPreset;
use freemail_core::import::{HeaderInfo, InvalidLine};
use freemail_core::model::{
    Account, AccountState, Channel, Group, ImapSecurity, MailServer, MailServerInput, Provider, SmtpEndpoint,
};
use freemail_core::proxy::ProxyRoute;
use freemail_core::service::{
    AccountEdit, AccountSecrets, DomainCount, ImapConfigInput, ImportChoice, ImportOptions, ImportPick,
    ImportPreview, PreviewRow, RestoreReport, ServerCount,
};
use serde::{Deserialize, Serialize};

/// 命令失败时返回给前端的错误。
#[derive(Debug, Clone, Serialize)]
pub struct AppError {
    pub code: String,
    pub message: String,
}

impl AppError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
        }
    }
}

impl From<freemail_core::Error> for AppError {
    fn from(error: freemail_core::Error) -> Self {
        Self::new(error.code(), error.to_string())
    }
}

// ---------- 账号 ----------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountDto {
    pub id: i64,
    pub email: String,
    pub display_name: Option<String>,
    pub provider: Provider,
    pub channel: Option<Channel>,
    pub state: AccountState,
    pub probing: bool,
    pub last_error: Option<String>,
    /// 上次通道检测结束的时刻（毫秒时间戳），没检测过为空
    pub last_probe_at: Option<i64>,
    /// 上次收取结束的时刻，不论成败
    pub last_receive_at: Option<i64>,
    /// 上次收取成功的时刻
    pub last_receive_ok_at: Option<i64>,
    /// 上次收取失败的原因；上次收取成功时为空
    pub last_receive_error: Option<String>,
    pub group_id: Option<i64>,
    pub note: Option<String>,
    pub login_name: Option<String>,
    pub server_id: Option<i64>,
    pub server_name: Option<String>,
    pub imap_host: Option<String>,
    pub imap_port: Option<u16>,
    pub imap_security: Option<ImapSecurity>,
    pub client_id: Option<String>,
    /// 全部未读（不含已发送）
    pub unread: u32,
    /// 新邮件：上次点开以后才收下来、还没读的。侧栏数字显示它
    pub fresh: u32,
    pub created_at: i64,
    /// 后台自动收取时要不要收这个邮箱
    pub auto_receive: bool,
    /// 这个邮箱联网走哪条路
    pub proxy: ProxyRoute,
    /// 第一次标为已用的时刻（毫秒），没标过为空
    pub used_at: Option<i64>,
    /// 微软邮箱当前授权在本机上次成功刷新的时刻（毫秒）；没有记录、换过令牌或不是微软邮箱时为空。
    /// 只是本机观察到的事实，不代表令牌仍然有效，也不是到期日
    pub token_refreshed_at: Option<i64>,
}

impl AccountDto {
    /// `servers` 用来把账号引用的邮局展开成名称和地址；`token_refreshed_at` 只对微软邮箱保留。
    pub fn new(
        account: Account,
        probing: bool,
        servers: &HashMap<i64, MailServer>,
        unread: u32,
        fresh: u32,
        token_refreshed_at: Option<i64>,
    ) -> Self {
        let server = account.server_id.and_then(|id| servers.get(&id));
        let token_refreshed_at = token_refreshed_at.filter(|_| account.provider == Provider::Microsoft);
        Self {
            id: account.id,
            email: account.email,
            display_name: account.display_name,
            provider: account.provider,
            channel: account.channel,
            state: account.state,
            probing,
            last_error: account.last_error,
            last_probe_at: account.last_probe_at,
            last_receive_at: account.last_receive_at,
            last_receive_ok_at: account.last_receive_ok_at,
            last_receive_error: account.last_receive_error,
            group_id: account.group_id,
            note: account.note,
            login_name: account.login_name,
            server_id: account.server_id,
            server_name: server.map(|s| s.name.clone()),
            imap_host: server.map(|s| s.host.clone()),
            imap_port: server.map(|s| s.port),
            imap_security: server.map(|s| s.security),
            client_id: account.oauth_client_id,
            unread,
            fresh,
            created_at: account.created_at,
            auto_receive: account.auto_receive,
            proxy: account.proxy,
            used_at: account.used_at,
            token_refreshed_at,
        }
    }
}

/// 编辑账号时前端提交的内容。密码和刷新令牌不传（或传 null）表示不改。
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountEditDto {
    pub group_id: Option<i64>,
    pub note: Option<String>,
    pub login_name: Option<String>,
    pub server_id: Option<i64>,
    pub client_id: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub refresh_token: Option<String>,
}

impl From<AccountEditDto> for AccountEdit {
    fn from(edit: AccountEditDto) -> Self {
        Self {
            group_id: edit.group_id,
            note: edit.note,
            login_name: edit.login_name,
            server_id: edit.server_id,
            client_id: edit.client_id,
            password: edit.password,
            refresh_token: edit.refresh_token,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountUpdateResult {
    pub account: AccountDto,
    /// 改动需要重新验证登录时，随即启动的探测任务
    pub job_id: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountSecretsDto {
    pub password: Option<String>,
    pub refresh_token: Option<String>,
    pub client_id: Option<String>,
}

impl From<AccountSecrets> for AccountSecretsDto {
    fn from(secrets: AccountSecrets) -> Self {
        Self {
            password: secrets.password,
            refresh_token: secrets.refresh_token,
            client_id: secrets.client_id,
        }
    }
}

// ---------- 导出 ----------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportSkippedDto {
    pub email: String,
    pub reason: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportTextDto {
    pub text: String,
    pub exported: usize,
    pub skipped: Vec<ExportSkippedDto>,
}

impl From<Exported> for ExportTextDto {
    fn from(exported: Exported) -> Self {
        Self {
            text: exported.text,
            exported: exported.exported,
            skipped: skipped(exported.skipped),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportCopyDto {
    pub exported: usize,
    pub skipped: Vec<ExportSkippedDto>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportSaveDto {
    /// 取消或全跳过时为 false；取消时 skipped 为空
    pub saved: bool,
    pub path: Option<String>,
    pub exported: usize,
    pub skipped: Vec<ExportSkippedDto>,
}

pub fn skipped(list: Vec<freemail_core::export::Skipped>) -> Vec<ExportSkippedDto> {
    list.into_iter()
        .map(|item| ExportSkippedDto {
            email: item.email,
            reason: item.reason,
        })
        .collect()
}

// ---------- 分组 ----------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupDto {
    pub id: i64,
    pub name: String,
    /// 组里跟随分组的邮箱走哪条路
    pub proxy: ProxyRoute,
}

impl From<Group> for GroupDto {
    fn from(group: Group) -> Self {
        Self {
            id: group.id,
            name: group.name,
            proxy: group.proxy,
        }
    }
}

// ---------- 邮局 ----------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerDto {
    pub id: i64,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub security: ImapSecurity,
    pub accept_invalid_certs: bool,
    pub smtp: Option<SmtpEndpoint>,
    pub domains: Vec<String>,
    /// 有多少个账号在使用这个邮局
    pub account_count: usize,
}

impl ServerDto {
    pub fn new(server: MailServer, account_count: usize) -> Self {
        Self {
            id: server.id,
            name: server.name,
            host: server.host,
            port: server.port,
            security: server.security,
            accept_invalid_certs: server.accept_invalid_certs,
            domains: server.domains,
            smtp: server.smtp,
            account_count,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerInputDto {
    /// 不传或为 null 表示新建
    #[serde(default)]
    pub id: Option<i64>,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub security: ImapSecurity,
    pub accept_invalid_certs: bool,
    pub smtp: Option<SmtpEndpoint>,
    #[serde(default)]
    pub domains: Vec<String>,
}

impl From<ServerInputDto> for MailServerInput {
    fn from(input: ServerInputDto) -> Self {
        Self {
            id: input.id,
            name: input.name,
            host: input.host,
            port: input.port,
            security: input.security,
            accept_invalid_certs: input.accept_invalid_certs,
            domains: input.domains,
            smtp: input.smtp,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerSaveResult {
    pub server: ServerDto,
    /// 连接参数变了、需要重新验证使用它的账号时，随即启动的探测任务
    pub job_id: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MailProtocol {
    #[default]
    Imap,
    Smtp,
}

// ---------- 导入 ----------

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ImportOptionsDto {
    pub server_id: Option<i64>,
    pub group_id: Option<i64>,
}

impl From<ImportOptionsDto> for ImportOptions {
    fn from(options: ImportOptionsDto) -> Self {
        Self {
            server_id: options.server_id,
            group_id: options.group_id,
        }
    }
}

/// 导入时在预检表里的选择。前端不传时是一个空对象：导入全部新行、跳过已存在的、导入后立即测试。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ImportChoiceDto {
    pub picks: Option<Vec<ImportPickDto>>,
    pub update_existing: bool,
    /// 导入后是否立即测试连接；不传表示是
    pub probe: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPickDto {
    pub line_no: usize,
    pub email: String,
}

impl From<ImportChoiceDto> for ImportChoice {
    fn from(choice: ImportChoiceDto) -> Self {
        Self {
            picks: choice.picks.map(|picks| {
                picks.into_iter().map(|pick| ImportPick { line_no: pick.line_no, email: pick.email }).collect()
            }),
            update_existing: choice.update_existing,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportInvalidLineDto {
    pub line_no: usize,
    pub reason: String,
    pub preview: String,
    pub delimiter: Option<&'static str>,
}

impl From<InvalidLine> for ImportInvalidLineDto {
    fn from(line: InvalidLine) -> Self {
        Self {
            line_no: line.line_no,
            reason: line.reason,
            preview: line.preview,
            delimiter: line.delimiter.map(|d| d.as_str()),
        }
    }
}

/// 预检表里的一行。没有密码和令牌。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportRowDto {
    pub line_no: usize,
    pub email: Option<String>,
    pub kind: Option<&'static str>,
    pub delimiter: Option<&'static str>,
    pub server_id: Option<i64>,
    pub server_name: Option<String>,
    pub status: &'static str,
    pub account_id: Option<i64>,
    pub first_line: Option<usize>,
    pub reason: Option<String>,
    pub note: Option<String>,
}

impl From<PreviewRow> for ImportRowDto {
    fn from(row: PreviewRow) -> Self {
        Self {
            line_no: row.line_no,
            email: row.email,
            kind: row.kind.map(|kind| kind.as_str()),
            delimiter: row.delimiter.map(|d| d.as_str()),
            server_id: row.server_id,
            server_name: row.server_name,
            status: row.status.as_str(),
            account_id: row.account_id,
            first_line: row.first_line,
            reason: row.reason,
            note: row.note,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportHeaderDto {
    pub line_no: usize,
    pub delimiter: &'static str,
    pub columns: Vec<&'static str>,
}

impl From<HeaderInfo> for ImportHeaderDto {
    fn from(header: HeaderInfo) -> Self {
        Self {
            line_no: header.line_no,
            delimiter: header.delimiter.as_str(),
            columns: header.columns.iter().map(|column| column.as_str()).collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportServerCountDto {
    /// 为 null 表示内置预设，导入时会自动保存成邮局
    pub server_id: Option<i64>,
    pub name: String,
    pub count: usize,
}

impl From<ServerCount> for ImportServerCountDto {
    fn from(item: ServerCount) -> Self {
        Self {
            server_id: item.server_id,
            name: item.name,
            count: item.count,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportDomainCountDto {
    pub domain: String,
    pub count: usize,
}

impl From<DomainCount> for ImportDomainCountDto {
    fn from(item: DomainCount) -> Self {
        Self {
            domain: item.domain,
            count: item.count,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreviewDto {
    pub total: usize,
    pub valid: usize,
    pub microsoft: usize,
    pub servers: Vec<ImportServerCountDto>,
    pub unmatched: Vec<ImportDomainCountDto>,
    pub invalid: Vec<ImportInvalidLineDto>,
    pub duplicates: usize,
    pub existing: usize,
    pub sample: Vec<String>,
    pub rows: Vec<ImportRowDto>,
    pub header: Option<ImportHeaderDto>,
    pub updatable: usize,
}

impl From<ImportPreview> for ImportPreviewDto {
    fn from(preview: ImportPreview) -> Self {
        Self {
            total: preview.total,
            valid: preview.valid,
            microsoft: preview.microsoft,
            servers: preview.servers.into_iter().map(Into::into).collect(),
            unmatched: preview.unmatched.into_iter().map(Into::into).collect(),
            invalid: preview.invalid.into_iter().map(Into::into).collect(),
            duplicates: preview.duplicates,
            existing: preview.existing,
            sample: preview.sample,
            rows: preview.rows.into_iter().map(Into::into).collect(),
            header: preview.header.map(Into::into),
            updatable: preview.updatable,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportRunResultDto {
    pub added: Vec<i64>,
    /// 更新了登录凭据的已有账号：状态改回未检测，要重新探测
    pub updated: Vec<i64>,
    /// 只更新了存档密码的微软账号：状态不变，不用重新探测
    pub archived: Vec<i64>,
    pub skipped_existing: usize,
    /// 其中凭据相同的行数
    pub skipped_same: usize,
    /// 能导入但没有勾选的行数
    pub unselected: usize,
    pub invalid: usize,
    /// 因为找不到邮局而没有导入的账号数
    pub unmatched: usize,
    /// 随后启动的通道探测任务；没有写入账号、或者选择了不测试时为空
    pub job_id: Option<String>,
}

// ---------- 通道探测任务 ----------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobStarted {
    pub job_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeProgressEvent {
    pub job_id: String,
    pub done: usize,
    pub total: usize,
    pub account_id: i64,
    pub email: String,
    pub ok: bool,
    pub channel: Option<Channel>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeFinishedEvent {
    pub job_id: String,
    pub total: usize,
    pub ok: usize,
    pub failed: usize,
    /// 叫停后没有测的账号数；它们状态不变，新导入的账号仍是新账号，下次启动会自动补测
    pub stopped: usize,
}

// ---------- 微软登录 ----------

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MsLoginModeDto {
    #[default]
    Imap,
    Graph,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MsLoginOptions {
    pub mode: Option<MsLoginModeDto>,
    pub login_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowStarted {
    pub flow_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MsLoginFinishedEvent {
    pub flow_id: String,
    pub ok: bool,
    pub cancelled: bool,
    pub account: Option<AccountDto>,
    pub error: Option<String>,
}

// ---------- 单个自定义账号 ----------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImapPresetDto {
    pub host: String,
    pub port: u16,
    pub security: ImapSecurity,
    pub hint: Option<String>,
}

impl From<ImapPreset> for ImapPresetDto {
    fn from(preset: ImapPreset) -> Self {
        Self {
            host: preset.host,
            port: preset.port,
            security: preset.security,
            hint: preset.hint,
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImapConfigDto {
    pub email: String,
    pub login_name: Option<String>,
    pub password: String,
    /// 选了已保存的邮局时传它；传了就忽略下面四项
    #[serde(default)]
    pub server_id: Option<i64>,
    /// 只填邮箱密码时由核心库按已登记域名找邮局；空主机不表示推测服务器。
    #[serde(default)]
    pub host: String,
    #[serde(default = "default_imap_port")]
    pub port: u16,
    #[serde(default = "default_imap_security")]
    pub security: ImapSecurity,
    #[serde(default)]
    pub accept_invalid_certs: bool,
    #[serde(default)]
    pub group_id: Option<i64>,
}

fn default_imap_port() -> u16 { 993 }
fn default_imap_security() -> ImapSecurity { ImapSecurity::Tls }

impl From<ImapConfigDto> for ImapConfigInput {
    fn from(config: ImapConfigDto) -> Self {
        Self {
            email: config.email,
            login_name: config.login_name,
            password: config.password,
            server_id: config.server_id,
            host: config.host,
            port: config.port,
            security: config.security,
            accept_invalid_certs: config.accept_invalid_certs,
            group_id: config.group_id,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnTestStepDto {
    pub name: &'static str,
    pub ok: bool,
    pub ms: u64,
    pub detail: Option<String>,
}

impl From<ConnTestStep> for ConnTestStepDto {
    fn from(step: ConnTestStep) -> Self {
        Self {
            name: match step.stage {
                Stage::Connect => "connect",
                Stage::Tls => "tls",
                Stage::Greeting => "greeting",
                Stage::Login => "login",
                Stage::List => "list",
            },
            ok: step.ok,
            ms: step.elapsed_ms,
            detail: step.detail,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnTestReportDto {
    pub ok: bool,
    pub steps: Vec<ConnTestStepDto>,
    pub error: Option<String>,
    pub folders: Vec<String>,
}

impl From<ConnTestReport> for ConnTestReportDto {
    fn from(report: ConnTestReport) -> Self {
        Self {
            ok: report.ok,
            steps: report.steps.into_iter().map(Into::into).collect(),
            error: report.error,
            folders: report.folders,
        }
    }
}

// ---------- 备份与恢复 ----------

/// 生成备份的结果。保存对话框里选了取消时 `saved` 为假，其余字段为空。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupSaveDto {
    pub saved: bool,
    pub path: Option<String>,
    pub bytes: u64,
    pub summary: Option<BackupSummary>,
    /// 本机已经解不开、原样放进备份的值的个数
    pub unreadable: u64,
}

/// 选中的备份文件：界面只拿到编号，恢复时凭编号找回路径。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickedBackupDto {
    pub id: String,
    pub name: String,
    pub bytes: u64,
}

/// 恢复的结果。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreResultDto {
    pub summary: BackupSummary,
    pub pre_restore_dir: String,
    pub unreadable: u64,
    pub local_api_disabled: bool,
}

impl From<RestoreReport> for RestoreResultDto {
    fn from(report: RestoreReport) -> Self {
        Self {
            summary: report.summary,
            pre_restore_dir: report.pre_restore_dir.display().to_string(),
            unreadable: report.unreadable,
            local_api_disabled: report.local_api_disabled,
        }
    }
}

#[cfg(test)]
mod tests {
    use freemail_core::model::AuthKind;

    use super::*;

    fn server() -> MailServer {
        MailServer {
            id: 3,
            name: "公司邮局".into(),
            host: "mail.corp.com".into(),
            port: 993,
            security: ImapSecurity::Tls,
            accept_invalid_certs: true,
            domains: vec!["corp.com".into()],
            smtp: Some(SmtpEndpoint { host: "smtp.corp.com".into(), port: 587, security: ImapSecurity::StartTls }),
        }
    }

    /// 序列化结果必须和 `src/ipc/types.ts` 里的字段名、取值一致。
    #[test]
    fn 账号的字段名和取值与前端约定一致() {
        let account = Account {
            id: 7,
            email: "a@outlook.com".into(),
            display_name: None,
            provider: Provider::Microsoft,
            channel: Some(Channel::Graph),
            auth_kind: AuthKind::OAuth2,
            login_name: None,
            server_id: None,
            group_id: Some(2),
            note: Some("备用".into()),
            oauth_client_id: Some("cid".into()),
            oauth_token_endpoint: None,
            state: AccountState::AuthRequired,
            last_error: Some("令牌失效".into()),
            last_probe_at: Some(1700000100000),
            last_receive_at: Some(1700000300000),
            last_receive_ok_at: Some(1700000200000),
            last_receive_error: Some("令牌失效".into()),
            created_at: 1700000000000,
            auto_receive: true,
            proxy: ProxyRoute::Fixed { proxy_id: 4 },
            used_at: Some(1700000400000),
        };
        let json = serde_json::to_value(AccountDto::new(account, true, &HashMap::new(), 5, 2, Some(1700000500000))).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "id": 7,
                "email": "a@outlook.com",
                "displayName": null,
                "provider": "microsoft",
                "channel": "graph",
                "state": "auth_required",
                "probing": true,
                "lastError": "令牌失效",
                "lastProbeAt": 1700000100000i64,
                "lastReceiveAt": 1700000300000i64,
                "lastReceiveOkAt": 1700000200000i64,
                "lastReceiveError": "令牌失效",
                "groupId": 2,
                "note": "备用",
                "loginName": null,
                "serverId": null,
                "serverName": null,
                "imapHost": null,
                "imapPort": null,
                "imapSecurity": null,
                "clientId": "cid",
                "unread": 5,
                "fresh": 2,
                "createdAt": 1700000000000i64,
                "autoReceive": true,
                "proxy": { "mode": "fixed", "proxyId": 4 },
                "usedAt": 1700000400000i64,
                "tokenRefreshedAt": 1700000500000i64,
            })
        );
    }

    #[test]
    fn 自定义账号带出所属邮局的名称和地址() {
        let account = Account {
            id: 8,
            email: "me@corp.com".into(),
            display_name: None,
            provider: Provider::Imap,
            channel: Some(Channel::Imap),
            auth_kind: AuthKind::Password,
            login_name: Some("me".into()),
            server_id: Some(3),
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
            created_at: 1,
            auto_receive: false,
            proxy: ProxyRoute::default(),
            used_at: None,
        };
        let servers = HashMap::from([(3, server())]);
        let json = serde_json::to_value(AccountDto::new(account, false, &servers, 0, 0, Some(5))).unwrap();
        assert_eq!(json["serverId"], 3);
        assert_eq!(json["serverName"], "公司邮局");
        assert_eq!(json["imapHost"], "mail.corp.com");
        assert_eq!(json["imapPort"], 993);
        assert_eq!(json["imapSecurity"], "tls");
        assert_eq!(json["loginName"], "me");
        assert_eq!(json["usedAt"], serde_json::Value::Null);
        // 刷新记录只对微软邮箱有意义，别的邮箱就算传进来也一律为空
        assert_eq!(json["tokenRefreshedAt"], serde_json::Value::Null);
    }

    #[test]
    fn 账号密码输入不依赖手填服务器参数() {
        for server in [None, Some(9_i64)] {
            let mut payload = serde_json::json!({"email":"alias@example.test","password":"fixture"});
            if let Some(id) = server { payload["serverId"] = id.into(); }
            let config: ImapConfigInput = serde_json::from_value::<ImapConfigDto>(payload).unwrap().into();
            assert_eq!(config.server_id, server);
            assert!(config.host.is_empty());
            assert!(config.login_name.is_none());
        }
    }

    #[test]
    fn 能读懂前端发来的参数() {
        let config: ImapConfigDto = serde_json::from_value(serde_json::json!({
            "email": "me@example.com",
            "loginName": null,
            "password": "pw",
            "host": "imap.example.com",
            "port": 143,
            "security": "starttls",
            "acceptInvalidCerts": true,
        }))
        .unwrap();
        assert_eq!(config.security, ImapSecurity::StartTls);
        assert!(config.accept_invalid_certs);
        // 不传邮局和分组时就是没有
        assert_eq!((config.server_id, config.group_id), (None, None));

        let options: MsLoginOptions =
            serde_json::from_value(serde_json::json!({ "mode": "graph", "loginHint": "a@b.c" }))
                .unwrap();
        assert!(matches!(options.mode, Some(MsLoginModeDto::Graph)));
        assert_eq!(options.login_hint.as_deref(), Some("a@b.c"));

        // 前端不传任何选项时是一个空对象
        let empty: MsLoginOptions = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(empty.mode.is_none() && empty.login_hint.is_none());
        let empty: ImportOptionsDto = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!((empty.server_id, empty.group_id), (None, None));
        let chosen: ImportOptionsDto =
            serde_json::from_value(serde_json::json!({ "serverId": 3, "groupId": null })).unwrap();
        assert_eq!((chosen.server_id, chosen.group_id), (Some(3), None));

        // 导入的选择：空对象表示全部新行、跳过已存在的、导入后测试
        let empty: ImportChoiceDto = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(empty.picks.is_none() && !empty.update_existing && empty.probe.is_none());
        assert_eq!(ImportChoice::from(empty), ImportChoice::default());
        let full: ImportChoiceDto = serde_json::from_value(serde_json::json!({
            "picks": [{ "lineNo": 3, "email": "a@example.com" }],
            "updateExisting": true,
            "probe": false,
        }))
        .unwrap();
        assert_eq!(full.probe, Some(false));
        let choice = ImportChoice::from(full);
        assert!(choice.update_existing);
        assert_eq!(choice.picks, Some(vec![ImportPick { line_no: 3, email: "a@example.com".into() }]));
    }

    #[test]
    fn 导入预检行的字段名() {
        use freemail_core::import::{Column, Delimiter};
        use freemail_core::service::{RowKind, RowStatus};
        let row = PreviewRow {
            line_no: 4,
            email: Some("a@example.com".into()),
            kind: Some(RowKind::Password),
            delimiter: Some(Delimiter::FullWidthComma),
            status: RowStatus::Rotated,
            server_id: None,
            server_name: Some("imap.example.com".into()),
            account_id: Some(9),
            first_line: None,
            reason: Some("原因".into()),
            note: Some("备注".into()),
        };
        assert_eq!(
            serde_json::to_value(ImportRowDto::from(row)).unwrap(),
            serde_json::json!({
                "lineNo": 4, "email": "a@example.com", "kind": "password", "delimiter": "fullComma",
                "serverId": null, "serverName": "imap.example.com", "status": "rotated", "accountId": 9,
                "firstLine": null, "reason": "原因", "note": "备注",
            })
        );
        let header = HeaderInfo { line_no: 1, delimiter: Delimiter::Tab, columns: vec![Column::Note, Column::Email, Column::ClientId, Column::Ignored] };
        assert_eq!(
            serde_json::to_value(ImportHeaderDto::from(header)).unwrap(),
            serde_json::json!({ "lineNo": 1, "delimiter": "tab", "columns": ["note", "email", "clientId", "ignored"] })
        );
        let statuses: Vec<_> = [
            RowStatus::New, RowStatus::Changed, RowStatus::Same, RowStatus::Rotated,
            RowStatus::Conflict, RowStatus::Duplicate, RowStatus::Invalid, RowStatus::Unmatched,
        ]
        .map(RowStatus::as_str)
        .to_vec();
        assert_eq!(statuses, ["new", "changed", "same", "rotated", "conflict", "duplicate", "invalid", "unmatched"]);
    }

    #[test]
    fn 编辑账号时不传的凭据表示不改() {
        let edit: AccountEditDto = serde_json::from_value(serde_json::json!({
            "groupId": 2,
            "note": "备注",
            "loginName": null,
            "serverId": null,
            "clientId": "cid",
        }))
        .unwrap();
        let edit = AccountEdit::from(edit);
        assert_eq!(edit.password, None);
        assert_eq!(edit.refresh_token, None);
        assert_eq!(edit.group_id, Some(2));

        let edit: AccountEditDto = serde_json::from_value(serde_json::json!({
            "groupId": null, "note": null, "loginName": null, "serverId": 1, "clientId": null,
            "password": "", "refreshToken": "T",
        }))
        .unwrap();
        // 空串和"不传"是两回事：空串表示清空
        assert_eq!(edit.password.as_deref(), Some(""));
        assert_eq!(edit.refresh_token.as_deref(), Some("T"));
    }

    #[test]
    fn 邮局的字段名() {
        assert_eq!(
            serde_json::to_value(ServerDto::new(server(), 5)).unwrap(),
            serde_json::json!({
                "id": 3,
                "name": "公司邮局",
                "host": "mail.corp.com",
                "port": 993,
                "security": "tls",
                "acceptInvalidCerts": true,
                "domains": ["corp.com"],
                "smtp": { "host": "smtp.corp.com", "port": 587, "security": "starttls" },
                "accountCount": 5,
            })
        );

        let input: ServerInputDto = serde_json::from_value(serde_json::json!({
            "name": "新邮局", "host": "mx.example.com", "port": 993,
            "security": "tls", "acceptInvalidCerts": false,
        }))
        .unwrap();
        let input = MailServerInput::from(input);
        assert_eq!(input.id, None);
        assert!(input.domains.is_empty());
        assert_eq!(input.smtp, None);
        let with_smtp: ServerInputDto = serde_json::from_value(serde_json::json!({
            "name": "自建邮局", "host": "imap.example.test", "port": 993,
            "security": "tls", "acceptInvalidCerts": false,
            "smtp": {"host": "smtp.example.test", "port": 587, "security": "starttls"}
        })).unwrap();
        let smtp = MailServerInput::from(with_smtp).smtp.unwrap();
        assert_eq!((smtp.host.as_str(), smtp.port, smtp.security), ("smtp.example.test", 587, ImapSecurity::StartTls));
    }

    #[test]
    fn 连接测试报告与错误的字段名() {
        let report = ConnTestReport {
            ok: false,
            steps: vec![ConnTestStep {
                stage: Stage::Greeting,
                ok: false,
                elapsed_ms: 12,
                detail: Some("原因".into()),
            }],
            failure: None,
            error: Some("原因".into()),
            folders: vec![],
        };
        assert_eq!(
            serde_json::to_value(ConnTestReportDto::from(report)).unwrap(),
            serde_json::json!({
                "ok": false,
                "steps": [{ "name": "greeting", "ok": false, "ms": 12, "detail": "原因" }],
                "error": "原因",
                "folders": [],
            })
        );

        let error = AppError::from(freemail_core::Error::Auth("密码错误".into()));
        assert_eq!(
            serde_json::to_value(error).unwrap(),
            serde_json::json!({ "code": "auth", "message": "密码错误" })
        );
    }
}
