//! 邮件收发与缓存。收取范围在启动时冻结，协议成功遍历后才清理对应类别的旧缓存。
use super::*;
use crate::auth::microsoft::Resource;
use crate::model::{Channel, SmtpEndpoint};
use crate::store::ReceiveResult;
use crate::graph::SeenWrite;
use crate::imap::receive::{SeenRequest, store_seen};
use crate::receive::{
    FetchedMail, FolderListing, FolderState, FolderView, MailContent, MailFilter, MailPage, MailScope, ReceiveFolders,
    ReceiveMode, ReceiveSettings, SyncHooks, plan_sync,
};

#[derive(Clone, Copy)]
enum RemoteRemoval {
    Trash,
    Permanent,
}

#[derive(Clone)]
pub(super) enum ReceiveRoute {
    Imap(ImapEndpoint, ImapAuth, Option<Resource>),
    Graph,
}

/// 标记已读或未读之后，写回服务器的情况。
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SeenOutcome {
    /// 这次已经写到服务器的邮件数
    pub synced: usize,
    /// 本机已改、服务器还没同步的邮件数；下次收取时会再试
    pub pending: usize,
    /// 没写成的原因，相同的只列一次
    pub errors: Vec<String>,
}

/// 同时向多少个账号的服务器回写已读状态。
const SEEN_ACCOUNTS: usize = 8;

/// 需要重新授权的邮箱，自动收取放慢到多久试一次（毫秒）。前端 src/lib/account.ts 里有一份同名的，两边要一致
pub const AUTO_AUTH_RETRY_MS: i64 = 6 * 60 * 60 * 1000;

impl ReceiveRoute {
    /// UIDVALIDITY 的命名空间只在当前服务器、登录用户、邮箱内成立。
    pub(super) fn source(&self, account: &Account) -> String {
        let identity = match self {
            Self::Imap(ep, auth, _) => {
                let login = match auth {
                    ImapAuth::Password { user, .. } | ImapAuth::XOAuth2 { user, .. } => user,
                };
                serde_json::json!([
                    "imap",
                    ep.host.to_ascii_lowercase(),
                    ep.port,
                    ep.security,
                    login
                ])
            }
            Self::Graph => serde_json::json!(["graph", account.email]),
        };
        identity.to_string()
    }
}

impl Core {
    pub fn receive_settings(&self) -> Result<ReceiveSettings> {
        self.store.receive_settings()
    }
    pub fn save_receive_settings(&self, settings: ReceiveSettings) -> Result<ReceiveSettings> {
        self.store.save_receive_settings(settings)
    }
    pub fn mail_list(
        &self,
        scope: &MailScope,
        folder: FolderView,
        offset: usize,
        limit: usize,
    ) -> Result<MailPage> {
        self.store.mail_list(scope, folder, offset, limit)
    }
    /// 与 `mail_list` 相同；给出 `recipient` 时只返回寄给这个地址的邮件。
    pub fn mail_list_for(
        &self,
        scope: &MailScope,
        folder: FolderView,
        recipient: Option<&str>,
        offset: usize,
        limit: usize,
    ) -> Result<MailPage> {
        self.store
            .mail_list_for(scope, folder, recipient, offset, limit)
    }
    /// 按范围、文件夹和附加条件查邮件，从新到旧。
    pub fn mail_search(
        &self,
        scope: &MailScope,
        folder: FolderView,
        filter: &crate::receive::MailFilter,
        offset: usize,
        limit: usize,
    ) -> Result<MailPage> {
        self.store.mail_search(scope, folder, filter, offset, limit)
    }
    /// 目前最大的邮件编号。编号按入库先后递增、不复用，比它大的就是之后才收下来的邮件。
    pub fn last_mail_id(&self) -> Result<i64> {
        self.store.last_mail_id()
    }
    /// 这一轮自动收取的邮箱：打开了自动收取的，按侧栏顺序。一个都没有时返回空，不算出错。
    ///
    /// 需要重新授权的放慢到每 `AUTO_AUTH_RETRY_MS` 试一次，从上次收取或检测算起，免得每隔几分钟拿错误的凭据去登录，
    /// 让服务商锁号或拉黑共用的代理出口；不完全停掉，是因为没带响应码的临时故障也会被当成登录被拒，隔一阵还能自己好。
    /// 之后换过凭据的马上回到名单（改了密码、检测被叫停时状态还没变）。`now` 由调用方给，方便测试。
    /// 手动收取、托盘收取全部、本地 API 的 refresh、等验证码不走这里，不受影响
    pub fn auto_receive_targets(&self, now: i64) -> Result<Vec<Account>> {
        self.store.auto_receive_accounts(now, AUTO_AUTH_RETRY_MS)
    }
    /// 一轮收取带来的新邮件，从新到旧，最多给 `limit` 封，`total` 是总数。
    ///
    /// "新"指三件事同时成立：编号大于收取前记下的 `last_id`（这一轮才入库）、还没读过、
    /// 邮件时间晚于 `since`。最后一条挡掉的是积压的旧邮件：第一次收取一个邮箱时，
    /// 几年前的未读邮件也是这一轮才入库的，但不该当成新邮件去提醒。已发送不算。
    pub fn new_mail(&self, last_id: i64, since: i64, limit: usize) -> Result<MailPage> {
        let filter = MailFilter { newer_than: Some(last_id), after: Some(since), unseen: true, ..MailFilter::default() };
        self.store.mail_search(&MailScope::All, FolderView::All, &filter, 0, limit)
    }
    /// 给升级前收下来的旧邮件补上验证码和验证链接的识别结果，一次最多 `limit` 封。
    /// 返回这次处理了几封；返回 0 说明已经全部补完。
    pub fn scan_verifications(&self, limit: usize) -> Result<usize> {
        self.store.scan_verifications(limit)
    }
    /// 取码表：这些邮箱各自最新的一封验证码（或验证链接）邮件，从新到旧，没有的邮箱不返回。
    /// 只查本机，不联网；规则见 `Store::latest_verifications`。
    pub fn latest_verifications(&self, ids: &[i64], since: i64, want: crate::receive::Wanted) -> Result<Vec<crate::receive::MailRow>> {
        self.store.latest_verifications(ids, since, want)
    }
    /// 按编号取一封邮件的列表信息；不属于这个账号（或不是寄给 `recipient` 的）时返回 `None`。
    pub fn mail_row_for(&self, account_id: i64, recipient: Option<&str>, id: i64) -> Result<Option<crate::receive::MailRow>> {
        self.store.mail_row_for(account_id, recipient, id)
    }
    pub fn mail_body(&self, id: i64) -> Result<String> {
        self.store.mail_body(id)
    }
    pub fn mail_content(&self, id: i64) -> Result<MailContent> {
        self.store.mail_content(id)
    }
    pub fn mail_unread_counts(&self) -> Result<HashMap<i64, u32>> {
        self.store.mail_unread_counts()
    }
    /// 各邮箱的新邮件数：上次点开以后才收下来、还没读的。侧栏数字显示的是它。
    pub fn mail_fresh_counts(&self) -> Result<HashMap<i64, u32>> {
        self.store.mail_fresh_counts()
    }
    /// 点开了这些邮箱：到现在为止收下来的都不再算新邮件。
    pub fn mark_accounts_viewed(&self, ids: &[i64]) -> Result<usize> {
        self.store.mark_accounts_viewed(ids)
    }
    /// 把范围和文件夹里的未读邮件全部标为已读。和 `mark_mail_seen` 一样只改本机并登记待回写，
    /// 返回（标了几封，要写回服务器的账号）；写回交给 `write_back_seen`。
    pub fn mark_all_read(&self, scope: &MailScope, folder: FolderView) -> Result<(usize, Vec<i64>)> {
        let ids = self.store.unread_mail_ids(scope, folder)?;
        let accounts = self.mark_mail_seen(&ids, true)?;
        Ok((ids.len(), accounts))
    }
    pub fn receive_targets(&self, scope: &MailScope) -> Result<Vec<Account>> {
        let mut accounts = self.list_accounts()?;
        match scope {
            MailScope::All => {}
            MailScope::Group { group_id } => {
                if let Some(id) = group_id
                    && !self.list_groups()?.iter().any(|g| g.id == *id)
                {
                    return Err(Error::NotFound);
                }
                accounts.retain(|a| a.group_id == *group_id);
            }
            MailScope::Accounts { ids } => {
                let ids: HashSet<_> = ids.iter().copied().collect();
                accounts.retain(|a| ids.contains(&a.id));
                if accounts.len() != ids.len() {
                    return Err(Error::Invalid("部分选中账号已被移除，请重新选择".into()));
                }
            }
        }
        if accounts.is_empty() {
            return Err(Error::Invalid("当前范围没有可收取的邮箱账号".into()));
        }
        Ok(accounts)
    }

