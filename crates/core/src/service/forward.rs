//! 新邮件转发：规则的增删改、测试消息，收取后入队，以及在后台发送。
//!
//! 收取（`receive_inner`）结束时只做数据库操作：找出这一轮新到的邮件、对规则、写投递表，
//! 然后叫醒发送的人。真正的 HTTP 发送由外壳起的后台任务调 `forward_dispatch` 完成，不拖慢收取。

use std::collections::HashSet;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use serde_json::Value;
use tokio::sync::Notify;

use super::Core;
use crate::forward::{self, ForwardFormat, ForwardResult, ForwardRule, ForwardRuleInput, ForwardScope};
use crate::http::{HttpResponse, PostError};
use crate::model::now_ms;
use crate::receive::{FolderView, MailFilter, MailRow, MailScope};
use crate::store::forward::{Delivery, ForwardTarget, PENDING_TTL_MS, PendingForward, Queued, QueuedForward};
use crate::{Error, Result};

/// 每条规则每轮最多转发这么多封（从新到旧），多出来的记下来不发。
const PER_ROUND: usize = 20;
/// 一轮新到的邮件最多看这么多封。
const MAX_CANDIDATES: usize = 1000;
const PAGE: usize = 200;
/// 邮件时间早于这一轮开始前一天的不转发：那是补收下来的老邮件，不是新到的。
const RECENT_MS: i64 = 86_400_000;
/// 规则建立前这么久以内到的邮件也算：建规则和收取差不多同时的时候不漏。
const BEFORE_RULE_MS: i64 = 10 * 60_000;
/// 一次从投递表里拿这么多条，其中每条规则最多这么多条。一批发完才拿下一批，
/// 每条规则限量，积压很多的规则就占不满一批，别的规则新到的不用排在它后面等。
const BATCH: usize = 100;
const PER_RULE: usize = 5;
/// 不同规则最多同时发这么多条；同一条规则按顺序发。
const RULES_AT_ONCE: usize = 4;
/// 发往同一个聊天机器人的两条之间隔几秒：企业微信群机器人每分钟最多 20 条。通用 JSON 不限。
const SPACING_SECS: u64 = 3;
/// 失败后隔几秒重试一次；对方给了 Retry-After 时按它等，最多等这么久。
const RETRY_SECS: u64 = 5;
const RETRY_MAX_SECS: u64 = 30;
/// 企业微信机器人发得太快（每分钟超过 20 条）时的错误码：这条没收下，过一会儿可以再发。
const WECOM_TOO_FAST: i64 = 45009;
/// 一次发送最多等这么久。
const SEND_TIMEOUT: Duration = Duration::from_secs(20);
const UNREADABLE: &str = "保存的目标地址无法读取，请重新填写";
/// 请求可能已经到了对方、没有重发时，接在原因后面的话。
const NOT_RESENT: &str = "；不确定对方是否收到，没有重发";

/// 几秒钟。测试里按十毫秒算一秒，免得真等。
fn seconds(count: u64) -> Duration {
    if cfg!(test) { Duration::from_millis(count * 10) } else { Duration::from_secs(count) }
}

/// 对方明说了没收下、过一会儿再来时才再发一次：429（太快了）、503（暂时不可用），以及企业微信的超频错误码。
/// 其他失败不重发：配置问题（其他 4xx、跳转）再发也没用；500、502、504 说不准对方是不是已经处理了，
/// 重发可能让群里收到两条，宁可少发。返回要等多久：对方说了等几秒就按它来（Telegram 写在正文里）。
fn retry_after(format: ForwardFormat, response: &HttpResponse) -> Option<Duration> {
    let parsed: Option<Value> = serde_json::from_str(&response.body).ok();
    if format == ForwardFormat::Wecom
        && response.is_success()
        && parsed.as_ref().and_then(|value| value.get("errcode")).and_then(Value::as_i64) == Some(WECOM_TOO_FAST)
    {
        // 限额按分钟算，几秒以后再发多半还是超
        return Some(seconds(RETRY_MAX_SECS));
    }
    if response.status != 429 && response.status != 503 {
        return None;
    }
    let told = response
        .retry_after
        .or_else(|| parsed.as_ref()?.get("parameters")?.get("retry_after")?.as_u64());
    Some(seconds(told.map_or(RETRY_SECS, |secs| secs.min(RETRY_MAX_SECS))))
}

