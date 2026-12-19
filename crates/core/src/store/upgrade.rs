//! 数据库升级前留副本：新版本第一次打开旧数据、要执行升级脚本时，先把整库拷成数据目录下的
//! `pre-upgrade-v旧版本-年月日-时分秒/freemail.db`，核对能用以后才升级。拷贝或核对没成功就不升级，
//! 原库保持原样。升级成功和失败以后都只留最近两份副本（按创建先后，不按版本号；刚留的那份一定在），
//! 升级反复失败、反复重试时副本不会越积越多。
//!
//! 副本先写进 `upgrade-tmp-*` 临时目录，核对通过才改名；中途出错时临时目录随之删掉。
//! 崩溃或强退留下的临时目录，下次要留副本前不看新旧一律先删掉：正式构建只允许一个实例，
//! 这时不会有别的进程正在往里拷。启动清理（`service/backup.rs`）在打开数据库之前也会删掉一小时以前的。
//! 临时目录和拷贝出错时的报错都不带数据目录的路径：这些文字会显示在启动失败的说明页上。
//! 清理旧副本时只删名字严格合格、是真目录（不是符号链接或目录连接点）、里面只有数据库文件的目录，
//! 别的目录和文件一律不碰。整个过程不读、不拷本机主密钥，也不访问钥匙串。

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{NaiveDate, NaiveDateTime};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;

use super::backup::{path_text, quick_check_ok};
use super::{MIGRATIONS, Migration, Store, migrate, open_file, prepare, stored_version};
use crate::error::{Error, Result};
use crate::secrets::Cipher;

/// 拷副本用的临时目录前缀。启动清理认这个前缀。
pub(crate) const UPGRADE_WORK_PREFIX: &str = "upgrade-tmp-";
const PRE_UPGRADE_PREFIX: &str = "pre-upgrade-v";
/// 留副本以后最多留几份副本（含刚留的那份）。
const KEEP_COPIES: usize = 2;
const DB_FILE: &str = "freemail.db";
/// 副本目录里允许出现的文件。只有这些文件的目录才会被清理掉。
const COPY_FILES: [&str; 3] = ["freemail.db", "freemail.db-wal", "freemail.db-shm"];
/// Windows 的目录连接点、符号链接都带这个属性。
#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// 把打开着的库整份拷到目标文件。测试里换成会失败、会写坏内容的版本。
pub(crate) type CopyDb<'a> = dyn Fn(&Connection, &Path) -> Result<()> + 'a;

impl Store {
    /// 正式启动时打开数据库：需要升级时先在数据目录留一份副本再升级。
    pub fn open_for_app(path: &Path, cipher: Cipher) -> Result<Self> {
        open_keeping_copy(path, cipher, MIGRATIONS, chrono::Local::now().naive_local(), &vacuum_copy)
            .map(|(store, _)| store)
    }
}

/// 用 `VACUUM INTO` 拷出一致的整库副本（WAL 里已提交的内容也在里面），再落盘。
/// SQLite 不替 `VACUUM INTO` 的输出做 fsync；Windows 上只读句柄落不了盘，所以用可写方式打开。
pub(crate) fn vacuum_copy(conn: &Connection, target: &Path) -> Result<()> {
    let text = path_text(target)?;
    conn.execute("VACUUM INTO ?1", [text]).map_err(|error| hide_target(error, text, target))?;
    std::fs::OpenOptions::new().read(true).write(true).open(target)?.sync_all()?;
    Ok(())
}

/// 打不开文件时，SQLite（`VACUUM INTO` 的输出：`unable to open database: /…/freemail.db`）和 rusqlite
/// （打开连接：`unable to open database file: /…/freemail.db`）都会把完整路径写进报错。
/// 换成最后两段（临时目录名和文件名），错误码不变，按错误码分类照旧。
fn hide_target(error: rusqlite::Error, text: &str, target: &Path) -> rusqlite::Error {
    match error {
        rusqlite::Error::SqliteFailure(code, Some(message)) if message.contains(text) => {
            let short = match (target.parent().and_then(Path::file_name), target.file_name()) {
                (Some(dir), Some(file)) => Path::new(dir).join(file).to_string_lossy().into_owned(),
                _ => DB_FILE.to_owned(),
            };
            rusqlite::Error::SqliteFailure(code, Some(message.replace(text, &short)))
        }
        other => other,
    }
}

