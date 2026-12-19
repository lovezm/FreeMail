//! 整库加密备份与恢复：把文件格式（`crate::backup`）和数据库这一侧（`store/backup.rs`）串起来。
//!
//! 工作目录都建在数据目录里，和数据库同等保护；出错、取消时随临时目录一起删掉，
//! 上次崩溃留下的（连同升级前拷副本用的 `upgrade-tmp-*`）在下次启动时清理。
//! 恢复前另存的 `pre-restore-*` 和升级前留的 `pre-upgrade-*` 一律不碰。
//! 输出文件先写同目录的临时文件再改名，不会留下半个文件。

use std::cell::Cell;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::Serialize;

use super::{Core, LOCAL_API_SETTING};
use crate::backup::{
    self, BackupControl, BackupEstimate, BackupKeys, BackupPhase, BackupSummary, FORMAT_VERSION, KdfParams,
};
use crate::error::{Error, Result};
use crate::local_api::LocalApiSettings;
use crate::model::now_ms;
use crate::store::backup::LAST_BACKUP_SETTING;
use crate::store::upgrade::{UPGRADE_WORK_PREFIX, claim_stamped_dir, is_plain_dir, is_upgrade_copy_name, stamp};

const BACKUP_WORK_PREFIX: &str = "backup-tmp-";
const RESTORE_WORK_PREFIX: &str = "restore-tmp-";
const PRE_RESTORE_PREFIX: &str = "pre-restore-";
/// 启动时清理超过这么久没动过的工作目录（上次崩溃留下的）。
const STALE_AFTER: Duration = Duration::from_secs(3600);

/// 生成备份的选项。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackupOptions {
    /// 包含已缓存的邮件
    pub include_mail: bool,
    pub kdf: KdfParams,
}

impl Default for BackupOptions {
    fn default() -> Self {
        Self { include_mail: true, kdf: KdfParams::DEFAULT }
    }
}

/// 生成完的备份。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupReport {
    pub summary: BackupSummary,
    /// 备份文件的字节数
    pub bytes: u64,
    /// 本机已经解不开、原样放进备份的值的个数
    pub unreadable: u64,
}

/// 读取（校验）备份后给界面看的内容。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupInspect {
    pub summary: BackupSummary,
    /// 当前程序的数据库版本：备份比它旧时恢复会自动升级
    pub current_db_version: u32,
    /// 当前库里有多少个账号：确认时告诉用户这些都会被取代
    pub current_accounts: u32,
}

/// 恢复的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreReport {
    pub summary: BackupSummary,
    /// 恢复前的数据另存在这里
    pub pre_restore_dir: PathBuf,
    /// 备份里就已经解不开的值的个数
    pub unreadable: u64,
    /// 备份里本地 API 是开着的，恢复时关掉了
    pub local_api_disabled: bool,
}

/// 数据目录里还留着几份副本。删除账号的确认框据此提醒：副本里仍有删除前的凭据和邮件。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalCopies {
    /// 升级前副本 `pre-upgrade-v版本-时间`。升级时会自动清掉较旧的（只清里面只有数据库文件的，
    /// 用户在里面放过别的文件的不动，所以可能不止两份）
    pub upgrade: u32,
    /// 恢复前副本 `pre-restore-*`，不会自动清理
    pub restore: u32,
}

/// 数一数数据目录下的升级前副本和恢复前副本。升级前副本的名字要严格合格（和清理旧副本、说明页列副本是同一个规则），
/// 恢复前副本的名字以 `pre-restore-` 开头；都得是真目录（符号链接、目录连接点不算，也不跟过去），
/// 里面有 `freemail.db` 这个普通文件（是链接的不算）。只读目录和文件属性，不打开数据库，不删不改任何东西。
pub(crate) fn count_local_copies(data_dir: &Path) -> Result<LocalCopies> {
    let mut found = LocalCopies::default();
    for entry in std::fs::read_dir(data_dir)?.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let slot = if is_upgrade_copy_name(name) {
            &mut found.upgrade
        } else if name.starts_with(PRE_RESTORE_PREFIX) {
            &mut found.restore
        } else {
            continue;
        };
        // 先确认是真目录再看里面：是链接的话不经过它去读别处
        let dir = entry.path();
        if is_plain_dir(&dir) && dir.join("freemail.db").symlink_metadata().is_ok_and(|meta| meta.file_type().is_file()) {
            *slot = slot.saturating_add(1);
        }
    }
    Ok(found)
}

