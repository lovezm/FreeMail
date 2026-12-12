//! 应用运行期间的共享状态，以及在后台跑的通道探测任务。

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use freemail_core::Error;
use freemail_core::secrets::{FileKeyStore, KeychainKeyStore};
use freemail_core::service::Core;
use tauri::{AppHandle, Emitter};
use tokio::sync::oneshot;

use crate::dto::{ProbeFinishedEvent, ProbeProgressEvent};

/// 同时探测的账号数。每次探测要换令牌并登录一次，太多会被服务器限流。
const PROBE_CONCURRENCY: usize = 8;
/// 批量探测期间通知界面刷新账号列表的最小间隔。
const LIST_REFRESH_INTERVAL: Duration = Duration::from_millis(400);

pub const EVENT_ACCOUNTS_CHANGED: &str = "accounts://changed";
pub const EVENT_GROUPS_CHANGED: &str = "groups://changed";
pub const EVENT_SERVERS_CHANGED: &str = "servers://changed";
pub const EVENT_PROBE_PROGRESS: &str = "probe://progress";
pub const EVENT_PROBE_FINISHED: &str = "probe://finished";
pub const EVENT_MS_LOGIN_FINISHED: &str = "auth://ms-finished";
/// 收取任务开始或结束了。界面平时不轮询任务状态，后台自动收取起了任务要靠它知道
pub const EVENT_RECEIVE_CHANGED: &str = "receive://changed";
/// 收发设置在界面之外被改了（托盘菜单里暂停或恢复自动收取）
pub const EVENT_RECEIVE_SETTINGS_CHANGED: &str = "receive://settings";
/// 点了新邮件通知：回到主窗口，带着要打开的那封邮件
pub const EVENT_MAIL_OPEN: &str = "mail://open";
/// 转发规则有增删改，或者后台发了转发、规则的最近结果变了
pub const EVENT_FORWARD_CHANGED: &str = "forward://changed";
/// 备份、校验或恢复的进度
pub const EVENT_BACKUP_PROGRESS: &str = "backup://progress";
/// 保存附件的进度
pub const EVENT_ATTACHMENT_PROGRESS: &str = "attachment://progress";
/// 等验证码的进度和结果：每秒一次进行中，结束时一次等到、超时、取消或失败
pub const EVENT_MAIL_WATCH: &str = "mail://watch";

pub struct AppState {
    pub core: Core,
    /// 手动和自动收取的任务、叫停开关、上次手动收取的失败名单
    pub(crate) receive: Mutex<crate::receive::ReceiveSlot>,
    /// 本地 API 服务：监听任务和运行状态
    pub(crate) local_api: crate::local_api::Server,
    /// 后台自动收取：叫醒定时任务的开关，和发出去的通知各自对应哪封邮件
    pub(crate) auto: crate::auto_receive::AutoReceive,
    /// 整库备份与恢复：正在跑的任务、选中的文件、恢复期间挡住后台任务的开关
    pub(crate) backup: crate::backup::BackupState,
    /// 正在保存的附件和保存结果（"在访达中显示"按编号找路径）
    pub(crate) attachments: crate::attachments::AttachmentJobs,
    /// 等验证码：正在等的那一次和叫它停下的开关
    pub(crate) code_watch: crate::watch::WatchState,
    /// 正在探测中的账号
    probing: Mutex<HashSet<i64>>,
    /// 进行中的探测任务，值是叫停开关
    probe_jobs: Mutex<HashMap<String, Arc<AtomicBool>>>,
    /// 进行中的浏览器登录，值是用来取消它的开关
    logins: Mutex<HashMap<String, oneshot::Sender<()>>>,
    sequence: AtomicU64,
}

impl AppState {
    pub fn open(data_dir: &Path, keychain_service: &str) -> freemail_core::Result<Arc<Self>> {
        Ok(Arc::new(Self {
            core: open_core(data_dir, keychain_service)?,
            receive: Default::default(),
            local_api: Default::default(),
            auto: Default::default(),
            backup: Default::default(),
            attachments: Default::default(),
            code_watch: Default::default(),
            probing: Mutex::new(HashSet::new()),
            probe_jobs: Mutex::new(HashMap::new()),
            logins: Mutex::new(HashMap::new()),
            sequence: AtomicU64::new(1),
        }))
    }

    /// 生成一个本次运行内不重复的编号。
    pub fn next_id(&self, prefix: &str) -> String {
        format!("{prefix}-{}", self.sequence.fetch_add(1, Ordering::Relaxed))
    }

    pub fn is_probing(&self, account_id: i64) -> bool {
        self.probing.lock().unwrap().contains(&account_id)
    }

    /// 现在正在检测的账号编号（复制一份，不拿着锁）。本地 API 领取时跳过它们。
    pub fn probing_ids(&self) -> HashSet<i64> {
        self.probing.lock().unwrap().clone()
    }

    pub fn register_login(&self, flow_id: &str, cancel: oneshot::Sender<()>) {
        self.logins.lock().unwrap().insert(flow_id.to_string(), cancel);
    }

    /// 登录结束（无论成败）后注销。返回取消开关，调用方可以用它取消仍在进行的登录。
    pub fn take_login(&self, flow_id: &str) -> Option<oneshot::Sender<()>> {
        self.logins.lock().unwrap().remove(flow_id)
    }

    /// 登记一个探测任务，返回它的叫停开关。
    fn register_probe(&self, job_id: &str) -> Arc<AtomicBool> {
        let cancel = Arc::new(AtomicBool::new(false));
        lock(&self.probe_jobs).insert(job_id.to_string(), cancel.clone());
        cancel
    }