    async fn ms_channel(&self, account: &Account) -> Result<Channel> {
        if let Some(channel) = account.channel {
            return Ok(channel);
        }
        let outcome = self.probe_account(account.id).await?;
        if !outcome.is_ok() {
            return Err(Error::Protocol(
                outcome
                    .error
                    .unwrap_or_else(|| "尚未找到可用的微软邮箱通道".into()),
            ));
        }
        outcome
            .channel
            .ok_or_else(|| Error::Protocol("尚未找到可用的微软邮箱通道".into()))
    }

    fn password_login(&self, a: &Account) -> Result<(MailServer, ImapAuth)> {
        let server = self.store.get_server(
            a.server_id
                .ok_or_else(|| Error::Invalid("请先为账号选择邮局".into()))?,
        )?;
        let password = self
            .store
            .get_secret(a.id, SecretKind::Password)?
            .ok_or_else(|| Error::Auth("请先填写邮箱密码或授权码".into()))?;
        Ok((
            server,
            ImapAuth::Password {
                user: a.imap_user().to_string(),
                password,
            },
        ))
    }

    // 同一账号的远端移动与全量对账必须串行，其他账号的收取仍可并发。
    async fn lock_mailbox(&self, id: i64) -> tokio::sync::OwnedMutexGuard<()> {
        self.mailbox_lock(id).lock_owned().await
    }

