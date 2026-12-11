//! 附件：列清单（还不知道时联网补一次）、按需从邮箱服务器取回写到磁盘。
//!
//! 下载是只读的（IMAP 只用 EXAMINE 和 BODY.PEEK，Graph 只发 GET），所以不拿邮箱锁，收取进行中也能保存。
//! 为了限制连接数，每个邮箱同时最多 2 个下载、全局最多 6 个；给旧缓存补清单另有每个邮箱 1 个名额，
//! 不排在大附件下载后面。附件内容不进数据库、不写日志。
use super::receiving::ReceiveRoute;
use super::*;
use std::collections::BTreeSet;
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Serialize;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::attachment::{
    self, AttachmentInfo, AttachmentKind, AttachmentSink, DownloadControl, DownloadProgress, DownloadStage, Manifest, TempTarget,
    VecSink,
};
use crate::auth::microsoft::Resource;
use crate::imap::receive::attachment::{PartReader, RemoteMail};
use crate::receive::{InlineImage, MailLocator};
use crate::store::AttachmentState;

/// 每个邮箱同时下载的附件数。
const PER_MAILBOX: usize = 2;
/// 每个邮箱同时给旧缓存补清单的个数，和下载的名额分开。
const LISTING_PER_MAILBOX: usize = 1;
/// 排队、连接时每隔这么久看一次取消开关。
const CANCEL_POLL: Duration = Duration::from_millis(100);
/// 全局同时下载的附件数。
pub(super) const GLOBAL_DOWNLOADS: usize = 6;
/// IMAP 每段取 1 MiB。
const CHUNK: usize = 1024 * 1024;
/// 补内嵌图片：最多这么多张，单张、合计各有上限。
const INLINE_MAX: usize = 40;
const INLINE_EACH: u64 = 5 * 1024 * 1024;
const INLINE_TOTAL: u64 = 32 * 1024 * 1024;

const LEGACY: &str = "这封邮件来自旧版缓存，重新收取这个邮箱后才能看附件";

