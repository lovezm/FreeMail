//! 把附件写到磁盘：先在目标目录写 `.freemail-*.part` 临时文件，写完 fsync 再改名。
//! 临时文件被丢掉时自动删除，所以失败、取消、磁盘写满都不会留下半个文件。
//! 程序崩溃时可能残留，名字能看出是谁留下的。

use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use tempfile::{NamedTempFile, TempPath};

use super::numbered;
use crate::{Error, Result};

/// 附件内容的去处：磁盘上的临时文件，或者内存（内嵌图片、测试）。
pub trait AttachmentSink: Send {
    fn write(&mut self, bytes: &[u8]) -> Result<()>;

    /// 调用方的取消开关：排队等名额、连接服务器这些还没有内容可写的阶段也要看它。
    fn cancel_flag(&self) -> Option<&AtomicBool> {
        None
    }

    /// 进入了新的阶段（排队、连接、接收），给界面报一次。
    fn stage(&mut self, _stage: DownloadStage) {}
}

/// 一个附件走到了哪一步。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DownloadStage {
    /// 在等下载名额（同一邮箱已有别的附件在下载）
    Queued,
    /// 正在连接邮箱服务器
    Connecting,
    /// 正在接收内容
    Receiving,
}

/// 保存进度：第 `index` 个（从 0 起）、共 `count` 个，这一个已写 `done`、预计 `total` 字节。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DownloadProgress {
    pub index: usize,
    pub count: usize,
    pub done: u64,
    pub total: u64,
    pub stage: DownloadStage,
}

/// 调用方给的取消开关和进度回调。
pub struct DownloadControl<'a> {
    pub cancel: &'a AtomicBool,
    pub progress: &'a mut (dyn FnMut(DownloadProgress) + Send),
}

/// 写缓冲：网络一块一块地来，攒够再落盘。
const BUFFER: usize = 256 * 1024;

pub(crate) struct TempTarget {
    file: BufWriter<NamedTempFile>,
}

impl TempTarget {
    /// 在目标目录里建临时文件。Unix 下权限 0666，再受 umask 约束，和别的程序新建的文件一样。
    pub(crate) fn new_in(dir: &Path) -> Result<Self> {
        let mut builder = tempfile::Builder::new();
        builder.prefix(".freemail-").suffix(".part");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(std::fs::Permissions::from_mode(0o666));
        }
        Ok(Self { file: BufWriter::with_capacity(BUFFER, builder.tempfile_in(dir)?) })
    }

    /// 本地 API 用：建在系统临时目录里，权限 0600，发完即删。
    pub(crate) fn new_system() -> Result<Self> {
        let file = tempfile::Builder::new().prefix(".freemail-").suffix(".part").tempfile()?;
        Ok(Self { file: BufWriter::with_capacity(BUFFER, file) })
    }

    /// 写进这个临时文件的入口：每次写之前看取消开关，超过 `limit` 字节就停。
    pub(crate) fn sink<'a, 'b>(
        &'a mut self,
        limit: u64,
        ctl: &'a mut DownloadControl<'b>,
        index: usize,
        count: usize,
        total: u64,
    ) -> FileSink<'a, 'b> {
        FileSink { file: &mut self.file, written: 0, limit, ctl, index, count, total }
    }

    /// 写到磁盘上：先清空缓冲、fsync，再交出底下的临时文件。
    fn settle(self) -> Result<NamedTempFile> {
        let file = self.file.into_inner().map_err(|e| Error::Io(e.into_error()))?;
        file.as_file().sync_all()?;
        Ok(file)
    }

    /// 改名成 `path`，已有同名文件时原子替换。用户在系统对话框里已经确认过覆盖。
    pub(crate) fn persist_replace(self, path: &Path) -> Result<PathBuf> {
        self.settle()?.persist(path).map_err(|e| Error::Io(e.error))?;
        Ok(path.to_path_buf())
    }

    /// 在 `dir` 里用 `name` 落盘，不覆盖已有文件，也不会写穿同名的符号链接：
    /// 名字被占用时依次试"名字 (1)"、"名字 (2)"……最多试 1000 次。
    pub(crate) fn persist_unique(self, dir: &Path, name: &str) -> Result<PathBuf> {
        let mut file = self.settle()?;
        for n in 0..1000 {
            let candidate = if n == 0 { name.to_owned() } else { numbered(name, n) };
            let path = dir.join(&candidate);
            match file.persist_noclobber(&path) {
                Ok(_) => return Ok(path),
                Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => file = e.file,
                // 文件系统不支持带排他标志的改名（例如 exFAT）：先确认没有这个名字再改名。
                // 中间有一个很短的竞争窗口，可以接受
                Err(e) if e.error.kind() == std::io::ErrorKind::Unsupported => {
                    file = e.file;
                    if std::fs::symlink_metadata(&path).is_err() {
                        file.persist(&path).map_err(|e| Error::Io(e.error))?;
                        return Ok(path);
                    }
                }
                Err(e) => return Err(Error::Io(e.error)),
            }
        }
        Err(Error::Invalid("同名文件太多，换个文件夹再试".into()))
    }

    /// 交出临时文件的路径：丢掉它时文件随之删除。
    pub(crate) fn into_temp_path(self) -> Result<TempPath> {
        Ok(self.settle()?.into_temp_path())
    }
}

/// 写进临时文件的入口，见 [`TempTarget::sink`]。
pub struct FileSink<'a, 'b> {
    file: &'a mut BufWriter<NamedTempFile>,
    written: u64,
    limit: u64,
    ctl: &'a mut DownloadControl<'b>,
    index: usize,
    count: usize,
    total: u64,
}

impl FileSink<'_, '_> {
    pub fn written(&self) -> u64 {
        self.written
    }

    fn report(&mut self, stage: DownloadStage) {
        (self.ctl.progress)(DownloadProgress {
            index: self.index,
            count: self.count,
            done: self.written,
            total: self.total.max(self.written),
            stage,
        });
    }
}

impl AttachmentSink for FileSink<'_, '_> {
    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        if self.ctl.cancel.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        if self.written.saturating_add(bytes.len() as u64) > self.limit {
            return Err(Error::Protocol("附件比清单里写的大很多，已停止保存".into()));
        }
        self.file.write_all(bytes)?;
        self.written += bytes.len() as u64;
        self.report(DownloadStage::Receiving);
        Ok(())
    }

    fn cancel_flag(&self) -> Option<&AtomicBool> {
        Some(self.ctl.cancel)
    }

    fn stage(&mut self, stage: DownloadStage) {
        self.report(stage);
    }
}

/// 在内存里收，带上限。内嵌图片和测试用。
pub(crate) struct VecSink {
    pub bytes: Vec<u8>,
    limit: usize,
}

impl VecSink {
    pub(crate) fn new(limit: usize) -> Self {
        Self { bytes: Vec::new(), limit }
    }
}

impl AttachmentSink for VecSink {
    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        if self.bytes.len().saturating_add(bytes.len()) > self.limit {
            return Err(Error::Protocol("附件比清单里写的大很多，已停止保存".into()));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }
}
