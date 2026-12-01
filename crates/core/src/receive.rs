//! 手动收信的范围、设置和本地邮件视图，以及增量同步的对账规则。
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReceiveSettings {
    pub concurrency: usize,
    /// 仅在收信时使用；可含代理凭据，不应出现在日志中。
    pub proxy_url: Option<String>,
    /// 打开未读邮件时标为已读并写回服务器。旧版保存的设置里没有这一项，缺省为开。
    #[serde(default = "enabled")]
    pub mark_read_on_open: bool,
}

fn enabled() -> bool {
    true
}

impl Default for ReceiveSettings {
    fn default() -> Self {
        Self {
            concurrency: 40,
            proxy_url: None,
            mark_read_on_open: true,
        }
    }
}

/// 收取方式。
#[derive(Debug, Copy, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ReceiveMode {
    /// 增量：只下载新邮件，并把已读状态和服务器上的删除同步到本地。
    Sync,
    /// 全量：把范围内的邮件全部重新下载一遍。接口不传方式时沿用这一种。
    #[default]
    Full,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum MailScope {
    All,
    Accounts { ids: Vec<i64> },
    Group { group_id: Option<i64> },
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ReceiveFolders {
    Incoming,
    Sent,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FolderKind {
    Inbox,
    Junk,
    Sent,
}

impl FolderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inbox => "inbox",
            Self::Junk => "junk",
            Self::Sent => "sent",
        }
    }
}
#[derive(Debug, Copy, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FolderView {
    All,
    Inbox,
    Junk,
    Sent,
}

#[derive(Clone)]
pub struct FetchedMail {
    pub folder: String,
    pub kind: FolderKind,
    pub remote_id: String,
    pub subject: String,
    pub sender: String,
    pub received_at: i64,
    pub seen: bool,
    /// 首选原生纯文本；只有 HTML 时可派生纯文本用于阅读和转发。
    pub body: String,
    /// 解码后的 HTML 正文，不是由纯文本重新拼成的标记。
    pub html: Option<String>,
    pub complete: bool,
    pub inline_images: Vec<InlineImage>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InlineImage {
    pub cid: String,
    pub data_url: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MailContent {
    pub text: String,
    pub html: Option<String>,
    pub complete: bool,
    pub legacy: bool,
    pub inline_images: Vec<InlineImage>,
}

/// 只从数据库获取，远端操作不接受前端传来的文件夹、UID 或地址。
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct MailLocator {
    pub account_id: i64,
    pub folder: String,
    pub kind: FolderKind,
    pub remote_id: String,
    pub source_key: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailRow {
    pub id: i64,
    pub account_id: i64,
    pub email: String,
    pub folder: String,
    pub kind: FolderKind,
    pub subject: String,
    pub sender: String,
    pub received_at: i64,
    pub seen: bool,
}

#[derive(Debug, Serialize)]
pub struct MailPage {
    pub items: Vec<MailRow>,
    pub total: usize,
}

/// 服务器上一封邮件的标识和已读状态，即增量同步"轻量清单"里的一项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteState {
    pub remote_id: String,
    pub seen: bool,
}

/// 一个文件夹在服务器上的完整轻量清单。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FolderListing {
    /// 与缓存里 `folder` 字段同义的文件夹名
    pub folder: String,
    pub kind: FolderKind,
    pub mails: Vec<RemoteState>,
}

/// 本地缓存里一封邮件的状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LocalState {
    pub id: i64,
    pub remote_id: String,
    pub seen: bool,
    /// 本机改过已读状态，还没有写回服务器
    pub pending: bool,
}

/// 对账的结论。
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct SyncPlan {
    /// 需要下载正文的新邮件，按清单里的顺序
    pub fetch: Vec<String>,
    /// 服务器上已经没有、要从本地缓存删掉的邮件（本地行号）
    pub remove: Vec<i64>,
    /// 已读状态要改成服务器上的值的邮件（本地行号，新的已读状态）
    pub seen: Vec<(i64, bool)>,
}

