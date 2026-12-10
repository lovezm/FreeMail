//! 面向界面层的操作入口。把存储、授权、探测这些部件组装起来，
//! 界面层（Tauri 外壳）只调用这里的方法。

mod alias;
mod forward;
#[cfg(test)]
mod forward_tests;
mod proxy;
mod receiving;
mod token_status;
#[cfg(test)]
mod token_receive_tests;
pub use receiving::SeenOutcome;
pub use token_status::TokenStatus;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use futures::StreamExt;

use crate::auth::login::PendingLogin;
use crate::auth::microsoft::{self, BUILTIN_CLIENT_ID, LoginMode};
use crate::auth::token::TokenManager;
use crate::error::{Error, Result};
use crate::export::{self, Exported};
use crate::http::{HttpClient, ReqwestClient};
use crate::imap::check::{self, ConnTestReport};
use crate::imap::conn::{ConnFailureKind, ImapAuth, ImapEndpoint};
use crate::imap::presets;
use crate::import::{self, InvalidLine, MicrosoftEntry, Parsed, PasswordEntry};
use crate::model::{
    Account, AccountState, AccountUpdate, Group, ImapSecurity, MailServer, MailServerInput,
    NewAccount, Provider, SecretKind, clean_server_host, domain_of,
};
use crate::probe::{self, ChannelTester, LiveTester, ProbeOutcome, server_endpoint};
use crate::secrets::{Cipher, KeyStore};
use crate::store::Store;

/// 预览里展示的邮箱个数。
const PREVIEW_SAMPLE: usize = 5;
/// 浏览器登录最长等待时间。
const LOGIN_TIMEOUT: Duration = Duration::from_secs(600);

/// 导入时的选项。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImportOptions {
    /// 手动指定的邮局：二段式的行全部使用它。为空则按域名自动匹配
    pub server_id: Option<i64>,
    /// 导入到哪个分组，为空表示不分组
    pub group_id: Option<i64>,
}

/// 预览里"某个邮局将导入多少个账号"。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerCount {
    /// 为空表示这是内置预设，还没有保存成邮局，导入时会自动创建
    pub server_id: Option<i64>,
    pub name: String,
    pub count: usize,
}

/// 预览里"某个域名有多少个账号找不到邮局"。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomainCount {
    pub domain: String,
    pub count: usize,
}

/// 导入前的预览。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportPreview {
    pub total: usize,
    /// 将被导入的账号数：微软账号加上匹配到邮局的密码账号
    pub valid: usize,
    pub microsoft: usize,
    pub servers: Vec<ServerCount>,
    /// 找不到邮局、不会被导入的域名
    pub unmatched: Vec<DomainCount>,
    pub invalid: Vec<InvalidLine>,
    pub duplicates: usize,
    pub existing: usize,
    pub sample: Vec<String>,
}

/// 导入写库的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportInserted {
    pub added: Vec<i64>,
    pub skipped_existing: usize,
    pub invalid: usize,
    /// 因为找不到邮局而没有导入的账号数
    pub unmatched: usize,
}

/// 添加单个自定义账号时用户填写的内容。
#[derive(Debug, Clone)]
pub struct ImapConfigInput {
    pub email: String,
    pub login_name: Option<String>,
    pub password: String,
    /// 选择已有邮局时填它，优先于域名和手填设置；未选择且 host 留空时只匹配已登记域名。
    pub server_id: Option<i64>,
    pub host: String,
    pub port: u16,
    pub security: ImapSecurity,
    pub accept_invalid_certs: bool,
    pub group_id: Option<i64>,
}

/// 编辑账号时提交的内容。分组、备注等字段是整体替换；
/// 密码和刷新令牌为 `None` 表示不改动。
#[derive(Debug, Clone, Default)]
pub struct AccountEdit {
    pub group_id: Option<i64>,
    pub note: Option<String>,
    /// 仅自定义账号
    pub login_name: Option<String>,
    /// 仅自定义账号，必填
    pub server_id: Option<i64>,
    /// 仅微软账号；为空或等于内置应用的标识表示使用内置应用
    pub client_id: Option<String>,
    pub password: Option<String>,
    /// 仅微软账号
    pub refresh_token: Option<String>,
}

/// 账号的凭据明文，供用户在编辑窗口里查看和复制。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountSecrets {
    pub password: Option<String>,
    pub refresh_token: Option<String>,
    /// 微软账号实际使用的应用标识；自定义账号为空
    pub client_id: Option<String>,
}

/// 批量探测时每完成一个账号汇报一次。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeReport {
    pub account_id: i64,
    pub email: String,
    pub outcome: ProbeOutcome,
}

/// 本地 API 设置在 `settings` 表里的名字。
const LOCAL_API_SETTING: &str = "local-api";

pub struct Core {
    store: Arc<Store>,
    tokens: TokenManager,
    mailbox_locks: Mutex<HashMap<i64, Weak<tokio::sync::Mutex<()>>>>,
    /// 各邮箱上次照常对完账（增量或全量）的时刻。自动收取据此决定这一轮是不是只找新邮件。
    /// 只记在内存里：程序重开后第一轮照常对账
    reconciled: Mutex<HashMap<i64, std::time::Instant>>,
    tester: Arc<dyn ChannelTester>,
    http: Arc<dyn HttpClient>,
    /// 有新的转发要发时叫醒外壳的发送任务
    forward_wake: Arc<tokio::sync::Notify>,
    /// 后台处理完一条转发时叫醒外壳，让它通知界面刷新
    forward_updates: Arc<tokio::sync::Notify>,
    /// 同一时间只有一个在发转发（定时兜底和叫醒可能同时到）
    forwarding: tokio::sync::Mutex<()>,
    /// 发往每个聊天机器人的下一条最早什么时候能发（键是目标地址的哈希），见 `pace`
    forward_pace: Mutex<HashMap<u64, tokio::time::Instant>>,
}

impl Core {
    /// 打开数据目录下的数据库，准备好访问网络的各个部件。
    pub fn open(data_dir: &Path, key_store: &dyn KeyStore) -> Result<Self> {
        let cipher = Cipher::load_or_create(key_store)?;
        let store = Arc::new(Store::open(&data_dir.join("freemail.db"), cipher)?);
        let http: Arc<dyn HttpClient> = Arc::new(ReqwestClient::new()?);
        let tester = Arc::new(LiveTester::new(http.clone()));
        Ok(Self::with_parts(store, http, tester))
    }

    /// 用给定的部件组装，测试时用来替换掉网络。
    pub fn with_parts(
        store: Arc<Store>,
        http: Arc<dyn HttpClient>,
        tester: Arc<dyn ChannelTester>,
    ) -> Self {
        Self {
            tokens: TokenManager::new(store.clone(), http.clone()),
            mailbox_locks: Mutex::new(HashMap::new()),
            reconciled: Mutex::new(HashMap::new()),
            store,
            tester,
            http,
            forward_wake: Arc::new(tokio::sync::Notify::new()),
            forward_updates: Arc::new(tokio::sync::Notify::new()),
            forwarding: tokio::sync::Mutex::new(()),
            forward_pace: Mutex::new(HashMap::new()),
        }
    }

    // ---------- 账号 ----------

    pub fn list_accounts(&self) -> Result<Vec<Account>> {
        self.store.list_accounts()
    }

    /// 按邮箱地址找账号，不分大小写。
    pub fn find_account_by_email(&self, email: &str) -> Result<Option<Account>> {
        self.store.find_account_by_email(email)
    }

    // ---------- 本地 API 服务的设置 ----------

    /// 读取本地 API 的设置。第一次读取时生成一把访问密钥并保存，之后每次读到的都是同一把。
    pub fn local_api_settings(&self) -> Result<crate::local_api::LocalApiSettings> {
        let fresh = crate::local_api::LocalApiSettings::fresh;
        match self.store.sealed_setting(LOCAL_API_SETTING) {
            Ok(Some(saved)) => Ok(saved),
            Ok(None) => self.store.init_sealed_setting(LOCAL_API_SETTING, &fresh()?),
            // 换了主密钥，或者这一行坏了：留着也读不出来。换成一份新的默认设置，
            // 服务是关着的，访问密钥也是新的，用户在设置窗口里重新开启即可
            Err(Error::Crypto) => {
                let fresh = fresh()?;
                self.store.save_sealed_setting(LOCAL_API_SETTING, &fresh)?;
                Ok(fresh)
            }
            Err(error) => Err(error),
        }
    }

    /// 检查并保存本地 API 的设置，返回整理后的结果。访问密钥等同于全部邮箱的读取权限，所以加密保存。
    pub fn save_local_api_settings(
        &self,
        settings: crate::local_api::LocalApiSettings,
    ) -> Result<crate::local_api::LocalApiSettings> {
        let settings = settings.validated()?;
        self.store.save_sealed_setting(LOCAL_API_SETTING, &settings)?;
        Ok(settings)
    }

    pub fn get_account(&self, id: i64) -> Result<Account> {
        self.store.get_account(id)
    }

    pub fn set_accounts_note(&self, ids: &[i64], note: Option<&str>) -> Result<usize> {
        self.store.set_accounts_note(ids, note)
    }

    /// 给一批邮箱打开或关掉后台自动收取。
    pub fn set_accounts_auto_receive(&self, ids: &[i64], on: bool) -> Result<usize> {
        self.store.set_accounts_auto_receive(ids, on)
    }

    pub fn remove_accounts(&self, ids: &[i64]) -> Result<usize> {
        let removed = self.store.delete_accounts(ids)?;
        for id in ids {
            self.tokens.forget(*id);
        }
        Ok(removed)
    }