/// 备份不能存进数据目录，防止选中 `freemail.db` 这类文件把数据库覆盖掉。两边都规范化后比较。
fn reject_inside_data_dir(target: &Path, data_dir: &Path) -> Result<()> {
    let data = std::fs::canonicalize(data_dir)?;
    let parent = target.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    if std::fs::canonicalize(parent)?.starts_with(&data) {
        return Err(Error::Invalid("备份不能存进 FreeMail 的数据目录，请换一个位置".into()));
    }
    Ok(())
}

/// 恢复前另存当前数据的目录：`pre-restore-年月日-时分秒`，重名时依次加 `-2`、`-3`。
pub(super) fn pre_restore_dir<Tz: chrono::TimeZone>(data_dir: &Path, now: chrono::DateTime<Tz>) -> Result<PathBuf>
where
    Tz::Offset: std::fmt::Display,
{
    let base = format!("{PRE_RESTORE_PREFIX}{}", stamp(&now.naive_local()));
    claim_stamped_dir(data_dir, &base, |dir| std::fs::create_dir(dir))?
        .ok_or_else(|| Error::Invalid("无法建立恢复前另存数据的目录".into()))
}

/// 启动时调用：删掉上次崩溃留下的备份、恢复、升级前拷副本的工作目录。
/// `pre-restore-*`、`pre-upgrade-*` 一律不碰。出错只忽略。
pub(crate) fn sweep_stale_work_dirs(data_dir: &Path) {
    sweep_older_than(data_dir, STALE_AFTER);
}