    /// 邮箱正被收取或别的远端操作占用时立即返回 `None`，不排队等待。
    fn try_lock_mailbox(&self, id: i64) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        self.mailbox_lock(id).try_lock_owned().ok()
    }

    fn mailbox_lock(&self, id: i64) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.mailbox_locks.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(lock) = locks.get(&id).and_then(Weak::upgrade) {
            lock
        } else {
            locks.retain(|_, v| v.strong_count() != 0);
            let lock = Arc::new(tokio::sync::Mutex::new(()));
            locks.insert(id, Arc::downgrade(&lock));
            lock
        }
    }

    pub(super) async fn receive_route(&self, account: &Account) -> Result<ReceiveRoute> {
        Ok(match account.provider {
            Provider::Imap => {
                let (server, auth) = self.password_login(account)?;
                ReceiveRoute::Imap(server_endpoint(&server), auth, None)
            }
            Provider::Microsoft => match self.ms_channel(account).await? {
                Channel::Graph => ReceiveRoute::Graph,
                Channel::Imap => ReceiveRoute::Imap(
                    probe::microsoft_imap_endpoint(),
                    ImapAuth::XOAuth2 {
                        user: account.email.clone(),
                        access_token: self
                            .tokens
                            .access_token(account.id, Resource::Outlook)
                            .await?,
                    },
                    Some(Resource::Outlook),
                ),
            },
        })
    }

    /// 全量收取一个账号。
    pub async fn receive_account(
        &self,
        target: &Account,
        folders: ReceiveFolders,
        progress: impl FnMut(usize) + Send,
    ) -> Result<()> {
        self.receive_account_with(target, folders, ReceiveMode::Full, progress)
            .await
    }

    /// 按指定方式收取一个账号。
    ///
    /// 全量：把范围内的邮件重新下载一遍，结束后清掉没再出现的旧邮件。
    /// 增量：每个文件夹取一份轻量清单和本地对账，只下载新邮件。
    ///
    /// 走哪个代理按这个邮箱自己的设置来（见 `proxy_for`）。
    pub async fn receive_account_with(
        &self,
        target: &Account,
        folders: ReceiveFolders,
        mode: ReceiveMode,
        progress: impl FnMut(usize) + Send,
    ) -> Result<()> {
        self.receive_inner(target, folders, mode, false, progress).await
    }

    /// 后台自动收取一个邮箱的收件箱和垃圾箱。
    ///
    /// 这个邮箱 `FULL_SYNC_EVERY` 之内照常对过账的，这一轮只找新邮件，不同步已读和删除，
    /// 间隔很短时也省流量；超过了（或者程序刚开）照常对账。
    pub async fn receive_account_auto(&self, target: &Account, progress: impl FnMut(usize) + Send) -> Result<()> {
        let recent = self.recently_reconciled(target.id);
        self.receive_inner(target, ReceiveFolders::Incoming, ReceiveMode::Sync, recent, progress).await
    }

    /// 等验证码时收一次：和自动收取一样只收收件箱和垃圾箱，最近对过账的只找新邮件。
    ///
    /// 邮箱正被收取或别的远端操作占着时不排队，直接返回 `Ok(false)`：别处收下来的邮件，
    /// 等待那边每秒查一次本机照样看得到。收了返回 `Ok(true)`。
    pub async fn receive_account_watch(&self, target: &Account, progress: impl FnMut(usize) + Send) -> Result<bool> {
        let Some(guard) = self.try_lock_mailbox(target.id) else {
            return Ok(false);
        };
        let recent = self.recently_reconciled(target.id);
        self.receive_locked(guard, target, ReceiveFolders::Incoming, ReceiveMode::Sync, recent, progress).await?;
        Ok(true)
    }

    /// 这个邮箱 `FULL_SYNC_EVERY` 之内照常对过账。
    fn recently_reconciled(&self, id: i64) -> bool {
        self.reconciled.lock().expect("lock").get(&id).is_some_and(|at| at.elapsed() < FULL_SYNC_EVERY)
    }

    /// `newest_only`：只找新邮件，不对账（见 `Reconciler`）。
    async fn receive_inner(
        &self,
        target: &Account,
        folders: ReceiveFolders,
        mode: ReceiveMode,
        newest_only: bool,
        progress: impl FnMut(usize) + Send,
    ) -> Result<()> {
        let guard = self.lock_mailbox(target.id).await;
        self.receive_locked(guard, target, folders, mode, newest_only, progress).await
    }

    /// 已经拿到这个邮箱的锁以后真正去收；锁在收完（连同转发入队）以后放开。
    async fn receive_locked(
        &self,
        _guard: tokio::sync::OwnedMutexGuard<()>,
        target: &Account,
        folders: ReceiveFolders,
        mode: ReceiveMode,
        newest_only: bool,
        mut progress: impl FnMut(usize) + Send,
    ) -> Result<()> {
        // 已经拿到邮箱锁、还没读凭据：这以后的探测和换令牌结论都比这次收取新
        let started_at = crate::model::now_ms();
        // 转发规则要知道这一轮新到了哪些邮件：记下开始的时刻和库里最大的行号（程序中途退出时留在库里）
        let watch = self.forward_watch(target.id);
        // 取代理也算在这次收取里：代理池空了、指定的代理被删了，同样要记到账号上。
        // 取不到时不联网，进去就报错（不会改走直连）
        let (proxy, proxy_error) = match self.proxy_for(target.id) {
            Ok(proxy) => (proxy, None),
            Err(error) => (None, Some(error)),
        };
        let outcome = crate::netroute::with_proxy(proxy.as_deref(), async {
            if let Some(error) = proxy_error {
                return Err(error);
            }
            let account = self.get_account(target.id)?;
            if account.email != target.email || account.created_at != target.created_at {
                return Err(Error::NotFound);
            }
            let mut nonce = [0u8; 16];
            getrandom::fill(&mut nonce)
                .map_err(|_| Error::Protocol("生成本次同步标识失败".into()))?;
            let round = format!("{:032x}", u128::from_be_bytes(nonce));
            // 只收最近多少天：全量只下载这以后的，增量不下载这以前、本地还没有的
            let settings = self.receive_settings()?;
            let since = settings.since(crate::model::now_ms());
            let route = self.receive_route(&account).await?;
            let source = route.source(&account);
            // 先把本机改过、还没写回的已读状态补上，这样接下来看到的服务器状态就是改过之后的。
            // 写不成只是继续留在待回写里，不影响收取。
            self.flush_seen(&account, &route, &source).await;
            let mut save = |messages: &[FetchedMail]| {
                self.store
                    .save_mail_page(&account, &round, &source, messages)?;
                progress(messages.len());
                Ok(())
            };
            let mut hooks = Reconciler {
                core: self,
                account: &account,
                source: &source,
                history_days: settings.history_days,
                newest_only,
            };
            // 结果里的 Some 是增量同步时在服务器上看到的文件夹；None 表示做的是全量
            let (resource, result) = match route {
                ReceiveRoute::Imap(ep, auth, resource) => (
                    resource,
                    match mode {
                        ReceiveMode::Full => crate::imap::receive::fetch(&ep, &auth, folders, since, &mut save)
                            .await
                            .map(|()| None),
                        ReceiveMode::Sync => {
                            crate::imap::receive::sync_with(&ep, &auth, folders, since, &mut hooks, &mut save)
                                .await
                                .map(Some)
                        }
                    },
                ),
                ReceiveRoute::Graph => {
                    let token = || async {
                        Ok(self
                            .tokens
                            .access_token(account.id, Resource::Graph)
                            .await?)
                    };
                    // Graph 的新邮件要逐封请求；本地一封都没有时，走每页带正文的全量路径更快
                    let incremental = mode == ReceiveMode::Sync
                        && self.store.has_cached_mail(account.id, &source, folders)?;
                    (
                        Some(Resource::Graph),
                        if incremental {
                            crate::graph::sync_with(self.http.as_ref(), token, folders, since, &mut hooks, &mut save)
                                .await
                                .map(Some)
                        } else {
                            crate::graph::fetch_refreshing(self.http.as_ref(), token, folders, since, &mut save)
                                .await
                                .map(|()| None)
                        },
                    )
                }
            };
            if let Some(resource) = resource
                && matches!(&result, Err(Error::Auth(_)))
            {
                self.tokens.invalidate(account.id, resource);
            }
            match result? {
                // 全量：成功遍历了每个文件夹，按批次号清掉这一轮没再出现的旧邮件。
                // 记着的文件夹状态是上次对账时的，和全量后的缓存不一定对得上，忘掉，下一轮照常对账
                None => self
                    .store
                    .finish_mail_round(&account, &round, folders, since)
                    .and_then(|()| self.store.clear_folder_states(account.id)),
                // 增量：每个文件夹已经各自对过账，这里只清掉服务器上已经没有的文件夹
                Some(present) => self
                    .store
                    .drop_missing_folders(&account, &source, folders, &present),
            }?;
            if !newest_only {
                self.reconciled.lock().expect("lock").insert(account.id, std::time::Instant::now());
            }
            // 第一次收完：收下来的都是积压，从这里开始算新邮件
            self.store.start_counting_fresh(account.id)
        })
        .await;
        // 中途失败时已经存下的那几页同样入队：下一轮的起点会越过它们，这时不入队就漏了
        if let Some(watch) = watch {
            self.queue_forwards(target.id, watch);
        }
        self.record_receive(target, started_at, &outcome);
        outcome
    }

    /// 把这次收取的结果记到账号上。写不进去（比如恢复备份后连接已只读）就算了，不影响收取本身的结果。
    fn record_receive(&self, target: &Account, started_at: i64, outcome: &Result<()>) {
        let message;
        let result = match outcome {
            Ok(()) => ReceiveResult::Ok,
            // 账号删掉或换了人、叫停了：不记
            Err(Error::NotFound | Error::Cancelled) => return,
            Err(error) => {
                message = error.to_string();
                let revoked = matches!(error, Error::Auth(_))
                    && match target.provider {
                        // 密码账号收取时的授权错误只有两种：登录被拒、没存密码（见 password_login）
                        Provider::Imap => true,
                        // 微软账号只认这次收取开始以后换令牌确认的失效；缺权限、XOAUTH2 被拒、Graph 401/403 都不算
                        Provider::Microsoft => self.tokens.revoked_since(target.id, started_at),
                    };
                if revoked { ReceiveResult::Revoked(&message) } else { ReceiveResult::Failed(&message) }
            }
        };
        let _ = self
            .store
            .record_receive_result(target.id, target.created_at, started_at, crate::model::now_ms(), result);
    }

    /// 把一个文件夹的服务器清单和本地缓存对账：立即应用"删除"和"已读变化"，返回要下载的新邮件。
    fn reconcile(
        &self,
        account: &Account,
        source: &str,
        listing: &FolderListing,
    ) -> Result<Vec<String>> {
        let local = self.store.mail_states(account.id, source, &listing.folder)?;
        // 早于"只收最近多少天"的邮件和仅从本机删除过的一样：本地没有就不下载
        let mut skip = self.store.hidden_mail(account.id, source, &listing.folder)?;
        skip.extend(listing.older.iter().cloned());
        let plan = plan_sync(&listing.mails, &local, &skip);
        self.store.apply_sync(account, &plan)?;
        Ok(plan.fetch)
    }

    /// 把一批邮件标为已读或未读：先改本机并登记待回写，再尝试写到各自的邮箱服务器。
    ///
    /// 写服务器失败不算这个操作失败：本机已经改好，待回写会在下次收取这个账号时重试。
    /// 账号正在收取时不抢连接，同样留到下次。
    pub async fn set_mail_seen(&self, ids: &[i64], seen: bool) -> Result<SeenOutcome> {
        let accounts = self.mark_mail_seen(ids, seen)?;
        self.write_back_seen(&accounts).await
    }

    /// 第一步：只改本机并登记待回写，不碰网络。返回有修改需要写回的账号。
    /// 界面层可以在这一步之后立刻刷新，再去做第二步。
    pub fn mark_mail_seen(&self, ids: &[i64], seen: bool) -> Result<Vec<i64>> {
        self.store.queue_seen(ids, seen)
    }

    /// 第二步：把这些账号还没写回的已读修改写到各自的邮箱服务器。
    pub async fn write_back_seen(&self, accounts: &[i64]) -> Result<SeenOutcome> {
        use futures::StreamExt;
        let results: Vec<(usize, Vec<String>)> = futures::stream::iter(accounts.iter().copied())
            .map(|account_id| async move {
                let Some(_guard) = self.try_lock_mailbox(account_id) else {
                    return (0, Vec::new());
                };
                let Ok(account) = self.get_account(account_id) else {
                    return (0, Vec::new());
                };
                let flushed = async {
                    let proxy = self.proxy_for(account_id)?;
                    crate::netroute::with_proxy(proxy.as_deref(), async {
                        let route = self.receive_route(&account).await?;
                        let source = route.source(&account);
                        Ok(self.flush_seen(&account, &route, &source).await)
                    })
                    .await
                }
                .await;
                // 代理配置有问题，或者连怎么登录都确定不了（比如密码被清掉了）：全部留待下次
                flushed.unwrap_or_else(|error| {
                    let reason = error.to_string();
                    if let Ok(pending) = self.store.pending_seen(account_id) {
                        let ids: Vec<i64> = pending.iter().map(|p| p.mail_id).collect();
                        let _ = self.store.fail_seen(&ids, &reason);
                    }
                    (0, vec![reason])
                })
            })
            .buffer_unordered(SEEN_ACCOUNTS)
            .collect()
            .await;

        let mut outcome = SeenOutcome::default();
        for (stored, errors) in results {
            outcome.synced += stored;
            for error in errors {
                if !outcome.errors.contains(&error) {
                    outcome.errors.push(error);
                }
            }
        }
        for account_id in accounts {
            outcome.pending += self.store.pending_seen(*account_id)?.len();
        }
        Ok(outcome)
    }

    /// 把一个账号还没写回的已读修改写到服务器，返回（写成的数量，没写成的原因）。
    ///
    /// 结果都记在待回写记录上，不向上报错。调用方必须已经持有这个账号的邮箱锁，并处在代理作用域里。
    async fn flush_seen(
        &self,
        account: &Account,
        route: &ReceiveRoute,
        source: &str,
    ) -> (usize, Vec<String>) {
        let Ok(pending) = self.store.pending_seen(account.id) else {
            return (0, Vec::new());
        };
        // 收取来源（服务器、登录名、通道）已经换过的邮件，编号在新来源下没有意义，写不回去了
        let (pending, stale): (Vec<_>, Vec<_>) =
            pending.into_iter().partition(|p| p.source_key == source);
        let stale: Vec<i64> = stale.iter().map(|p| p.mail_id).collect();
        let _ = self.store.abandon_seen(&stale);
        if pending.is_empty() {
            return (0, Vec::new());
        }
        let all: Vec<i64> = pending.iter().map(|p| p.mail_id).collect();
        let mut stored = 0;
        let mut errors: Vec<String> = Vec::new();
        let mut note = |reason: &str| {
            if !errors.iter().any(|known| known == reason) {
                errors.push(reason.to_string());
            }
        };

        match route {
            ReceiveRoute::Imap(endpoint, auth, resource) => {
                let requests: Vec<SeenRequest> = pending
                    .iter()
                    .map(|p| SeenRequest {
                        mail_id: p.mail_id,
                        folder: p.folder.clone(),
                        kind: p.kind,
                        remote_id: p.remote_id.clone(),
                        seen: p.seen,
                    })
                    .collect();
                match store_seen(endpoint, auth, &requests).await {
                    Ok(report) => {
                        stored = report.stored.len();
                        let _ = self.store.settle_seen(&report.stored);
                        let abandoned: Vec<i64> = report.abandoned.iter().map(|(id, _)| *id).collect();
                        let _ = self.store.abandon_seen(&abandoned);
                        for (id, reason) in report.failed.iter().chain(&report.abandoned) {
                            note(reason);
                            if report.failed.iter().any(|(failed, _)| failed == id) {
                                let _ = self.store.fail_seen(&[*id], reason);
                            }
                        }
                    }
                    Err(error) => {
                        if let Some(resource) = resource
                            && matches!(error, Error::Auth(_))
                        {
                            self.tokens.invalidate(account.id, *resource);
                        }
                        let reason = error.to_string();
                        let _ = self.store.fail_seen(&all, &reason);
                        note(&reason);
                    }
                }
            }
            ReceiveRoute::Graph => {
                let token = match self.tokens.access_token(account.id, Resource::GraphWrite).await {
                    Ok(token) => token,
                    Err(failure) => {
                        let reason = Error::from(failure).to_string();
                        let _ = self.store.fail_seen(&all, &reason);
                        note(&reason);
                        return (0, errors);
                    }
                };
                let mut remaining = pending.iter();
                while let Some(p) = remaining.next() {
                    match crate::graph::set_read(self.http.as_ref(), &token, p.kind, &p.remote_id, p.seen).await {
                        Ok(SeenWrite::Stored) => {
                            stored += 1;
                            let _ = self.store.settle_seen(&[(p.mail_id, p.seen)]);
                        }
                        Ok(SeenWrite::Gone) => {
                            let _ = self.store.abandon_seen(&[p.mail_id]);
                        }
                        Err(error) => {
                            let reason = error.to_string();
                            note(&reason);
                            let _ = self.store.fail_seen(&[p.mail_id], &reason);
                            // 没有权限或连不上时，后面的也不会成功，不再逐封去试
                            if matches!(error, Error::Auth(_) | Error::Network(_)) {
                                if matches!(error, Error::Auth(_)) {
                                    self.tokens.invalidate(account.id, Resource::GraphWrite);
                                }
                                let rest: Vec<i64> = remaining.map(|p| p.mail_id).collect();
                                let _ = self.store.fail_seen(&rest, &reason);
                                break;
                            }
                        }
                    }
                }
            }
        }
        (stored, errors)
    }

    // 不读取凭据，不建立网络连接。与同一账号正在进行的收信或远端删除串行。
    pub async fn delete_mail_local(&self, id: i64) -> Result<()> {
        let loc = self.store.mail_locator(id)?;
        let _guard = self.lock_mailbox(loc.account_id).await;
        self.store.delete_mail_local(id)
    }

    pub async fn purge_mail(&self, id: i64) -> Result<()> {
        self.remove_remote_mail(id, RemoteRemoval::Permanent).await
    }

    pub async fn trash_mail(&self, id: i64) -> Result<()> {
        self.remove_remote_mail(id, RemoteRemoval::Trash).await
    }

    async fn remove_remote_mail(&self, id: i64, mode: RemoteRemoval) -> Result<()> {
        let loc = self.store.mail_locator(id)?;
        let Some(source) = &loc.source_key else {
            return Err(Error::Invalid(
                "这封邮件来自旧版缓存，请重新收取后再操作服务器上的邮件".into(),
            ));
        };
        let _guard = self.lock_mailbox(loc.account_id).await;
        if self.store.mail_locator(id)? != loc {
            return Err(Error::Invalid("邮件位置已变化，请重新收取后再操作".into()));
        }
        let account = self.get_account(loc.account_id)?;
        let proxy = self.proxy_for(account.id)?;
        crate::netroute::with_proxy(proxy.as_deref(), async {
            let route = self.receive_route(&account).await?;
            if route.source(&account) != *source {
                return Err(Error::Invalid(
                    "收信服务器、登录名或通道已变化，请重新收取后再操作".into(),
                ));
            }
            let (resource, result) = match route {
                ReceiveRoute::Imap(ep, auth, resource) => (
                    resource,
                    match mode {
                        RemoteRemoval::Permanent => crate::imap::receive::permanent_delete(&ep, &auth, &loc.folder, loc.kind, &loc.remote_id).await,
                        RemoteRemoval::Trash => crate::imap::receive::trash(&ep, &auth, &loc.folder, loc.kind, &loc.remote_id).await,
                    },
                ),
                ReceiveRoute::Graph => {
                    let token = self
                        .tokens
                        .access_token(account.id, Resource::GraphWrite)
                        .await?;
                    (
                        Some(Resource::GraphWrite),
                        match mode {
                            RemoteRemoval::Permanent => crate::graph::permanent_delete(self.http.as_ref(), &token, loc.kind, &loc.remote_id).await,
                            RemoteRemoval::Trash => crate::graph::trash(self.http.as_ref(), &token, loc.kind, &loc.remote_id).await,
                        },
                    )
                }
            };
            if let Some(resource) = resource
                && matches!(&result, Err(Error::Auth(_)))
            {
                self.tokens.invalidate(account.id, resource);
            }
            result?;
            self.store.forget_removed(id, &loc)
        })
        .await
    }

    pub async fn send_mail(
        &self,
        id: i64,
        expected_from: &str,
        to: &str,
        subject: &str,
        body: &str,
    ) -> Result<()> {
        let account = self.get_account(id)?;
        if !account.email.eq_ignore_ascii_case(expected_from) {
            return Err(Error::Invalid(
                "发件账号已变化，请重新选择并核对发件地址".into(),
            ));
        }
        let to = to.trim();
        let draft = crate::smtp::submission::draft(&account.email, to, subject, body)?;
        let proxy = self.proxy_for(account.id)?;
        crate::netroute::with_proxy(proxy.as_deref(), async {
            match account.provider {
                Provider::Imap => {
                    let (server, auth) = self.password_login(&account)?;
                    let endpoint = server.smtp.ok_or_else(|| {
                        Error::Invalid(
                            "该邮局尚未配置 SMTP 发信服务器，请先在邮局管理中填写".into(),
                        )
                    })?;
                    crate::smtp::submission::submit(
                        &endpoint,
                        server.accept_invalid_certs,
                        &auth,
                        &draft,
                    )
                    .await
                }
                Provider::Microsoft => {
                    let channel = self.ms_channel(&account).await?;
                    let resource = match channel {
                        Channel::Imap => Resource::SmtpSend,
                        Channel::Graph => Resource::GraphSend,
                    };
                    let token =
                        self.tokens
                            .access_token(id, resource)
                            .await
                            .map_err(|e| match e.kind {
                                microsoft::TokenFailureKind::Scope => Error::Auth(format!(
                                    "此账号缺少 {} 发信权限，请重新授权",
                                    resource.label()
                                )),
                                _ => Error::from(e),
                            })?;
                    let result = match channel {
                        Channel::Graph => {
                            crate::graph::send(
                                self.http.as_ref(),
                                &token,
                                &account.email,
                                to,
                                subject,
                                body,
                            )
                            .await
                        }
                        Channel::Imap => {
                            crate::smtp::submission::submit(
                                &SmtpEndpoint {
                                    host: "smtp-mail.outlook.com".into(),
                                    port: 587,
                                    security: ImapSecurity::StartTls,
                                },
                                false,
                                &ImapAuth::XOAuth2 {
                                    user: account.email.clone(),
                                    access_token: token,
                                },
                                &draft,
                            )
                            .await
                        }
                    };
                    if matches!(&result, Err(Error::Auth(_))) {
                        self.tokens.invalidate(id, resource);
                    }
                    result
                }
            }
        })
        .await
    }
}