    /// 编辑账号。返回更新后的账号，以及是否需要重新验证登录
    /// （改了凭据、应用标识、登录名或邮局时需要）。
    pub fn edit_account(&self, id: i64, edit: &AccountEdit) -> Result<(Account, bool)> {
        let account = self.store.get_account(id)?;
        let note = non_empty(edit.note.as_deref());

        let (update, mut needs_probe) = match account.provider {
            Provider::Microsoft => {
                let client_id = normalize_client_id(edit.client_id.as_deref())?;
                // 四段式可能显式保存了内置标识。实际应用相同时不要仅因存储表示不同
                // 重置端点、触发联网验证或改写导入来源。
                let changed = !client_id.as_deref().unwrap_or(BUILTIN_CLIENT_ID)
                    .eq_ignore_ascii_case(account.oauth_client_id.as_deref().unwrap_or(BUILTIN_CLIENT_ID));
                let update = AccountUpdate {
                    login_name: None,
                    server_id: None,
                    group_id: edit.group_id,
                    note,
                    oauth_client_id: if changed { client_id } else { account.oauth_client_id.clone() },
                };
                (update, changed)
            }
            Provider::Imap => {
                let server_id = edit
                    .server_id
                    .ok_or_else(|| Error::Invalid("请为这个账号选择一个邮局".into()))?;
                let server = self.store.get_server(server_id)?;
                check_password_imap_host(&server.host)?;
                let login_name = non_empty(edit.login_name.as_deref())
                    .filter(|name| !name.eq_ignore_ascii_case(&account.email));
                let changed =
                    Some(server_id) != account.server_id || login_name != account.login_name;
                let update = AccountUpdate {
                    login_name,
                    server_id: Some(server_id),
                    group_id: edit.group_id,
                    note,
                    oauth_client_id: None,
                };
                (update, changed)
            }
        };

        // 先检查凭据是否合规，再动数据库，避免只改了一半
        let new_password = match (&edit.password, account.provider) {
            (None, _) => None,
            (Some(password), Provider::Imap) if password.is_empty() => {
                return Err(Error::Invalid("密码不能为空".into()));
            }
            (Some(password), _) => Some(password.as_str()),
        };
        let new_token = match (&edit.refresh_token, account.provider) {
            (None, _) | (Some(_), Provider::Imap) => None,
            (Some(token), Provider::Microsoft) => {
                let token = token.trim();
                if token.is_empty() {
                    return Err(Error::Invalid("刷新令牌不能为空".into()));
                }
                if token.contains(char::is_whitespace) {
                    return Err(Error::Invalid(
                        "刷新令牌中间有空白字符，可能是复制时被截断或换行".into(),
                    ));
                }
                Some(token)
            }
        };

        self.store.update_account_with_secrets(id, &update, new_password, new_token)?;
        // 微软账号的密码只是本地存档；仅真正参与认证的变更需要重新验证。
        needs_probe |= new_token.is_some() || (account.provider == Provider::Imap && new_password.is_some());
        if needs_probe {
            // 旧凭据换出来的访问令牌不能再用
            self.tokens.forget(id);
        }
        Ok((self.store.get_account(id)?, needs_probe))
    }

    /// 仅在用户打开本地编辑窗口时读取，不刷新令牌，不连接邮箱。
    pub fn account_secrets(&self, id: i64) -> Result<AccountSecrets> {
        let (account, password, refresh_token) = self.store.account_credentials(id)?;
        Ok(AccountSecrets {
            password,
            refresh_token,
            client_id: (account.provider == Provider::Microsoft).then(|| {
                account
                    .oauth_client_id
                    .unwrap_or_else(|| BUILTIN_CLIENT_ID.to_string())
            }),
        })
    }

    /// 导出账号文本。`ids` 为空表示导出全部。
    pub fn export(&self, ids: Option<&[i64]>) -> Result<Exported> {
        match ids {
            Some(ids) => export::export(&self.store, ids),
            None => {
                let all: Vec<i64> = self.store.list_accounts()?.iter().map(|a| a.id).collect();
                export::export(&self.store, &all)
            }
        }
    }

    // ---------- 分组 ----------

    pub fn list_groups(&self) -> Result<Vec<Group>> {
        self.store.list_groups()
    }

    pub fn create_group(&self, name: &str) -> Result<Group> {
        self.store.create_group(name)
    }

    pub fn rename_group(&self, id: i64, name: &str) -> Result<Group> {
        self.store.rename_group(id, name)
    }

    pub fn delete_group(&self, id: i64) -> Result<()> {
        self.store.delete_group(id)
    }

    pub fn set_accounts_group(&self, ids: &[i64], group_id: Option<i64>) -> Result<usize> {
        self.store.set_accounts_group(ids, group_id)
    }

    // ---------- 邮局 ----------

    /// 全部邮局，以及各自被多少个账号使用。
    pub fn list_servers(&self) -> Result<Vec<(MailServer, usize)>> {
        let usage = self.store.server_usage()?;
        Ok(self
            .store
            .list_servers()?
            .into_iter()
            .map(|server| {
                let count = usage.get(&server.id).copied().unwrap_or(0);
                (server, count)
            })
            .collect())
    }

    /// 新建或修改邮局。修改了连接参数时，返回使用它的账号编号，调用方应当重新验证这些账号。
    pub fn save_server(&self, input: &MailServerInput) -> Result<(MailServer, Vec<i64>)> {
        let before = match input.id {
            Some(id) => Some(server_endpoint(&self.store.get_server(id)?)),
            None => None,
        };
        let saved = self.store.save_server(input)?;
        let affected = match before {
            Some(before) if before != server_endpoint(&saved) => {
                self.store.accounts_by_server(saved.id)?
            }
            _ => Vec::new(),
        };
        Ok((saved, affected))
    }

    pub fn delete_server(&self, id: i64) -> Result<()> {
        self.store.delete_server(id)
    }

    /// 检查一份邮局配置能否连通：只测连接、加密和问候，不需要账号。
    pub async fn test_server(&self, input: &MailServerInput) -> Result<ConnTestReport> {
        let endpoint = validate_endpoint(
            &input.host,
            input.port,
            input.security,
            input.accept_invalid_certs,
        )?;
        Ok(check::run_handshake(&endpoint).await)
    }

    // ---------- 导入 ----------

    fn parse_import(&self, text: &str) -> Result<Parsed> {
        Ok(import::parse_with_aliases(text, &self.store.exact_aliases()?))
    }

    pub fn import_preview(&self, text: &str, options: &ImportOptions) -> Result<ImportPreview> {
        let parsed = self.parse_import(text)?;
        let plan = self.plan_import(&parsed, options)?;
        if let Some(group_id) = options.group_id
            && !self.store.list_groups()?.iter().any(|g| g.id == group_id)
        {
            return Err(Error::Invalid("所选的分组不存在，可能已被删除".into()));
        }

        // 按出现的先后汇总：每个邮局几个、每个未匹配的域名几个
        let mut servers: Vec<ServerCount> = Vec::new();
        let mut unmatched: Vec<DomainCount> = Vec::new();
        for (_, target) in &plan.password {
            match target {
                Target::Saved(server) => {
                    match servers.iter_mut().find(|s| s.server_id == Some(server.id)) {
                        Some(entry) => entry.count += 1,
                        None => servers.push(ServerCount {
                            server_id: Some(server.id),
                            name: server.name.clone(),
                            count: 1,
                        }),
                    }
                }
                Target::Preset { host } => {
                    match servers.iter_mut().find(|s| s.server_id.is_none() && s.name == *host) {
                        Some(entry) => entry.count += 1,
                        None => servers.push(ServerCount {
                            server_id: None,
                            name: host.clone(),
                            count: 1,
                        }),
                    }
                }
                Target::Unmatched { domain } => match unmatched.iter_mut().find(|d| d.domain == *domain) {
                    Some(entry) => entry.count += 1,
                    None => unmatched.push(DomainCount {
                        domain: domain.clone(),
                        count: 1,
                    }),
                },
            }
        }

        let matched: Vec<&str> = plan
            .password
            .iter()
            .filter(|(_, target)| !matches!(target, Target::Unmatched { .. }))
            .map(|(entry, _)| entry.email.as_str())
            .collect();
        Ok(ImportPreview {
            total: parsed.total,
            valid: plan.microsoft.len() + matched.len(),
            microsoft: plan.microsoft.len(),
            servers,
            unmatched,
            duplicates: parsed.duplicates,
            existing: plan.existing,
            sample: plan
                .microsoft
                .iter()
                .map(|entry| entry.email.as_str())
                .chain(matched)
                .take(PREVIEW_SAMPLE)
                .map(str::to_string)
                .collect(),
            invalid: parsed.invalid,
        })
    }

    /// 把文本里的新账号写入数据库。已存在的邮箱跳过，不覆盖；找不到邮局的行不导入。
    /// 新账号的状态是"未探测"，调用方随后应当对返回的编号做通道探测。
    pub fn import_insert(&self, text: &str, options: &ImportOptions) -> Result<ImportInserted> {
        let parsed = self.parse_import(text)?;
        let plan = self.plan_import(&parsed, options)?;

        let mut items: Vec<(NewAccount, Vec<(SecretKind, &str)>)> = Vec::new();
        for entry in &plan.microsoft {
            let mut secrets = vec![(SecretKind::RefreshToken, entry.refresh_token.as_str())];
            // 密码不参与登录，只为导出时原样带回
            if !entry.password.is_empty() {
                secrets.push((SecretKind::Password, entry.password.as_str()));
            }
            items.push((
                NewAccount::microsoft(entry.email.clone(), Some(entry.client_id.clone()))
                    .in_group(options.group_id),
                secrets,
            ));
        }

        let mut unmatched = 0;
        // 同一个内置预设在一次导入里只创建一次邮局
        let mut created: HashMap<String, i64> = HashMap::new();
        for (entry, target) in &plan.password {
            let server_id = match target {
                Target::Saved(server) => server.id,
                Target::Preset { host } => match created.get(host) {
                    Some(id) => *id,
                    None => {
                        let server = self.ensure_server(host, 993, ImapSecurity::Tls, false)?;
                        created.insert(host.clone(), server.id);
                        server.id
                    }
                },
                Target::Unmatched { .. } => {
                    unmatched += 1;
                    continue;
                }
            };
            // 内置预设对应的域名顺带归到这个邮局名下，以后同域名直接命中
            if matches!(target, Target::Preset { .. })
                && let Some(domain) = domain_of(&entry.email)
            {
                self.store.bind_domain_if_free(server_id, &domain)?;
            }
            items.push((
                NewAccount::password(entry.email.clone(), server_id, AccountState::New)
                    .in_group(options.group_id),
                vec![(SecretKind::Password, entry.password.as_str())],
            ));
        }

        Ok(ImportInserted {
            added: self.store.insert_accounts(&items)?,
            skipped_existing: plan.existing,
            invalid: parsed.invalid.len(),
            unmatched,
        })
    }

