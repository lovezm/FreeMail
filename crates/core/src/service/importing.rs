//! 批量导入：解析、逐行预检、写库。
//!
//! 预检和导入各自重新解析同一段文本。导入时界面带上预检里勾选的行（行号加邮箱），
//! 这里逐条核对，对不上就整批拒绝，免得文本在两次之间变了而导错账号。
//! 预检的每一行只给出固定的说明文字，以及行号、域名、邮局名，不带出任何一格的内容。

use std::collections::{HashMap, HashSet};

use super::{Core, check_password_imap_host};
use crate::auth::microsoft::BUILTIN_CLIENT_ID;
use crate::error::{Error, Result};
use crate::imap::presets;
use crate::import::{self, Delimiter, HeaderInfo, InvalidLine, MicrosoftEntry, Parsed, PasswordEntry};
use crate::model::{AccountState, ImapSecurity, MailServer, NewAccount, Provider, SecretKind, domain_of};
use crate::store::{CredentialUpdate, NewAccountItem};

/// 预览里展示的邮箱个数。
const PREVIEW_SAMPLE: usize = 5;

/// 导入时的选项。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImportOptions {
    /// 手动指定的邮局：二段式的行全部使用它。为空则按域名自动匹配
    pub server_id: Option<i64>,
    /// 导入到哪个分组，为空表示不分组
    pub group_id: Option<i64>,
}

/// 导入时用户在预检表里做的选择。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportChoice {
    /// 勾选的行。为空表示按默认勾选：新账号全部导入；打开了更新时，凭据有变化的已有账号也更新，
    /// 但本机轮换过令牌的不更新（文件里的多半是旧令牌）
    pub picks: Option<Vec<ImportPick>>,
    /// 已存在的账号是否更新密码、令牌和 client_id；为假时一律跳过
    pub update_existing: bool,
}

/// 勾选的一行：行号加这一行的邮箱，导入前和重新解析的结果逐条核对。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportPick {
    pub line_no: usize,
    pub email: String,
}

/// 一行是哪种账号。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    /// 二段式：邮箱加密码
    Password,
    /// 四段式：微软授权
    Microsoft,
}

impl RowKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Microsoft => "microsoft",
        }
    }
}

/// 预检里一行的处理结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowStatus {
    /// 新账号，可以导入
    New,
    /// 库里已有，凭据和文件里的不同，可以选择更新
    Changed,
    /// 库里已有，凭据相同
    Same,
    /// 库里已有，文件里的令牌不同，而本机观察到过令牌轮换：文件里的多半是旧令牌
    Rotated,
    /// 库里已有同一个邮箱，但类型不同（微软授权和密码登录），不能覆盖
    Conflict,
    /// 文本里重复的邮箱
    Duplicate,
    /// 格式错误
    Invalid,
    /// 二段式的行找不到邮局
    Unmatched,
}

impl RowStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Changed => "changed",
            Self::Same => "same",
            Self::Rotated => "rotated",
            Self::Conflict => "conflict",
            Self::Duplicate => "duplicate",
            Self::Invalid => "invalid",
            Self::Unmatched => "unmatched",
        }
    }
}

/// 预检表里的一行。里面没有密码和令牌。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewRow {
    pub line_no: usize,
    /// 这一行的邮箱；格式错误的行只在第一段像邮箱时才有
    pub email: Option<String>,
    pub kind: Option<RowKind>,
    pub delimiter: Option<Delimiter>,
    pub status: RowStatus,
    /// 二段式新账号将使用的邮局。`server_id` 为空而有名称时，是导入时才保存的内置预设
    pub server_id: Option<i64>,
    pub server_name: Option<String>,
    /// 库里已有的那个账号
    pub account_id: Option<i64>,
    /// 重复的行：第一次出现在第几行
    pub first_line: Option<usize>,
    /// 固定的说明文字，只拼行号、域名和邮局名
    pub reason: Option<String>,
    pub note: Option<String>,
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
    /// 非空行数，不含表头
    pub total: usize,
    /// 将被导入的新账号数：微软账号加上匹配到邮局的密码账号
    pub valid: usize,
    pub microsoft: usize,
    pub servers: Vec<ServerCount>,
    /// 找不到邮局、不会被导入的域名
    pub unmatched: Vec<DomainCount>,
    pub invalid: Vec<InvalidLine>,
    pub duplicates: usize,
    /// 库里已经存在的账号数
    pub existing: usize,
    pub sample: Vec<String>,
    /// 每一行的处理结果，按行号排
    pub rows: Vec<PreviewRow>,
    /// 认出的表头
    pub header: Option<HeaderInfo>,
    /// 已存在而凭据有变化、可以选择更新的行数
    pub updatable: usize,
}