/// 界面和本地 API 看到的一个附件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentView {
    /// 部件号或附件编号，保存时原样传回来，只用来在清单里精确查找
    pub part: String,
    pub name: String,
    /// 保存时用的文件名（清洗过）
    pub file_name: String,
    pub mime: String,
    pub size: u64,
    pub approx: bool,
    pub inline: bool,
    pub kind: AttachmentKind,
    /// 打开时能执行代码的文件
    pub risky: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ListState {
    Known,
    /// 很早版本的缓存，重新收取后才能看附件
    Legacy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentList {
    pub state: ListState,
    pub items: Vec<AttachmentView>,
    /// 附件总数（不含内嵌图片），清单截断时比列出来的多
    pub count: u32,
    pub truncated: bool,
    /// 这次是联网补上的
    pub filled: bool,
}

/// 单个保存的结果。
#[derive(Debug)]
pub struct SavedFile {
    pub path: PathBuf,
    pub file_name: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedItem {
    pub part: String,
    pub file_name: String,
    #[serde(skip)]
    pub path: PathBuf,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FailedItem {
    pub part: String,
    /// 和清单里显示的一样：没有名字的附件是生成的"附件-N.ext"
    pub name: String,
    pub message: String,
}

/// 全部保存的结果：存好的、没存成的，以及是不是中途取消了。
#[derive(Debug, Default)]
pub struct SaveAllReport {
    pub saved: Vec<SavedItem>,
    pub failed: Vec<FailedItem>,
    pub cancelled: bool,
}

/// 取到系统临时目录里的附件（本地 API 用）。`path` 丢掉时文件随之删除。
pub struct TempAttachment {
    pub view: AttachmentView,
    pub path: tempfile::TempPath,
    pub bytes: u64,
}

fn view(item: &AttachmentInfo, index: usize) -> AttachmentView {
    let file_name = attachment::safe_file_name(&item.name, &item.mime, item.kind, index + 1);
    AttachmentView {
        part: item.part.clone(),
        name: item.name.clone(),
        risky: attachment::is_risky(&file_name, &item.mime),
        file_name,
        mime: item.mime.clone(),
        size: item.size,
        approx: item.approx,
        inline: item.inline,
        kind: item.kind,
    }
}

/// 清单里显示的名字：没有名字时是保存用的文件名。
fn shown_name(item: &AttachmentInfo, index: usize) -> String {
    if item.name.is_empty() { attachment::safe_file_name(&item.name, &item.mime, item.kind, index + 1) } else { item.name.clone() }
}

/// 一边做 `work`，一边每隔一小段看一次取消开关：排队等名额、连接服务器时点了取消也能马上停下。
async fn cancellable<T>(cancel: Option<&AtomicBool>, work: impl Future<Output = Result<T>>) -> Result<T> {
    let Some(cancel) = cancel else { return work.await };
    let cancelled = async {
        while !cancel.load(Ordering::SeqCst) {
            tokio::time::sleep(CANCEL_POLL).await;
        }
    };
    tokio::select! {
        biased;
        () = cancelled => Err(Error::Cancelled),
        result = work => result,
    }
}

fn listed(manifest: &Manifest, filled: bool) -> AttachmentList {
    AttachmentList {
        state: ListState::Known,
        items: manifest.items.iter().enumerate().map(|(i, item)| view(item, i)).collect(),
        count: manifest.count,
        truncated: manifest.truncated,
        filled,
    }
}

fn legacy() -> AttachmentList {
    AttachmentList { state: ListState::Legacy, items: Vec::new(), count: 0, truncated: false, filled: false }
}

fn remote(loc: &MailLocator) -> RemoteMail<'_> {
    RemoteMail { folder: &loc.folder, kind: loc.kind, remote_id: &loc.remote_id }
}

/// 一次保存用的连接：第一次要联网时才连，IMAP 全程用同一条连接。
enum Fetcher {
    Imap(Box<PartReader>, Option<Resource>),
    Graph(String),
}

struct Job<'a> {
    core: &'a Core,
    loc: MailLocator,
    account: Account,
    proxy: Option<String>,
    small: bool,
    fetcher: Option<Fetcher>,
    permits: Option<(OwnedSemaphorePermit, OwnedSemaphorePermit)>,
    /// 正文缓存里的内嵌图片，第一次用到时才解开正文
    cached: Option<Vec<InlineImage>>,
    mail_id: i64,
}

impl Job<'_> {
    /// 写一个附件。正文缓存里正好有的内嵌图片直接从缓存写出，不联网。
    /// 出错后连接说不清状态（写到一半失败、断线）时断开，下一项重新连。
    async fn write(&mut self, item: &AttachmentInfo, sink: &mut dyn AttachmentSink) -> Result<u64> {
        if item.inline
            && let Some(cid) = &item.cid
            && let Some(bytes) = self.cached_image(cid)
        {
            sink.write(&bytes)?;
            return Ok(bytes.len() as u64);
        }
        if item.kind == AttachmentKind::Link {
            return Err(Error::Invalid("云端附件暂不支持下载".into()));
        }
        self.open(sink).await?;
        sink.stage(DownloadStage::Receiving);
        let mut broken = false;
        let result = match self.fetcher.as_mut().expect("刚连上") {
            Fetcher::Imap(reader, _) => {
                let result = reader.read(item, sink, CHUNK).await;
                broken = result.is_err() && reader.broken();
                result
            }
            Fetcher::Graph(token) => {
                let http = self.core.http.as_ref();
                let first = crate::graph::attachments::download(http, token, &self.loc.remote_id, item, sink).await;
                if matches!(first, Err(Error::Auth(_))) {
                    // 令牌是开始保存时取的，连着下载很久时可能中途过期：作废它，重新取一次再试这一项。
                    // 401 时什么也没写进 sink，可以直接重来
                    self.core.tokens.invalidate(self.account.id, Resource::Graph);
                    match self.core.tokens.access_token(self.account.id, Resource::Graph).await {
                        Ok(fresh) => {
                            *token = fresh;
                            crate::graph::attachments::download(http, token, &self.loc.remote_id, item, sink).await
                        }
                        Err(error) => Err(error.into()),
                    }
                } else {
                    first
                }
            }
        };
        match &result {
            Err(Error::Auth(_)) => {
                self.forget_token();
                self.reset().await;
            }
            Err(Error::Network(_)) => self.reset().await,
            Err(_) if broken => self.reset().await,
            _ => {}
        }
        result
    }

    fn cached_image(&mut self, cid: &str) -> Option<Vec<u8>> {
        let images = self
            .cached
            .get_or_insert_with(|| self.core.store.mail_content(self.mail_id).map(|c| c.inline_images).unwrap_or_default());
        let image = images.iter().find(|image| image.cid == cid)?;
        let (_, data) = image.data_url.split_once(";base64,")?;
        STANDARD.decode(data).ok()
    }

    fn forget_token(&self) {
        match &self.fetcher {
            Some(Fetcher::Imap(_, Some(resource))) => self.core.tokens.invalidate(self.account.id, *resource),
            Some(Fetcher::Graph(_)) => self.core.tokens.invalidate(self.account.id, Resource::Graph),
            _ => {}
        }
    }

    /// 拿下载名额、连上服务器。排队和连接时都看着 `sink` 的取消开关，并给界面报一次在等什么。
    async fn open(&mut self, sink: &mut dyn AttachmentSink) -> Result<()> {
        if self.fetcher.is_some() {
            return Ok(());
        }
        if self.permits.is_none() {
            let core = self.core;
            let id = self.account.id;
            let permits = match core.try_download_permits(id) {
                Some(permits) => permits,
                None => {
                    sink.stage(DownloadStage::Queued);
                    cancellable(sink.cancel_flag(), async { Ok(core.download_permits(id).await) }).await?
                }
            };
            self.permits = Some(permits);
        }
        sink.stage(DownloadStage::Connecting);
        let fetcher = cancellable(sink.cancel_flag(), connect(self.core, &self.account, &self.loc, self.small)).await?;
        self.fetcher = Some(fetcher);
        Ok(())
    }

    /// 断开，下次要用时重新连。
    async fn reset(&mut self) {
        if let Some(Fetcher::Imap(reader, _)) = self.fetcher.take() {
            reader.close().await;
        }
    }

    async fn close(mut self) {
        self.reset().await;
    }
}