/// 收取开始时记下的：这一轮从哪个行号以后算新到的、开始的时刻、这个邮箱收取成功过没有。
pub(super) struct ForwardWatch {
    before: i64,
    started: i64,
    armed: bool,
}

impl Core {
    pub fn forward_rules(&self) -> Result<Vec<ForwardRule>> {
        self.store.list_forward_rules()
    }

    /// 新建（`id` 为空）或修改一条规则，返回存好的样子。
    pub fn forward_rule_save(&self, id: Option<i64>, input: ForwardRuleInput) -> Result<ForwardRule> {
        let id = self.store.save_forward_rule(id, &input)?;
        self.forward_rules()?.into_iter().find(|rule| rule.id == id).ok_or(Error::NotFound)
    }

    pub fn forward_rules_remove(&self, ids: &[i64]) -> Result<usize> {
        self.store.delete_forward_rules(ids)
    }

    pub fn forward_rule_set_enabled(&self, id: i64, on: bool) -> Result<()> {
        self.store.set_forward_rule_enabled(id, on)
    }

    /// 用表单里（可能还没保存）的设置发一条测试消息。`target` 为空且给了 `id` 时用已保存的地址。
    ///
    /// 发送失败不算出错，结果里 `ok` 为 false；只有填得不对才报错。返回结果，以及记没记到规则上：
    /// 给了 `id`、而且地址、格式、代理都和已保存的一样时才记，测的是还没保存的改动时只给编辑页看，
    /// 免得列表和红点说的是一个没保存、甚至已经放弃的地址。
    pub async fn forward_test(&self, id: Option<i64>, input: ForwardRuleInput) -> Result<(ForwardResult, bool)> {
        let saved = match id {
            None => None,
            Some(id) => match self.store.forward_target(id) {
                Ok(found) => Some(found.ok_or(Error::NotFound)?),
                // 保存的地址解不开，但填了新的：照样测，结果不记
                Err(Error::Crypto) if input.target.is_some() => None,
                Err(Error::Crypto) => return Err(Error::Invalid(UNREADABLE.into())),
                Err(error) => return Err(error),
            },
        };
        let url = match (&input.target, &saved) {
            (Some(raw), _) => forward::validate_target(input.format, raw)?,
            (None, Some(saved)) => forward::validate_target(input.format, &saved.url)?,
            (None, None) => return Err(Error::Invalid("请填写目标地址".into())),
        };
        let record = saved
            .as_ref()
            .is_some_and(|saved| saved.url == url && saved.format == input.format && saved.proxy_id == input.proxy_id);
        let name = match input.name.trim() {
            "" => "未命名规则",
            name => name,
        };
        let mailbox = self.sample_mailbox(&input.scope)?.unwrap_or_else(|| "示例邮箱".into());
        let target = ForwardTarget { name: name.into(), format: input.format, url, proxy_id: input.proxy_id };
        let result = self.deliver(&target, &forward::sample_mail(&mailbox, now_ms()), true).await;
        if let (Some(id), true) = (id, record) {
            self.store.record_forward_result(id, &result)?;
        }
        Ok((result, record))
    }

    /// 测试消息里写的收件邮箱：范围里的第一个邮箱。
    fn sample_mailbox(&self, scope: &ForwardScope) -> Result<Option<String>> {
        let accounts = self.store.list_accounts()?;
        Ok(match scope {
            ForwardScope::All => accounts.first(),
            ForwardScope::Accounts { ids } => ids.iter().find_map(|id| accounts.iter().find(|account| account.id == *id)),
            ForwardScope::Groups { ids } => accounts.iter().find(|account| account.group_id.is_some_and(|group| ids.contains(&group))),
        }
        .map(|account| account.email.clone()))
    }

