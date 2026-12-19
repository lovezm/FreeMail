//! 整库加密备份与恢复的命令：弹保存和选择对话框、同一时间只跑一个任务、推进度、
//! 恢复期间挡住后台任务、恢复后重启。真正的备份和恢复在核心库的 `service/backup.rs`。
//!
//! 恢复的正确性靠数据库这一层兜底：替换前后一直拿着唯一那条连接的锁，替换完成后连接改成只读，
//! 残留的写入都会失败。这里再主动停掉本地 API、叫停收取并等正在收的收完、让后台任务跳过，免得白跑网络、报一堆错。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use freemail_core::backup::{
    BackupControl, BackupEstimate, BackupPhase, BackupProgress, FILE_EXTENSION, Zeroizing, check_password,
    default_file_name,
};
use freemail_core::service::watch::Halt;
use freemail_core::service::{BackupInspect, BackupOptions, LocalCopies};
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_dialog::DialogExt;

use crate::dto::{AppError, BackupSaveDto, PickedBackupDto, RestoreResultDto};
use crate::state::{AppState, EVENT_BACKUP_PROGRESS, EVENT_RECEIVE_CHANGED};

type Shared<'a> = State<'a, Arc<AppState>>;
type CommandResult<T> = Result<T, AppError>;

/// 同一阶段里进度事件最多每隔这么久发一次；阶段变了立刻发。
const PROGRESS_EVERY: Duration = Duration::from_millis(100);
/// 恢复前等正在进行的收取结束，最多等这么久；等不到也继续，有数据库这一层兜底。
const RECEIVE_DRAIN: Duration = Duration::from_secs(30);
/// 等收取这一轮结束、后台任务等恢复结束时，多久看一次。
const RECEIVE_POLL: Duration = Duration::from_millis(200);
const FILTER_NAME: &str = "FreeMail 备份";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// 备份与恢复在应用里的那一份状态。
#[derive(Default)]
pub struct BackupState {
    /// 正在跑的备份、校验或恢复，值是取消开关。同一时间只跑一个
    job: Mutex<Option<Arc<AtomicBool>>>,
    /// 选中的备份文件。界面只拿到编号，不能自己指定路径
    picked: Mutex<Option<(String, PathBuf)>>,
    /// 恢复开始到重启前为真：后台任务一律不再动数据库
    restoring: AtomicBool,
    /// 已经替换，等重启
    restored: AtomicBool,
}

/// 占着任务位，被丢掉时放开。
struct JobGuard<'a> {
    state: &'a BackupState,
    cancel: Arc<AtomicBool>,
}

impl Drop for JobGuard<'_> {
    fn drop(&mut self) {
        *lock(&self.state.job) = None;
    }
}

impl BackupState {
    /// 恢复开始以后（直到重启）为真。自动收取、转发、探测据此跳过，补识别据此等着（见 `wait_out_restore`）。
    pub fn restoring(&self) -> bool {
        self.restoring.load(Ordering::SeqCst)
    }

    /// 已经替换完、等着重启。
    pub fn restored(&self) -> bool {
        self.restored.load(Ordering::SeqCst)
    }

    /// 后台分批做的事（补识别）每一批之前调：恢复进行中就等着。恢复完成、等重启时返回 `false`，
    /// 停下，重启后再接着做；恢复失败或取消（没有重启）、或者根本没在恢复时返回 `true`，接着做。
    /// 会阻塞，只能在阻塞线程里调。
    pub fn wait_out_restore(&self) -> bool {
        while self.restoring() {
            if self.restored() {
                return false;
            }
            std::thread::sleep(RECEIVE_POLL);
        }
        true
    }

    /// 测试里直接设恢复标记，不用真去恢复。
    #[cfg(test)]
    pub(crate) fn force_restoring(&self, on: bool) {
        self.restoring.store(on, Ordering::SeqCst);
    }