fn sweep_older_than(data_dir: &Path, age: Duration) {
    let Ok(entries) = std::fs::read_dir(data_dir) else { return };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if ![BACKUP_WORK_PREFIX, RESTORE_WORK_PREFIX, UPGRADE_WORK_PREFIX].iter().any(|prefix| name.starts_with(prefix)) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let stale = meta.modified().ok().and_then(|at| now.duration_since(at).ok()).is_some_and(|d| d >= age);
        if meta.is_dir() && stale {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

impl Core {
    /// 数据目录里还留着几份升级前、恢复前的副本（见 `count_local_copies`）。只读。
    pub fn local_copies(&self) -> Result<LocalCopies> {
        count_local_copies(&self.store.data_dir()?)
    }

    /// 数据目录：数据库文件所在的目录。外壳的「显示数据目录」用它，只用来打开，不在这里改动任何东西。
    pub fn data_dir(&self) -> Result<PathBuf> {
        self.store.data_dir()
    }

    /// 估算备份的大小，以及上次备份的时间。用另一条只读连接，不挡收取。
    pub fn backup_estimate(&self) -> Result<BackupEstimate> {
        self.store.backup_estimate()
    }

    /// 生成一份加密备份，写到 `target`。用另一条只读连接拍快照，备份期间后台收取照常进行。
    pub fn backup_create(
        &self,
        target: &Path,
        password: &str,
        options: &BackupOptions,
        ctl: &mut BackupControl,
    ) -> Result<BackupReport> {
        backup::check_password(password)?;
        let data_dir = self.store.data_dir()?;
        reject_inside_data_dir(target, &data_dir)?;
        ctl.check()?;
        let keys = BackupKeys::generate(password, options.kdf)?;
        let work = tempfile::Builder::new().prefix(BACKUP_WORK_PREFIX).tempdir_in(&data_dir)?;
        let created_at = now_ms();
        let snapshot = self.store.backup_snapshot(work.path(), options.include_mail, &keys.columns, created_at, ctl)?;
        let counts = snapshot.counts;
        let summary = BackupSummary {
            format: FORMAT_VERSION,
            app_version: env!("CARGO_PKG_VERSION").into(),
            db_version: crate::store::schema_version() as u32,
            created_at,
            includes_mail: options.include_mail,
            accounts: counts.accounts,
            groups: counts.groups,
            servers: counts.servers,
            proxies: counts.proxies,
            aliases: counts.aliases,
            forward_rules: counts.forward_rules,
            mails: counts.mails,
            payload_len: snapshot.len,
        };
        // 同目录写齐再改名：Unix 上临时文件创建时即为 0600，不跟随目标符号链接；失败或取消时临时文件被删掉
        let parent = target.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let mut out = tempfile::NamedTempFile::new_in(parent)?;
        let bytes = {
            let mut payload = BufReader::new(File::open(&snapshot.path)?);
            let mut writer = BufWriter::new(out.as_file_mut());
            let bytes = backup::write_backup(&mut writer, &keys, &summary, &mut payload, ctl)?;
            writer.flush()?;
            bytes
        };
        ctl.check()?;
        out.as_file().sync_all()?;
        out.persist(target).map_err(|e| Error::Io(e.error))?;
        drop(work);
        // 记不上"上次备份"不影响这份备份本身
        let _ = self.store.set_setting(LAST_BACKUP_SETTING, &created_at.to_string());
        Ok(BackupReport { summary, bytes, unreadable: snapshot.unreadable })
    }

    /// 读取一份备份：核对密码，把正文完整解一遍校验（不落盘），返回概要。
    pub fn backup_inspect(&self, file: &Path, password: &str, ctl: &mut BackupControl) -> Result<BackupInspect> {
        let mut reader = BufReader::new(File::open(file)?);
        let opened = backup::open_backup(&mut reader, password)?;
        backup::read_payload(&mut reader, &opened, &mut io::sink(), BackupPhase::Verify, ctl)?;
        Ok(BackupInspect {
            summary: opened.summary,
            current_db_version: crate::store::schema_version() as u32,
            current_accounts: u32::try_from(self.store.list_accounts()?.len()).unwrap_or(u32::MAX),
        })
    }

    /// 用一份备份整库替换当前数据。`expected_created_at` 是确认前看到的创建时间，
    /// 对不上说明确认之后文件被换掉了。本地 API 一律先关（地址、端口、密钥都保留）。
    /// 恢复前的数据另存到数据目录下的 `pre-restore-时间/`；替换之后到重启为止，数据库只读。
    /// 不读写钥匙串：恢复后的库用这台机器的本机主密钥加密。
    pub fn backup_restore(
        &self,
        file: &Path,
        password: &str,
        expected_created_at: i64,
        ctl: &mut BackupControl,
    ) -> Result<RestoreReport> {
        // 外壳先等收取结束才调到这里，那期间点的取消不必再跑一遍密钥派生
        ctl.check()?;
        let mut reader = BufReader::new(File::open(file)?);
        let opened = backup::open_backup(&mut reader, password)?;
        if opened.summary.created_at != expected_created_at {
            return Err(Error::Invalid("备份文件在确认后被改动了，请重新选择".into()));
        }
        let data_dir = self.store.data_dir()?;
        let work = tempfile::Builder::new().prefix(RESTORE_WORK_PREFIX).tempdir_in(&data_dir)?;
        let staged = work.path().join("freemail.db");
        {
            let file = File::create(&staged)?;
            let mut writer = BufWriter::new(&file);
            backup::read_payload(&mut reader, &opened, &mut writer, BackupPhase::Decrypt, ctl)?;
            writer.flush()?;
            drop(writer);
            file.sync_all()?;
        }
        drop(reader);

        // 新机器上不悄悄开出一个对局域网开放的端口：本地 API 先关，其余设置原样保留。
        // 领取和标记邮箱的开关也关掉：打破只读要用户在这台机器上自己再打开一次
        let was_enabled = Cell::new(false);
        let disable_local_api = |key: &str, plain: Vec<u8>| -> Result<Vec<u8>> {
            if key != LOCAL_API_SETTING {
                return Ok(plain);
            }
            // 读不懂的留给程序：读设置时解析不了会换成一份关闭的默认设置
            let Ok(mut settings) = serde_json::from_slice::<LocalApiSettings>(&plain) else { return Ok(plain) };
            was_enabled.set(settings.enabled);
            settings.enabled = false;
            settings.allow_claim = false;
            serde_json::to_vec(&settings).map_err(|_| Error::Invalid("本地 API 设置无法保存".into()))
        };
        let prepared = self.store.prepare_staged(
            &staged,
            opened.summary.db_version as usize,
            &opened.keys.columns,
            &disable_local_api,
            ctl,
        )?;
        // 过了这一步就不能再取消
        ctl.check()?;
        ctl.report(BackupPhase::Replace, 0, 1);
        let dir = pre_restore_dir(&data_dir, chrono::Local::now())?;
        if let Err(error) = self.store.replace_with(&staged, &dir.join("freemail.db")) {
            // 原库没动过；刚建的目录和半个副本删掉
            let _ = std::fs::remove_dir_all(&dir);
            return Err(error);
        }
        ctl.report(BackupPhase::Replace, 1, 1);
        drop(work);
        Ok(RestoreReport {
            summary: opened.summary,
            pre_restore_dir: dir,
            unreadable: prepared.unreadable,
            local_api_disabled: was_enabled.get(),
        })
    }
}