    /// 有新的转发要发时会被叫醒。外壳的发送任务等着它（另有每分钟一次的兜底）。
    pub fn forward_signal(&self) -> Arc<Notify> {
        self.forward_wake.clone()
    }

    /// 后台每处理完一条转发（发出、失败、过期、不再发）都会叫醒它：规则的最近结果、过期的条数可能变了。
    /// 一批可能要发好几分钟，外壳据此及时通知界面刷新，自己控制频率。
    pub fn forward_progress(&self) -> Arc<Notify> {
        self.forward_updates.clone()
    }

    /// 程序启动时调：上次退出时正在发的记为失败、不重发，等太久的记为过期。返回记为失败的条数。
    pub fn forward_recover(&self) -> Result<usize> {
        self.store.recover_forwards(now_ms())
    }

    /// 发一批等着的转发，返回处理了几条（含过期、不再符合规则而不发的）。
    /// 每条规则一批最多拿 5 条，不同规则最多 4 条同时发，同一条规则按顺序发。一批没拿完的叫醒自己接着发。
    pub async fn forward_dispatch(&self) -> Result<usize> {
        let _only = self.forwarding.lock().await;
        let batch = self.store.take_pending_forwards(now_ms(), PER_RULE, BATCH)?;
        let total = batch.len();
        // 按规则分开；规则的先后照批里第一次出现的顺序，等得久的在前
        let mut by_rule: Vec<(i64, Vec<PendingForward>)> = Vec::new();
        for item in batch {
            match by_rule.iter_mut().find(|(rule, _)| *rule == item.rule_id) {
                Some((_, items)) => items.push(item),
                None => by_rule.push((item.rule_id, vec![item])),
            }
        }
        if total == BATCH || by_rule.iter().any(|(_, items)| items.len() == PER_RULE) {
            self.forward_wake.notify_one();
        }
        futures::stream::iter(by_rule)
            .map(|(rule, items)| self.dispatch_rule(rule, items))
            .buffer_unordered(RULES_AT_ONCE)
            .collect::<Vec<()>>()
            .await;
        Ok(total)
    }

    async fn dispatch_rule(&self, rule_id: i64, items: Vec<PendingForward>) {
        for item in &items {
            if let Err(error) = self.dispatch_one(rule_id, item).await {
                // 不写地址和内容，只写规则编号和错误类别
                eprintln!("转发规则 {rule_id} 处理一封邮件时出错：{}", error.code());
            }
            self.forward_updates.notify_one();
        }
    }

    async fn dispatch_one(&self, rule_id: i64, item: &PendingForward) -> Result<()> {
        let finish = |state| self.store.finish_forward(rule_id, &item.fingerprint, state, now_ms());
        // 一批里排在后面的，轮到时可能已经等了一小时以上：过时的验证码发出去也没用
        if now_ms() - item.created_at > PENDING_TTL_MS {
            return finish(Delivery::Expired);
        }
        // 按规则现在的样子再核对一遍：等着的时候规则停用、删除，或者改了范围，这个邮箱不再归它管，就不发
        let Some(rule) = self.store.forward_rules_for(item.account_id)?.into_iter().find(|rule| rule.id == rule_id) else {
            return finish(Delivery::Dropped);
        };
        let target = match self.store.forward_target(rule_id) {
            Ok(Some(target)) => target,
            Ok(None) => return finish(Delivery::Dropped),
            // 换了本机主密钥，地址解不开：不发，记在规则上让用户重新填写
            Err(Error::Crypto) => {
                finish(Delivery::Failed)?;
                let result = ForwardResult { ok: false, http: None, detail: Some(UNREADABLE.into()), test: false, at: now_ms(), attempts: 0 };
                return self.store.record_forward_result(rule_id, &result);
            }
            Err(error) => return Err(error),
        };
        let mail = match item.mail_id {
            Some(id) => self.store.mail_row_for(item.account_id, None, id)?,
            None => None,
        };
        // 等着的时候邮件被删了，或者规则改了条件、这封不再符合
        let Some(mail) = mail.filter(|mail| forward::matches(&rule.conditions, mail)) else {
            return finish(Delivery::Dropped);
        };
        if !self.store.claim_forward(rule_id, &item.fingerprint)? {
            return Ok(());
        }
        let result = self.deliver(&target, &mail, false).await;
        finish(if result.ok { Delivery::Sent } else { Delivery::Failed })?;
        self.store.record_forward_result(rule_id, &result)
    }

