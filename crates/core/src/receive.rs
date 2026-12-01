//! 手动收信的范围、设置和本地只读邮件视图。
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReceiveSettings {
    pub concurrency: usize,
    /// 仅在收信时使用；可含代理凭据，不应出现在日志中。
    pub proxy_url: Option<String>,
}

impl Default for ReceiveSettings {
    fn default() -> Self {
        Self {
            concurrency: 40,
            proxy_url: None,
        }
    }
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
