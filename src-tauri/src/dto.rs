//! 与前端之间传递的数据结构。字段名与 `src/ipc/types.ts` 一一对应。

use freemail_core::imap::check::{ConnTestReport, ConnTestStep};
use freemail_core::imap::conn::Stage;
use freemail_core::imap::presets::ImapPreset;
use freemail_core::import::InvalidLine;
use freemail_core::model::{Account, AccountState, Channel, ImapSecurity, Provider};
use freemail_core::service::{ImapConfigInput, ImportPreview};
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
    pub imap_host: Option<String>,
    pub imap_port: Option<u16>,
    pub imap_security: Option<ImapSecurity>,
    pub client_id: Option<String>,
    pub unread: u32,
    pub created_at: i64,
}

impl AccountDto {
    pub fn new(account: Account, probing: bool) -> Self {
        Self {
            id: account.id,
            email: account.email,
            display_name: account.display_name,
            provider: account.provider,
            channel: account.channel,
            state: account.state,
            probing,
            last_error: account.last_error,
            imap_host: account.imap_host,
            imap_port: account.imap_port,
            imap_security: account.imap_security,
            client_id: account.oauth_client_id,
            // 收信功能完成前没有未读数
            unread: 0,
            created_at: account.created_at,
        }
    }
}

// ---------- 四段式导入 ----------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportInvalidLineDto {
    pub line_no: usize,
    pub reason: String,
    pub preview: String,
}

impl From<InvalidLine> for ImportInvalidLineDto {
    fn from(line: InvalidLine) -> Self {
        Self {
            line_no: line.line_no,
            reason: line.reason,
            preview: line.preview,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreviewDto {
    pub total: usize,
    pub valid: usize,
    pub invalid: Vec<ImportInvalidLineDto>,
    pub duplicates: usize,
    pub existing: usize,
    pub sample: Vec<String>,
}

impl From<ImportPreview> for ImportPreviewDto {
    fn from(preview: ImportPreview) -> Self {
        Self {
            total: preview.total,
            valid: preview.valid,
            invalid: preview.invalid.into_iter().map(Into::into).collect(),
            duplicates: preview.duplicates,
            existing: preview.existing,
            sample: preview.sample,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportRunResultDto {
    pub added: Vec<i64>,
    pub skipped_existing: usize,
    pub invalid: usize,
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

// ---------- 自定义 IMAP ----------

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
    pub host: String,
    pub port: u16,
    pub security: ImapSecurity,
    pub accept_invalid_certs: bool,
}

impl From<ImapConfigDto> for ImapConfigInput {
    fn from(config: ImapConfigDto) -> Self {
        Self {
            email: config.email,
            login_name: config.login_name,
            password: config.password,
            host: config.host,
            port: config.port,
            security: config.security,
            accept_invalid_certs: config.accept_invalid_certs,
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

#[cfg(test)]
mod tests {
    use freemail_core::model::AuthKind;

    use super::*;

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
            imap_host: None,
            imap_port: None,
            imap_security: None,
            tls_accept_invalid: false,
            oauth_client_id: Some("cid".into()),
            oauth_token_endpoint: None,
            state: AccountState::AuthRequired,
            last_error: Some("令牌失效".into()),
            created_at: 1700000000000,
        };
        let json = serde_json::to_value(AccountDto::new(account, true)).unwrap();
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
                "imapHost": null,
                "imapPort": null,
                "imapSecurity": null,
                "clientId": "cid",
                "unread": 0,
                "createdAt": 1700000000000i64,
            })
        );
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

        let options: MsLoginOptions =
            serde_json::from_value(serde_json::json!({ "mode": "graph", "loginHint": "a@b.c" }))
                .unwrap();
        assert!(matches!(options.mode, Some(MsLoginModeDto::Graph)));
        assert_eq!(options.login_hint.as_deref(), Some("a@b.c"));

        // 前端不传任何选项时是一个空对象
        let empty: MsLoginOptions = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(empty.mode.is_none() && empty.login_hint.is_none());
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