/// 导入写库的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportInserted {
    pub added: Vec<i64>,
    /// 更新了登录凭据的已有账号：状态改回未检测，要重新探测
    pub updated: Vec<i64>,
    /// 只更新了存档密码的微软账号：密码不参与登录，状态不变，不用重新探测
    pub archived: Vec<i64>,
    /// 已存在而没有写的行：凭据相同、类型不同，或者没有选择更新
    pub skipped_existing: usize,
    /// 其中凭据和库里相同的行数
    pub skipped_same: usize,
    /// 能导入、能更新，但没有勾选的行数
    pub unselected: usize,
    pub invalid: usize,
    /// 因为找不到邮局而没有导入的账号数
    pub unmatched: usize,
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
    /// 域名归属的邮局是微软收信服务器，不能用密码登录，不导入
    MicrosoftHost { domain: String, server: String },
}

impl Target {
    /// 这一行导入不了时，涉及的域名
    fn unusable_domain(&self) -> Option<&str> {
        match self {
            Self::Unmatched { domain } | Self::MicrosoftHost { domain, .. } => Some(domain),
            Self::Saved(_) | Self::Preset { .. } => None,
        }
    }
}

#[derive(Clone, Copy)]
enum Entry<'a> {
    Microsoft(&'a MicrosoftEntry),
    Password(&'a PasswordEntry),
}

impl<'a> Entry<'a> {
    fn line_no(self) -> usize {
        match self {
            Self::Microsoft(entry) => entry.line_no,
            Self::Password(entry) => entry.line_no,
        }
    }

    fn email(self) -> &'a str {
        match self {
            Self::Microsoft(entry) => &entry.email,
            Self::Password(entry) => &entry.email,
        }
    }

    fn provider(self) -> Provider {
        match self {
            Self::Microsoft(_) => Provider::Microsoft,
            Self::Password(_) => Provider::Imap,
        }
    }
}

/// 库里已有的账号和文件里这一行比较的结果。
struct Existing {
    id: i64,
    password_changed: bool,
    token_changed: bool,
    client_changed: bool,
}

impl Existing {
    /// 参与登录的凭据有没有变。微软账号的密码只是存档，只变了它不用重新验证
    fn reauth(&self, entry: Entry<'_>) -> bool {
        match entry {
            Entry::Password(_) => self.password_changed,
            Entry::Microsoft(_) => self.token_changed || self.client_changed,
        }
    }
}

/// 凭据有变化的行的说明：只写哪几项不同，不带内容。
fn changed_reason(existing: &Existing, entry: Entry<'_>) -> String {
    if !existing.reauth(entry) {
        return "库里已有这个账号，只有存档的密码和文件里的不同；微软账号的密码不参与登录，更新后不用重新测试".into();
    }
    let items: Vec<&str> =
        [(existing.password_changed, "密码"), (existing.token_changed, "令牌"), (existing.client_changed, "client_id")]
            .into_iter()
            .filter_map(|(changed, item)| changed.then_some(item))
            .collect();
    format!("库里已有这个账号，和文件里不同的有：{}", items.join("、"))
}

/// 规划好的一行（格式正确、不重复的行）。
struct Planned<'a> {
    entry: Entry<'a>,
    status: RowStatus,
    /// 二段式新账号的邮局
    target: Option<Target>,
    existing: Option<Existing>,
}