/// 按现在的设置连上这封邮件所在的服务器。收取来源变了就不去猜。
async fn connect(core: &Core, account: &Account, loc: &MailLocator, small: bool) -> Result<Fetcher> {
    let route = core.receive_route(account).await?;
    if Some(route.source(account)) != loc.source_key {
        return Err(Error::Invalid("收信服务器、登录名或通道已变化，请重新收取后再操作".into()));
    }
    Ok(match route {
        ReceiveRoute::Imap(endpoint, auth, resource) => match PartReader::open(&endpoint, &auth, &remote(loc), small).await {
            Ok(reader) => Fetcher::Imap(Box::new(reader), resource),
            Err(error) => {
                if let (Some(resource), Error::Auth(_)) = (resource, &error) {
                    core.tokens.invalidate(account.id, resource);
                }
                return Err(error);
            }
        },
        ReceiveRoute::Graph => Fetcher::Graph(core.tokens.access_token(account.id, Resource::Graph).await?),
    })
}

impl Core {
    /// 某个邮箱的一组名额：还在用就共用，没人用了就收掉。
    fn mailbox_slot(slots: &Mutex<HashMap<i64, Weak<Semaphore>>>, account_id: i64, size: usize) -> Arc<Semaphore> {
        let mut slots = slots.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(slot) = slots.get(&account_id).and_then(Weak::upgrade) {
            return slot;
        }
        slots.retain(|_, v| v.strong_count() != 0);
        let slot = Arc::new(Semaphore::new(size));
        slots.insert(account_id, Arc::downgrade(&slot));
        slot
    }