    fn claim(&self) -> CommandResult<JobGuard<'_>> {
        if self.restored() {
            return Err(AppError::new("busy", "已经恢复完成，请先重启 FreeMail"));
        }
        let mut job = lock(&self.job);
        if job.is_some() {
            return Err(AppError::new("busy", "已有备份或恢复任务正在进行"));
        }
        let cancel = Arc::new(AtomicBool::new(false));
        *job = Some(cancel.clone());
        Ok(JobGuard { state: self, cancel })
    }

    fn cancel(&self) {
        if let Some(flag) = lock(&self.job).as_ref() {
            flag.store(true, Ordering::SeqCst);
        }
    }

    fn remember_pick(&self, id: String, path: PathBuf) {
        *lock(&self.picked) = Some((id, path));
    }

    fn picked(&self, id: &str) -> CommandResult<PathBuf> {
        match lock(&self.picked).as_ref() {
            Some((picked, path)) if picked == id => Ok(path.clone()),
            _ => Err(AppError::new("invalid", "所选的备份文件已失效，请重新选择")),
        }
    }

    fn ensure_restored(&self) -> CommandResult<()> {
        if self.restored() { Ok(()) } else { Err(AppError::new("invalid", "还没有完成恢复，不需要重启")) }
    }
}

/// 把进度推给界面：阶段变了立刻发，同一阶段最多每 100 毫秒发一次，做完的那一下也发。
fn progress_emitter(app: AppHandle) -> impl FnMut(BackupProgress) {
    let mut last: Option<(BackupPhase, Instant)> = None;
    move |progress| {
        let now = Instant::now();
        let due = match last {
            None => true,
            Some((phase, at)) => {
                phase != progress.phase || now.duration_since(at) >= PROGRESS_EVERY || progress.done >= progress.total
            }
        };
        if due {
            last = Some((progress.phase, now));
            let _ = app.emit(EVENT_BACKUP_PROGRESS, progress);
        }
    }
}

/// 在阻塞线程里跑一个备份任务，带取消开关和进度事件。
async fn run_job<T: Send + 'static>(
    app: &AppHandle,
    cancel: Arc<AtomicBool>,
    work: impl FnOnce(&mut BackupControl) -> freemail_core::Result<T> + Send + 'static,
) -> CommandResult<T> {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut emit = progress_emitter(app);
        work(&mut BackupControl { cancel: &cancel, progress: &mut emit })
    })
    .await
    .map_err(|_| AppError::new("io", "备份任务意外中止"))?
    .map_err(Into::into)
}

#[tauri::command]
pub async fn backup_estimate(state: Shared<'_>) -> CommandResult<BackupEstimate> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.core.backup_estimate())
        .await
        .map_err(|_| AppError::new("io", "估算备份大小时意外中止"))?
        .map_err(Into::into)
}

/// 数据目录里还留着几份升级前、恢复前的副本：删除账号的确认框据此提醒副本里还有旧凭据。只读，不删任何东西。
#[tauri::command]
pub async fn local_copies(state: Shared<'_>) -> CommandResult<LocalCopies> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.core.local_copies())
        .await
        .map_err(|_| AppError::new("io", "查看本地副本时意外中止"))?
        .map_err(Into::into)
}

/// 先查密码规则，再弹保存对话框；选了取消返回 `saved: false`。
#[tauri::command]
pub async fn backup_create(
    app: AppHandle,
    state: Shared<'_>,
    password: String,
    include_mail: bool,
) -> CommandResult<BackupSaveDto> {
    let password = Zeroizing::new(password);
    check_password(&password)?;
    let job = state.backup.claim()?;
    // 命令运行在后台线程上，可以阻塞等待用户选择
    let chosen = app
        .dialog()
        .file()
        .set_title("保存备份")
        .set_file_name(default_file_name())
        .add_filter(FILTER_NAME, &[FILE_EXTENSION])
        .blocking_save_file();
    let Some(chosen) = chosen else {
        return Ok(BackupSaveDto { saved: false, path: None, bytes: 0, summary: None, unreadable: 0 });
    };
    let path = chosen.into_path().map_err(|e| AppError::new("io", format!("无法使用所选的位置：{e}")))?;
    let options = BackupOptions { include_mail, ..BackupOptions::default() };
    let shared = state.inner().clone();
    let target = path.clone();
    let report =
        run_job(&app, job.cancel.clone(), move |ctl| shared.core.backup_create(&target, &password, &options, ctl)).await?;
    drop(job);
    Ok(BackupSaveDto {
        saved: true,
        path: Some(path.display().to_string()),
        bytes: report.bytes,
        summary: Some(report.summary),
        unreadable: report.unreadable,
    })
}

/// 取消正在跑的备份、校验或恢复。恢复到了替换那一步就不再理会。
#[tauri::command]
pub async fn backup_cancel(state: Shared<'_>) -> CommandResult<()> {
    state.backup.cancel();
    Ok(())
}