/// 打开数据库，需要升级时先留副本。返回打开的库和这次留下的副本目录（没留时为 `None`）。
/// - 库比程序新：直接报 `SchemaNewer`，不留副本；
/// - 全新的库、已经是最新的库：不留副本；
/// - 留副本失败：报 `UpgradeCopy`，不升级；
/// - 升级失败：升级已整体撤回，报 `UpgradeFailed`，带上刚留的副本目录名。
///
/// 留了副本时，不管升级成没成功都清理旧副本：失败后每重试一次都会再留一份，不清理会越积越多，
/// 磁盘满导致的失败还会越试越满。
pub(super) fn open_keeping_copy(
    path: &Path,
    cipher: Cipher,
    migrations: &[Migration],
    now: NaiveDateTime,
    copy: &CopyDb,
) -> Result<(Store, Option<PathBuf>)> {
    let mut conn = open_file(path)?;
    prepare(&conn)?;
    let current = stored_version(&conn)?;
    let supported = migrations.len();
    if current > supported {
        return Err(Error::SchemaNewer { found: current, supported });
    }
    let data_dir = path.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let kept = if current > 0 && current < supported {
        let dir = keep_copy(&conn, data_dir, current, &now, copy)
            .map_err(|reason| Error::UpgradeCopy { version: current, reason: Box::new(reason) })?;
        Some(dir)
    } else {
        None
    };
    let migrated = migrate(&mut conn, migrations);
    if let Some(dir) = &kept {
        prune_copies(data_dir, dir);
    }
    if let Err(error) = migrated {
        return Err(match (&kept, error) {
            // 这期间别的进程已经把库升到更新的版本：照实说库比程序新
            (_, error @ Error::SchemaNewer { .. }) | (None, error) => error,
            (Some(dir), error) => Error::UpgradeFailed {
                from: current,
                to: supported,
                kept: dir_name(dir),
                reason: Box::new(error),
            },
        });
    }
    Ok((Store { conn: Mutex::new(conn), cipher }, kept))
}