impl Planned<'_> {
    fn row(&self) -> PreviewRow {
        let (server_id, server_name) = match &self.target {
            Some(Target::Saved(server)) => (Some(server.id), Some(server.name.clone())),
            Some(Target::Preset { host }) => (None, Some(host.clone())),
            _ => (None, None),
        };
        let (kind, delimiter, note) = match self.entry {
            Entry::Microsoft(entry) => (RowKind::Microsoft, entry.delimiter, entry.note.clone()),
            Entry::Password(entry) => (RowKind::Password, entry.delimiter, entry.note.clone()),
        };
        let reason = match (&self.status, &self.target) {
            (RowStatus::Unmatched, Some(Target::Unmatched { domain })) => {
                Some(format!("找不到 {domain} 对应的邮局，可以在上面指定邮局，或先到邮局管理里添加"))
            }
            (RowStatus::Unmatched, Some(Target::MicrosoftHost { domain, server })) => Some(format!(
                "{domain} 归属的邮局“{server}”是微软收信服务器，要用四段式或微软登录导入；也可以在上面指定别的邮局"
            )),
            (RowStatus::Same, _) => Some("库里已有这个账号，凭据相同".into()),
            (RowStatus::Changed, _) => self.existing.as_ref().map(|existing| changed_reason(existing, self.entry)),
            (RowStatus::Rotated, _) => Some("库里已有这个账号，本机换过新令牌，文件里的可能是旧令牌".into()),
            (RowStatus::Conflict, _) => Some("库里已有这个邮箱，但一个是微软授权、一个是密码登录，不能覆盖".into()),
            _ => None,
        };
        PreviewRow {
            line_no: self.entry.line_no(),
            email: Some(self.entry.email().to_string()),
            kind: Some(kind),
            delimiter: Some(delimiter),
            status: self.status,
            server_id,
            server_name,
            account_id: self.existing.as_ref().map(|existing| existing.id),
            first_line: None,
            reason,
            note,
        }
    }
}