    /// 先拿邮箱的名额再拿全局的，顺序固定，不会互相等死。
    pub(super) async fn download_permits(&self, account_id: i64) -> (OwnedSemaphorePermit, OwnedSemaphorePermit) {
        let slot = Self::mailbox_slot(&self.attachment_slots, account_id, PER_MAILBOX);
        let mailbox = slot.acquire_owned().await.expect("名额从不关闭");
        let global = self.attachment_permits.clone().acquire_owned().await.expect("名额从不关闭");
        (mailbox, global)
    }

    /// 不用等就能拿到时直接拿；要排队时为空。
    fn try_download_permits(&self, account_id: i64) -> Option<(OwnedSemaphorePermit, OwnedSemaphorePermit)> {
        let slot = Self::mailbox_slot(&self.attachment_slots, account_id, PER_MAILBOX);
        let mailbox = slot.try_acquire_owned().ok()?;
        let global = self.attachment_permits.clone().try_acquire_owned().ok()?;
        Some((mailbox, global))
    }

    /// 只读缓存里的清单，不联网。还不知道时是 `None`。
    pub fn cached_attachments(&self, id: i64) -> Result<Option<AttachmentList>> {
        Ok(match self.store.attachment_state(id)? {
            AttachmentState::Known(manifest) => Some(listed(&manifest, false)),
            AttachmentState::Legacy => Some(legacy()),
            AttachmentState::Unknown => None,
        })
    }

    /// 一封邮件的附件清单。缓存里有就直接给；还不知道时联网取一次结构（不取内容）补上，之后再打开就不联网。
    pub async fn mail_attachments(&self, id: i64) -> Result<AttachmentList> {
        if let Some(list) = self.cached_attachments(id)? {
            return Ok(list);
        }
        let manifest = self.fill_attachments(id).await?;
        Ok(listed(&manifest, true))
    }

    async fn fill_attachments(&self, id: i64) -> Result<Manifest> {
        let loc = self.store.mail_locator(id)?;
        if loc.source_key.is_none() {
            return Err(Error::Invalid(LEGACY.into()));
        }
        // 判断哪些是内嵌图片要看正文；正文解不开也照样列附件
        let html = self.store.mail_content(id).ok().and_then(|content| content.html);
        let account = self.get_account(loc.account_id)?;
        let proxy = self.proxy_for(account.id)?;
        let manifest = crate::netroute::with_proxy(proxy.as_deref(), async {
            // 只取结构，很快：不和附件下载抢名额
            let slot = Self::mailbox_slot(&self.listing_slots, account.id, LISTING_PER_MAILBOX);
            let _permit = slot.acquire_owned().await.expect("名额从不关闭");
            let route = self.receive_route(&account).await?;
            if Some(route.source(&account)) != loc.source_key {
                return Err(Error::Invalid("收信服务器、登录名或通道已变化，请重新收取后再操作".into()));
            }
            let (resource, result) = match route {
                ReceiveRoute::Imap(endpoint, auth, resource) => (
                    resource,
                    crate::imap::receive::attachment::structure(&endpoint, &auth, &remote(&loc), html.as_deref()).await,
                ),
                ReceiveRoute::Graph => {
                    let token = self.tokens.access_token(account.id, Resource::Graph).await?;
                    (
                        Some(Resource::Graph),
                        crate::graph::attachments::structure(self.http.as_ref(), &token, &loc.remote_id, html.as_deref()).await,
                    )
                }
            };
            if let Some(resource) = resource
                && matches!(result, Err(Error::Auth(_)))
            {
                self.tokens.invalidate(account.id, resource);
            }
            result
        })
        .await?;
        if !self.store.record_attachments(id, &loc, &manifest)?
            && let AttachmentState::Known(saved) = self.store.attachment_state(id)?
        {
            // 这期间被重新收取或者被别处补上了：以库里的为准
            return Ok(saved);
        }
        Ok(manifest)
    }