/// 自动收取只找新邮件的邮箱，隔多久照常对一次账（同步已读和删除）。
const FULL_SYNC_EVERY: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// 增量收取时回答收取过程的几个问题。
///
/// - 照常对账：拿完整清单和本地缓存比（`Core::reconcile`）。
/// - IMAP 的文件夹和上次对完账时一模一样（UIDVALIDITY、UIDNEXT、EXISTS、HIGHESTMODSEQ 都没变，
///   "只收最近多少天"没改，也没有要补齐收件人的旧缓存）：整个跳过。只有服务器支持 CONDSTORE 才会跳过。
/// - `newest_only`：只找新邮件，不对账。IMAP 从上次对账时的 UIDNEXT 往后找，Graph 只看最新一页。
struct Reconciler<'a> {
    core: &'a Core,
    account: &'a Account,
    source: &'a str,
    history_days: u32,
    newest_only: bool,
}

impl SyncHooks for Reconciler<'_> {
    fn unchanged(&mut self, folder: &str, now: &FolderState) -> Result<bool> {
        let store = &self.core.store;
        let Some((saved, days)) = store.folder_state(self.account.id, self.source, folder)? else {
            return Ok(false);
        };
        Ok(now.mod_seq.is_some()
            && saved == *now
            && days == self.history_days
            && !store.has_stale_mail(self.account.id, self.source, folder)?)
    }

    fn new_since(&mut self, folder: &str, now: &FolderState) -> Result<Option<u32>> {
        if !self.newest_only {
            return Ok(None);
        }
        let saved = self.core.store.folder_state(self.account.id, self.source, folder)?;
        // 编号空间换过、"只收最近"改过的，起点不作数，照常对账
        Ok(saved
            .filter(|(saved, days)| saved.validity == now.validity && *days == self.history_days)
            .and_then(|(saved, _)| saved.uid_next))
    }

    fn newest_only(&mut self, _folder: &str) -> bool {
        self.newest_only
    }

    fn choose(&mut self, listing: &FolderListing) -> Result<Vec<String>> {
        self.core.reconcile(self.account, self.source, listing)
    }

    fn pick_new(&mut self, folder: &str, candidates: &[String], older: &HashSet<String>) -> Result<Vec<String>> {
        let store = &self.core.store;
        let known: HashSet<String> =
            store.mail_states(self.account.id, self.source, folder)?.into_iter().map(|mail| mail.remote_id).collect();
        let hidden = store.hidden_mail(self.account.id, self.source, folder)?;
        Ok(candidates
            .iter()
            .filter(|id| !known.contains(*id) && !hidden.contains(*id) && !older.contains(*id))
            .cloned()
            .collect())
    }

    fn finished(&mut self, folder: &str, state: &FolderState) -> Result<()> {
        self.core.store.save_folder_state(self.account.id, self.source, folder, state, self.history_days)
    }
}