/// 整段文本的逐行结果：规划好的行、格式错误的行、重复的行，按行号排。
fn preview_rows(parsed: &Parsed, plan: &[Planned<'_>]) -> Vec<PreviewRow> {
    let mut rows: Vec<PreviewRow> = plan.iter().map(Planned::row).collect();
    rows.extend(parsed.invalid.iter().map(|line| PreviewRow {
        line_no: line.line_no,
        email: (!line.preview.is_empty()).then(|| line.preview.clone()),
        kind: None,
        delimiter: line.delimiter,
        status: RowStatus::Invalid,
        server_id: None,
        server_name: None,
        account_id: None,
        first_line: None,
        reason: Some(line.reason.clone()),
        note: None,
    }));
    rows.extend(parsed.duplicate_lines.iter().map(|line| PreviewRow {
        line_no: line.line_no,
        email: Some(line.email.clone()),
        kind: None,
        delimiter: Some(line.delimiter),
        status: RowStatus::Duplicate,
        server_id: None,
        server_name: None,
        account_id: None,
        first_line: Some(line.first_line),
        reason: Some(format!("和第 {0} 行的邮箱重复，只导入第 {0} 行", line.first_line)),
        note: None,
    }));
    rows.sort_by_key(|row| row.line_no);
    rows
}

impl Core {
    fn parse_import(&self, text: &str) -> Result<Parsed> {
        if import::too_many_lines(text) {
            return Err(Error::Invalid(format!("一次最多导入 {} 行，请分批导入", import::MAX_LINES)));
        }
        Ok(import::parse_with_aliases(text, &self.store.exact_aliases()?))
    }

    pub fn import_preview(&self, text: &str, options: &ImportOptions) -> Result<ImportPreview> {
        let parsed = self.parse_import(text)?;
        let plan = self.plan_import(&parsed, options)?;

        // 按出现的先后汇总：每个邮局几个、每个未匹配的域名几个
        let mut servers: Vec<ServerCount> = Vec::new();
        let mut unmatched: Vec<DomainCount> = Vec::new();
        for target in plan.iter().filter_map(|row| row.target.as_ref()) {
            match target {
                Target::Saved(server) => match servers.iter_mut().find(|s| s.server_id == Some(server.id)) {
                    Some(entry) => entry.count += 1,
                    None => servers.push(ServerCount { server_id: Some(server.id), name: server.name.clone(), count: 1 }),
                },
                Target::Preset { host } => {
                    match servers.iter_mut().find(|s| s.server_id.is_none() && s.name == *host) {
                        Some(entry) => entry.count += 1,
                        None => servers.push(ServerCount { server_id: None, name: host.clone(), count: 1 }),
                    }
                }
                Target::Unmatched { domain } | Target::MicrosoftHost { domain, .. } => {
                    match unmatched.iter_mut().find(|d| d.domain == *domain) {
                        Some(entry) => entry.count += 1,
                        None => unmatched.push(DomainCount { domain: domain.clone(), count: 1 }),
                    }
                }
            }
        }

        let fresh = |microsoft: bool| {
            plan.iter()
                .filter(move |row| row.status == RowStatus::New && matches!(row.entry, Entry::Microsoft(_)) == microsoft)
                .map(|row| row.entry.email())
        };
        let microsoft = fresh(true).count();
        Ok(ImportPreview {
            total: parsed.total,
            valid: microsoft + fresh(false).count(),
            microsoft,
            servers,
            unmatched,
            duplicates: parsed.duplicates,
            existing: plan.iter().filter(|row| row.existing.is_some()).count(),
            sample: fresh(true).chain(fresh(false)).take(PREVIEW_SAMPLE).map(str::to_string).collect(),
            updatable: plan.iter().filter(|row| matches!(row.status, RowStatus::Changed | RowStatus::Rotated)).count(),
            rows: preview_rows(&parsed, &plan),
            header: parsed.header.clone(),
            invalid: parsed.invalid.clone(),
        })
    }

    /// 把文本里的新账号写入数据库。已存在的邮箱跳过，不覆盖；找不到邮局的行不导入。
    /// 新账号的状态是"未探测"，调用方随后应当对返回的编号做通道探测。
    pub fn import_insert(&self, text: &str, options: &ImportOptions) -> Result<ImportInserted> {
        self.import_apply(text, options, &ImportChoice::default())
    }

    /// 按预检时的选择导入：新建勾选的新账号；选择了更新时，更新勾选的已有账号的密码、令牌和 client_id
    /// （不动分组、邮局和备注）。新建和更新在一个事务里完成。
    /// `added` 和 `updated` 里的账号状态都是"未探测"，调用方随后应当对它们做通道探测；
    /// `archived` 里的微软账号只换了存档密码，状态不变，不用探测。
    pub fn import_apply(&self, text: &str, options: &ImportOptions, choice: &ImportChoice) -> Result<ImportInserted> {
        let parsed = self.parse_import(text)?;
        let plan = self.plan_import(&parsed, options)?;
        let picked = match &choice.picks {
            Some(picks) => Some(check_picks(&parsed, &plan, picks)?),
            None => None,
        };
        let selected = |row: &Planned<'_>| match &picked {
            Some(lines) => lines.contains(&row.entry.line_no()),
            None => row.status != RowStatus::Rotated,
        };

        let mut result = ImportInserted {
            added: Vec::new(),
            updated: Vec::new(),
            archived: Vec::new(),
            skipped_existing: 0,
            skipped_same: 0,
            unselected: 0,
            invalid: parsed.invalid.len(),
            unmatched: 0,
        };
        let mut items: Vec<NewAccountItem<'_>> = Vec::new();
        let mut updates: Vec<CredentialUpdate<'_>> = Vec::new();
        // 同一个内置预设在一次导入里只创建一次邮局
        let mut created: HashMap<String, i64> = HashMap::new();
        for row in &plan {
            match row.status {
                RowStatus::Unmatched => result.unmatched += 1,
                RowStatus::Same => {
                    result.skipped_existing += 1;
                    result.skipped_same += 1;
                }
                RowStatus::Conflict => result.skipped_existing += 1,
                RowStatus::Changed | RowStatus::Rotated if !choice.update_existing => result.skipped_existing += 1,
                _ if !selected(row) => result.unselected += 1,
                RowStatus::Changed | RowStatus::Rotated => {
                    if let Some(existing) = &row.existing {
                        updates.push(credential_update(row.entry, existing));
                    }
                }
                RowStatus::New => items.push(self.new_account_item(row, options, &mut created)?),
                // 格式错误和重复的行不在规划里
                RowStatus::Duplicate | RowStatus::Invalid => {}
            }
        }

        result.added = self.store.apply_import(&items, &updates)?;
        for update in &updates {
            if update.reauth {
                // 旧凭据换出来的访问令牌不能再用
                self.tokens.forget(update.id);
                result.updated.push(update.id);
            } else {
                result.archived.push(update.id);
            }
        }
        Ok(result)
    }

    fn new_account_item<'a>(
        &self,
        row: &Planned<'a>,
        options: &ImportOptions,
        created: &mut HashMap<String, i64>,
    ) -> Result<NewAccountItem<'a>> {
        match row.entry {
            Entry::Microsoft(entry) => {
                let mut secrets = vec![(SecretKind::RefreshToken, entry.refresh_token.as_str())];
                // 密码不参与登录，只为导出时原样带回
                if !entry.password.is_empty() {
                    secrets.push((SecretKind::Password, entry.password.as_str()));
                }
                let account = NewAccount::microsoft(entry.email.clone(), Some(entry.client_id.clone()))
                    .in_group(options.group_id)
                    .with_note(entry.note.clone());
                Ok((account, secrets))
            }
            Entry::Password(entry) => {
                let server_id = match &row.target {
                    Some(Target::Saved(server)) => server.id,
                    Some(Target::Preset { host }) => match created.get(host) {
                        Some(id) => *id,
                        None => {
                            let server = self.ensure_server(host, 993, ImapSecurity::Tls, false)?;
                            created.insert(host.clone(), server.id);
                            server.id
                        }
                    },
                    _ => return Err(Error::Invalid("找不到这个账号对应的邮局".into())),
                };
                // 内置预设对应的域名顺带归到这个邮局名下，以后同域名直接命中
                if matches!(row.target, Some(Target::Preset { .. }))
                    && let Some(domain) = domain_of(&entry.email)
                {
                    self.store.bind_domain_if_free(server_id, &domain)?;
                }
                let account = NewAccount::password(entry.email.clone(), server_id, AccountState::New)
                    .in_group(options.group_id)
                    .with_note(entry.note.clone());
                Ok((account, vec![(SecretKind::Password, entry.password.as_str())]))
            }
        }
    }

    /// 决定每一行怎么处理：已存在的和库里比较凭据，二段式的新行找邮局。按行号排。
    fn plan_import<'a>(&self, parsed: &'a Parsed, options: &ImportOptions) -> Result<Vec<Planned<'a>>> {
        let existing = self.store.existing_accounts()?;
        let manual = match options.server_id {
            Some(id) => Some(self.store.get_server(id).map_err(|error| match error {
                Error::NotFound => Error::Invalid("所选的邮局不存在，可能已被删除".into()),
                other => other,
            })?),
            None => None,
        };
        if let Some(group_id) = options.group_id
            && !self.store.list_groups()?.iter().any(|g| g.id == group_id)
        {
            return Err(Error::Invalid("所选的分组不存在，可能已被删除".into()));
        }

        let mut entries: Vec<Entry<'a>> = parsed
            .microsoft
            .iter()
            .map(Entry::Microsoft)
            .chain(parsed.password.iter().map(Entry::Password))
            .collect();
        entries.sort_by_key(|entry| entry.line_no());

        let mut plan = Vec::with_capacity(entries.len());
        // 同一个域名只查一次
        let mut by_domain: HashMap<String, Target> = HashMap::new();
        for entry in entries {
            if let Some(&(id, provider)) = existing.get(&entry.email().to_ascii_lowercase()) {
                let (status, compared) = self.compare_existing(id, provider, entry)?;
                plan.push(Planned { entry, status, target: None, existing: Some(compared) });
                continue;
            }
            let Entry::Password(password) = entry else {
                plan.push(Planned { entry, status: RowStatus::New, target: None, existing: None });
                continue;
            };
            let target = match &manual {
                Some(server) => {
                    // 手动指定的邮局对所有二段式的行都生效，不能用就整批报错
                    check_password_imap_host(&server.host)?;
                    Target::Saved(server.clone())
                }
                None => {
                    // 解析阶段已经确认过地址里有合法的域名
                    let domain = domain_of(&password.email).unwrap_or_default();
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
            let status = if target.unusable_domain().is_some() { RowStatus::Unmatched } else { RowStatus::New };
            plan.push(Planned { entry, status, target: Some(target), existing: None });
        }
        Ok(plan)
    }

    /// 文件里的一行和库里同一个邮箱的账号比较。只在内存里比较明文，不写库。
    fn compare_existing(&self, id: i64, provider: Provider, entry: Entry<'_>) -> Result<(RowStatus, Existing)> {
        let mut existing = Existing { id, password_changed: false, token_changed: false, client_changed: false };
        if provider != entry.provider() {
            return Ok((RowStatus::Conflict, existing));
        }
        let (account, password, token) = match self.store.account_credentials(id) {
            Ok(snapshot) => snapshot,
            // 库里的凭据解不开（比如换了主密钥）：允许用文件里的覆盖
            Err(Error::Crypto) => {
                match entry {
                    Entry::Password(_) => existing.password_changed = true,
                    Entry::Microsoft(line) => {
                        existing.password_changed = !line.password.is_empty();
                        existing.token_changed = true;
                        existing.client_changed = true;
                    }
                }
                return Ok((RowStatus::Changed, existing));
            }
            Err(error) => return Err(error),
        };
        match entry {
            Entry::Password(line) => existing.password_changed = password.as_deref() != Some(line.password.as_str()),
            Entry::Microsoft(line) => {
                let stored_client = account.oauth_client_id.as_deref().unwrap_or(BUILTIN_CLIENT_ID);
                existing.client_changed = !stored_client.eq_ignore_ascii_case(&line.client_id);
                existing.token_changed = token.as_deref() != Some(line.refresh_token.as_str());
                // 文件里没写密码时保留原有的密码，不算变化
                existing.password_changed =
                    !line.password.is_empty() && password.as_deref() != Some(line.password.as_str());
            }
        }
        let status = if !existing.password_changed && !existing.token_changed && !existing.client_changed {
            RowStatus::Same
        } else if existing.token_changed && self.store.refresh_history(id)?.1.is_some() {
            RowStatus::Rotated
        } else {
            RowStatus::Changed
        };
        Ok((status, existing))
    }

    /// 按域名找邮局：先找用户保存的，再找内置预设。
    /// 找到的是微软收信服务器时，这一行不能导入，但不影响其他行。
    fn match_server(&self, domain: &str) -> Result<Target> {
        Ok(match self.find_server(domain)? {
            Target::Saved(server) if check_password_imap_host(&server.host).is_err() => {
                Target::MicrosoftHost { domain: domain.to_string(), server: server.name }
            }
            Target::Preset { host } if check_password_imap_host(&host).is_err() => {
                Target::MicrosoftHost { domain: domain.to_string(), server: host }
            }
            target => target,
        })
    }

    fn find_server(&self, domain: &str) -> Result<Target> {
        if let Some(server) = self.store.find_server_by_domain(domain)? {
            return Ok(Target::Saved(server));
        }
        // 已进邮局管理清单的域名以用户当前保存的归属为准，删除或解绑后不回落到旧预设。
        let legacy_preset = if crate::store::is_catalog_domain(domain)? { None } else { presets::known(domain) };
        let Some(preset) = legacy_preset else {
            return Ok(Target::Unmatched { domain: domain.to_string() });
        };
        // 预设对应的服务器可能已经保存过，只是这个域名还没挂上去
        Ok(
            match self.store.find_server_by_endpoint(&preset.host, preset.port, preset.security, false)? {
                Some(server) => Target::Saved(server),
                None => Target::Preset { host: preset.host },
            },
        )
    }
}

