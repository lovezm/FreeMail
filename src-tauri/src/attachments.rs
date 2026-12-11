//! 附件的命令：弹保存对话框、推进度、可以取消、保存后打上系统的下载来源标记、在访达（资源管理器）里显示。
//! 真正的下载在核心库的 `service/attachments.rs`。
//!
//! 界面只拿到保存结果的编号，"在访达中显示"按编号找路径，界面传不进任意路径。日志里不写文件名和路径。

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use freemail_core::attachment::{AttachmentKind, DownloadControl, DownloadProgress, DownloadStage, LARGE_ATTACHMENT};
use freemail_core::receive::InlineImage;
use freemail_core::service::{AttachmentList, AttachmentView, FailedItem, ListState, SavedItem};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use crate::dto::AppError;
use crate::state::{AppState, EVENT_ATTACHMENT_PROGRESS};

type Shared<'a> = State<'a, Arc<AppState>>;
type CommandResult<T> = Result<T, AppError>;

/// 同一个附件的进度事件最多每隔这么久发一次；换了一个附件、换了阶段、或者写完了立刻发。
const PROGRESS_EVERY: Duration = Duration::from_millis(100);
/// 最多记住这么多次保存的结果，再早的"在访达中显示"就失效了。
const REMEMBERED: usize = 200;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// 附件保存在应用里的那一份状态。
#[derive(Default)]
pub struct AttachmentJobs {
    /// 正在保存的任务，值是取消开关
    jobs: Mutex<HashMap<String, Arc<AtomicBool>>>,
    /// 保存结果的编号和存到了哪里
    saved: Mutex<VecDeque<(String, Vec<PathBuf>)>>,
}

/// 占着任务编号，被丢掉时放开。
struct JobGuard<'a> {
    jobs: &'a AttachmentJobs,
    id: String,
    cancel: Arc<AtomicBool>,
}

impl Drop for JobGuard<'_> {
    fn drop(&mut self) {
        lock(&self.jobs.jobs).remove(&self.id);
    }
}

/// 任务编号由界面生成：只能是 1 到 64 位的字母、数字和连字符。
fn valid_job_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

impl AttachmentJobs {
    fn start(&self, id: &str) -> CommandResult<JobGuard<'_>> {
        if !valid_job_id(id) {
            return Err(AppError::new("invalid", "保存任务的编号无效"));
        }
        let mut jobs = lock(&self.jobs);
        if jobs.contains_key(id) {
            return Err(AppError::new("busy", "这个附件正在保存"));
        }
        let cancel = Arc::new(AtomicBool::new(false));
        jobs.insert(id.to_owned(), cancel.clone());
        Ok(JobGuard { jobs: self, id: id.to_owned(), cancel })
    }

    fn cancel(&self, id: &str) {
        if let Some(flag) = lock(&self.jobs).get(id) {
            flag.store(true, Ordering::SeqCst);
        }
    }

    fn remember(&self, id: String, paths: Vec<PathBuf>) {
        let mut saved = lock(&self.saved);
        saved.push_back((id, paths));
        while saved.len() > REMEMBERED {
            saved.pop_front();
        }
    }

    fn saved(&self, id: &str) -> CommandResult<Vec<PathBuf>> {
        lock(&self.saved)
            .iter()
            .find(|(saved, _)| saved == id)
            .map(|(_, paths)| paths.clone())
            .ok_or_else(|| AppError::new("invalid", "保存记录已失效，请到保存的位置找这个文件"))
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProgressEvent {
    job_id: String,
    index: usize,
    count: usize,
    done: u64,
    total: u64,
    /// 排队等名额、正在连接、正在接收
    stage: DownloadStage,
}

/// 这一次进度要不要发：换了一个附件、换了阶段、写完了立刻发，否则同一个附件最多每 100 毫秒发一次。
fn progress_due(last: Option<(usize, DownloadStage, Instant)>, progress: &DownloadProgress, now: Instant) -> bool {
    match last {
        None => true,
        Some((index, stage, at)) => {
            index != progress.index || stage != progress.stage || now.duration_since(at) >= PROGRESS_EVERY || progress.done >= progress.total
        }
    }
}

/// 把进度推给界面，见 [`progress_due`]。
fn progress_emitter(app: AppHandle, job_id: String) -> impl FnMut(DownloadProgress) + Send {
    let mut last: Option<(usize, DownloadStage, Instant)> = None;
    move |progress| {
        let now = Instant::now();
        if progress_due(last, &progress, now) {
            last = Some((progress.index, progress.stage, now));
            let _ = app.emit(
                EVENT_ATTACHMENT_PROGRESS,
                ProgressEvent {
                    job_id: job_id.clone(),
                    index: progress.index,
                    count: progress.count,
                    done: progress.done,
                    total: progress.total,
                    stage: progress.stage,
                },
            );
        }
    }
}

/// 给保存下来的文件打上系统的下载来源标记，之后用户双击时由系统把关（macOS 的隔离属性、
/// Windows 的 Zone.Identifier）。尽力而为，失败不报错。
#[cfg(target_os = "macos")]
fn mark_downloaded(path: &Path) {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return };
    let seconds = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let value = format!("0081;{seconds:x};FreeMail;");
    // SAFETY: 两个字符串都以 NUL 结尾、在调用期间有效；value 按给出的长度读取
    unsafe {
        libc::setxattr(c_path.as_ptr(), c"com.apple.quarantine".as_ptr(), value.as_ptr().cast(), value.len(), 0, 0);
    }
}