    /// 发往同一个聊天机器人的消息至少隔 3 秒：所有规则、所有批次和测试消息共用一份记录，
    /// 两条规则指向同一个机器人时合起来也不超频。按整条地址认（同一个机器人、同一个会话），
    /// 记录里只有地址的哈希。通用 JSON 交给自己的服务，不限。
    async fn pace(&self, target: &ForwardTarget) {
        if target.format == ForwardFormat::Json {
            return;
        }
        let mut hasher = DefaultHasher::new();
        target.url.hash(&mut hasher);
        let key = hasher.finish();
        let slot = {
            let mut next = self.forward_pace.lock().expect("lock");
            let now = tokio::time::Instant::now();
            next.retain(|_, at| *at > now);
            let slot = next.get(&key).copied().unwrap_or(now);
            next.insert(key, slot + seconds(SPACING_SECS));
            slot
        };
        tokio::time::sleep_until(slot).await;
    }

    /// 发一条：按格式拼好、经规则指定的代理（或直连）POST。只在确定对方没收下时重试一次
    /// （见 `retry_after`，以及没连上的时候），请求可能已经到了对方的不重试：宁可少发，不重发。
    /// 从不报错，结果里写明成败；失败原因去掉了地址里的密钥。
    async fn deliver(&self, target: &ForwardTarget, mail: &MailRow, test: bool) -> ForwardResult {
        let secrets = forward::secrets_of(target.format, &target.url);
        let (url, body) = forward::compose(target.format, &target.url, &target.name, mail, test);
        let failed = |http: Option<u16>, detail: &str, attempts: u8| ForwardResult {
            ok: false,
            http,
            detail: Some(forward::scrub(detail, &secrets)),
            test,
            at: now_ms(),
            attempts,
        };
        // 选了代理就只走代理：代理不在了、连不上都算失败，不改走直连
        let proxy = match target.proxy_id {
            None => None,
            Some(id) => match self.store.proxy_url(id) {
                Ok(url) => Some(url),
                Err(Error::NotFound) => return failed(None, "指定的代理已不存在，请重新选择", 0),
                Err(error) => return failed(None, &error.to_string(), 0),
            },
        };
        let mut attempts = 0u8;
        loop {
            self.pace(target).await;
            attempts += 1;
            let sent = tokio::time::timeout(
                SEND_TIMEOUT,
                crate::netroute::with_proxy(proxy.as_deref(), async { Ok(self.http.post_json(&url, &body).await) }),
            )
            .await;
            let (http, detail, retry) = match sent {
                Ok(Ok(Ok(response))) => match forward::judge(target.format, &response) {
                    Ok(()) => {
                        return ForwardResult { ok: true, http: Some(response.status), detail: None, test, at: now_ms(), attempts };
                    }
                    Err(detail) => (Some(response.status), detail, retry_after(target.format, &response)),
                },
                // 没连上：对方肯定没收到，值得再试一次。说明里本来就不带地址（见 http::post_json）
                Ok(Ok(Err(PostError::Unsent(message)))) => (None, message, Some(seconds(RETRY_SECS))),
                // 请求可能已经到了对方：等应答超时、读应答时断开。再发可能让对方收到两条
                Ok(Ok(Err(PostError::Uncertain(message)))) => (None, format!("{message}{NOT_RESENT}"), None),
                Ok(Err(error)) => (None, error.to_string(), None),
                Err(_) => (None, format!("{} 秒内没有等到对方应答{NOT_RESENT}", SEND_TIMEOUT.as_secs()), None),
            };
            let detail = match (&proxy, http) {
                (Some(_), None) => format!("经代理发送失败：{detail}"),
                _ => detail,
            };
            match retry {
                Some(wait) if attempts < 2 => tokio::time::sleep(wait).await,
                _ => return failed(http, &detail, attempts),
            }
        }
    }