    /// 决定每一行怎么处理：跳过已存在的，给二段式的行找邮局。
    fn plan_import<'a>(
        &self,
        parsed: &'a Parsed,
        options: &ImportOptions,
    ) -> Result<ImportPlan<'a>> {
        let existing: HashSet<String> = self.store.existing_emails()?;
        let manual = match options.server_id {
            Some(id) => Some(self.store.get_server(id).map_err(|error| match error {
                Error::NotFound => Error::Invalid("所选的邮局不存在，可能已被删除".into()),
                other => other,
            })?),
            None => None,
        };

        let mut plan = ImportPlan::default();
        for entry in &parsed.microsoft {
            if existing.contains(&entry.email.to_lowercase()) {
                plan.existing += 1;
            } else {
                plan.microsoft.push(entry);
            }
        }

        // 同一个域名只查一次
        let mut by_domain: HashMap<String, Target> = HashMap::new();
        for entry in &parsed.password {
            if existing.contains(&entry.email.to_lowercase()) {
                plan.existing += 1;
                continue;
            }
            let target = match &manual {
                Some(server) => Target::Saved(server.clone()),
                None => {
                    // 解析阶段已经确认过地址里有合法的域名
                    let domain = domain_of(&entry.email).unwrap_or_default();
                    match by_domain.get(&domain) {
                        Some(target) => target.clone(),
                        None => {
                            let target = self.match_server(&domain)?;
                            by_domain.insert(domain, target.clone());
                            target
                        }
                    }
                }
            };
            if let Target::Saved(server) = &target {
                check_password_imap_host(&server.host)?;
            }
            plan.password.push((entry, target));
        }
        Ok(plan)
    }

    /// 按域名找邮局：先找用户保存的，再找内置预设。
    fn match_server(&self, domain: &str) -> Result<Target> {
        if let Some(server) = self.store.find_server_by_domain(domain)? {
            return Ok(Target::Saved(server));
        }
        // 已进邮局管理清单的域名以用户当前保存的归属为准，删除或解绑后不回落到旧预设。
        let legacy_preset = if crate::store::is_catalog_domain(domain)? { None } else { presets::known(domain) };
        let Some(preset) = legacy_preset else {
            return Ok(Target::Unmatched {
                domain: domain.to_string(),
            });
        };
        // 预设对应的服务器可能已经保存过，只是这个域名还没挂上去
        Ok(
            match self.store.find_server_by_endpoint(
                &preset.host,
                preset.port,
                preset.security,
                false,
            )? {
                Some(server) => Target::Saved(server),
                None => Target::Preset { host: preset.host },
            },
        )
    }

    /// 找到连接参数相同的邮局；没有就新建一个，名称取服务器地址。
    fn ensure_server(
        &self,
        host: &str,
        port: u16,
        security: ImapSecurity,
        accept_invalid_certs: bool,
    ) -> Result<MailServer> {
        if let Some(server) =
            self.store
                .find_server_by_endpoint(host, port, security, accept_invalid_certs)?
        {
            return Ok(server);
        }

        let host = host.trim().to_ascii_lowercase();
        let base = if port == 993 {
            host.clone()
        } else {
            format!("{host}:{port}")
        };
        // 同名的邮局已经存在（参数不同）时，在名称后面加序号
        let taken: HashSet<String> = self
            .store
            .list_servers()?
            .into_iter()
            .map(|server| server.name.to_lowercase())
            .collect();
        let name = std::iter::once(base.clone())
            .chain((2..).map(|n| format!("{base} ({n})")))
            .find(|candidate| !taken.contains(&candidate.to_lowercase()))
            .expect("序号可以一直加下去，总能找到没用过的名称");

        self.store.save_server(&MailServerInput {
            smtp: None,
            id: None,
            name,
            host,
            port,
            security,
            accept_invalid_certs,
            domains: Vec::new(),
        })
    }

    // ---------- 通道探测 ----------

    /// 探测一个已保存的邮箱。和收信一样走它自己的代理。
    pub async fn probe_account(&self, id: i64) -> Result<ProbeOutcome> {
        let proxy = self.proxy_for(id)?;
        crate::netroute::with_proxy(proxy.as_deref(), async {
            probe::probe_account(&self.store, &self.tokens, self.tester.as_ref(), id).await
        })
        .await
    }

    /// 并发探测多个账号，同时进行的不超过 `concurrency` 个。
    /// 每完成一个调用一次 `on_done`。已被删除的账号直接跳过。
    /// 探测一个账号。探测本身出了错（凭据解不开、该走代理却没有可用的代理）也如实记到账号上，
    /// 不往外报：账号已经存下了，调用方要的是它现在的状态。
    async fn probe_or_record(&self, id: i64) -> ProbeOutcome {
        match self.probe_account(id).await {
            Ok(outcome) => outcome,
            Err(error) => {
                let outcome = ProbeOutcome {
                    channel: None,
                    state: AccountState::Error,
                    error: Some(error.to_string()),
                };
                let _ = self.store.set_probe_result(id, outcome.channel, outcome.state, outcome.error.as_deref());
                outcome
            }
        }
    }

    pub async fn probe_many(
        &self,
        ids: Vec<i64>,
        concurrency: usize,
        mut on_done: impl FnMut(ProbeReport),
    ) {
        let mut reports = futures::stream::iter(ids)
            .map(|id| async move {
                let email = self.store.get_account(id).ok()?.email;
                let outcome = self.probe_or_record(id).await;
                Some(ProbeReport {
                    account_id: id,
                    email,
                    outcome,
                })
            })
            .buffer_unordered(concurrency.max(1));

        while let Some(report) = reports.next().await {
            if let Some(report) = report {
                on_done(report);
            }
        }
    }

    // ---------- 单个自定义账号 ----------

    pub fn imap_preset(&self, email: &str) -> Result<Option<presets::ImapPreset>> {
        if self.store.exact_alias_kind(email)?.is_some() {
            return Ok(None);
        }
        Ok(presets::lookup(email))
    }

    pub async fn test_imap(&self, input: &ImapConfigInput) -> Result<ConnTestReport> {
        let (_, endpoint, auth) = self.validate_imap(input)?;
        self.check_new_imap(input.group_id, &endpoint, &auth).await
    }

    /// 添加前的连接测试。走的代理和这个邮箱保存以后要走的一样。
    async fn check_new_imap(
        &self,
        group_id: Option<i64>,
        endpoint: &ImapEndpoint,
        auth: &ImapAuth,
    ) -> Result<ConnTestReport> {
        let proxy = self.proxy_for_new(group_id)?;
        crate::netroute::with_proxy(proxy.as_deref(), async { Ok(check::run(endpoint, auth).await) }).await
    }

    /// 添加自定义账号。保存前先完整连一次，连不通就不保存。
    ///
    /// 手选或自动匹配到的邮局只作为账号引用，不改域名归属。显式手填端点时才复用或
    /// 创建该端点对应的邮局，并尝试绑定尚无归属的域名。
    pub async fn add_imap(&self, input: &ImapConfigInput) -> Result<Account> {
        let (saved_id, endpoint, auth) = self.validate_imap(input)?;
        let email = input.email.trim();
        if self.store.find_account_by_email(email)?.is_some() {
            return Err(Error::Invalid(format!("账号 {email} 已存在")));
        }

        let report = self.check_new_imap(input.group_id, &endpoint, &auth).await?;
        if !report.ok {
            let message = report.error.unwrap_or_else(|| "连接测试失败".into());
            return Err(match report.failure {
                Some(ConnFailureKind::Auth) => Error::Auth(message),
                Some(ConnFailureKind::Network) => Error::Network(message),
                _ => Error::Protocol(message),
            });
        }

        let (server_id, domain_to_bind) = match saved_id {
            Some(id) => (id, None),
            None => {
                let server = self.ensure_server(
                    &endpoint.host,
                    endpoint.port,
                    endpoint.security,
                    endpoint.accept_invalid_certs,
                )?;
                (server.id, domain_of(email))
            }
        };

        let mut account =
            NewAccount::password(email, server_id, AccountState::Ok).in_group(input.group_id);
        account.login_name = non_empty(input.login_name.as_deref())
            .filter(|name| !name.eq_ignore_ascii_case(email));
        let id = self.store.insert_verified_imap(
            &account, &input.password, &endpoint, domain_to_bind.as_deref(),
        )?;
        self.store.get_account(id)
    }

    /// 检查用户填写的内容，整理成连接参数。
    fn validate_imap(&self, input: &ImapConfigInput) -> Result<(Option<i64>, ImapEndpoint, ImapAuth)> {
        let email = input.email.trim();
        let domain = domain_of(email)
            .filter(|_| import::looks_like_email(email))
            .ok_or_else(|| Error::Invalid("请填写完整的邮箱地址".into()))?;
        self.check_login_address(email, &domain)?;
        if presets::is_microsoft(email) {
            return Err(Error::Invalid(
                "微软邮箱不支持密码登录，请改用\u{201c}微软登录\u{201d}或\u{201c}批量导入\u{201d}".into(),
            ));
        }
        if input.password.is_empty() {
            return Err(Error::Invalid("请填写密码或授权码".into()));
        }

        let saved = match input.server_id {
            Some(id) => Some(self.store.get_server(id).map_err(|error| match error {
                Error::NotFound => Error::Invalid("所选的邮局不存在，可能已被删除".into()),
                other => other,
            })?),
            None if input.host.trim().is_empty() => Some(
                self.store.find_server_by_domain(&domain)?.ok_or_else(||
                    Error::Invalid("没有匹配此域名的邮局，请选择已有邮局或手动填写服务器地址".into())
                )?
            ),
            None => None,
        };
        let endpoint = match &saved {
            Some(server) => server_endpoint(server),
            None => validate_endpoint(
                &input.host,
                input.port,
                input.security,
                input.accept_invalid_certs,
            )?,
        };

        check_password_imap_host(&endpoint.host)?;
        let user = non_empty(input.login_name.as_deref()).unwrap_or_else(|| email.to_string());
        Ok((
            saved.map(|server| server.id),
            endpoint,
            ImapAuth::Password {
                user,
                password: input.password.clone(),
            },
        ))
    }

    /// 苹果转发地址和别名簿里登记的完整地址不能充当密码或微软授权的登录账号。整域登记不拦。
    fn check_login_address(&self, email: &str, domain: &str) -> Result<()> {
        if presets::apple_relay_hint(domain).is_some() {
            return Err(Error::Invalid(presets::apple_hidden_hint().into()));
        }
        if let Some(kind) = self.store.exact_alias_kind(email)? {
            return Err(Error::Invalid(crate::alias::login_hint(kind).into()));
        }
        Ok(())
    }

    // ---------- 微软登录 ----------

    /// 开始一次浏览器登录。返回的对象里有需要打开的地址。
    pub async fn begin_ms_login(
        &self,
        mode: LoginMode,
        login_hint: Option<&str>,
    ) -> Result<PendingLogin> {
        if let Some(email) = login_hint && let Some(domain) = domain_of(email) {
            self.check_login_address(email, &domain)?;
        }
        PendingLogin::begin(BUILTIN_CLIENT_ID, mode, login_hint).await
    }

    /// 等用户在浏览器里完成登录，然后保存账号并探测通道。
    /// 调用方想取消时直接丢弃这个 future 即可，监听的端口会随之关闭。
    pub async fn finish_ms_login(&self, pending: PendingLogin) -> Result<Account> {
        let code = pending.wait_for_code(LOGIN_TIMEOUT).await?;
        let tokens = pending.exchange(self.http.as_ref(), &code).await?;

        let refresh_token = tokens.refresh_token.as_deref().ok_or_else(|| {
            Error::Auth("微软没有返回刷新令牌，无法保持登录".into())
        })?;
        let email = tokens
            .id_token
            .as_deref()
            .and_then(microsoft::email_from_id_token)
            .ok_or_else(|| Error::Auth("无法从登录结果里确定邮箱地址".into()))?;

        if let Some(domain) = domain_of(&email) {
            self.check_login_address(&email, &domain)?;
        }

        let id = match self.store.find_account_by_email(&email)? {
            // 已有的账号重新登录：换成内置应用和新令牌
            Some(existing) => {
                if existing.provider != Provider::Microsoft {
                    return Err(Error::Invalid(format!(
                        "{email} 已经作为自定义 IMAP 账号添加过，请先删除再用微软登录"
                    )));
                }
                self.store.replace_oauth_credentials(existing.id, None, Some(refresh_token))?;
                self.tokens.forget(existing.id);
                existing.id
            }
            None => self.store.insert_account(
                &NewAccount::microsoft(email, None),
                &[(SecretKind::RefreshToken, refresh_token)],
            )?,
        };

        // 账号和令牌已经存下了；探测不成（比如该走代理却没有可用的代理）只记在账号上，
        // 不当成登录失败，否则界面会以为没加上
        self.probe_or_record(id).await;
        self.store.get_account(id)
    }
}