    /// 准备一次保存：清单还不知道时先补上。
    async fn prepare_job(&self, id: i64) -> Result<(Job<'_>, Manifest)> {
        let manifest = match self.store.attachment_state(id)? {
            AttachmentState::Known(manifest) => manifest,
            AttachmentState::Legacy => return Err(Error::Invalid(LEGACY.into())),
            AttachmentState::Unknown => self.fill_attachments(id).await?,
        };
        let loc = self.store.mail_locator(id)?;
        let account = self.get_account(loc.account_id)?;
        let proxy = self.proxy_for(account.id)?;
        let job = Job {
            core: self,
            loc,
            account,
            proxy,
            small: manifest.small,
            fetcher: None,
            permits: None,
            cached: None,
            mail_id: id,
        };
        Ok((job, manifest))
    }

    /// 把一个附件存到用户在系统对话框里选的 `target`（同名文件已经由用户确认过覆盖）。
    /// 先写同目录的临时文件，写完 fsync 再改名；失败或取消时不留下半个文件。
    pub async fn save_attachment(&self, id: i64, part: &str, target: &Path, ctl: &mut DownloadControl<'_>) -> Result<SavedFile> {
        let (mut job, manifest) = self.prepare_job(id).await?;
        let item = manifest.find(part).cloned().ok_or(Error::NotFound)?;
        if item.kind == AttachmentKind::Link {
            return Err(Error::Invalid("云端附件暂不支持下载".into()));
        }
        let dir = target.parent().filter(|p| !p.as_os_str().is_empty()).ok_or_else(|| Error::Invalid("保存位置无效".into()))?;
        let mut temp = TempTarget::new_in(dir)?;
        let proxy = job.proxy.clone();
        let result = crate::netroute::with_proxy(proxy.as_deref(), async {
            let mut sink = temp.sink(u64::MAX, ctl, 0, 1, item.size);
            job.write(&item, &mut sink).await
        })
        .await;
        job.close().await;
        let bytes = result?;
        let path = temp.persist_replace(target)?;
        let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Ok(SavedFile { path, file_name, bytes })
    }