/// 核对勾选的行：行号要在、邮箱要对得上、那一行现在还能导入。返回勾选的行号。
fn check_picks(parsed: &Parsed, plan: &[Planned<'_>], picks: &[ImportPick]) -> Result<HashSet<usize>> {
    let rows = preview_rows(parsed, plan);
    let by_line: HashMap<usize, &PreviewRow> = rows.iter().map(|row| (row.line_no, row)).collect();
    let mut lines = HashSet::with_capacity(picks.len());
    for pick in picks {
        let mismatch =
            || Error::Invalid(format!("导入内容和预检时不一致（第 {} 行），请等预检刷新后再导入", pick.line_no));
        let row = by_line.get(&pick.line_no).ok_or_else(mismatch)?;
        if matches!(row.status, RowStatus::Invalid | RowStatus::Duplicate | RowStatus::Unmatched | RowStatus::Conflict) {
            return Err(Error::Invalid(format!(
                "第 {} 行现在不能导入：{}，请重新预检",
                pick.line_no,
                row.reason.as_deref().unwrap_or_default()
            )));
        }
        let same = row.email.as_deref().is_some_and(|email| email.to_lowercase() == pick.email.trim().to_lowercase());
        if !same {
            return Err(mismatch());
        }
        lines.insert(pick.line_no);
    }
    Ok(lines)
}

/// 已有账号要写的凭据：只写有变化的那几项。
fn credential_update<'a>(entry: Entry<'a>, existing: &Existing) -> CredentialUpdate<'a> {
    let reauth = existing.reauth(entry);
    match entry {
        Entry::Password(line) => CredentialUpdate {
            id: existing.id,
            email: &line.email,
            provider: Provider::Imap,
            password: existing.password_changed.then_some(line.password.as_str()),
            refresh_token: None,
            client_id: None,
            reauth,
        },
        Entry::Microsoft(line) => CredentialUpdate {
            id: existing.id,
            email: &line.email,
            provider: Provider::Microsoft,
            password: existing.password_changed.then_some(line.password.as_str()),
            refresh_token: existing.token_changed.then_some(line.refresh_token.as_str()),
            client_id: existing.client_changed.then_some(line.client_id.as_str()),
            reauth,
        },
    }
}