/// 把服务器上的清单和本地缓存比对。清单必须是这个文件夹的完整清单。
///
/// - 服务器有、本地没有：下载。用户"仅从本机删除"过的（`hidden`）除外。
/// - 本地有、服务器没有：从本地删除。
/// - 两边都有但已读状态不同：以服务器为准。本机有修改还没写回的除外，
///   否则刚标的已读会被冲回未读。
pub(crate) fn plan_sync(
    remote: &[RemoteState],
    local: &[LocalState],
    hidden: &HashSet<String>,
) -> SyncPlan {
    let cached: HashMap<&str, &LocalState> =
        local.iter().map(|m| (m.remote_id.as_str(), m)).collect();
    let mut on_server = HashSet::with_capacity(remote.len());
    let mut plan = SyncPlan::default();

    for mail in remote {
        // 清单里出现重复标识时只处理第一次
        if !on_server.insert(mail.remote_id.as_str()) {
            continue;
        }
        match cached.get(mail.remote_id.as_str()) {
            Some(known) => {
                if known.seen != mail.seen && !known.pending {
                    plan.seen.push((known.id, mail.seen));
                }
            }
            None if hidden.contains(&mail.remote_id) => {}
            None => plan.fetch.push(mail.remote_id.clone()),
        }
    }
    plan.remove = local
        .iter()
        .filter(|m| !on_server.contains(m.remote_id.as_str()))
        .map(|m| m.id)
        .collect();
    plan
}