    /// 全部保存到 `dir`：不含内嵌图片和云端链接；名字被占用时加序号，不覆盖已有文件。
    /// 一项失败其他照存；遇到网络错误时为剩下的附件重连一次。
    pub async fn save_attachments_into(&self, id: i64, dir: &Path, ctl: &mut DownloadControl<'_>) -> Result<SaveAllReport> {
        let (mut job, manifest) = self.prepare_job(id).await?;
        let items: Vec<(usize, AttachmentInfo)> = manifest
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| !item.inline && item.kind != AttachmentKind::Link)
            .map(|(i, item)| (i, item.clone()))
            .collect();
        let count = items.len();
        let mut report = SaveAllReport::default();
        let proxy = job.proxy.clone();
        crate::netroute::with_proxy(proxy.as_deref(), async {
            // 每一项遇到网络错误时重连一次再试；重连以后还是网络错误，说明连不上了
            let mut reconnected = false;
            let mut position = 0;
            while position < count {
                let (index, item) = &items[position];
                if ctl.cancel.load(Ordering::SeqCst) {
                    report.cancelled = true;
                    break;
                }
                let failed = |message: String| FailedItem { part: item.part.clone(), name: shown_name(item, *index), message };
                let mut temp = match TempTarget::new_in(dir) {
                    Ok(temp) => temp,
                    Err(error) => {
                        report.failed.push(failed(error.to_string()));
                        position += 1;
                        continue;
                    }
                };
                let result = {
                    let mut sink = temp.sink(u64::MAX, ctl, position, count, item.size);
                    job.write(item, &mut sink).await
                };
                match result {
                    Ok(bytes) => {
                        let name = attachment::safe_file_name(&item.name, &item.mime, item.kind, index + 1);
                        match temp.persist_unique(dir, &name) {
                            Ok(path) => report.saved.push(SavedItem {
                                part: item.part.clone(),
                                file_name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(name),
                                path,
                                bytes,
                            }),
                            Err(error) => report.failed.push(failed(error.to_string())),
                        }
                    }
                    Err(Error::Cancelled) => {
                        report.cancelled = true;
                        break;
                    }
                    Err(Error::Network(_)) if !reconnected => {
                        // 连接已经断开，下一次写的时候重连，再试这一项
                        reconnected = true;
                        continue;
                    }
                    Err(error @ (Error::Auth(_) | Error::Invalid(_) | Error::Network(_))) => {
                        // 登录不上、来源变了、重连了也连不上：后面的也不会成，不再逐个去试
                        let message = error.to_string();
                        report.failed.extend(items[position..].iter().map(|(index, item)| FailedItem {
                            part: item.part.clone(),
                            name: shown_name(item, *index),
                            message: message.clone(),
                        }));
                        break;
                    }
                    Err(error) => report.failed.push(failed(error.to_string())),
                }
                reconnected = false;
                position += 1;
            }
            Ok(())
        })
        .await?;
        job.close().await;
        Ok(report)
    }

    /// 取一个附件到系统临时目录（本地 API 用），最多 `limit` 字节。
    pub async fn attachment_to_temp(&self, id: i64, part: &str, limit: u64) -> Result<TempAttachment> {
        let (mut job, manifest) = self.prepare_job(id).await?;
        let (index, item) = manifest
            .items
            .iter()
            .enumerate()
            .find(|(_, item)| item.part == part)
            .map(|(i, item)| (i, item.clone()))
            .ok_or(Error::NotFound)?;
        if item.kind == AttachmentKind::Link {
            return Err(Error::Invalid("云端附件暂不支持下载".into()));
        }
        let mut temp = TempTarget::new_system()?;
        let cancel = AtomicBool::new(false);
        let mut quiet = |_: DownloadProgress| {};
        let mut ctl = DownloadControl { cancel: &cancel, progress: &mut quiet };
        let proxy = job.proxy.clone();
        let result = crate::netroute::with_proxy(proxy.as_deref(), async {
            let mut sink = temp.sink(limit, &mut ctl, 0, 1, item.size);
            job.write(&item, &mut sink).await
        })
        .await;
        job.close().await;
        let bytes = result?;
        Ok(TempAttachment { view: view(&item, index), path: temp.into_temp_path()?, bytes })
    }

    /// 补上正文缓存里没有的内嵌图片：最多 40 张，单张 5 MiB、合计 32 MiB，只给验证过的位图。
    pub async fn inline_images(&self, id: i64, cids: &[String]) -> Result<Vec<InlineImage>> {
        let wanted: BTreeSet<String> = cids
            .iter()
            .filter_map(|cid| crate::imap::inline::normalize_cid(cid))
            .map(str::to_owned)
            .take(INLINE_MAX)
            .collect();
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let (mut job, manifest) = self.prepare_job(id).await?;
        let items: Vec<AttachmentInfo> = manifest
            .items
            .iter()
            .filter(|item| {
                item.cid.as_ref().is_some_and(|cid| wanted.contains(cid))
                    && crate::imap::inline::allowed_mime(&item.mime).is_some()
                    && item.size <= INLINE_EACH
            })
            .cloned()
            .collect();
        let proxy = job.proxy.clone();
        let result = crate::netroute::with_proxy(proxy.as_deref(), async {
            let mut images = Vec::new();
            let mut total = 0u64;
            for item in &items {
                let left = INLINE_TOTAL.saturating_sub(total);
                if left == 0 {
                    break;
                }
                // 放不下的不去取，免得白下
                if item.size > left {
                    continue;
                }
                let mut sink = VecSink::new(INLINE_EACH.min(left) as usize);
                match job.write(item, &mut sink).await {
                    Ok(_) => {}
                    // 连不上、登录不上：后面的也不会成
                    Err(error @ (Error::Network(_) | Error::Auth(_) | Error::Invalid(_))) if images.is_empty() => return Err(error),
                    Err(Error::Network(_) | Error::Auth(_) | Error::Invalid(_)) => break,
                    Err(_) => continue,
                }
                if let (Some(cid), Some(data_url)) = (&item.cid, crate::imap::inline::raster_data(&item.mime, &sink.bytes)) {
                    total += sink.bytes.len() as u64;
                    images.push(InlineImage { cid: cid.clone(), data_url });
                }
            }
            Ok(images)
        })
        .await;
        job.close().await;
        result
    }
}