/// 选一个备份文件。界面只拿到编号、文件名和大小。
#[tauri::command]
pub async fn backup_pick(app: AppHandle, state: Shared<'_>) -> CommandResult<Option<PickedBackupDto>> {
    if state.backup.restored() {
        return Err(AppError::new("busy", "已经恢复完成，请先重启 FreeMail"));
    }
    let chosen = app
        .dialog()
        .file()
        .set_title("选择备份文件")
        .add_filter(FILTER_NAME, &[FILE_EXTENSION])
        .blocking_pick_file();
    let Some(chosen) = chosen else { return Ok(None) };
    let path = chosen.into_path().map_err(|e| AppError::new("io", format!("无法使用所选的文件：{e}")))?;
    let bytes = std::fs::metadata(&path)
        .map(|meta| meta.len())
        .map_err(|e| AppError::new("io", format!("读不到所选的文件：{e}")))?;
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let id = state.next_id("backup-file");
    state.backup.remember_pick(id.clone(), path);
    Ok(Some(PickedBackupDto { id, name, bytes }))
}

/// 核对密码并把整份备份解一遍校验（不落盘），返回概要。
#[tauri::command]
pub async fn backup_inspect(
    app: AppHandle,
    state: Shared<'_>,
    id: String,
    password: String,
) -> CommandResult<BackupInspect> {
    let password = Zeroizing::new(password);
    let path = state.backup.picked(&id)?;
    let job = state.backup.claim()?;
    let shared = state.inner().clone();
    let result = run_job(&app, job.cancel.clone(), move |ctl| shared.core.backup_inspect(&path, &password, ctl)).await;
    drop(job);
    result
}

/// 恢复没有完成（出错或取消，原库没有动过）：先放开后台任务，再放开任务位，最后按原设置重新开启本地 API。
/// 顺序不能反：任务位一放开就可能开始下一次恢复，那时不能再把恢复标记改回去。
async fn restore_failed(app: &AppHandle, state: &Arc<AppState>, job: JobGuard<'_>, error: AppError) -> AppError {
    state.backup.restoring.store(false, Ordering::SeqCst);
    drop(job);
    let status = crate::local_api::apply(state, crate::local_api::notifier(app)).await;
    if let Some(reason) = status.error {
        eprintln!("恢复没有完成，本地 API 服务没能重新开启：{reason}");
    }
    error
}

/// 用选中的备份整库替换当前数据。先停本地 API、叫停收取并等正在收的收完（期间告诉界面在等什么，也能取消），
/// 后台任务从此跳过；失败或取消时放开后台任务、按原设置重新开启本地 API。成功后只能重启。
#[tauri::command]
pub async fn backup_restore(
    app: AppHandle,
    state: Shared<'_>,
    id: String,
    password: String,
    expected_created_at: i64,
) -> CommandResult<RestoreResultDto> {
    let password = Zeroizing::new(password);
    let path = state.backup.picked(&id)?;
    let job = state.backup.claim()?;
    state.backup.restoring.store(true, Ordering::SeqCst);
    // 先设恢复标记再叫停等验证码和收取：那两边都是在同一把锁里查标记、登记的，两边不会错过对方
    crate::watch::halt(state.inner(), Halt::Restoring);
    // 还没开始收的邮箱不再收，正在收的收完；下面的排空循环等的就是它们
    if crate::receive::stop(&state, None) {
        let _ = app.emit(EVENT_RECEIVE_CHANGED, ());
    }
    crate::local_api::stop(state.inner()).await;
    // 手动、自动收取占着任务位；等验证码发出的收取另有登记
    let receiving = |state: &AppState| crate::receive::is_running(state) || crate::watch::is_fetching(state);
    if receiving(&state) {
        let _ = app.emit(EVENT_BACKUP_PROGRESS, BackupProgress { phase: BackupPhase::Drain, done: 0, total: 0 });
        let deadline = Instant::now() + RECEIVE_DRAIN;
        while receiving(&state) && Instant::now() < deadline {
            if job.cancel.load(Ordering::SeqCst) {
                let cancelled = freemail_core::Error::Cancelled.into();
                return Err(restore_failed(&app, state.inner(), job, cancelled).await);
            }
            tokio::time::sleep(RECEIVE_POLL).await;
        }
    }
    let shared = state.inner().clone();
    let result = run_job(&app, job.cancel.clone(), move |ctl| {
        shared.core.backup_restore(&path, &password, expected_created_at, ctl)
    })
    .await;
    match result {
        Ok(report) => {
            state.backup.restored.store(true, Ordering::SeqCst);
            drop(job);
            Ok(report.into())
        }
        Err(error) => Err(restore_failed(&app, state.inner(), job, error).await),
    }
}