/// 二段式的一行将使用哪个邮局。
#[derive(Debug, Clone)]
enum Target {
    /// 已保存的邮局
    Saved(MailServer),
    /// 内置预设，导入时才保存成邮局
    Preset { host: String },
    /// 找不到，不导入
    Unmatched { domain: String },
}

#[derive(Default)]
struct ImportPlan<'a> {
    microsoft: Vec<&'a MicrosoftEntry>,
    password: Vec<(&'a PasswordEntry, Target)>,
    /// 库里已经存在、将被跳过的账号数
    existing: usize,
}

/// 去掉首尾空白；空串视为没有填。
/// 即使邮箱地址是自有域名，也不要对微软收信端点发起普通密码登录。
fn check_password_imap_host(host: &str) -> Result<()> {
    if host.trim_end_matches('.').eq_ignore_ascii_case(microsoft::IMAP_HOST) {
        return Err(Error::Invalid("微软收信服务器需要微软授权，请使用微软登录或四段式导入".into()));
    }
    Ok(())
}

fn non_empty(text: Option<&str>) -> Option<String> {
    text.map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// 整理用户填写的应用标识：空或等于内置应用的标识都表示使用内置应用。
fn normalize_client_id(client_id: Option<&str>) -> Result<Option<String>> {
    let Some(client_id) = non_empty(client_id).map(|id| id.to_ascii_lowercase()) else {
        return Ok(None);
    };
    if client_id == BUILTIN_CLIENT_ID {
        return Ok(None);
    }
    if !import::is_guid(&client_id) {
        return Err(Error::Invalid(
            "client_id 格式不对，应形如 xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx".into(),
        ));
    }
    Ok(Some(client_id))
}

/// 检查服务器地址和端口。
fn validate_endpoint(
    host: &str,
    port: u16,
    security: ImapSecurity,
    accept_invalid_certs: bool,
) -> Result<ImapEndpoint> {
    let host = clean_server_host(host)?;
    if port == 0 {
        return Err(Error::Invalid("端口号应在 1 到 65535 之间".into()));
    }
    Ok(ImapEndpoint {
        host,
        port,
        security,
        accept_invalid_certs,
    })
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    use super::*;
    use crate::alias::{AliasInput, AliasKind};
    use crate::http::fake::{FakeHttp, json};
    use crate::model::Channel;
    use crate::probe::tests::FakeTester;
    use crate::store::tests::{memory_store, server_input};

    const CID: &str = "9e5f94bc-e8a4-4e73-b8be-63364c29d753";
    const AUTO: ImportOptions = ImportOptions {
        server_id: None,
        group_id: None,
    };

    fn core_with(tester: FakeTester) -> (Core, Arc<Store>, Arc<FakeHttp>) {
        let store = Arc::new(memory_store());
        // 令牌端点一律成功，并轮换出新的刷新令牌
        let http = Arc::new(FakeHttp::new(|_| {
            json(200, r#"{"access_token":"AT","refresh_token":"ROTATED","expires_in":3600}"#)
        }));
        let core = Core::with_parts(store.clone(), http.clone(), Arc::new(tester));
        (core, store, http)
    }

    fn four_part(email: &str, password: &str) -> String {
        format!("{email}----{password}----{CID}----TOKEN-{email}")
    }

    // ---------- 四段式导入 ----------

    #[tokio::test]
    async fn 预览时区分新账号重复和已存在() {
        let (core, store, _) = core_with(FakeTester::default());
        store
            .insert_account(&NewAccount::microsoft("old@outlook.com", None), &[])
            .unwrap();

        let text = [
            four_part("new1@outlook.com", "p"),
            four_part("OLD@outlook.com", "p"),
            four_part("new2@outlook.com", "p"),
            four_part("new1@outlook.com", "p"),
            "坏掉的一行".to_string(),
        ]
        .join("\n");
        let preview = core.import_preview(&text, &AUTO).unwrap();

        assert_eq!(preview.total, 5);
        assert_eq!((preview.valid, preview.microsoft), (2, 2));
        assert_eq!(preview.existing, 1);
        assert_eq!(preview.duplicates, 1);
        assert_eq!(preview.invalid.len(), 1);
        assert_eq!(preview.sample, vec!["new1@outlook.com", "new2@outlook.com"]);
        assert!(preview.servers.is_empty() && preview.unmatched.is_empty());
        // 预览不写库
        assert_eq!(store.list_accounts().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn 导入后保存各自的应用标识令牌和密码() {
        let (core, store, _) = core_with(FakeTester::default());
        let text = format!(
            "{}\n{}",
            four_part("a@outlook.com", "pw-a"),
            four_part("b@hotmail.com", "")
        );
        let inserted = core.import_insert(&text, &AUTO).unwrap();
        assert_eq!(inserted.added.len(), 2);
        assert_eq!((inserted.skipped_existing, inserted.invalid, inserted.unmatched), (0, 0, 0));

        let a = store.get_account(inserted.added[0]).unwrap();
        assert_eq!(a.provider, Provider::Microsoft);
        assert_eq!(a.oauth_client_id.as_deref(), Some(CID));
        assert_eq!((a.channel, a.state), (None, AccountState::New));
        assert_eq!(
            store.get_secret(a.id, SecretKind::RefreshToken).unwrap().as_deref(),
            Some("TOKEN-a@outlook.com")
        );
        assert_eq!(store.get_secret(a.id, SecretKind::Password).unwrap().as_deref(), Some("pw-a"));
        // 没有密码的行不保存空密码
        assert_eq!(store.get_secret(inserted.added[1], SecretKind::Password).unwrap(), None);

        // 再导入一次：全部跳过，不覆盖
        let again = core.import_insert(&text, &AUTO).unwrap();
        assert!(again.added.is_empty());
        assert_eq!(again.skipped_existing, 2);
    }

    // ---------- 二段式导入与邮局匹配 ----------

    const MIXED: &str = "u1@corp.com----p1\n\
                         u2@corp.com----p2\n\
                         u3@qq.com----code\n\
                         u4@foxmail.com----code\n\
                         u5@unknown.net----p5\n\
                         u6@unknown.net----p6\n\
                         u7@partner.org----p7";

    #[tokio::test]
    async fn 按域名自动匹配已保存的邮局和内置预设() {
        let (core, store, _) = core_with(FakeTester::default());
        let initial = store.list_servers().unwrap();
        let qq = store.find_server_by_domain("qq.com").unwrap().unwrap();
        let corp = store.save_server(&server_input("公司邮局", "mail.corp.com", &["corp.com"])).unwrap();
        let text = format!("{MIXED}\n{}", four_part("ms@outlook.com", "p"));

        let preview = core.import_preview(&text, &AUTO).unwrap();
        assert_eq!(preview.total, 8);
        assert_eq!(preview.microsoft, 1);
        // 5 个能导入：1 个微软、2 个公司邮局、2 个共用 QQ 的预设
        assert_eq!(preview.valid, 5);
        assert_eq!(
            preview.servers,
            vec![
                ServerCount { server_id: Some(corp.id), name: "公司邮局".into(), count: 2 },
                ServerCount { server_id: Some(qq.id), name: qq.name.clone(), count: 2 },
            ]
        );
        assert_eq!(
            preview.unmatched,
            vec![
                DomainCount { domain: "unknown.net".into(), count: 2 },
                DomainCount { domain: "partner.org".into(), count: 1 },
            ]
        );
        // 预览不会创建邮局
        assert_eq!(store.list_servers().unwrap().len(), initial.len() + 1);

        let inserted = core.import_insert(&text, &AUTO).unwrap();
        assert_eq!(inserted.added.len(), 5);
        assert_eq!(inserted.unmatched, 3);

        // 两个域名使用同一份初始配置；预览和导入都不会复制邮局。
        assert_eq!(store.list_servers().unwrap().len(), initial.len() + 1);
        assert!(qq.smtp.is_some());

        let by_email = |email: &str| store.find_account_by_email(email).unwrap().unwrap();
        let u1 = by_email("u1@corp.com");
        assert_eq!((u1.provider, u1.server_id), (Provider::Imap, Some(corp.id)));
        assert_eq!((u1.channel, u1.state), (Some(Channel::Imap), AccountState::New));
        assert_eq!(store.get_secret(u1.id, SecretKind::Password).unwrap().as_deref(), Some("p1"));
        assert_eq!(by_email("u3@qq.com").server_id, Some(qq.id));
        assert_eq!(by_email("u4@foxmail.com").server_id, Some(qq.id));
        assert!(store.find_account_by_email("u5@unknown.net").unwrap().is_none());

        // 下次再导入 QQ 邮箱，直接命中刚才保存的邮局
        let next = core.import_preview("u9@qq.com----code", &AUTO).unwrap();
        assert_eq!(next.servers, vec![ServerCount { server_id: Some(qq.id), name: qq.name, count: 1 }]);
    }

    #[tokio::test]
    async fn 默认邮局解绑或删除后不会通过旧预设重新匹配() {
        let (core, store, _) = core_with(FakeTester::default());
        let qq = store.find_server_by_domain("qq.com").unwrap().unwrap();
        let mut edit = server_input(&qq.name, &qq.host, &["qq.com"]);
        edit.id = Some(qq.id);
        edit.smtp = qq.smtp;
        core.save_server(&edit).unwrap();
        assert_eq!(core.import_preview("u@foxmail.com----test", &AUTO).unwrap().valid, 0);
        core.delete_server(qq.id).unwrap();
        let result = core.import_insert("u@qq.com----test", &AUTO).unwrap();
        assert_eq!(result.unmatched, 1);
        assert!(result.added.is_empty());
        assert!(store.find_server_by_domain("qq.com").unwrap().is_none());
    }

    #[tokio::test]
    async fn 微软预设只做端点配置而不接收密码登录() {
        let (core, store, _) = core_with(FakeTester::default());
        let ms = store.find_server_by_domain("hotmail.com").unwrap().unwrap();
        for domain in &ms.domains {
            assert!(presets::is_microsoft(&format!("user@{domain}")));
        }
        let options = ImportOptions { server_id: Some(ms.id), group_id: None };
        let mut input = imap_input(993);
        input.email = "user@another.example".into();
        input.server_id = Some(ms.id);
        assert!(matches!(core.validate_imap(&input), Err(Error::Invalid(m)) if m.contains("微软授权")));
        assert!(matches!(core.import_insert("user@another.example----test", &options),
            Err(Error::Invalid(m)) if m.contains("微软授权")));
        assert!(store.list_accounts().unwrap().is_empty());
        let preview = core.import_preview(&four_part("user@hotmail.com", ""), &options).unwrap();
        assert_eq!((preview.microsoft, preview.valid), (1, 1));
    }

    #[tokio::test]
    async fn 手动指定邮局时所有二段式的行都用它() {
        let (core, store, _) = core_with(FakeTester::default());
        let initial = store.list_servers().unwrap();
        store.save_server(&server_input("公司邮局", "mail.corp.com", &["corp.com"])).unwrap();
        let shared = store.save_server(&server_input("共用邮局", "mx.shared.com", &[])).unwrap();
        let manual = ImportOptions { server_id: Some(shared.id), group_id: None };

        let preview = core.import_preview(MIXED, &manual).unwrap();
        assert_eq!(preview.valid, 7);
        assert_eq!(
            preview.servers,
            vec![ServerCount { server_id: Some(shared.id), name: "共用邮局".into(), count: 7 }]
        );
        assert!(preview.unmatched.is_empty());

        let inserted = core.import_insert(MIXED, &manual).unwrap();
        assert_eq!((inserted.added.len(), inserted.unmatched), (7, 0));
        assert!(store.list_accounts().unwrap().iter().all(|a| a.server_id == Some(shared.id)));
        // 手动指定不会改变域名的归属，也不会凭空多出邮局
        assert_eq!(store.list_servers().unwrap().len(), initial.len() + 2);
        assert_eq!(store.find_server_by_domain("unknown.net").unwrap(), None);
        assert_eq!(store.find_server_by_domain("corp.com").unwrap().unwrap().name, "公司邮局");
    }

    #[tokio::test]
    async fn 导入到指定分组() {
        let (core, store, _) = core_with(FakeTester::default());
        let server = store.save_server(&server_input("公司邮局", "mail.corp.com", &["corp.com"])).unwrap();
        let group = core.create_group("新号").unwrap();
        let options = ImportOptions { server_id: None, group_id: Some(group.id) };

        let text = format!("u1@corp.com----p1\n{}", four_part("ms@outlook.com", "p"));
        let inserted = core.import_insert(&text, &options).unwrap();
        assert_eq!(inserted.added.len(), 2);
        assert!(store.list_accounts().unwrap().iter().all(|a| a.group_id == Some(group.id)));
        assert_eq!(store.find_account_by_email("u1@corp.com").unwrap().unwrap().server_id, Some(server.id));
    }

    #[tokio::test]
    async fn 指定的邮局或分组不存在时拒绝导入() {
        let (core, store, _) = core_with(FakeTester::default());
        let bad_server = ImportOptions { server_id: Some(999), group_id: None };
        let error = core.import_preview("u@corp.com----p", &bad_server).unwrap_err();
        assert!(matches!(&error, Error::Invalid(m) if m.contains("邮局不存在")), "{error}");
        assert!(core.import_insert("u@corp.com----p", &bad_server).is_err());

        let bad_group = ImportOptions { server_id: None, group_id: Some(999) };
        let error = core.import_preview(&four_part("a@outlook.com", "p"), &bad_group).unwrap_err();
        assert!(matches!(&error, Error::Invalid(m) if m.contains("分组不存在")), "{error}");
        assert!(core.import_insert(&four_part("a@outlook.com", "p"), &bad_group).is_err());
        assert!(store.list_accounts().unwrap().is_empty());
    }

    #[tokio::test]
    async fn 预设的服务器已保存但域名没挂上时复用它() {
        let (core, store, _) = core_with(FakeTester::default());
        let initial = store.list_servers().unwrap();
        let existing = store.save_server(&server_input("我的新浪邮局", "imap.sina.com", &[])).unwrap();

        let preview = core.import_preview("u@sina.com----code", &AUTO).unwrap();
        assert_eq!(preview.servers[0].server_id, Some(existing.id));
        core.import_insert("u@sina.com----code", &AUTO).unwrap();
        assert_eq!(store.list_servers().unwrap().len(), initial.len() + 1);
    }

    // ---------- 探测 ----------

    #[tokio::test]
    async fn 批量探测逐个汇报并写回结果() {
        let (core, store, _) = core_with(FakeTester::default());
        let text: Vec<_> = (0..7).map(|i| four_part(&format!("u{i}@outlook.com"), "p")).collect();
        let ids = core.import_insert(&text.join("\n"), &AUTO).unwrap().added;

        let mut reports = Vec::new();
        // 混入一个不存在的编号，应当被跳过
        let mut targets = ids.clone();
        targets.push(9999);
        core.probe_many(targets, 3, |report| reports.push(report)).await;

        assert_eq!(reports.len(), 7);
        assert!(reports.iter().all(|r| r.outcome == ProbeOutcome {
            channel: Some(Channel::Imap),
            state: AccountState::Ok,
            error: None
        }));
        for account in store.list_accounts().unwrap() {
            assert_eq!(account.channel, Some(Channel::Imap));
            // 探测过程中轮换出的令牌已保存
            assert_eq!(
                store.get_secret(account.id, SecretKind::RefreshToken).unwrap().as_deref(),
                Some("ROTATED")
            );
        }
    }

    #[tokio::test]
    async fn 删除账号后不再保留它的令牌缓存() {
        let (core, _, http) = core_with(FakeTester::default());
        let id = core.import_insert(&four_part("a@outlook.com", "p"), &AUTO).unwrap().added[0];
        core.probe_account(id).await.unwrap();
        let before = http.calls().len();

        assert_eq!(core.remove_accounts(&[id]).unwrap(), 1);
        assert!(matches!(core.get_account(id), Err(Error::NotFound)));
        assert!(matches!(core.probe_account(id).await, Err(Error::NotFound)));
        assert_eq!(http.calls().len(), before);
    }

    // ---------- 编辑、查看凭据、导出 ----------

    #[test]
    fn 编辑器离线查看和仅改备注不会提交打开时的旧令牌() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("freemail-editor-{:016x}", getrandom::u64().unwrap()));
        let keys = crate::secrets::MemoryKeyStore::default();
        let open = || -> Result<_> {
            let store = Arc::new(Store::open(&dir.join("fixture.db"), Cipher::load_or_create(&keys)?)?);
            let no_http = Arc::new(FakeHttp::new(|_| panic!("本地操作不应发送 HTTP 请求")));
            let tester = Arc::new(FakeTester::default());
            Ok((Core::with_parts(store.clone(), no_http.clone(), tester.clone()), store, tester))
        };
        let (ms, imap) = {
            let (core, store, tester) = open()?;
            let ms = store.insert_account(
                &NewAccount::microsoft("one@example.invalid", None),
                &[(SecretKind::RefreshToken, "fixture-opened")],
            )?;
            let office = store.save_server(&server_input("本地示例", "imap.example.invalid", &[]))?;
            let imap = store.insert_account(
                &NewAccount::password("two@example.invalid", office.id, AccountState::Ok),
                &[(SecretKind::Password, "fixture-imap-password")],
            )?;
            let shown = core.account_secrets(ms)?;
            assert!(shown.password.is_none());
            assert_eq!(shown.client_id.as_deref(), Some(BUILTIN_CLIENT_ID));
            assert_eq!(shown.refresh_token.as_deref(), Some("fixture-opened"));
            let local = core.account_secrets(imap)?;
            assert_eq!(local.password.as_deref(), Some("fixture-imap-password"));
            assert!(local.client_id.is_none() && local.refresh_token.is_none());

            // 四段导入也可能直接存下内置 ID，只改备注不会触发探测或清掉早已验证的端点。
            let explicit = store.insert_account(
                &NewAccount::microsoft("imported@example.invalid", Some(BUILTIN_CLIENT_ID.to_owned())),
                &[(SecretKind::RefreshToken, "fixture-explicit")],
            )?;
            store.set_token_endpoint(explicit, microsoft::TOKEN_URL_LIVE)?;
            let (a, needs_probe) = core.edit_account(explicit, &AccountEdit {
                client_id: Some(BUILTIN_CLIENT_ID.to_owned()), note: Some("备注".into()), ..Default::default()
            })?;
            assert!(!needs_probe);
            assert_eq!(a.oauth_token_endpoint.as_deref(), Some(microsoft::TOKEN_URL_LIVE));

            // 用户阅读期间后台已经轮换。仅改备注，不得把打开时展示的值写回。
            store.commit_refresh(&core.get_account(ms)?, "fixture-opened", Some("fixture-rotated"), microsoft::TOKEN_URL_CONSUMERS)?;
            let (a, needs_probe) = core.edit_account(ms, &AccountEdit {
                note: Some("仅整理本地备注".into()),
                client_id: shown.client_id,
                ..Default::default()
            })?;
            assert!(a.oauth_client_id.is_none() && !needs_probe);
            assert_eq!(core.account_secrets(ms)?.refresh_token.as_deref(), Some("fixture-rotated"));
            let (_, needs_probe) = core.edit_account(ms, &AccountEdit {
                client_id: Some(CID.into()),
                password: Some("fixture-saved-password".into()),
                ..Default::default()
            })?;
            assert!(needs_probe);
            assert!(tester.imap_calls.lock().unwrap().is_empty());
            assert!(tester.graph_calls.lock().unwrap().is_empty());
            (ms, imap)
        };
        {
            let (core, _, _) = open()?;
            let reopened = core.account_secrets(ms)?;
            assert_eq!(reopened.password.as_deref(), Some("fixture-saved-password"));
            assert_eq!(reopened.refresh_token.as_deref(), Some("fixture-rotated"));
            assert_eq!(reopened.client_id.as_deref(), Some(CID));
            let (_, needs_probe) = core.edit_account(ms, &AccountEdit {
                client_id: Some(CID.into()),
                password: Some(String::new()),
                ..Default::default()
            })?;
            assert!(!needs_probe);
            assert!(core.account_secrets(ms)?.password.is_none());
            assert_eq!(core.account_secrets(imap)?.password.as_deref(), Some("fixture-imap-password"));
        }
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn 编辑器禁止把普通密码账号改到微软授权端点() -> Result<()> {
        let (core, store, http) = core_with(FakeTester::default());
        let server = store.save_server(&server_input("测试", "imap.example.invalid", &[]))?;
        let id = store.insert_account(
            &NewAccount::password("two@example.invalid", server.id, AccountState::Ok),
            &[(SecretKind::Password, "fixture-imap-password")],
        )?;
        let microsoft = store.find_server_by_domain("hotmail.com")?.unwrap();
        let error = core.edit_account(id, &AccountEdit {
            server_id: Some(microsoft.id),
            password: Some("not-applied".into()),
            ..Default::default()
        }).unwrap_err();
        assert!(matches!(error, Error::Invalid(ref hint) if hint.contains("微软授权")));
        assert_eq!(core.get_account(id)?.server_id, Some(server.id));
        assert_eq!(core.account_secrets(id)?.password.as_deref(), Some("fixture-imap-password"));
        assert!(http.calls().is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn 编辑微软账号的凭据后需要重新验证() {
        let (core, store, http) = core_with(FakeTester::default());
        let id = core.import_insert(&four_part("a@outlook.com", "old-pw"), &AUTO).unwrap().added[0];
        core.probe_account(id).await.unwrap();
        let group = core.create_group("主力").unwrap();

        // 只改分组和备注：不需要重新验证
        let unchanged = AccountEdit {
            group_id: Some(group.id),
            note: Some("  常用  ".into()),
            client_id: Some(CID.to_uppercase()),
            ..Default::default()
        };
        let (account, needs_probe) = core.edit_account(id, &unchanged).unwrap();
        assert!(!needs_probe);
        assert_eq!((account.group_id, account.note.as_deref()), (Some(group.id), Some("常用")));
        assert_eq!(account.oauth_client_id.as_deref(), Some(CID));

        // 换了令牌：需要重新验证，而且之前缓存的访问令牌作废
        let calls_before = http.calls().len();
        let new_token = AccountEdit {
            group_id: Some(group.id),
            client_id: Some(CID.into()),
            refresh_token: Some(" NEW-TOKEN ".into()),
            password: Some("new-pw".into()),
            ..Default::default()
        };
        let (_, needs_probe) = core.edit_account(id, &new_token).unwrap();
        assert!(needs_probe);
        assert_eq!(store.get_secret(id, SecretKind::Password).unwrap().as_deref(), Some("new-pw"));
        core.probe_account(id).await.unwrap();
        let refresh = &http.calls()[calls_before];
        assert_eq!(refresh.form["refresh_token"], "NEW-TOKEN");

        // 把应用标识清空：改用内置应用
        let builtin = AccountEdit { client_id: Some("  ".into()), ..Default::default() };
        let (account, needs_probe) = core.edit_account(id, &builtin).unwrap();
        assert!(needs_probe);
        assert_eq!(account.oauth_client_id, None);
        // 备注没有再传，就是清空
        assert_eq!((account.note, account.group_id), (None, None));
    }

    #[tokio::test]
    async fn 编辑时拒绝不合规的内容且不留下改了一半的数据() {
        let (core, store, _) = core_with(FakeTester::default());
        let id = core.import_insert(&four_part("a@outlook.com", "pw"), &AUTO).unwrap().added[0];
        let before = store.get_account(id).unwrap();

        let cases = [
            ("client_id 格式", AccountEdit { client_id: Some("not-a-guid".into()), ..Default::default() }),
            ("刷新令牌不能为空", AccountEdit { client_id: Some(CID.into()), refresh_token: Some("  ".into()), ..Default::default() }),
            ("空白字符", AccountEdit { client_id: Some(CID.into()), refresh_token: Some("TO KEN".into()), note: Some("x".into()), ..Default::default() }),
        ];
        for (expected, edit) in cases {
            let error = core.edit_account(id, &edit).unwrap_err();
            assert!(matches!(&error, Error::Invalid(m) if m.contains(expected)), "{error}");
        }
        assert_eq!(store.get_account(id).unwrap(), before);
        assert_eq!(
            store.get_secret(id, SecretKind::RefreshToken).unwrap().as_deref(),
            Some("TOKEN-a@outlook.com")
        );
        assert!(matches!(core.edit_account(999, &AccountEdit::default()), Err(Error::NotFound)));
    }

    #[tokio::test]
    async fn 编辑自定义账号的邮局登录名和密码() {
        let (core, store, _) = core_with(FakeTester::default());
        let a = store.save_server(&server_input("甲", "a.corp.com", &["corp.com"])).unwrap();
        let b = store.save_server(&server_input("乙", "b.corp.com", &[])).unwrap();
        let id = core.import_insert("me@corp.com----pw", &AUTO).unwrap().added[0];

        // 什么都没变
        let same = AccountEdit { server_id: Some(a.id), ..Default::default() };
        assert!(!core.edit_account(id, &same).unwrap().1);
        // 登录名填成邮箱本身等于没填
        let same_login = AccountEdit { server_id: Some(a.id), login_name: Some("ME@corp.com".into()), ..Default::default() };
        let (account, needs_probe) = core.edit_account(id, &same_login).unwrap();
        assert!(!needs_probe);
        assert_eq!(account.login_name, None);

        let moved = AccountEdit {
            server_id: Some(b.id),
            login_name: Some("me".into()),
            password: Some("new-pw".into()),
            ..Default::default()
        };
        let (account, needs_probe) = core.edit_account(id, &moved).unwrap();
        assert!(needs_probe);
        assert_eq!((account.server_id, account.login_name.as_deref()), (Some(b.id), Some("me")));
        assert_eq!(store.get_secret(id, SecretKind::Password).unwrap().as_deref(), Some("new-pw"));

        let no_server = AccountEdit::default();
        assert!(matches!(core.edit_account(id, &no_server), Err(Error::Invalid(m)) if m.contains("邮局")));
        let empty_password = AccountEdit { server_id: Some(b.id), password: Some("".into()), ..Default::default() };
        assert!(matches!(core.edit_account(id, &empty_password), Err(Error::Invalid(m)) if m.contains("密码")));
        assert_eq!(store.get_secret(id, SecretKind::Password).unwrap().as_deref(), Some("new-pw"));
    }

    #[tokio::test]
    async fn 查看凭据与导出() {
        let (core, store, _) = core_with(FakeTester::default());
        store.save_server(&server_input("公司邮局", "mail.corp.com", &["corp.com"])).unwrap();
        let text = format!("{}\nme@corp.com----pw-me", four_part("a@outlook.com", "pw-a"));
        let ids = core.import_insert(&text, &AUTO).unwrap().added;

        assert_eq!(
            core.account_secrets(ids[0]).unwrap(),
            AccountSecrets {
                password: Some("pw-a".into()),
                refresh_token: Some("TOKEN-a@outlook.com".into()),
                client_id: Some(CID.into()),
            }
        );
        assert_eq!(
            core.account_secrets(ids[1]).unwrap(),
            AccountSecrets { password: Some("pw-me".into()), refresh_token: None, client_id: None }
        );
        assert!(matches!(core.account_secrets(999), Err(Error::NotFound)));

        // 探测后令牌轮换了，导出的是新的
        core.probe_account(ids[0]).await.unwrap();
        let all = core.export(None).unwrap();
        assert_eq!(all.exported, 2);
        assert_eq!(
            all.text,
            format!("a@outlook.com----pw-a----{CID}----ROTATED\nme@corp.com----pw-me\n")
        );
        let one = core.export(Some(&ids[1..])).unwrap();
        assert_eq!(one.text, "me@corp.com----pw-me\n");
    }

    // ---------- 邮局 ----------

    #[tokio::test]
    async fn 修改邮局的连接参数后返回需要重新验证的账号() {
        let (core, store, _) = core_with(FakeTester::default());
        let initial = store.list_servers().unwrap();
        let (server, affected) = core.save_server(&server_input("公司邮局", "mail.corp.com", &["corp.com"])).unwrap();
        assert!(affected.is_empty());
        let ids = core.import_insert("a@corp.com----p\nb@corp.com----p", &AUTO).unwrap().added;
        assert!(core.list_servers().unwrap().contains(&(server.clone(), 2)));

        // 只改名称和域名：账号不受影响
        let mut rename = server_input("总部邮局", "mail.corp.com", &["corp.com", "corp.cn"]);
        rename.id = Some(server.id);
        assert!(core.save_server(&rename).unwrap().1.is_empty());

        // 仅添加或修改发信参数，不应重测收信账号。
        rename.smtp = Some(crate::model::SmtpEndpoint { host: "smtp.corp.com".into(), port: 465, security: ImapSecurity::Tls });
        assert!(core.save_server(&rename).unwrap().1.is_empty());

        // 改了地址：两个账号都要重新验证
        let mut moved = server_input("总部邮局", "mail2.corp.com", &["corp.com", "corp.cn"]);
        moved.id = Some(server.id);
        assert_eq!(core.save_server(&moved).unwrap().1, ids);

        assert!(core.delete_server(server.id).is_err());
        core.remove_accounts(&ids).unwrap();
        core.delete_server(server.id).unwrap();
        assert_eq!(store.list_servers().unwrap(), initial);
    }

    #[tokio::test]
    async fn 测试邮局连通性不需要账号() {
        let (core, _, _) = core_with(FakeTester::default());
        let port = imap_server(true).await;
        let mut input = server_input("本机", "127.0.0.1", &[]);
        input.port = port;
        input.security = ImapSecurity::None;
        assert!(core.test_server(&input).await.unwrap().ok);

        input.host = " ".into();
        assert!(matches!(core.test_server(&input).await, Err(Error::Invalid(_))));
    }

    // ---------- 微软登录 ----------

    /// 令牌端点的假应答：身份令牌里带着登录的邮箱。
    fn login_http(email: &str) -> Arc<FakeHttp> {
        use base64::Engine;
        let encode = |text: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(text);
        let id_token = format!(
            "{}.{}.sig",
            encode("{}"),
            encode(&format!(r#"{{"email":"{email}"}}"#))
        );
        let body = format!(
            r#"{{"access_token":"AT","refresh_token":"RT-LOGIN","expires_in":3600,"id_token":"{id_token}"}}"#
        );
        Arc::new(FakeHttp::new(move |_| json(200, &body)))
    }

    /// 模拟用户在浏览器里登录完成后被跳回本机。
    async fn browser_redirect(auth_url: String) {
        use tokio::io::AsyncReadExt;
        let query: std::collections::HashMap<_, _> = url::Url::parse(&auth_url)
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect();
        let port = url::Url::parse(&query["redirect_uri"]).unwrap().port().unwrap();
        let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let request = format!("GET /?code=CODE&state={} HTTP/1.1\r\n\r\n", query["state"]);
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut page = String::new();
        socket.read_to_string(&mut page).await.unwrap();
        assert!(page.contains("登录完成"));
    }

    #[tokio::test]
    async fn 浏览器登录完成后保存账号并探测通道() {
        let store = Arc::new(memory_store());
        let http = login_http("New@Outlook.com");
        let core = Core::with_parts(store.clone(), http.clone(), Arc::new(FakeTester::default()));

        let pending = core.begin_ms_login(LoginMode::Imap, None).await.unwrap();
        let auth_url = pending.auth_url.clone();
        let (account, ()) = tokio::join!(core.finish_ms_login(pending), browser_redirect(auth_url));
        let account = account.unwrap();

        assert_eq!(account.email, "New@Outlook.com");
        assert_eq!(account.provider, Provider::Microsoft);
        // 用内置应用登录的账号不单独记录应用标识
        assert_eq!(account.oauth_client_id, None);
        assert_eq!((account.channel, account.state), (Some(Channel::Imap), AccountState::Ok));
        assert_eq!(
            store.get_secret(account.id, SecretKind::RefreshToken).unwrap().as_deref(),
            Some("RT-LOGIN")
        );

        let calls = http.calls();
        assert_eq!(calls[0].form["grant_type"], "authorization_code");
        assert_eq!(calls[0].form["code"], "CODE");
        assert_eq!(calls[0].form["client_id"], BUILTIN_CLIENT_ID);
    }

    #[tokio::test]
    async fn 已导入的账号重新登录后改用内置应用() {
        let store = Arc::new(memory_store());
        let http = login_http("a@outlook.com");
        let core = Core::with_parts(store.clone(), http.clone(), Arc::new(FakeTester::default()));
        let id = core.import_insert(&four_part("a@outlook.com", "p"), &AUTO).unwrap().added[0];
        store
            .set_probe_result(id, None, AccountState::AuthRequired, Some("令牌失效"))
            .unwrap();

        let pending = core
            .begin_ms_login(LoginMode::Graph, Some("a@outlook.com"))
            .await
            .unwrap();
        let auth_url = pending.auth_url.clone();
        let (account, ()) = tokio::join!(core.finish_ms_login(pending), browser_redirect(auth_url));
        let account = account.unwrap();

        // 还是同一个账号，没有新增
        assert_eq!(account.id, id);
        assert_eq!(store.list_accounts().unwrap().len(), 1);
        assert_eq!(account.oauth_client_id, None);
        assert_eq!(account.state, AccountState::Ok);
        assert_eq!(account.last_error, None);
        // 之后刷新令牌用的是内置应用和新令牌
        let refresh = http
            .calls()
            .into_iter()
            .find(|call| call.form["grant_type"] == "refresh_token")
            .unwrap();
        assert_eq!(refresh.form["client_id"], BUILTIN_CLIENT_ID);
        assert_eq!(refresh.form["refresh_token"], "RT-LOGIN");
    }

    #[tokio::test]
    async fn 登录的邮箱已是自定义账号时拒绝并保持原样() {
        let store = Arc::new(memory_store());
        let http = login_http("me@example.com");
        let core = Core::with_parts(store.clone(), http, Arc::new(FakeTester::default()));
        let port = imap_server(true).await;
        let existing = core.add_imap(&imap_input(port)).await.unwrap();

        let pending = core.begin_ms_login(LoginMode::Imap, None).await.unwrap();
        let auth_url = pending.auth_url.clone();
        let (result, ()) = tokio::join!(core.finish_ms_login(pending), browser_redirect(auth_url));

        assert!(matches!(result, Err(Error::Invalid(m)) if m.contains("自定义 IMAP")));
        assert_eq!(store.get_account(existing.id).unwrap(), existing);
    }

    // ---------- 单个自定义账号 ----------

    fn imap_input(port: u16) -> ImapConfigInput {
        ImapConfigInput {
            email: " me@example.com ".into(),
            login_name: Some("me@example.com".into()),
            password: "pw".into(),
            server_id: None,
            host: " 127.0.0.1 ".into(),
            port,
            security: ImapSecurity::None,
            accept_invalid_certs: false,
            group_id: None,
        }
    }

    /// 最小的 IMAP 服务器，可以服务多个连接。
    async fn imap_server(accept_login: bool) -> u16 {
        imap_server_observing(accept_login, |_| {}).await
    }

    async fn imap_server_observing(accept_login: bool, on_login: impl Fn(&str) + Send + Sync + 'static) -> u16 {
        let on_login = Arc::new(on_login);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let on_login = on_login.clone();
                tokio::spawn(async move {
                    let (read, mut write) = socket.into_split();
                    let mut lines = BufReader::new(read).lines();
                    write.write_all(b"* OK ready\r\n").await.ok();
                    while let Ok(Some(line)) = lines.next_line().await {
                        let (tag, command) = line.split_once(' ').unwrap();
                        if command.starts_with("LOGIN ") {
                            on_login(command);
                        }
                        let reply = if command.starts_with("LOGIN") && !accept_login {
                            format!("{tag} NO wrong password\r\n")
                        } else if command.starts_with("CAPABILITY") {
                            format!("* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n")
                        } else if command.starts_with("LIST") {
                            format!("* LIST () \"/\" \"INBOX\"\r\n{tag} OK\r\n")
                        } else {
                            format!("{tag} OK\r\n")
                        };
                        if write.write_all(reply.as_bytes()).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });
        port
    }

    #[tokio::test]
    async fn 连接通过后保存账号并把服务器存成邮局() {
        let (core, store, _) = core_with(FakeTester::default());
        let initial = store.list_servers().unwrap();
        let port = imap_server(true).await;

        let report = core.test_imap(&imap_input(port)).await.unwrap();
        assert!(report.ok, "{report:?}");
        // 只是测试，不保存任何东西
        assert!(store.list_accounts().unwrap().is_empty());
        assert_eq!(store.list_servers().unwrap(), initial);

        let account = core.add_imap(&imap_input(port)).await.unwrap();
        assert_eq!(account.email, "me@example.com");
        assert_eq!(account.provider, Provider::Imap);
        assert_eq!((account.channel, account.state), (Some(Channel::Imap), AccountState::Ok));
        // 登录名和邮箱相同时不单独保存
        assert_eq!(account.login_name, None);
        assert_eq!(
            store.get_secret(account.id, SecretKind::Password).unwrap().as_deref(),
            Some("pw")
        );

        // 填写的服务器被存成了邮局，这个邮箱的域名归到它名下
        let server = store.get_server(account.server_id.unwrap()).unwrap();
        assert_eq!(server.name, format!("127.0.0.1:{port}"));
        assert_eq!((server.host.as_str(), server.port, server.security), ("127.0.0.1", port, ImapSecurity::None));
        assert_eq!(server.domains, vec!["example.com"]);

        let error = core.add_imap(&imap_input(port)).await.unwrap_err();
        assert!(matches!(error, Error::Invalid(m) if m.contains("已存在")));

        // 同一台服务器再加一个账号：复用邮局，不重复保存
        let mut second = imap_input(port);
        second.email = "you@example.com".into();
        second.login_name = Some("you".into());
        let second = core.add_imap(&second).await.unwrap();
        assert_eq!(second.server_id, account.server_id);
        assert_eq!(second.login_name.as_deref(), Some("you"));
        assert_eq!(store.list_servers().unwrap().len(), initial.len() + 1);
    }

    #[tokio::test]
    async fn 已登记的苹果隐藏地址不会作为登录账号而普通主邮箱仍匹配() {
        let (core, store, _)=core_with(FakeTester::default());
        let target=store.insert_account(&NewAccount::microsoft("inbox@example.test",None),&[]).unwrap();
        core.alias_save(&AliasInput { address: "hidden@icloud.com".into(), account_id: target, kind: AliasKind::Apple, note: None }, false).unwrap();
        let mut input=imap_input(1);
        input.email="Hidden@iCloud.com".into();
        assert!(core.imap_preset(&input.email).unwrap().is_none());
        assert!(matches!(core.begin_ms_login(LoginMode::Imap,Some(&input.email)).await,Err(Error::Invalid(s)) if s.contains("转发")));
        assert_eq!(core.imap_preset("primary@icloud.com").unwrap().unwrap().host,"imap.mail.me.com");
        assert!(matches!(core.test_imap(&input).await,Err(Error::Invalid(s)) if s.contains("转发")));
        assert!(matches!(core.add_imap(&input).await,Err(Error::Invalid(s)) if s.contains("转发")));
        for text in ["Hidden@iCloud.com----test".to_string(),four_part("Hidden@iCloud.com","test")] {
            let p=core.import_preview(&text,&AUTO).unwrap();
            assert_eq!(p.valid,0); assert_eq!(p.invalid.len(),1);
            let r=core.import_insert(&text,&AUTO).unwrap();
            assert!(r.added.is_empty()); assert_eq!(r.invalid,1);
        }
        let mixed=core.import_preview("Hidden@iCloud.com----test\nprimary@icloud.com----test",&AUTO).unwrap();
        assert_eq!((mixed.valid,mixed.invalid.len()),(1,1));
        assert_eq!(core.list_accounts().unwrap().len(),1);
        core.alias_remove("hidden@icloud.com").unwrap();
        assert!(core.imap_preset("hidden@icloud.com").unwrap().is_some());
    }

    #[tokio::test]
    async fn 登记成别名的普通地址不能登录_整域登记不挡() {
        let (core, store, _) = core_with(FakeTester::default());
        let target = store.insert_account(&NewAccount::microsoft("inbox@example.test", None), &[]).unwrap();
        let save = |address: &str, kind| core.alias_save(&AliasInput { address: address.into(), account_id: target, kind, note: None }, false);
        save("team@forward.example.net", AliasKind::Other).unwrap();
        save("inbox+shop@example.test", AliasKind::Plus).unwrap();
        save("*@catchall.example", AliasKind::Domain).unwrap();
        let hint = |result: Result<_>| matches!(result, Err(Error::Invalid(s)) if s == crate::alias::ALIAS_LOGIN_HINT);
        for address in ["Team@Forward.example.net", "inbox+SHOP@example.test"] {
            let mut input = imap_input(1);
            input.email = address.into();
            assert!(core.imap_preset(address).unwrap().is_none(), "{address}");
            assert!(hint(core.test_imap(&input).await.map(|_| ())), "{address}");
            assert!(hint(core.add_imap(&input).await.map(|_| ())), "{address}");
            assert!(hint(core.begin_ms_login(LoginMode::Imap, Some(address)).await.map(|_| ())), "{address}");
            for text in [format!("{address}----test"), four_part(address, "test")] {
                let preview = core.import_preview(&text, &AUTO).unwrap();
                assert_eq!((preview.valid, preview.invalid.len()), (0, 1));
                assert_eq!(preview.invalid[0].reason, crate::alias::ALIAS_LOGIN_HINT);
                let inserted = core.import_insert(&text, &AUTO).unwrap();
                assert!(inserted.added.is_empty() && inserted.invalid == 1);
            }
        }
        // 整域登记不拦同域名的真实账号
        assert!(core.imap_preset("someone@catchall.example").unwrap().is_some());
        let text = four_part("someone@catchall.example", "test");
        assert_eq!(core.import_preview(&text, &AUTO).unwrap().valid, 1);
        assert_eq!(core.import_insert(&text, &AUTO).unwrap().added.len(), 1);
        // 移除以后又能添加
        core.alias_remove("team@forward.example.net").unwrap();
        assert!(core.imap_preset("team@forward.example.net").unwrap().is_some());
        assert_eq!(core.import_insert(&four_part("team@forward.example.net", "test"), &AUTO).unwrap().added.len(), 1);
    }

    #[tokio::test]
    async fn 苹果转发地址即使指定邮局也不会登录或入库() {
        let (core, store, _) = core_with(FakeTester::default());
        let icloud = store.find_server_by_domain("icloud.com").unwrap().unwrap();
        let mut input = imap_input(1);
        for domain in ["private.icloud.com", "privaterelay.appleid.com"] {
            input.email = format!("alias@{domain}");
            for id in [None, Some(icloud.id)] {
                input.server_id = id;
                assert!(matches!(core.test_imap(&input).await, Err(Error::Invalid(s)) if s.contains("转发")));
                assert!(matches!(core.add_imap(&input).await, Err(Error::Invalid(s)) if s.contains("转发")));
            }
        }
        assert!(store.list_accounts().unwrap().is_empty());
    }

    #[tokio::test]
    async fn 仅填账号密码时按域名选邮局且可手选跨域复用收发配置() {
        let (core, store, _) = core_with(FakeTester::default());
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let wire = seen.clone();
        let port = imap_server_observing(true, move |login| {
            wire.lock().unwrap().push(login.to_owned());
        }).await;
        let mut settings = server_input("共用邮局", "127.0.0.1", &["company.test", "partner.test"]);
        settings.port = port;
        settings.security = ImapSecurity::None;
        settings.smtp = Some(crate::model::SmtpEndpoint {
            host: "smtp.company.test".into(), port: 587, security: ImapSecurity::StartTls,
        });
        let office = store.save_server(&settings).unwrap();
        let other = store.save_server(&server_input("另一邮局", "imap.other.test", &["other.test"])).unwrap();

        let mut input = imap_input(0);
        input.login_name = None;
        input.host.clear();
        for addr in ["first@Company.TEST", "second@partner.test", "third@alias.test", "fourth@other.test"] {
            input.email = addr.into();
            // 第三个地址的域名未登记；第四个虽然有匹配，也允许用户显式改选。
            input.server_id = (addr.starts_with("third") || addr.starts_with("fourth")).then_some(office.id);
            let account = core.add_imap(&input).await.unwrap();
            assert_eq!(account.imap_user(), addr);
            assert_eq!(account.login_name, None);
            assert_eq!(account.server_id, Some(office.id));
            assert_eq!(store.get_server(account.server_id.unwrap()).unwrap().smtp, settings.smtp);
            assert!(seen.lock().unwrap().last().is_some_and(|line|line.contains(addr)));
        }
        assert!(store.find_server_by_domain("alias.test").unwrap().is_none());
        assert_eq!(store.find_server_by_domain("other.test").unwrap(), Some(other));
        assert_eq!(store.get_server(office.id).unwrap(), office);
        let count = seen.lock().unwrap().len();
        input.server_id = None;
        input.email = "x@wrong.test@company.test".into();
        assert!(matches!(core.add_imap(&input).await, Err(Error::Invalid(m)) if m.contains("邮箱地址")));

        input.email = "other@unregistered.test".into();
        assert!(matches!(core.add_imap(&input).await, Err(Error::Invalid(m)) if m.contains("选择已有邮局")));
        assert_eq!(seen.lock().unwrap().len(), count);
        assert_eq!(store.list_accounts().unwrap().len(), 4);
    }

    #[tokio::test]
    async fn 验证中邮局改了连接地址则不把账号存到新地址() {
        let (core, store, _) = core_with(FakeTester::default());
        let changing = store.clone();
        let port = imap_server_observing(true, move |_| {
            let server = changing.find_server_by_domain("company.test").unwrap().unwrap();
            let mut moved = server_input(&server.name, "new.invalid", &["company.test"]);
            moved.id = Some(server.id);
            changing.save_server(&moved).unwrap();
        }).await;
        let mut settings = server_input("本机邮局", "127.0.0.1", &["company.test"]);
        settings.port = port;
        settings.security = ImapSecurity::None;
        let office = store.save_server(&settings).unwrap();
        let mut input = imap_input(1);
        input.server_id = Some(office.id);
        input.email = "user@another.test".into();
        assert!(matches!(core.add_imap(&input).await, Err(Error::Invalid(m)) if m.contains("配置已变更")));
        assert!(store.list_accounts().unwrap().is_empty());
        assert!(store.find_server_by_domain("another.test").unwrap().is_none());
    }

    #[tokio::test]
    async fn 选择已保存的邮局添加账号() {
        let (core, store, _) = core_with(FakeTester::default());
        let port = imap_server(true).await;
        let mut server = server_input("本机邮局", "127.0.0.1", &[]);
        server.port = port;
        server.security = ImapSecurity::None;
        let server = store.save_server(&server).unwrap();
        let group = core.create_group("测试").unwrap();

        // 选了邮局之后，表单里填的服务器地址被忽略
        let mut input = imap_input(1);
        input.host = "ignored.invalid".into();
        input.server_id = Some(server.id);
        input.group_id = Some(group.id);
        let account = core.add_imap(&input).await.unwrap();
        assert_eq!((account.server_id, account.group_id), (Some(server.id), Some(group.id)));
        // 手动选的邮局不会自动认领这个域名
        assert_eq!(store.get_server(server.id).unwrap().domains, Vec::<String>::new());

        input.email = "x@example.com".into();
        input.server_id = Some(999);
        let error = core.add_imap(&input).await.unwrap_err();
        assert!(matches!(&error, Error::Invalid(m) if m.contains("邮局不存在")), "{error}");
    }

    #[tokio::test]
    async fn 连接不通时不保存并说明原因() {
        let (core, store, _) = core_with(FakeTester::default());
        let initial = store.list_servers().unwrap();
        let port = imap_server(false).await;

        let error = core.add_imap(&imap_input(port)).await.unwrap_err();
        assert!(matches!(&error, Error::Auth(m) if m.contains("登录被拒绝") && !m.contains("wrong password")), "{error}");
        assert!(store.list_accounts().unwrap().is_empty());
        // 连不通的服务器也不会被存成邮局
        assert_eq!(store.list_servers().unwrap(), initial);
    }

    #[tokio::test]
    async fn 填写不合规时不发起连接() {
        let (core, _, _) = core_with(FakeTester::default());
        let cases: [(&str, fn(&mut ImapConfigInput)); 6] = [
            ("邮箱地址", |i| i.email = "not-an-email".into()),
            ("微软邮箱", |i| i.email = "a@outlook.com".into()),
            ("服务器地址", |i| i.host = "  ".into()),
            ("服务器地址", |i| i.host = "https://imap.example.com/".into()),
            ("端口号", |i| i.port = 0),
            ("密码", |i| i.password.clear()),
        ];
        for (expected, change) in cases {
            let mut input = imap_input(993);
            change(&mut input);
            let error = core.test_imap(&input).await.unwrap_err();
            assert!(
                matches!(&error, Error::Invalid(m) if m.contains(expected)),
                "期望提到“{expected}”，实际：{error}"
            );
        }
    }

    #[tokio::test]
    async fn 同名邮局已存在时新邮局自动加序号() {
        let (core, store, _) = core_with(FakeTester::default());
        // 名称撞了内置预设将要使用的名称，但连接参数不同
        let mut clash = server_input("imap.sina.com", "other.example.com", &[]);
        clash.port = 143;
        store.save_server(&clash).unwrap();

        core.import_insert("u@sina.com----code", &AUTO).unwrap();
        let names: Vec<_> = store.list_servers().unwrap().into_iter().filter(|s| s.name.starts_with("imap.sina.com")).map(|s| s.name).collect();
        assert_eq!(names, vec!["imap.sina.com", "imap.sina.com (2)"]);
    }
}