#[cfg(windows)]
fn mark_downloaded(path: &Path) {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    let _ = std::fs::write(PathBuf::from(stream), "[ZoneTransfer]\r\nZoneId=3\r\n");
}

#[cfg(not(any(target_os = "macos", windows)))]
fn mark_downloaded(_path: &Path) {}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentSaveDto {
    saved: bool,
    file_name: Option<String>,
    bytes: u64,
    reveal_id: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentSaveAllDto {
    saved: Vec<SavedItem>,
    failed: Vec<FailedItem>,
    reveal_id: Option<String>,
    cancelled: bool,
    /// 用户选了文件夹（取消时为假）
    picked: bool,
}

fn refuse_while_restoring(state: &AppState) -> CommandResult<()> {
    if state.backup.restoring() {
        return Err(AppError::new("busy", "正在恢复备份，请等恢复完成"));
    }
    Ok(())
}

/// 读缓存里的清单（保存前界面已经看到过它），找到要保存的那一项。
fn listed(state: &AppState, mail_id: i64) -> CommandResult<AttachmentList> {
    match state.core.cached_attachments(mail_id)? {
        Some(list) if list.state == ListState::Legacy => Err(AppError::new("invalid", "这封邮件来自旧版缓存，重新收取这个邮箱后才能看附件")),
        Some(list) => Ok(list),
        None => Err(AppError::new("invalid", "附件信息还没有取到，请稍后再试")),
    }
}

fn confirm_large(size: u64, confirmed: bool) -> CommandResult<()> {
    if size > LARGE_ATTACHMENT && !confirmed {
        return Err(AppError::new("confirm_large", "附件很大，确认后再保存"));
    }
    Ok(())
}

fn find(list: &AttachmentList, part: &str) -> CommandResult<AttachmentView> {
    let item = list.items.iter().find(|item| item.part == part).ok_or_else(|| AppError::new("not_found", "这封邮件里没有这个附件"))?;
    if item.kind == AttachmentKind::Link {
        return Err(AppError::new("invalid", "云端附件暂不支持下载"));
    }
    Ok(item.clone())
}

/// 一封邮件的附件清单；还不知道时联网补一次。
#[tauri::command]
pub async fn mail_attachments(state: Shared<'_>, id: i64) -> CommandResult<AttachmentList> {
    if state.backup.restoring() {
        // 恢复期间不联网补，也不写库
        return state.core.cached_attachments(id)?.ok_or_else(|| AppError::new("busy", "正在恢复备份，请等恢复完成"));
    }
    Ok(state.core.mail_attachments(id).await?)
}

/// 保存一个附件：弹系统保存对话框（默认在下载文件夹、用清洗过的文件名），选了取消返回 `saved: false`。
/// 超过 100 MB 时要界面先确认（`confirm_large`）。进度走 `attachment://progress`。
#[tauri::command]
pub async fn attachment_save(
    app: AppHandle,
    state: Shared<'_>,
    mail_id: i64,
    part: String,
    job_id: String,
    confirm_large: Option<bool>,
) -> CommandResult<AttachmentSaveDto> {
    refuse_while_restoring(&state)?;
    let job = state.attachments.start(&job_id)?;
    let item = find(&listed(&state, mail_id)?, &part)?;
    self::confirm_large(item.size, confirm_large.unwrap_or(false))?;
    // 命令运行在后台线程上，可以阻塞等待用户选择
    let mut dialog = app.dialog().file().set_title("保存附件").set_file_name(&item.file_name);
    if let Ok(downloads) = app.path().download_dir() {
        dialog = dialog.set_directory(downloads);
    }
    let Some(chosen) = dialog.blocking_save_file() else {
        return Ok(AttachmentSaveDto { saved: false, file_name: None, bytes: 0, reveal_id: None });
    };
    let path = chosen.into_path().map_err(|e| AppError::new("io", format!("无法使用所选的位置：{e}")))?;
    let mut emit = progress_emitter(app.clone(), job_id.clone());
    let mut control = DownloadControl { cancel: &job.cancel, progress: &mut emit };
    let saved = state.core.save_attachment(mail_id, &part, &path, &mut control).await?;
    drop(job);
    mark_downloaded(&saved.path);
    let reveal_id = state.next_id("saved");
    state.attachments.remember(reveal_id.clone(), vec![saved.path]);
    Ok(AttachmentSaveDto { saved: true, file_name: Some(saved.file_name), bytes: saved.bytes, reveal_id: Some(reveal_id) })
}

/// 全部保存：选一个文件夹，存进去的名字被占用时加序号，不覆盖已有文件。不含内嵌图片和云端链接。
#[tauri::command]
pub async fn attachment_save_all(
    app: AppHandle,
    state: Shared<'_>,
    mail_id: i64,
    job_id: String,
    confirm_large: Option<bool>,
) -> CommandResult<AttachmentSaveAllDto> {
    refuse_while_restoring(&state)?;
    let job = state.attachments.start(&job_id)?;
    let list = listed(&state, mail_id)?;
    let total: u64 = list.items.iter().filter(|i| !i.inline && i.kind != AttachmentKind::Link).map(|i| i.size).sum();
    self::confirm_large(total, confirm_large.unwrap_or(false))?;
    let mut dialog = app.dialog().file().set_title("把附件保存到");
    if let Ok(downloads) = app.path().download_dir() {
        dialog = dialog.set_directory(downloads);
    }
    let Some(chosen) = dialog.blocking_pick_folder() else {
        return Ok(AttachmentSaveAllDto { saved: vec![], failed: vec![], reveal_id: None, cancelled: false, picked: false });
    };
    let dir = chosen.into_path().map_err(|e| AppError::new("io", format!("无法使用所选的文件夹：{e}")))?;
    let mut emit = progress_emitter(app.clone(), job_id.clone());
    let mut control = DownloadControl { cancel: &job.cancel, progress: &mut emit };
    let report = state.core.save_attachments_into(mail_id, &dir, &mut control).await?;
    drop(job);
    let paths: Vec<PathBuf> = report.saved.iter().map(|item| item.path.clone()).collect();
    paths.iter().for_each(|path| mark_downloaded(path));
    let reveal_id = (!paths.is_empty()).then(|| {
        let id = state.next_id("saved");
        state.attachments.remember(id.clone(), paths);
        id
    });
    Ok(AttachmentSaveAllDto { saved: report.saved, failed: report.failed, reveal_id, cancelled: report.cancelled, picked: true })
}

/// 取消正在进行的保存。已经写了一半的临时文件随之删除。
#[tauri::command]
pub async fn attachment_cancel(state: Shared<'_>, job_id: String) -> CommandResult<()> {
    state.attachments.cancel(&job_id);
    Ok(())
}

/// 在访达（资源管理器）里显示保存下来的文件。界面只传保存结果的编号。
#[tauri::command]
pub async fn attachment_reveal(app: AppHandle, state: Shared<'_>, reveal_id: String) -> CommandResult<()> {
    let paths = state.attachments.saved(&reveal_id)?;
    let shown = match paths.as_slice() {
        [one] => app.opener().reveal_item_in_dir(one),
        many => app.opener().reveal_items_in_dir(many),
    };
    shown.map_err(|_| AppError::new("io", "没能打开文件所在的文件夹，文件可能已被移走"))
}

/// 补上正文缓存里没有的内嵌图片。
#[tauri::command]
pub async fn mail_inline_images(state: Shared<'_>, id: i64, cids: Vec<String>) -> CommandResult<Vec<InlineImage>> {
    refuse_while_restoring(&state)?;
    Ok(state.core.inline_images(id, &cids).await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 任务编号格式校验且同一编号不能同时跑两个() {
        let jobs = AttachmentJobs::default();
        for bad in ["", "has space", "中文", "a/b", &"x".repeat(65)] {
            assert_eq!(jobs.start(bad).err().unwrap().code, "invalid", "{bad:?}");
        }
        let job = jobs.start("0f2c-41aa-9b").unwrap();
        assert_eq!(jobs.start("0f2c-41aa-9b").err().unwrap().code, "busy");
        jobs.cancel("0f2c-41aa-9b");
        assert!(job.cancel.load(Ordering::SeqCst), "取消开关传到正在跑的任务上");
        drop(job);
        assert!(!jobs.start("0f2c-41aa-9b").unwrap().cancel.load(Ordering::SeqCst), "结束后放开，新任务的开关是新的");
    }

    #[test]
    fn 不认识的保存编号报错且只记最近的() {
        let jobs = AttachmentJobs::default();
        assert_eq!(jobs.saved("saved-1").unwrap_err().code, "invalid");
        jobs.remember("saved-1".into(), vec![PathBuf::from("/tmp/a.pdf")]);
        assert_eq!(jobs.saved("saved-1").unwrap(), [PathBuf::from("/tmp/a.pdf")]);
        assert!(jobs.saved("saved-2").is_err(), "界面不能自己编一个编号");
        for n in 2..=REMEMBERED + 1 {
            jobs.remember(format!("saved-{n}"), vec![]);
        }
        assert!(jobs.saved("saved-1").is_err(), "太早的记录不再保留");
        assert!(jobs.saved(&format!("saved-{}", REMEMBERED + 1)).is_ok());
    }

    #[test]
    fn 换了阶段的进度立刻发而同一阶段按间隔发() {
        let start = Instant::now();
        let at = |index, stage, done, total| DownloadProgress { index, count: 2, done, total, stage };
        let last = Some((0, DownloadStage::Queued, start));
        assert!(progress_due(None, &at(0, DownloadStage::Queued, 0, 10), start));
        assert!(progress_due(last, &at(0, DownloadStage::Connecting, 0, 10), start), "从排队变成连接");
        let receiving = Some((0, DownloadStage::Receiving, start));
        assert!(!progress_due(receiving, &at(0, DownloadStage::Receiving, 3, 10), start), "同一阶段太密的不发");
        assert!(progress_due(receiving, &at(0, DownloadStage::Receiving, 10, 10), start), "写完的那一下发");
        assert!(progress_due(receiving, &at(1, DownloadStage::Receiving, 0, 10), start), "换了一个附件");
        assert!(progress_due(receiving, &at(0, DownloadStage::Receiving, 3, 10), start + PROGRESS_EVERY));
    }

    #[test]
    fn 大附件要先确认() {
        assert_eq!(confirm_large(LARGE_ATTACHMENT + 1, false).unwrap_err().code, "confirm_large");
        assert!(confirm_large(LARGE_ATTACHMENT + 1, true).is_ok());
        assert!(confirm_large(LARGE_ATTACHMENT, false).is_ok());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn 保存的文件带上系统的下载来源标记() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("附件.pdf");
        std::fs::write(&path, "x").unwrap();
        mark_downloaded(&path);
        mark_downloaded(&dir.path().join("不存在.pdf"));
        let c_path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        let mut value = vec![0u8; 256];
        // SAFETY: 缓冲区长度按给出的大小，路径和属性名都以 NUL 结尾
        let n = unsafe {
            libc::getxattr(c_path.as_ptr(), c"com.apple.quarantine".as_ptr(), value.as_mut_ptr().cast(), value.len(), 0, 0)
        };
        // 有的文件系统不支持扩展属性：那就只要求不报错
        if n > 0 {
            let text = String::from_utf8_lossy(&value[..n as usize]).into_owned();
            let parts: Vec<&str> = text.split(';').collect();
            assert_eq!(parts[0], "0081", "{text}");
            assert!(u64::from_str_radix(parts[1], 16).is_ok(), "{text}");
            assert_eq!(parts[2], "FreeMail", "{text}");
        }
    }
}