/// 恢复完成后重启程序：下次启动打开的就是替换好的库。
#[tauri::command]
pub async fn app_restart(app: AppHandle, state: Shared<'_>) -> CommandResult<()> {
    state.backup.ensure_restored()?;
    app.request_restart();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use freemail_core::receive::{ReceiveFolders, ReceiveMode};

    #[test]
    fn 选中编号对不上时报错() {
        let state = BackupState::default();
        assert_eq!(state.picked("backup-file-1").unwrap_err().code, "invalid", "还没选过");
        state.remember_pick("backup-file-1".into(), PathBuf::from("/tmp/a.freemail-backup"));
        assert_eq!(state.picked("backup-file-1").unwrap(), PathBuf::from("/tmp/a.freemail-backup"));
        assert_eq!(state.picked("backup-file-2").unwrap_err().code, "invalid", "界面不能自己编一个编号");
        state.remember_pick("backup-file-3".into(), PathBuf::from("/tmp/b.freemail-backup"));
        assert!(state.picked("backup-file-1").is_err(), "换了文件以后旧编号失效");
    }

    #[test]
    fn 没恢复成功时不允许重启() {
        let state = BackupState::default();
        assert_eq!(state.ensure_restored().unwrap_err().code, "invalid");
        state.restoring.store(true, Ordering::SeqCst);
        assert!(state.ensure_restored().is_err(), "恢复还在进行时也不行");
        state.restored.store(true, Ordering::SeqCst);
        assert!(state.ensure_restored().is_ok());
        assert_eq!(state.claim().err().unwrap().code, "busy", "恢复完成后不能再开新任务");
    }

    #[test]
    fn 同一时间只跑一个任务且结束后放开() {
        let state = BackupState::default();
        let job = state.claim().unwrap();
        assert_eq!(state.claim().err().unwrap().code, "busy");
        state.cancel();
        assert!(job.cancel.load(Ordering::SeqCst), "取消开关传到正在跑的任务上");
        drop(job);
        let again = state.claim().unwrap();
        assert!(!again.cancel.load(Ordering::SeqCst), "新任务的取消开关是新的");
    }

    #[test]
    fn 后台分批任务在恢复期间等着恢复失败后接着做完成后停下() {
        let state = Arc::new(BackupState::default());
        assert!(state.wait_out_restore(), "没在恢复时直接接着做");
        state.restoring.store(true, Ordering::SeqCst);
        let waiter = {
            let state = state.clone();
            std::thread::spawn(move || state.wait_out_restore())
        };
        std::thread::sleep(RECEIVE_POLL * 2);
        assert!(!waiter.is_finished(), "恢复进行中一直等着");
        // 恢复失败或取消：不会重启，后台任务要接着做
        state.restoring.store(false, Ordering::SeqCst);
        assert!(waiter.join().unwrap(), "恢复没完成时放开后接着做");
        state.restoring.store(true, Ordering::SeqCst);
        state.restored.store(true, Ordering::SeqCst);
        assert!(!state.wait_out_restore(), "已经替换、等重启时停下");
    }

    #[test]
    fn 恢复期间收取不能开始() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppState::open(dir.path(), "freemail-backup-test").unwrap();
        assert!(crate::receive::claim(&app, 1, ReceiveMode::Sync, ReceiveFolders::Incoming, false).is_ok());
        assert!(crate::receive::is_running(&app));
        let dir = tempfile::tempdir().unwrap();
        let app = AppState::open(dir.path(), "freemail-backup-test").unwrap();
        app.backup.restoring.store(true, Ordering::SeqCst);
        let Err(refused) = crate::receive::claim(&app, 1, ReceiveMode::Sync, ReceiveFolders::Incoming, true) else {
            panic!("恢复期间不应占住收取")
        };
        assert_eq!((refused.code.as_str(), refused.message.as_str()), ("busy", "正在恢复备份，请等恢复完成"));
        assert!(!crate::receive::is_running(&app));
    }
}