fn dir_name(dir: &Path) -> String {
    dir.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

/// 在数据目录留一份第 `version` 版的副本，返回副本目录。
/// 先拷进临时目录，核对完整、版本对得上才改名成正式的名字；改名前任何一步出错，临时目录都会删干净。
/// 动手前先删掉以前留下的临时目录：它们可能正占着磁盘，让这次拷贝也失败。
fn keep_copy(conn: &Connection, data_dir: &Path, version: usize, now: &NaiveDateTime, copy: &CopyDb) -> Result<PathBuf> {
    clear_work_dirs(data_dir);
    let mut builder = tempfile::Builder::new();
    builder.prefix(UPGRADE_WORK_PREFIX);
    // Unix 上目录只有本人能进（0700），改名后的副本目录也是。不指定的话按 umask 一般是 0755
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    // tempfile 的报错带着完整路径（`… at path "/…/upgrade-tmp-xxxx"`，按转义写法输出，Windows 上反斜杠成双），
    // 家目录打码认不出来。只留错误种类，按种类分类照旧
    let mut work = builder.tempdir_in(data_dir).map_err(|error| io::Error::from(error.kind()))?;
    copy(conn, &work.path().join(DB_FILE))?;
    verify_copy(&work.path().join(DB_FILE), version)?;
    let base = format!("{PRE_UPGRADE_PREFIX}{version}-{}", stamp(now));
    let dir = claim_stamped_dir(data_dir, &base, |to| move_if_absent(work.path(), to))?
        .ok_or_else(|| Error::Invalid("同一时刻留下的升级前副本太多，没能再留一份".into()))?;
    // 已经改名走了，临时目录这个名字不再存在，不用再删
    work.disable_cleanup(true);
    sync_dir(data_dir);
    Ok(dir)
}

/// 只读打开副本做快速检查，并核对版本。核对完马上关掉连接：Windows 上目录里有打开的文件时改不了名。
fn verify_copy(target: &Path, version: usize) -> Result<()> {
    let ok = {
        let copy = Connection::open_with_flags(target, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
            .map_err(|error| hide_target(error, &target.to_string_lossy(), target))?;
        quick_check_ok(&copy) && stored_version(&copy).is_ok_and(|found| found == version)
    };
    if ok { Ok(()) } else { Err(Error::Invalid("升级前留下的副本校验没有通过".into())) }
}

/// 删掉数据目录下所有 `upgrade-tmp-*` 目录，不看新旧：都是以前拷到一半崩溃或被强退留下的。
/// 只删真目录，名字合格的符号链接、目录连接点和普通文件都不碰。出错只忽略。
fn clear_work_dirs(data_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(data_dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_name().to_str().is_some_and(|name| name.starts_with(UPGRADE_WORK_PREFIX)) && is_plain_dir(&path) {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

/// 尽力让改名落盘。做不成不影响结果。
fn sync_dir(_dir: &Path) {
    #[cfg(unix)]
    if let Ok(dir) = std::fs::File::open(_dir) {
        let _ = dir.sync_all();
    }
}

/// 副本目录名里的时间：年月日-时分秒。
pub(crate) fn stamp(now: &NaiveDateTime) -> String {
    now.format("%Y%m%d-%H%M%S").to_string()
}

/// 按时间命名的目录：依次试 `base`、`base-2` 到 `base-99`，`place` 报「已存在」时换下一个序号。
/// 返回放好的目录；序号用完时返回 `None`，由调用方给出合适的说明。
pub(crate) fn claim_stamped_dir(
    data_dir: &Path,
    base: &str,
    mut place: impl FnMut(&Path) -> io::Result<()>,
) -> Result<Option<PathBuf>> {
    for n in 1..=99 {
        let dir = data_dir.join(if n == 1 { base.to_owned() } else { format!("{base}-{n}") });
        match place(&dir) {
            Ok(()) => return Ok(Some(dir)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(None)
}

/// 目标不存在时才改名：Unix 上把目录改名到一个已存在的空目录会把它替换掉，这里绝不覆盖已有的东西。
fn move_if_absent(from: &Path, to: &Path) -> io::Result<()> {
    match to.symlink_metadata() {
        Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => std::fs::rename(from, to),
        Err(e) => Err(e),
    }
}

/// 副本目录名解析出来的内容。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CopyName {
    version: usize,
    created_at: NaiveDateTime,
    /// 同一秒里的第几份：不带序号的是 1
    seq: u32,
}

impl CopyName {
    /// 创建先后
    fn order(&self) -> (NaiveDateTime, u32) {
        (self.created_at, self.seq)
    }
}

fn all_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// 是名字严格合格的升级前副本目录名（规则见 `parse_copy_name`）。删除账号前数本地副本时用。
pub(crate) fn is_upgrade_copy_name(name: &str) -> bool {
    parse_copy_name(name).is_some()
}

/// 严格解析 `pre-upgrade-v<版本>-<年月日>-<时分秒>[-<序号>]`：版本 1 到 9 位、不以 0 开头；
/// 日期时间必须是真实存在的时刻；序号 2 到 99、不以 0 开头。别的写法一律不认。
fn parse_copy_name(name: &str) -> Option<CopyName> {
    let rest = name.strip_prefix(PRE_UPGRADE_PREFIX)?;
    let mut parts = rest.split('-');
    let (version, date, time, seq) = (parts.next()?, parts.next()?, parts.next()?, parts.next());
    if parts.next().is_some() {
        return None;
    }
    if !all_digits(version) || version.len() > 9 || version.starts_with('0') {
        return None;
    }
    if !all_digits(date) || date.len() != 8 || !all_digits(time) || time.len() != 6 {
        return None;
    }
    let seq = match seq {
        None => 1,
        Some(text) if all_digits(text) && !text.starts_with('0') && text.len() <= 2 => {
            let n: u32 = text.parse().ok()?;
            if n < 2 {
                return None;
            }
            n
        }
        Some(_) => return None,
    };
    let number = |text: &str| text.parse::<u32>().ok();
    let created_at = NaiveDate::from_ymd_opt(date[..4].parse().ok()?, number(&date[4..6])?, number(&date[6..8])?)?
        .and_hms_opt(number(&time[..2])?, number(&time[2..4])?, number(&time[4..6])?)?;
    Some(CopyName { version: version.parse().ok()?, created_at, seq })
}

/// 是真目录：不是符号链接，Windows 上也不是目录连接点。
pub(crate) fn is_plain_dir(path: &Path) -> bool {
    let Ok(meta) = path.symlink_metadata() else { return false };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return false;
        }
    }
    meta.file_type().is_dir()
}

/// 目录里只有数据库文件（都是普通文件，不是链接），并且一定有 freemail.db。
fn holds_only_db_files(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else { return false };
    let mut has_db = false;
    for entry in entries {
        let Ok(entry) = entry else { return false };
        let name = entry.file_name();
        let Some(name) = name.to_str().filter(|name| COPY_FILES.contains(name)) else { return false };
        let Ok(meta) = entry.path().symlink_metadata() else { return false };
        if !meta.file_type().is_file() {
            return false;
        }
        has_db |= name == DB_FILE;
    }
    has_db
}

struct FoundCopy {
    path: PathBuf,
    name: CopyName,
}

/// 数据目录下合格的副本目录：名字严格合格、是真目录、就在数据目录下、里面只有数据库文件。
fn scan_copies(data_dir: &Path) -> Vec<FoundCopy> {
    let Ok(home) = std::fs::canonicalize(data_dir) else { return Vec::new() };
    let Ok(entries) = std::fs::read_dir(data_dir) else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = parse_copy_name(entry.file_name().to_str()?)?;
            let path = entry.path();
            if !is_plain_dir(&path) {
                return None;
            }
            // read_dir 给出的本来就在数据目录下；规范化后再比一次兜底
            if std::fs::canonicalize(&path).ok()?.parent()? != home {
                return None;
            }
            holds_only_db_files(&path).then_some(FoundCopy { path, name })
        })
        .collect()
}

/// 从新到旧排（按创建先后）。
fn newest_first(copies: &mut [FoundCopy]) {
    copies.sort_by(|a, b| b.name.order().cmp(&a.name.order()));
}

/// 留了副本以后（不管升级成没成功）清理旧副本：刚留的 `newest` 一定保留，其余按创建先后再留最新的几份，
/// 凑够 `KEEP_COPIES`。
fn prune_copies(data_dir: &Path, newest: &Path) {
    let mut others: Vec<FoundCopy> =
        scan_copies(data_dir).into_iter().filter(|copy| copy.path.file_name() != newest.file_name()).collect();
    newest_first(&mut others);
    for old in others.iter().skip(KEEP_COPIES - 1) {
        remove_copy(&old.path);
    }
}

/// 删掉一份副本：删之前再看一次是不是真目录，只删认得的那几个文件，最后非递归地删目录。
/// 这期间目录里多出了别的东西就删不掉目录，留着。
fn remove_copy(dir: &Path) {
    if !is_plain_dir(dir) {
        return;
    }
    for name in COPY_FILES {
        let file = dir.join(name);
        if file.symlink_metadata().is_ok_and(|meta| meta.file_type().is_file()) {
            let _ = std::fs::remove_file(&file);
        }
    }
    let _ = std::fs::remove_dir(dir);
}

/// 说明页上列出的一份可以退回的副本。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpgradeCopyInfo {
    /// 副本目录名
    pub name: String,
    /// 副本里数据库的结构版本
    pub version: usize,
    /// 创建时间（本机时间），例如 2026-12-13 10:15:00
    pub created_at: String,
    /// 和当前程序的结构版本一样：用它退回后当前程序直接能打开，不用再升级
    pub same_version: bool,
}

/// 数据目录下当前程序能打开的副本（结构版本不比程序新），按创建先后从新到旧。不依赖已打开的库。
pub fn rollback_copies(data_dir: &Path) -> Vec<UpgradeCopyInfo> {
    let supported = MIGRATIONS.len();
    let mut copies: Vec<FoundCopy> =
        scan_copies(data_dir).into_iter().filter(|copy| copy.name.version <= supported).collect();
    newest_first(&mut copies);
    copies
        .into_iter()
        .map(|copy| UpgradeCopyInfo {
            name: dir_name(&copy.path),
            version: copy.name.version,
            created_at: copy.name.created_at.format("%Y-%m-%d %H:%M:%S").to_string(),
            same_version: copy.name.version == supported,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemoryKeyStore;
    use crate::store::backup::create_db_at;

    fn cipher() -> Cipher {
        Cipher::load_or_create(&MemoryKeyStore::default()).unwrap()
    }

    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, mo, d).unwrap().and_hms_opt(h, mi, s).unwrap()
    }

    /// 在 `db` 建一个第 `version` 版的库，放两个虚构账号。
    fn old_db(db: &Path, version: usize) {
        let conn = create_db_at(db, version).unwrap();
        conn.execute_batch(
            "INSERT INTO accounts (id, email, provider, auth_kind, state, created_at, updated_at)
               VALUES (7, 'first@example.com', 'microsoft', 'oauth2', 'ok', 1, 1),
                      (8, 'second@example.com', 'microsoft', 'oauth2', 'error', 2, 2);",
        )
        .unwrap();
    }

    fn rows(conn: &Connection) -> Vec<(i64, String, String)> {
        conn.prepare("SELECT id, email, state FROM accounts ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    fn read_only(path: &Path) -> Connection {
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap()
    }

    fn version_of(path: &Path) -> usize {
        stored_version(&read_only(path)).unwrap()
    }

    /// 数据目录下以 `prefix` 开头的条目名，排好序。
    fn names(dir: &Path, prefix: &str) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
            .filter(|name| name.starts_with(prefix))
            .collect();
        names.sort();
        names
    }

    fn open(db: &Path, migrations: &[Migration], now: NaiveDateTime) -> Result<(Store, Option<PathBuf>)> {
        open_keeping_copy(db, cipher(), migrations, now, &vacuum_copy)
    }

    /// 在数据目录放一个看起来合格的副本目录（里面只有一个 freemail.db）。
    fn fake_copy(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join(DB_FILE), name.as_bytes()).unwrap();
        path
    }

    #[test]
    fn 从旧版本打开先留副本再升级() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join(DB_FILE);
        old_db(&db, 20);
        let before = rows(&read_only(&db));
        let (store, kept) = open(&db, MIGRATIONS, at(2026, 12, 13, 10, 15, 0)).unwrap();
        let kept = kept.expect("要升级时留副本");
        assert_eq!(names(dir.path(), "pre-upgrade-"), ["pre-upgrade-v20-20261213-101500"]);
        assert_eq!(kept, dir.path().join("pre-upgrade-v20-20261213-101500"));

        let copy = read_only(&kept.join(DB_FILE));
        assert_eq!(stored_version(&copy).unwrap(), 20, "副本是升级前的版本");
        assert_eq!(rows(&copy), before, "副本里的账号逐行一致");
        assert!(quick_check_ok(&copy));
        assert_eq!(names(&kept, ""), [DB_FILE], "副本目录里只有数据库文件");

        assert_eq!(store.with_conn_for_test(|conn| stored_version(conn).unwrap()), MIGRATIONS.len(), "主库升到最新");
        assert_eq!(store.with_conn_for_test(rows), before);
        assert!(names(dir.path(), UPGRADE_WORK_PREFIX).is_empty(), "没有临时目录残留");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&kept).unwrap().permissions().mode() & 0o777, 0o700, "副本目录只有本人能进");
        }
    }

    #[test]
    fn 全新库和已是最新的库都不留副本() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join(DB_FILE);
        let (store, kept) = open(&db, MIGRATIONS, at(2026, 12, 13, 10, 15, 0)).unwrap();
        assert!(kept.is_none(), "全新的库不留");
        drop(store);
        let (store, kept) = open(&db, MIGRATIONS, at(2026, 12, 13, 10, 16, 0)).unwrap();
        assert!(kept.is_none(), "已是最新的库不留");
        drop(store);
        for name in names(dir.path(), "") {
            assert!(COPY_FILES.contains(&name.as_str()), "数据目录里多了 {name}");
        }
    }

    #[test]
    fn 连续升级三次只留两份且别的目录一律不动() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join(DB_FILE);
        old_db(&db, 18);
        // 这些都不能动：别的备份、恢复前的副本、名字不合格的、里面多了文件的、同名的普通文件
        let untouched: Vec<(PathBuf, Vec<u8>)> = [
            "release-backup-v12/freemail.db",
            "pre-restore-20261211-153045/freemail.db",
            "dev-backup-v1/freemail.db",
            "pre-upgrade-v20-bad/freemail.db",
            "pre-upgrade-v17-20250101-000000/freemail.db",
            "pre-upgrade-v17-20250101-000000/master.key",
        ]
        .iter()
        .map(|relative| {
            let path = dir.path().join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let content = format!("测试用的虚设内容：{relative}").into_bytes();
            std::fs::write(&path, &content).unwrap();
            (path, content)
        })
        .collect();
        let plain_file = dir.path().join("pre-upgrade-v16-20250101-000000");
        std::fs::write(&plain_file, b"plain file").unwrap();
        // 以前拷到一半留下的临时目录：留副本前就删掉
        let stale_work = dir.path().join("upgrade-tmp-old");
        std::fs::create_dir(&stale_work).unwrap();
        std::fs::write(stale_work.join(DB_FILE), b"half").unwrap();
        // 仅 Unix：两个名字合格的符号链接，一个指向临时目录外，一个指向数据目录里另一个只有 freemail.db 的目录。
        // 后一个规范化以后父目录就是数据目录，只能靠「不是符号链接」挡住
        #[cfg(unix)]
        let outside = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        let links = {
            std::fs::write(outside.path().join(DB_FILE), b"outside").unwrap();
            let inside = dir.path().join("link-target");
            std::fs::create_dir(&inside).unwrap();
            std::fs::write(inside.join(DB_FILE), b"inside").unwrap();
            let far = dir.path().join("pre-upgrade-v15-20250101-000000");
            let near = dir.path().join("pre-upgrade-v14-20250101-000000");
            std::os::unix::fs::symlink(outside.path(), &far).unwrap();
            std::os::unix::fs::symlink(&inside, &near).unwrap();
            [(far, outside.path().join(DB_FILE), b"outside".as_slice()), (near, inside.join(DB_FILE), b"inside".as_slice())]
        };

        let t1 = at(2026, 12, 1, 8, 0, 0);
        let t2 = at(2026, 12, 2, 8, 0, 0);
        let t3 = at(2026, 12, 3, 8, 0, 0);
        for (migrations, now) in [(&MIGRATIONS[..19], t1), (&MIGRATIONS[..20], t2), (&MIGRATIONS[..21], t3)] {
            let (store, kept) = open(&db, migrations, now).unwrap();
            assert!(kept.is_some());
            drop(store);
        }
        assert_eq!(version_of(&db), 21);
        let copies: Vec<String> = names(dir.path(), "pre-upgrade-v")
            .into_iter()
            .filter(|name| parse_copy_name(name).is_some_and(|parsed| parsed.version >= 18))
            .collect();
        assert_eq!(copies, ["pre-upgrade-v19-20261202-080000", "pre-upgrade-v20-20261203-080000"], "第一次留的 v18 被挤掉");
        assert!(!stale_work.exists(), "以前留下的临时目录删掉");
        for (path, content) in &untouched {
            assert_eq!(&std::fs::read(path).unwrap(), content, "{} 不能动", path.display());
        }
        assert_eq!(std::fs::read(&plain_file).unwrap(), b"plain file");
        #[cfg(unix)]
        for (link, target, content) in &links {
            assert!(link.symlink_metadata().unwrap().file_type().is_symlink(), "符号链接本身还在：{}", link.display());
            assert_eq!(std::fs::read(target).unwrap(), *content, "链接指向的内容还在：{}", target.display());
        }
    }

    #[test]
    fn 删副本时只删认得的文件且不跟随链接() {
        let dir = tempfile::tempdir().unwrap();
        // 扫描以后目录里又多出了别的文件：数据库文件删掉，别的文件和目录留着
        let copy = fake_copy(dir.path(), "pre-upgrade-v20-20261201-000000");
        std::fs::write(copy.join("freemail.db-wal"), b"wal").unwrap();
        std::fs::write(copy.join("note.txt"), b"note").unwrap();
        remove_copy(&copy);
        assert_eq!(names(&copy, ""), ["note.txt"]);
        // 只有认得的文件时整个目录删掉
        let copy = fake_copy(dir.path(), "pre-upgrade-v20-20261202-000000");
        remove_copy(&copy);
        assert!(!copy.exists());
        #[cfg(unix)]
        {
            let target = fake_copy(dir.path(), "target");
            let link = dir.path().join("pre-upgrade-v20-20261203-000000");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            remove_copy(&link);
            assert!(target.join(DB_FILE).exists() && link.symlink_metadata().is_ok(), "不跟着链接去删");
        }
    }

    #[test]
    fn 按创建先后保留不按版本号且刚建的那份一定保留() {
        // 版本更高但更早建的那份被删掉，版本低但更晚建的留着
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join(DB_FILE);
        old_db(&db, 20);
        fake_copy(dir.path(), "pre-upgrade-v21-20261101-000000");
        fake_copy(dir.path(), "pre-upgrade-v19-20261201-000000");
        drop(open(&db, MIGRATIONS, at(2026, 12, 13, 10, 15, 0)).unwrap());
        assert_eq!(
            names(dir.path(), "pre-upgrade-"),
            ["pre-upgrade-v19-20261201-000000", "pre-upgrade-v20-20261213-101500"]
        );

        // 时钟往回拨：刚建的这份比已有的都早，照样保留，另外再留一份最新的
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join(DB_FILE);
        old_db(&db, 20);
        fake_copy(dir.path(), "pre-upgrade-v18-20261120-000000");
        fake_copy(dir.path(), "pre-upgrade-v19-20261201-000000");
        fake_copy(dir.path(), "pre-upgrade-v19-20261201-000000-2");
        drop(open(&db, MIGRATIONS, at(2026, 1, 1, 0, 0, 0)).unwrap());
        assert_eq!(
            names(dir.path(), "pre-upgrade-"),
            ["pre-upgrade-v19-20261201-000000-2", "pre-upgrade-v20-20260101-000000"],
            "同一秒里序号大的更新"
        );
    }

    fn assert_not_upgraded(dir: &Path, db: &Path, error: &Error) {
        assert!(matches!(error, Error::UpgradeCopy { version: 20, .. }), "{error:?}");
        assert_eq!(error.startup_kind(), "upgrade_copy");
        assert!(error.to_string().contains("没有升级"), "{error}");
        assert_eq!(version_of(db), 20, "没有升级");
        assert!(names(dir, UPGRADE_WORK_PREFIX).is_empty(), "临时目录删干净");
        assert!(names(dir, "pre-upgrade-").is_empty(), "没有留下半个副本");
    }

    #[test]
    fn 拷贝失败时不升级() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join(DB_FILE);
        old_db(&db, 20);
        let half = |_: &Connection, target: &Path| -> Result<()> {
            std::fs::write(target, b"SQLite format 3\0half")?;
            Err(Error::Io(io::ErrorKind::StorageFull.into()))
        };
        let error = open_keeping_copy(&db, cipher(), MIGRATIONS, at(2026, 12, 13, 10, 15, 0), &half).err().unwrap();
        assert!(matches!(&error, Error::UpgradeCopy { reason, .. } if reason.startup_kind() == "storage"), "{error:?}");
        assert_not_upgraded(dir.path(), &db, &error);
        assert_eq!(rows(&read_only(&db)).len(), 2);
    }

    #[test]
    fn 副本校验不过时不升级() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join(DB_FILE);
        old_db(&db, 20);
        let garbage = |_: &Connection, target: &Path| -> Result<()> {
            std::fs::write(target, vec![0x5a; 8192])?;
            Ok(())
        };
        let error = open_keeping_copy(&db, cipher(), MIGRATIONS, at(2026, 12, 13, 10, 15, 0), &garbage).err().unwrap();
        assert_not_upgraded(dir.path(), &db, &error);

        // 拷出来的是好库但版本对不上，同样不升级
        let other = dir.path().join("other.db");
        create_db_at(&other, 19).unwrap();
        let wrong = |_: &Connection, target: &Path| -> Result<()> {
            std::fs::copy(&other, target)?;
            Ok(())
        };
        let error = open_keeping_copy(&db, cipher(), MIGRATIONS, at(2026, 12, 13, 10, 15, 0), &wrong).err().unwrap();
        assert_not_upgraded(dir.path(), &db, &error);
    }

    #[test]
    fn 迁移中途失败时回到原版本且副本可用() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join(DB_FILE);
        old_db(&db, 20);
        let before = rows(&read_only(&db));
        let now = at(2026, 12, 13, 10, 15, 0);
        let error = open(&db, &broken_migrations(), now).err().unwrap();
        match &error {
            Error::UpgradeFailed { from: 20, to: 22, kept, .. } => assert_eq!(kept, "pre-upgrade-v20-20261213-101500"),
            other => panic!("{other:?}"),
        }
        assert_eq!(error.startup_kind(), "upgrade_failed");
        assert!(error.to_string().contains("pre-upgrade-v20-20261213-101500"), "{error}");

        let main = read_only(&db);
        assert_eq!(stored_version(&main).unwrap(), 20, "主库回到原版本");
        let has_used_at: bool = main
            .query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('accounts') WHERE name = 'used_at')", [], |r| r.get(0))
            .unwrap();
        assert!(!has_used_at, "0021 加的列跟着撤回");
        assert_eq!(rows(&main), before);
        drop(main);
        let copy = read_only(&dir.path().join("pre-upgrade-v20-20261213-101500").join(DB_FILE));
        assert_eq!(stored_version(&copy).unwrap(), 20);
        assert_eq!(rows(&copy), before);
        drop(copy);

        // 换回正常的脚本再打开：升级成功，同一秒里的第二份副本加序号，数据完整
        let (store, kept) = open(&db, MIGRATIONS, now).unwrap();
        assert_eq!(kept.as_deref().and_then(Path::file_name).unwrap(), "pre-upgrade-v20-20261213-101500-2");
        assert_eq!(
            names(dir.path(), "pre-upgrade-"),
            ["pre-upgrade-v20-20261213-101500", "pre-upgrade-v20-20261213-101500-2"]
        );
        assert_eq!(store.with_conn_for_test(|conn| stored_version(conn).unwrap()), MIGRATIONS.len());
        assert_eq!(store.with_conn_for_test(rows), before);
    }

    /// 一定失败的升级脚本：在第 21 版后面再加一个引用不存在的表的脚本。
    fn broken_migrations() -> Vec<Migration> {
        let mut broken = MIGRATIONS[..21].to_vec();
        broken.push(Migration::Schema("INSERT INTO no_such_table VALUES (1)"));
        broken
    }

    #[test]
    fn 升级反复失败时副本也只留两份() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join(DB_FILE);
        old_db(&db, 20);
        fake_copy(dir.path(), "pre-upgrade-v19-20261101-000000");
        let broken = broken_migrations();
        let mut kept = Vec::new();
        for minute in 0..3 {
            match open(&db, &broken, at(2026, 12, 13, 10, minute, 0)).err().unwrap() {
                Error::UpgradeFailed { kept: name, .. } => kept.push(name),
                other => panic!("{other:?}"),
            }
            let copies = names(dir.path(), "pre-upgrade-");
            assert!(copies.len() <= KEEP_COPIES, "每次重试都多留一份：{copies:?}");
            assert!(copies.contains(kept.last().unwrap()), "刚留的那份一定在：{copies:?}");
        }
        assert_eq!(names(dir.path(), "pre-upgrade-"), [kept[1].as_str(), kept[2].as_str()]);
        assert_eq!(version_of(&db), 20, "每次都撤回");
    }

    #[test]
    fn 留副本前先删掉以前留下的临时目录() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join(DB_FILE);
        old_db(&db, 20);
        // 上次拷到一半被强退，刚留下不久：启动清理的一小时门槛挡不住它，一直占着磁盘
        let crash = dir.path().join("upgrade-tmp-crash");
        std::fs::create_dir(&crash).unwrap();
        std::fs::write(crash.join(DB_FILE), vec![0u8; 8192]).unwrap();
        // 名字合格但不是真目录的不碰
        let note = dir.path().join("upgrade-tmp-note");
        std::fs::write(&note, b"note").unwrap();
        #[cfg(unix)]
        let outside = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        let link = {
            std::fs::write(outside.path().join(DB_FILE), b"outside").unwrap();
            let link = dir.path().join("upgrade-tmp-link");
            std::os::unix::fs::symlink(outside.path(), &link).unwrap();
            link
        };
        let full = |_: &Connection, _: &Path| -> Result<()> {
            assert!(!crash.exists(), "拷贝之前就删掉，腾出它占的空间");
            Err(Error::Io(io::ErrorKind::StorageFull.into()))
        };
        let error = open_keeping_copy(&db, cipher(), MIGRATIONS, at(2026, 12, 13, 10, 15, 0), &full).err().unwrap();
        assert!(matches!(error, Error::UpgradeCopy { .. }), "{error:?}");
        assert!(!crash.exists(), "打开失败以后也不留");
        assert_eq!(std::fs::read(&note).unwrap(), b"note");
        #[cfg(unix)]
        {
            assert!(link.symlink_metadata().unwrap().file_type().is_symlink(), "符号链接本身还在");
            assert_eq!(std::fs::read(outside.path().join(DB_FILE)).unwrap(), b"outside", "不跟着链接去删");
        }
        assert_eq!(version_of(&db), 20);
    }

    /// 第 20 版的库另加一张填充表，每行占一页，再把最后一页（填充表的一个叶子页）开头写坏。
    /// 升级脚本不读这张表；整库拷贝要读每一页，会读到坏页。
    fn damaged_db(db: &Path) {
        {
            let conn = create_db_at(db, 20).unwrap();
            conn.execute_batch("CREATE TABLE filler (id INTEGER PRIMARY KEY, data BLOB);").unwrap();
            for _ in 0..50 {
                conn.execute("INSERT INTO filler (data) VALUES (zeroblob(3000))", []).unwrap();
            }
        }
        let page_size: u32 = read_only(db).pragma_query_value(None, "page_size", |r| r.get(0)).unwrap();
        let len = std::fs::metadata(db).unwrap().len();
        use std::io::{Seek, SeekFrom, Write};
        let mut file = std::fs::OpenOptions::new().write(true).open(db).unwrap();
        file.seek(SeekFrom::Start(len - u64::from(page_size))).unwrap();
        file.write_all(&[0xff; 8]).unwrap();
        file.sync_all().unwrap();
    }

    #[test]
    fn 局部损坏的库拷不出副本时按损坏说且不升级() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join(DB_FILE);
        damaged_db(&db);
        let error = Store::open_for_app(&db, cipher()).err().unwrap();
        match &error {
            Error::UpgradeCopy { version: 20, reason } => assert_eq!(reason.startup_kind(), "db_corrupt", "{reason:?}"),
            other => panic!("{other:?}"),
        }
        assert_eq!(error.startup_kind(), "db_corrupt", "不说成磁盘满");
        assert_eq!(version_of(&db), 20, "没有升级");
        assert!(names(dir.path(), "pre-upgrade-").is_empty() && names(dir.path(), UPGRADE_WORK_PREFIX).is_empty());
    }

    #[test]
    fn 留副本出错时报错里没有数据目录的路径() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join(DB_FILE);
        old_db(&db, 20);
        let conn = open_file(&db).unwrap();
        let dir_text = dir.path().to_string_lossy().into_owned();
        // 建临时目录失败：拿一个普通文件当数据目录。tempfile 的报错本来带着完整路径
        let not_dir = dir.path().join("not-a-dir");
        std::fs::write(&not_dir, b"x").unwrap();
        let error = keep_copy(&conn, &not_dir, 20, &at(2026, 12, 13, 10, 15, 0), &vacuum_copy).unwrap_err();
        assert!(matches!(&error, Error::Io(_)), "{error:?}");
        assert!(!error.to_string().contains(&dir_text), "{error}");
        // VACUUM INTO 打不开输出文件：SQLite 的报错本来也带着完整路径
        let target = dir.path().join("upgrade-tmp-missing").join(DB_FILE);
        let error = vacuum_copy(&conn, &target).unwrap_err();
        let text = error.to_string();
        assert!(!text.contains(&dir_text) && text.contains("upgrade-tmp-missing"), "{text}");
        assert_eq!(error.startup_kind(), "storage", "错误码不变，分类照旧：{error:?}");
        // 只读打开副本做核对时打不开：rusqlite 会在报错后面接上完整路径
        let error = verify_copy(&target, 20).unwrap_err();
        let text = error.to_string();
        assert!(!text.contains(&dir_text) && text.contains("upgrade-tmp-missing"), "{text}");
        assert_eq!(error.startup_kind(), "storage", "{error:?}");
    }

    #[test]
    fn 副本目录名的严格解析() {
        let parsed = parse_copy_name("pre-upgrade-v20-20261213-101500").unwrap();
        assert_eq!((parsed.version, parsed.created_at, parsed.seq), (20, at(2026, 12, 13, 10, 15, 0), 1));
        let parsed = parse_copy_name("pre-upgrade-v7-20250101-000000-12").unwrap();
        assert_eq!((parsed.version, parsed.seq), (7, 12));
        assert_eq!(parse_copy_name("pre-upgrade-v123456789-20250101-000000-99").unwrap().seq, 99);
        for bad in [
            "pre-upgrade-v20-20261213-101500-1",
            "pre-upgrade-v20-20261213-101500-100",
            "pre-upgrade-v20-20261213-101500-02",
            "pre-upgrade-v020-20261213-101500",
            "pre-upgrade-v0-20261213-101500",
            "pre-upgrade-v1234567890-20261213-101500",
            "pre-upgrade-v20-20261213",
            "pre-upgrade-v20",
            "pre-upgrade-v-20261213-101500",
            "pre-upgrade-v20-20261213-101500-2-3",
            "pre-upgrade-v20-2026121-101500",
            "pre-upgrade-v20-20261213-10150",
            "pre-upgrade-v2x-20261213-101500",
            "pre-upgrade-v20-2026121x-101500",
            "pre-upgrade-v20-20261213-101500-",
            "pre-upgrade-v20-20261313-101500",
            "pre-upgrade-v20-20261213-246000",
            "PRE-UPGRADE-V20-20261213-101500",
            "pre-upgrade-V20-20261213-101500",
            "pre-upgrade-v20-bad",
            "pre-upgrade-v+20-20261213-101500",
            "xpre-upgrade-v20-20261213-101500",
            "pre-restore-20261213-101500",
        ] {
            assert!(parse_copy_name(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn 列出可退回的副本() {
        let dir = tempfile::tempdir().unwrap();
        let supported = MIGRATIONS.len();
        fake_copy(dir.path(), &format!("pre-upgrade-v{}-20261120-203000", supported - 1));
        fake_copy(dir.path(), &format!("pre-upgrade-v{supported}-20261210-091500"));
        fake_copy(dir.path(), &format!("pre-upgrade-v{}-20261212-000000", supported + 1));
        fake_copy(dir.path(), "pre-upgrade-v20-bad");
        let extra = fake_copy(dir.path(), "pre-upgrade-v19-20261211-000000");
        std::fs::write(extra.join("master.key"), b"dummy").unwrap();
        std::fs::create_dir(dir.path().join("pre-upgrade-v18-20261211-000000")).unwrap();
        assert_eq!(
            rollback_copies(dir.path()),
            [
                UpgradeCopyInfo {
                    name: format!("pre-upgrade-v{supported}-20261210-091500"),
                    version: supported,
                    created_at: "2026-12-10 09:15:00".into(),
                    same_version: true,
                },
                UpgradeCopyInfo {
                    name: format!("pre-upgrade-v{}-20261120-203000", supported - 1),
                    version: supported - 1,
                    created_at: "2026-11-20 20:30:00".into(),
                    same_version: false,
                },
            ],
            "比程序新的、名字不合格的、多了别的文件的、空目录都不列"
        );
        assert!(rollback_copies(&dir.path().join("missing")).is_empty());
    }

    #[test]
    fn 按时间命名的目录重名时加序号且序号用完时返回空() {
        let dir = tempfile::tempdir().unwrap();
        let mut made = Vec::new();
        for _ in 0..3 {
            let path = claim_stamped_dir(dir.path(), "x-20261213-101500", |d| std::fs::create_dir(d)).unwrap().unwrap();
            made.push(dir_name(&path));
        }
        assert_eq!(made, ["x-20261213-101500", "x-20261213-101500-2", "x-20261213-101500-3"]);
        let full = claim_stamped_dir(dir.path(), "y", |_| Err(io::ErrorKind::AlreadyExists.into())).unwrap();
        assert!(full.is_none());
        let failed = claim_stamped_dir(dir.path(), "z", |_| Err(io::ErrorKind::PermissionDenied.into()));
        assert!(matches!(failed, Err(Error::Io(_))));
        // 已经有同名的目录（哪怕是空的）也不会被改名覆盖
        let from = dir.path().join("from");
        std::fs::create_dir(&from).unwrap();
        std::fs::create_dir(dir.path().join("taken")).unwrap();
        assert_eq!(move_if_absent(&from, &dir.path().join("taken")).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert!(from.exists());
        assert_eq!(stamp(&at(2026, 1, 2, 3, 4, 5)), "20260102-030405");
    }
}