#[cfg(test)]
#[path = "sync_tests.rs"]
pub(crate) mod sync_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::fake::{FakeHttp, json};
    use crate::probe::tests::FakeTester;
    use crate::store::tests::memory_store;

    #[test]
    fn 自动收取只收打开了的邮箱且新邮件不含积压已读和已发送() -> Result<()> {
        use crate::receive::FolderKind;
        let store = Arc::new(memory_store());
        let core = Core::with_parts(
            store.clone(),
            Arc::new(FakeHttp::new(|_| unreachable!())),
            Arc::new(FakeTester::default()),
        );
        let mut ids = Vec::new();
        for name in ["a", "b", "c"] {
            ids.push(store.insert_account(&NewAccount::microsoft(format!("{name}@example.test"), None), &[])?);
        }
        assert!(core.auto_receive_targets(crate::model::now_ms())?.is_empty(), "新加的邮箱缺省不自动收取");
        assert_eq!(core.set_accounts_auto_receive(&[ids[0], ids[2], ids[0]], true)?, 2);
        let emails = |core: &Core| -> Result<Vec<String>> {
            Ok(core.auto_receive_targets(crate::model::now_ms())?.into_iter().map(|account| account.email).collect())
        };
        assert_eq!(emails(&core)?, ["a@example.test", "c@example.test"]);
        assert!(core.set_accounts_auto_receive(&[ids[1], -5], true).is_err());
        assert_eq!(emails(&core)?, ["a@example.test", "c@example.test"], "整批没改");
        core.set_accounts_auto_receive(&[ids[2]], false)?;
        assert_eq!(emails(&core)?, ["a@example.test"]);

        let mail = |kind: FolderKind, uid: &str, stamp: i64, seen: bool| FetchedMail {
            folder: kind.as_str().to_string(),
            kind,
            remote_id: uid.into(),
            subject: uid.into(),
            sender: "sender@example.test".into(),
            recipients: vec![],
            received_at: stamp,
            seen,
            body: if uid == "code" { "你的验证码是 604815，10 分钟内有效。".into() } else { "正文".into() },
            html: None,
            complete: true,
            inline_images: vec![],
            attachments: None,
        };
        let a = store.get_account(ids[0])?;
        let b = store.get_account(ids[1])?;
        // 这一轮之前就在库里的
        store.save_mail_page(&a, "r1", "fixture", &[mail(FolderKind::Inbox, "before", 9_000, false)])?;
        let last = core.last_mail_id()?;
        assert_eq!(core.new_mail(last, 0, 10)?.total, 0);
        // 这一轮收下来的：一封新的、一封进了垃圾箱的、一封几年前的积压、一封在别处读过的、一封自己发出去的
        store.save_mail_page(
            &a,
            "r2",
            "fixture",
            &[
                mail(FolderKind::Inbox, "code", 9_500, false),
                mail(FolderKind::Inbox, "backlog", 100, false),
                mail(FolderKind::Inbox, "read", 9_600, true),
                mail(FolderKind::Sent, "sent", 9_700, false),
                // 重新收到的旧邮件编号不变，不算新的
                mail(FolderKind::Inbox, "before", 9_000, false),
            ],
        )?;
        store.save_mail_page(&b, "r2", "fixture", &[mail(FolderKind::Junk, "junk", 9_800, false)])?;
        let page = core.new_mail(last, 5_000, 10)?;
        let found: Vec<_> = page.items.iter().map(|row| (row.subject.as_str(), row.email.as_str(), row.code.as_deref())).collect();
        assert_eq!(found, [("junk", "b@example.test", None), ("code", "a@example.test", Some("604815"))]);
        assert_eq!(page.total, 2);
        // 只要最新的一封时，总数照样是全部
        let top = core.new_mail(last, 5_000, 1)?;
        assert_eq!((top.items.len(), top.total, top.items[0].subject.as_str()), (1, 2, "junk"));
        // 邮件时间要晚于给出的时刻
        assert_eq!(core.new_mail(last, 9_500, 10)?.total, 1);
        // 下一轮从新的水位算起
        assert_eq!(core.new_mail(core.last_mail_id()?, 0, 10)?.total, 0);
        Ok(())
    }

    #[test]
    fn 分组与多选在启动时固定且空选择不扩大范围() -> Result<()> {
        let store = Arc::new(memory_store());
        let core = Core::with_parts(
            store.clone(),
            Arc::new(FakeHttp::new(|_| unreachable!())),
            Arc::new(FakeTester::default()),
        );
        let g = core.create_group("测试组")?;
        let mut ids = Vec::new();
        for (i, group) in [Some(g.id), Some(g.id), None].into_iter().enumerate() {
            ids.push(store.insert_account(
                &NewAccount::microsoft(format!("{i}@example.test"), None).in_group(group),
                &[],
            )?);
        }
        let members = core.receive_targets(&MailScope::Group {
            group_id: Some(g.id),
        })?;
        store.set_accounts_group(&[ids[0]], None)?;
        assert_eq!(members.len(), 2);
        assert_eq!(
            core.receive_targets(&MailScope::Group { group_id: None })?
                .len(),
            2
        );
        assert_eq!(core.receive_targets(&MailScope::All)?.len(), 3);
        assert_eq!(
            core.receive_targets(&MailScope::Accounts {
                ids: vec![ids[2], ids[1], ids[1]]
            })?
            .len(),
            2
        );
        assert!(
            core.receive_targets(&MailScope::Accounts { ids: vec![] })
                .is_err()
        );
        assert!(
            core.receive_targets(&MailScope::Accounts {
                ids: vec![ids[2], -44]
            })
            .is_err()
        );
        assert!(
            core.receive_targets(&MailScope::Group {
                group_id: Some(-44)
            })
            .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    async fn 移动仅在远端确认后清理指定账号与文件夹的邮件() -> Result<()> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let store = Arc::new(memory_store());
        let mut ms = NewAccount::microsoft("fixture@example.invalid", None);
        ms.channel = Some(Channel::Graph);
        let id = store.insert_account(&ms, &[(SecretKind::RefreshToken, "fixture")])?;
        let moves = Arc::new(AtomicUsize::new(0));
        let called = moves.clone();
        let http = Arc::new(FakeHttp::new(move |c| {
            if !c.form.is_empty() {
                return json(
                    200,
                    r#"{"access_token":"ok","expires_in":3600,"scope":"Mail.ReadWrite"}"#,
                );
            }
            if c.url.ends_with("/move") {
                assert!(c.url.ends_with("/inbox/messages/inbox-id/move"));
                return if called.fetch_add(1, Ordering::Relaxed) == 0 {
                    json(403, "")
                } else {
                    json(201, r#"{"id":"inbox-id"}"#)
                };
            }
            let uid = if c.url.contains("/inbox/") {
                "inbox-id"
            } else {
                "junk-id"
            };
            json(200, &serde_json::json!({"value":[{"id":uid,"subject":"fixture","receivedDateTime":"2025-01-01T00:00:00Z",
                "isRead":false,"body":{"contentType":"html","content":"<b>原文</b>"}}]}).to_string())
        }));
        let core = Core::with_parts(store.clone(), http, Arc::new(FakeTester::default()));
        core.receive_account(
            &core.get_account(id)?,
            ReceiveFolders::Incoming,
            |_| {},
        )
        .await?;
        let inbox_id = core
            .mail_list(&MailScope::All, FolderView::Inbox, 0, 10)?
            .items[0]
            .id;
        assert!(matches!(
            core.trash_mail(inbox_id).await,
            Err(Error::Auth(_))
        ));
        assert_eq!(
            core.mail_content(inbox_id)?.html.as_deref(),
            Some("<b>原文</b>")
        );
        assert_eq!(core.mail_unread_counts()?[&id], 2);
        core.trash_mail(inbox_id).await?;
        assert!(matches!(core.mail_content(inbox_id), Err(Error::NotFound)));
        assert_eq!(core.mail_unread_counts()?[&id], 1);
        assert_eq!(
            core.mail_list(&MailScope::All, FolderView::Junk, 0, 10)?
                .total,
            1
        );
        assert!(matches!(
            core.trash_mail(inbox_id).await,
            Err(Error::NotFound)
        ));
        assert_eq!(moves.load(Ordering::Relaxed), 2);
        Ok(())
    }

    #[tokio::test]
    async fn 本地删除不鉴权不联系服务器_永久删除仅在远端确认后移除() -> Result<()> {
        use crate::receive::FolderKind;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let store = Arc::new(memory_store());
        let mut ms = NewAccount::microsoft("owner@example.invalid", None);
        ms.channel = Some(Channel::Graph);
        let aid = store.insert_account(&ms, &[(SecretKind::RefreshToken, "fixture")])?;
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let http = Arc::new(FakeHttp::new(move |c| {
            if !c.form.is_empty() {
                return json(200, r#"{"access_token":"ok","expires_in":3600,"scope":"Mail.ReadWrite"}"#);
            }
            assert!(c.url.ends_with("/inbox/messages/purge/permanentDelete"), "不应触及其他邮件");
            assert_eq!(c.bearer.as_deref(), Some("ok"));
            assert!(c.json.is_none());
            json(match counter.fetch_add(1, Ordering::SeqCst) { 0 => 403, 1 => 503, _ => 204 }, "")
        }));
        let core = Core::with_parts(store.clone(), http.clone(), Arc::new(FakeTester::default()));
        let a = core.get_account(aid)?;
        let mail = |uid: &str| FetchedMail {
            folder: "收件箱".into(), kind: FolderKind::Inbox, remote_id: uid.into(),
            subject: uid.into(), sender: String::new(), recipients: vec![], received_at: 1, seen: false,
            body: uid.into(), html: None, complete: true, inline_images: vec![], attachments: None,
        };
        let source = ReceiveRoute::Graph.source(&a);
        store.save_mail_page(&a, "r1", &source, &[mail("local"), mail("purge"), mail("keep")])?;
        let items = core.mail_list(&MailScope::All, FolderView::All, 0, 10)?.items;
        let id = |sub: &str| items.iter().find(|r| r.subject == sub).unwrap().id;
        core.delete_mail_local(id("local")).await?;
        assert!(http.calls().is_empty());
        assert!(matches!(core.mail_content(id("local")), Err(Error::NotFound)));
        assert_eq!(core.mail_unread_counts()?[&aid], 2);
        store.save_mail_page(&a, "r2", &source, &[mail("local"), mail("purge"), mail("keep")])?;
        assert_eq!(core.mail_list(&MailScope::All, FolderView::All, 0, 10)?.total, 2);
        for _ in 0..2 {
            assert!(core.purge_mail(id("purge")).await.is_err());
            assert_eq!(core.mail_content(id("purge"))?.text, "purge");
            assert_eq!(core.mail_unread_counts()?[&aid], 2);
        }
        core.purge_mail(id("purge")).await?;
        assert!(matches!(core.mail_content(id("purge")), Err(Error::NotFound)));
        assert_eq!(core.mail_unread_counts()?[&aid], 1);
        assert_eq!(core.mail_content(id("keep"))?.text, "keep");
        assert!(core.purge_mail(id("purge")).await.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        Ok(())
    }

    #[tokio::test]
    async fn 同一邮箱串行不阻塞其他邮箱且来源变化禁止远端移动() -> Result<()> {
        let store = Arc::new(memory_store());
        let core = Core::with_parts(
            store.clone(),
            Arc::new(FakeHttp::new(|_| panic!("来源变化时不应向 Graph 发出请求"))),
            Arc::new(FakeTester::default()),
        );
        let mut ms = NewAccount::microsoft("fixture@example.invalid", None);
        ms.channel = Some(Channel::Graph);
        let id = store.insert_account(&ms, &[])?;
        let guard = core.lock_mailbox(id).await;
        assert!(
            tokio::time::timeout(Duration::from_millis(2), core.lock_mailbox(id))
                .await
                .is_err()
        );
        let other = tokio::time::timeout(Duration::from_secs(1), core.lock_mailbox(id + 1))
            .await
            .unwrap();
        drop((guard, other));
        store.save_mail_page(
            &core.get_account(id)?,
            "old",
            "different-endpoint",
            &[FetchedMail {
                folder: "folder".into(),
                kind: crate::receive::FolderKind::Inbox,
                remote_id: "id".into(),
                subject: String::new(),
                sender: String::new(),
                recipients: vec![],
                received_at: 1,
                seen: true,
                body: "test".into(),
                html: None,
                complete: true, inline_images: vec![], attachments: None,
            }],
        )?;
        let row_id = core
            .mail_list(&MailScope::All, FolderView::All, 0, 1)?
            .items[0]
            .id;
        assert!(matches!(
            core.trash_mail(row_id).await,
            Err(Error::Invalid(_))
        ));
        assert_eq!(core.mail_body(row_id)?, "test");
        Ok(())
    }

    #[tokio::test]
    async fn 微软收取和发送各自使用对应权限并轮换令牌() -> Result<()> {
        let store = Arc::new(memory_store());
        let mut ms = NewAccount::microsoft("me@hotmail.com", None);
        ms.channel = Some(Channel::Graph);
        ms.state = AccountState::Ok;
        let id = store.insert_account(&ms, &[(SecretKind::RefreshToken, "initial")])?;
        let tester = Arc::new(FakeTester::default());
        let http = Arc::new(FakeHttp::new(|c| {
            if let Some(scope) = c.form.get("scope") {
                let send = scope.contains("Mail.Send");
                let expected = if send { "rotated-read" } else { "initial" };
                assert_eq!(c.form["refresh_token"], expected);
                let (token, rotated, scope) = if send {
                    ("send", "rotated-send", "Mail.Send")
                } else {
                    ("read", "rotated-read", "Mail.ReadWrite")
                };
                return json(200,&serde_json::json!({"access_token":token,"refresh_token":rotated,"expires_in":3600,"scope":scope}).to_string());
            }
            if c.url.ends_with("/sendMail") {
                assert_eq!(c.bearer.as_deref(), Some("send"));
                assert_eq!(
                    c.json.as_ref().unwrap()["message"]["toRecipients"][0]["emailAddress"]["address"],
                    "to@example.test"
                );
                return json(202, "");
            }
            assert_eq!(c.bearer.as_deref(), Some("read"));
            assert!(c.url.contains("/mailFolders/"));
            json(
                200,
                r#"{"value":[{"id":"m","subject":"test","receivedDateTime":"2025-01-01T00:00:00Z","isRead":false,"body":{"contentType":"text","content":"local fixture"}}]}"#,
            )
        }));
        let core = Core::with_parts(store.clone(), http.clone(), tester.clone());
        let a = core.get_account(id)?;
        let mut count = 0;
        core.receive_account(&a, ReceiveFolders::Incoming, |n| count += n)
            .await?;
        assert_eq!(count, 2);
        assert_eq!(
            core.mail_list(&MailScope::All, FolderView::Sent, 0, 20)?
                .total,
            0
        );
        assert!(
            core.send_mail(
                id,
                "different@example.test",
                "to@example.test",
                "hello",
                "test message"
            )
            .await
            .is_err()
        );
        core.send_mail(
            id,
            "me@hotmail.com",
            "to@example.test",
            "hello",
            "test message",
        )
        .await?;
        assert_eq!(
            core.mail_list(&MailScope::All, FolderView::Sent, 0, 20)?
                .total,
            0
        );
        core.receive_account(&a, ReceiveFolders::Sent, |_| {})
            .await?;
        let sent = core.mail_list(&MailScope::All, FolderView::Sent, 0, 20)?;
        assert_eq!(sent.total, 1);
        assert_eq!(core.mail_body(sent.items[0].id)?, "local fixture");
        assert_eq!(
            core.mail_list(&MailScope::All, FolderView::All, 0, 20)?
                .total,
            2
        );
        assert_eq!(
            store.get_secret(id, SecretKind::RefreshToken)?.as_deref(),
            Some("rotated-send")
        );
        assert!(tester.imap_calls.lock().unwrap().is_empty());
        assert_eq!(
            http.calls().iter().filter(|c| !c.form.is_empty()).count(),
            2
        );
        Ok(())
    }
}