    /// 收取前记下这一轮从哪个行号以后算新到的（见 `Store::forward_watch_begin`）。邮箱已删时返回 `None`。
    /// 出错也只是这一轮不转发，不影响收取。
    pub(super) fn forward_watch(&self, account_id: i64) -> Option<ForwardWatch> {
        let started = now_ms();
        match self.store.forward_watch_begin(account_id) {
            Ok(found) => found.map(|(before, armed)| ForwardWatch { before, started, armed }),
            Err(error) => {
                eprintln!("准备转发新邮件时出错（邮箱 {account_id}）：{}", error.code());
                None
            }
        }
    }

    /// 收取结束后把这一轮新到、符合规则的邮件写进投递表，有要发的就叫醒发送任务。
    /// 邮箱第一次收取时收下来的都是积压，只记下指纹、不发。
    /// 只做数据库操作；出错只记一行（不带地址），不影响收取的结果。
    pub(super) fn queue_forwards(&self, account_id: i64, watch: ForwardWatch) {
        let queued = self.try_queue_forwards(account_id, &watch);
        // 不论成败都清掉起点。清不掉的话下一轮从旧起点算，有指纹去重，不会重发
        if let Err(error) = self.store.forward_watch_end(account_id) {
            eprintln!("清理转发的收取起点时出错（邮箱 {account_id}）：{}", error.code());
        }
        match queued {
            Ok(0) => {}
            Ok(_) => self.forward_wake.notify_one(),
            Err(error) => eprintln!("新邮件转发入队时出错（邮箱 {account_id}）：{}", error.code()),
        }
    }

    fn try_queue_forwards(&self, account_id: i64, watch: &ForwardWatch) -> Result<usize> {
        let rules = self.store.forward_rules_for(account_id)?;
        if rules.is_empty() {
            return Ok(0);
        }
        // 这一轮才入库（行号大于收取前的最大行号）、邮件时间在一天以内、不是已发送的
        let filter =
            MailFilter { newer_than: Some(watch.before), after: Some(watch.started - RECENT_MS), ..MailFilter::default() };
        let scope = MailScope::Accounts { ids: vec![account_id] };
        let mut candidates: Vec<MailRow> = Vec::new();
        loop {
            let page = self.store.mail_search(&scope, FolderView::All, &filter, candidates.len(), PAGE)?;
            let last = page.items.len() < PAGE;
            candidates.extend(page.items);
            if last || candidates.len() >= MAX_CANDIDATES {
                break;
            }
        }
        let prints: Vec<String> = candidates.iter().map(|mail| self.store.forward_fingerprint(mail)).collect();
        let mut items = Vec::new();
        for rule in &rules {
            let mut seen = HashSet::new();
            // 候选从新到旧排：每轮先发最新的
            let matched = candidates.iter().zip(&prints).filter(|(mail, _)| {
                mail.received_at >= rule.created_at - BEFORE_RULE_MS && forward::matches(&rule.conditions, mail)
            });
            for (mail, fingerprint) in matched {
                if !seen.insert(fingerprint) {
                    continue;
                }
                let state = if !watch.armed {
                    Queued::Dropped
                } else if seen.len() > PER_ROUND {
                    Queued::Skipped
                } else {
                    Queued::Pending
                };
                items.push(QueuedForward {
                    rule_id: rule.id,
                    fingerprint: fingerprint.clone(),
                    account_id,
                    mail_id: mail.id,
                    mail_at: mail.received_at,
                    state,
                });
            }
        }
        self.store.queue_forward(&items)
    }
}