    /// 叫停一个探测任务：还没开始测的账号不再测，正在测的测完。编号不认识（已经结束）时什么也不做。
    pub fn cancel_probe(&self, job_id: &str) {
        if let Some(cancel) = lock(&self.probe_jobs).get(job_id) {
            cancel.store(true, Ordering::SeqCst);
        }
    }

    /// 探测任务结束后注销。
    fn finish_probe(&self, job_id: &str) {
        lock(&self.probe_jobs).remove(job_id);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// 数据目录里的本地密钥文件。
const KEY_FILE: &str = "master.key";

/// 主密钥直接用数据目录里的 master.key、不去系统的密钥存储：开发构建，或者这个文件已经在了。
/// 启动失败的说明页用同一个判断区分是钥匙串的问题还是密钥文件的问题。
pub(crate) fn uses_key_file(data_dir: &Path) -> bool {
    cfg!(debug_assertions) || data_dir.join(KEY_FILE).exists()
}

/// 决定主密钥放在哪里，然后打开核心库。
///
/// - 开发构建一律用本地密钥文件：未签名的程序每次重新编译后访问钥匙串都会弹授权框。
/// - 正式构建用系统钥匙串。
/// - 全新安装而系统又没有可用的密钥服务时（常见于精简的 Linux 环境），退回到本地密钥文件；
///   之后只要这个文件存在就一直用它，不会在两种方式之间来回切换。
fn open_core(data_dir: &Path, keychain_service: &str) -> freemail_core::Result<Core> {
    let key_file = data_dir.join(KEY_FILE);
    let file_store = FileKeyStore::new(&key_file);
    if uses_key_file(data_dir) {
        return Core::open(data_dir, &file_store);
    }

    match Core::open(data_dir, &KeychainKeyStore::new(keychain_service)) {
        Err(Error::Keyring(reason)) if !data_dir.join("freemail.db").exists() => {
            eprintln!("系统密钥服务不可用（{reason}），主密钥将保存在本地文件 {}", key_file.display());
            Core::open(data_dir, &file_store)
        }
        other => other,
    }
}

/// 在后台探测一批账号的通道。立即返回任务号，进度通过事件推给界面。
pub fn start_probe_job(app: AppHandle, state: Arc<AppState>, ids: Vec<i64>) -> String {
    let job_id = state.next_id("probe");
    let cancel = state.register_probe(&job_id);
    state.probing.lock().unwrap().extend(ids.iter().copied());
    let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());

    let job = job_id.clone();
    tauri::async_runtime::spawn(async move {
        // 正在恢复备份：不再动数据库，清掉标记直接结束
        if state.backup.restoring() {
            state.finish_probe(&job);
            let mut probing = state.probing.lock().unwrap();
            for id in &ids {
                probing.remove(id);
            }
            drop(probing);
            let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
            return;
        }
        let total = ids.len();
        let mut done = 0;
        let mut ok = 0;
        let mut last_refresh = Instant::now();

        // 叫停以后没测的账号跳过，状态不变；新导入的账号仍是新账号，下次启动会自动补测
        let stopped = state
            .core
            .probe_many(ids.clone(), PROBE_CONCURRENCY, &cancel, |report| {
                done += 1;
                if report.outcome.is_ok() {
                    ok += 1;
                }
                state.probing.lock().unwrap().remove(&report.account_id);

                let _ = app.emit(
                    EVENT_PROBE_PROGRESS,
                    ProbeProgressEvent {
                        job_id: job.clone(),
                        done,
                        total,
                        account_id: report.account_id,
                        email: report.email,
                        ok: report.outcome.is_ok(),
                        channel: report.outcome.channel,
                        error: report.outcome.error,
                    },
                );
                // 账号很多时每完成一个就刷新整个列表太频繁，隔一小段时间刷一次
                if last_refresh.elapsed() >= LIST_REFRESH_INTERVAL {
                    last_refresh = Instant::now();
                    let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
                }
            })
            .await;

        state.finish_probe(&job);
        // 探测期间被删除的账号、叫停后跳过的账号不会有汇报，这里统一清掉标记
        {
            let mut probing = state.probing.lock().unwrap();
            for id in &ids {
                probing.remove(id);
            }
        }
        let _ = app.emit(
            EVENT_PROBE_FINISHED,
            ProbeFinishedEvent {
                job_id: job,
                total,
                ok,
                failed: done - ok,
                stopped,
            },
        );
        let _ = app.emit(EVENT_ACCOUNTS_CHANGED, ());
    });

    job_id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 探测任务按编号叫停结束后注销() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::open(dir.path(), "freemail-probe-test").unwrap();
        let first = state.register_probe("probe-1");
        let second = state.register_probe("probe-2");
        state.cancel_probe("probe-9");
        assert!(!first.load(Ordering::SeqCst) && !second.load(Ordering::SeqCst), "不认识的编号什么也不做");
        state.cancel_probe("probe-1");
        assert!(first.load(Ordering::SeqCst), "叫停编号对得上的那个");
        assert!(!second.load(Ordering::SeqCst), "别的任务照常");
        state.finish_probe("probe-2");
        state.cancel_probe("probe-2");
        assert!(!second.load(Ordering::SeqCst), "结束注销以后再叫停不起作用");
        state.finish_probe("probe-1");
        assert!(lock(&state.probe_jobs).is_empty(), "结束的任务都注销了");
    }
}