/// 账号是并发粒度；单账号内按文件夹/页顺序处理。只有取得位置才启动工作任务。
pub async fn run_accounts<T, F, Fut, Report>(
    items: Vec<T>,
    limit: usize,
    work: F,
    mut report: Report,
) where
    T: Clone + Send + 'static,
    F: Fn(T) -> Fut,
    Fut: std::future::Future<Output = crate::Result<()>> + Send + 'static,
    Report: FnMut(T, crate::Result<()>),
{
    use futures::StreamExt;
    let mut running = futures::stream::iter(items)
        .map(|item| {
            let handle = tokio::spawn(work(item.clone()));
            async move {
                let result = handle
                    .await
                    .unwrap_or_else(|_| Err(crate::Error::Protocol("账号收取任务意外结束".into())));
                (item, result)
            }
        })
        .buffer_unordered(limit.clamp(1, 128));
    while let Some((item, result)) = running.next().await {
        report(item, result);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    fn remote(id: &str, seen: bool) -> RemoteState {
        RemoteState { remote_id: id.into(), seen }
    }
    fn local(id: i64, remote_id: &str, seen: bool) -> LocalState {
        LocalState { id, remote_id: remote_id.into(), seen, pending: false }
    }

    #[test]
    fn 对账得出新邮件已消失和已读变化() {
        let server = [remote("a", true), remote("b", false), remote("c", false), remote("d", true)];
        let cache = [local(1, "a", false), local(2, "b", false), local(9, "gone", true)];
        let plan = plan_sync(&server, &cache, &HashSet::new());

        // c、d 是新邮件，按清单顺序下载
        assert_eq!(plan.fetch, vec!["c", "d"]);
        // gone 在服务器上已经没有
        assert_eq!(plan.remove, vec![9]);
        // a 在别处被读过；b 没有变化，不出现在结论里
        assert_eq!(plan.seen, vec![(1, true)]);
    }

    #[test]
    fn 完全一致时什么都不用做() {
        let server = [remote("a", true), remote("b", false)];
        let cache = [local(1, "a", true), local(2, "b", false)];
        assert_eq!(plan_sync(&server, &cache, &HashSet::new()), SyncPlan::default());
        assert_eq!(plan_sync(&[], &[], &HashSet::new()), SyncPlan::default());
    }

    #[test]
    fn 本机删除过的邮件不会再下载回来() {
        let hidden: HashSet<String> = ["b".to_string()].into();
        let plan = plan_sync(&[remote("a", false), remote("b", false)], &[], &hidden);
        assert_eq!(plan.fetch, vec!["a"]);
        assert!(plan.remove.is_empty());
    }

    #[test]
    fn 还没写回的已读修改不被服务器的旧状态覆盖() {
        let mut waiting = local(1, "a", true);
        waiting.pending = true;
        let plan = plan_sync(&[remote("a", false)], &[waiting.clone()], &HashSet::new());
        assert!(plan.seen.is_empty());

        // 但服务器上已经删掉的邮件，即使有待回写也要从本地移除
        let plan = plan_sync(&[], &[waiting], &HashSet::new());
        assert_eq!(plan.remove, vec![1]);
    }

    #[test]
    fn 文件夹标识变化后旧缓存全部移除并重新下载() {
        // IMAP 的邮件标识里带着 UIDVALIDITY，它一变，新旧标识就没有任何交集
        let server = [remote("imap:2:1", false), remote("imap:2:2", true)];
        let cache = [local(1, "imap:1:1", true), local(2, "imap:1:2", true)];
        let plan = plan_sync(&server, &cache, &HashSet::new());
        assert_eq!(plan.fetch, vec!["imap:2:1", "imap:2:2"]);
        assert_eq!(plan.remove, vec![1, 2]);
        assert!(plan.seen.is_empty());
    }

    #[test]
    fn 服务器清空后本地也清空() {
        let cache = [local(1, "a", false), local(2, "b", true)];
        let plan = plan_sync(&[], &cache, &HashSet::new());
        assert_eq!(plan.remove, vec![1, 2]);
        assert!(plan.fetch.is_empty());
    }

    #[test]
    fn 清单里的重复标识只处理一次() {
        let plan = plan_sync(&[remote("a", false), remote("a", true)], &[], &HashSet::new());
        assert_eq!(plan.fetch, vec!["a"]);
    }

    #[test]
    fn 旧版设置里没有新开关时缺省为开() {
        let old: ReceiveSettings =
            serde_json::from_str(r#"{"concurrency":8,"proxyUrl":null}"#).unwrap();
        assert!(old.mark_read_on_open);
        assert_eq!(old.concurrency, 8);
        let off: ReceiveSettings =
            serde_json::from_str(r#"{"concurrency":8,"proxyUrl":null,"markReadOnOpen":false}"#).unwrap();
        assert!(!off.mark_read_on_open);
        // 接口不传收取方式时沿用全量
        assert_eq!(ReceiveMode::default(), ReceiveMode::Full);
        assert_eq!(serde_json::to_string(&ReceiveMode::Sync).unwrap(), r#""sync""#);
    }
    #[tokio::test(start_paused = true)]
    async fn 单个账号失败不会中断其他账号且严格限制并行数() {
        for limit in [1, 3, 40] {
            let active = Arc::new(AtomicUsize::new(0));
            let peak = Arc::new(AtomicUsize::new(0));
            let mut result = Vec::new();
            run_accounts(
                (0..64).collect(),
                limit,
                |n| {
                    let active = active.clone();
                    let peak = peak.clone();
                    async move {
                        let count = active.fetch_add(1, Ordering::SeqCst) + 1;
                        peak.fetch_max(count, Ordering::SeqCst);
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                        active.fetch_sub(1, Ordering::SeqCst);
                        if n == 2 {
                            Err(crate::Error::NotFound)
                        } else {
                            Ok(())
                        }
                    }
                },
                |n, r| result.push((n, r.is_ok())),
            )
            .await;
            assert_eq!(result.len(), 64);
            assert_eq!(result.iter().filter(|(_, ok)| !ok).count(), 1);
            assert_eq!(peak.load(Ordering::SeqCst), limit);
        }
    }
}
