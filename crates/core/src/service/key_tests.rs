//! 主密钥丢失保护的端到端测试：用 `Core::open(临时目录, 测试用的密钥存储)`，不碰钥匙串和真实数据目录。

use std::path::Path;

use super::*;
use crate::secrets::{FileKeyStore, KeyStore, MemoryKeyStore};
use crate::store::KEY_CHECK_SETTING;

/// 账号带一项凭据：库里就有了加密数据。
fn add_account(core: &Core, email: &str) -> i64 {
    core.store.insert_account(&NewAccount::microsoft(email, None), &[(SecretKind::RefreshToken, "fixture-token")]).unwrap()
}

/// 库文件的原始字节（含 -wal），用来核对「什么都没改」。程序关着时调用。
fn db_bytes(dir: &Path) -> Vec<Vec<u8>> {
    ["freemail.db", "freemail.db-wal"].iter().map(|name| std::fs::read(dir.join(name)).unwrap_or_default()).collect()
}

/// 预先放好一把指定的密钥。
fn store_with(key: [u8; 32]) -> MemoryKeyStore {
    let store = MemoryKeyStore::default();
    store.save(&key).unwrap();
    store
}

#[test]
fn 取不到密钥而库里有凭据时报密钥不在且不保存新密钥() {
    let dir = tempfile::tempdir().unwrap();
    let keys = MemoryKeyStore::default();
    let core = Core::open(dir.path(), &keys).unwrap();
    let id = add_account(&core, "a@example.com");
    drop(core);
    let before = db_bytes(dir.path());

    let empty = MemoryKeyStore::default();
    let error = Core::open(dir.path(), &empty).err().expect("应当拦下");
    assert!(matches!(error, Error::KeyMissing), "{error:?}");
    assert_eq!((error.code(), error.startup_kind()), ("key_missing", "key_missing"));
    assert_eq!(empty.load().unwrap(), None, "密钥存储里仍然没有新密钥");
    assert_eq!(db_bytes(dir.path()), before, "库文件一个字节都没改");

    // 找回原来那把以后一切照旧
    let core = Core::open(dir.path(), &keys).unwrap();
    assert_eq!(core.store.get_secret(id, SecretKind::RefreshToken).unwrap().as_deref(), Some("fixture-token"));
}

#[test]
fn 全新安装和只有本地接口设置的库照常新建密钥() {
    // 全新安装：数据目录都还没有
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("new");
    let keys = MemoryKeyStore::default();
    let core = Core::open(&data, &keys).unwrap();
    assert!(keys.load().unwrap().is_some(), "新建并保存了密钥");
    let api = core.local_api_settings().unwrap();
    assert!(core.store.get_setting(KEY_CHECK_SETTING).unwrap().is_some(), "打开时写入了校验行");
    drop(core);

    // 只打开过一次的库（只有本地 API 那一行和校验行），钥匙串丢了：照常新建密钥，本地 API 设置换一份新的
    let lost = MemoryKeyStore::default();
    let core = Core::open(&data, &lost).unwrap();
    assert!(lost.load().unwrap().is_some());
    assert_ne!(lost.load().unwrap(), keys.load().unwrap(), "是一把新密钥");
    let fresh = core.local_api_settings().unwrap();
    assert_ne!(fresh.key, api.key, "解不开的本地 API 设置照旧换一份新的");
    assert!(!fresh.enabled);
    drop(core);

    // 同样的库拷到一台装过 FreeMail 的电脑（钥匙串里是另一把）：库里没有用户数据，也照常启动
    let other = store_with([9; 32]);
    let core = Core::open(&data, &other).unwrap();
    assert!(core.store.sealed_setting::<String>(KEY_CHECK_SETTING).unwrap().is_some(), "校验行改用这台电脑的密钥重写");
    assert_eq!(other.load().unwrap(), Some(vec![9; 32]), "钥匙串里那把不动");

    // 空文件当作没有数据
    let empty = tempfile::tempdir().unwrap();
    std::fs::write(empty.path().join("freemail.db"), b"").unwrap();
    Core::open(empty.path(), &MemoryKeyStore::default()).unwrap();
}

#[test]
fn 密钥文件不在而库里有数据时报密钥不在且不生成文件() {
    let dir = tempfile::tempdir().unwrap();
    let key_file = dir.path().join("master.key");
    let core = Core::open(dir.path(), &FileKeyStore::new(&key_file)).unwrap();
    assert!(key_file.is_file(), "全新安装生成密钥文件");
    add_account(&core, "a@example.com");
    drop(core);

    let saved = std::fs::read(&key_file).unwrap();
    std::fs::remove_file(&key_file).unwrap();
    let error = Core::open(dir.path(), &FileKeyStore::new(&key_file)).err().expect("应当拦下");
    assert!(matches!(error, Error::KeyMissing), "{error:?}");
    assert!(!key_file.exists(), "没有生成新的密钥文件");

    // 放回去就好
    std::fs::write(&key_file, &saved).unwrap();
    Core::open(dir.path(), &FileKeyStore::new(&key_file)).unwrap();

    // 库里没有数据时删了密钥文件：照常生成新的
    let fresh = tempfile::tempdir().unwrap();
    let fresh_key = fresh.path().join("master.key");
    drop(Core::open(fresh.path(), &FileKeyStore::new(&fresh_key)).unwrap());
    std::fs::remove_file(&fresh_key).unwrap();
    Core::open(fresh.path(), &FileKeyStore::new(&fresh_key)).unwrap();
    assert!(fresh_key.is_file());
}

#[test]
fn 换一把密钥打开时报对不上且库和密钥都不变() {
    let dir = tempfile::tempdir().unwrap();
    let keys = store_with([1; 32]);
    let core = Core::open(dir.path(), &keys).unwrap();
    let id = add_account(&core, "a@example.com");
    let mut settings = core.receive_settings().unwrap();
    settings.concurrency = 3;
    core.save_receive_settings(settings).unwrap();
    drop(core);
    let before = db_bytes(dir.path());

    let other = store_with([2; 32]);
    let error = Core::open(dir.path(), &other).err().expect("应当拦下");
    assert!(matches!(error, Error::KeyMismatch), "{error:?}");
    assert_eq!((error.code(), error.startup_kind()), ("key_mismatch", "key_mismatch"));
    assert_eq!(other.load().unwrap(), Some(vec![2; 32]), "钥匙串里那把不动");
    assert_eq!(db_bytes(dir.path()), before, "库文件一个字节都没改：本地 API 设置没被换掉，校验行没被重写");

    let core = Core::open(dir.path(), &keys).unwrap();
    assert_eq!(core.store.get_secret(id, SecretKind::RefreshToken).unwrap().as_deref(), Some("fixture-token"));
    assert_eq!(core.receive_settings().unwrap().concurrency, 3);
}

#[test]
fn 升级上来还没有校验行的库按抽查写入() {
    let dir = tempfile::tempdir().unwrap();
    let keys = store_with([1; 32]);
    // 上一个版本建的库：有数据，没有校验行
    let store = Store::open(&dir.path().join("freemail.db"), Cipher::load(&keys).unwrap().unwrap()).unwrap();
    let id = store.insert_account(&NewAccount::microsoft("a@example.com", None), &[(SecretKind::RefreshToken, "fixture-token")]).unwrap();
    assert_eq!(store.get_setting(KEY_CHECK_SETTING).unwrap(), None);
    drop(store);

    let error = Core::open(dir.path(), &store_with([2; 32])).err().expect("别的密钥一个都解不开");
    assert!(matches!(error, Error::KeyMismatch), "{error:?}");
    let core = Core::open(dir.path(), &keys).unwrap();
    assert!(core.store.sealed_setting::<String>(KEY_CHECK_SETTING).unwrap().is_some(), "解得开，写入校验行");
    assert_eq!(core.store.get_secret(id, SecretKind::RefreshToken).unwrap().as_deref(), Some("fixture-token"));
}

/// 数据目录下以 `prefix` 开头的条目和各自里面 freemail.db 的内容，按名字排好。
fn copies(dir: &Path, prefix: &str) -> Vec<(String, Vec<u8>)> {
    let mut out: Vec<(String, Vec<u8>)> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
        .filter(|name| name.starts_with(prefix))
        .map(|name| {
            let bytes = std::fs::read(dir.join(&name).join("freemail.db")).unwrap_or_default();
            (name, bytes)
        })
        .collect();
    out.sort();
    out
}

#[test]
fn 对不上时不升级旧版本的库也不动升级前副本() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("freemail.db");
    let keys = store_with([1; 32]);
    let cipher = Cipher::load(&keys).unwrap().unwrap();
    {
        // 上一个版本（第 20 版）建的库，凭据用 keys 那把加密
        let conn = crate::store::backup::create_db_at(&path, 20).unwrap();
        conn.execute(
            "INSERT INTO accounts (id, email, provider, auth_kind, state, created_at, updated_at)
             VALUES (7, 'legacy@example.com', 'microsoft', 'oauth2', 'ok', 1, 1)",
            [],
        )
        .unwrap();
        let sealed = cipher.seal(b"7|refresh_token", b"fixture-token").unwrap();
        conn.execute(
            "INSERT INTO secrets (account_id, kind, nonce, ciphertext, updated_at) VALUES (7, 'refresh_token', ?1, ?2, 0)",
            rusqlite::params![sealed.nonce, sealed.ciphertext],
        )
        .unwrap();
    }
    // 以前升级时留下的两份副本：再升级一次的话，较早的那份会被挤掉
    for name in ["pre-upgrade-v18-20261101-080000", "pre-upgrade-v19-20261201-080000"] {
        std::fs::create_dir(dir.path().join(name)).unwrap();
        std::fs::write(dir.path().join(name).join("freemail.db"), name.as_bytes()).unwrap();
    }
    let before = (db_bytes(dir.path()), copies(dir.path(), "pre-upgrade-"), copies(dir.path(), "upgrade-tmp-"));

    let error = Core::open(dir.path(), &store_with([2; 32])).err().expect("别的密钥应当拦下");
    assert!(matches!(error, Error::KeyMismatch), "{error:?}");
    let version: i64 = rusqlite::Connection::open(&path).unwrap().pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
    assert_eq!(version, 20, "没有升级");
    let after = (db_bytes(dir.path()), copies(dir.path(), "pre-upgrade-"), copies(dir.path(), "upgrade-tmp-"));
    assert_eq!(after, before, "库文件、两份旧副本都原样，没有新留副本，也没有临时目录");

    // 用对的密钥打开：照常升级、留副本、写校验行
    let core = Core::open(dir.path(), &keys).unwrap();
    assert_eq!(core.store.get_secret(7, SecretKind::RefreshToken).unwrap().as_deref(), Some("fixture-token"));
    assert!(core.store.sealed_setting::<String>(KEY_CHECK_SETTING).unwrap().is_some());
    assert!(copies(dir.path(), "pre-upgrade-v20-").len() == 1, "这次才留升级前副本");
}

#[test]
fn 主文件为空而日志文件有内容时按有数据算() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("freemail.db"), b"").unwrap();
    std::fs::write(dir.path().join("freemail.db-wal"), b"fixture-wal-content").unwrap();
    assert!(crate::store::has_sealed_data(&dir.path().join("freemail.db")).unwrap());
    let empty = MemoryKeyStore::default();
    let error = Core::open(dir.path(), &empty).err().expect("应当拦下");
    assert!(matches!(error, Error::KeyMissing), "{error:?}");
    assert_eq!(empty.load().unwrap(), None, "没有生成新密钥");
    assert_eq!(std::fs::read(dir.path().join("freemail.db-wal")).unwrap(), b"fixture-wal-content", "-wal 原样留着");
    assert_eq!(std::fs::metadata(dir.path().join("freemail.db")).unwrap().len(), 0);
}

#[cfg(unix)]
#[test]
fn 看不到数据库文件时报错且不生成密钥() {
    use std::os::unix::fs::PermissionsExt;
    /// 测完把权限改回去，临时目录才删得掉
    struct Restore<'a>(&'a Path);
    impl Drop for Restore<'_> {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(self.0, std::fs::Permissions::from_mode(0o700));
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    drop(Core::open(&data, &store_with([1; 32])).unwrap());
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o000)).unwrap();
    let _restore = Restore(&data);
    if std::fs::read_dir(&data).is_ok() {
        // 以 root 运行时权限拦不住，测不到这一支
        return;
    }
    assert!(crate::store::has_sealed_data(&data.join("freemail.db")).is_err(), "看不到文件时报错，不当成没有数据");
    let empty = MemoryKeyStore::default();
    let error = Core::open(&data, &empty).err().expect("应当报错");
    assert!(matches!(&error, Error::Io(io) if io.kind() == std::io::ErrorKind::PermissionDenied), "{error:?}");
    assert_eq!(error.startup_kind(), "storage");
    assert_eq!(empty.load().unwrap(), None, "密钥存储里仍然没有新密钥");
}

#[test]
fn 写不进校验行时照常启动下次再写() {
    let dir = tempfile::tempdir().unwrap();
    let keys = store_with([1; 32]);
    let core = Core::open(dir.path(), &keys).unwrap();
    let id = add_account(&core, "a@example.com");
    // 升级上来还没有校验行；写 settings 里这一行时出错（模拟磁盘满、库只读）
    core.store
        .with_conn_for_test(|conn| {
            conn.execute_batch(&format!(
                "DELETE FROM settings WHERE key = '{KEY_CHECK_SETTING}';
                 CREATE TRIGGER deny_check_insert BEFORE INSERT ON settings WHEN NEW.key = '{KEY_CHECK_SETTING}'
                   BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END;
                 CREATE TRIGGER deny_check_update BEFORE UPDATE ON settings WHEN NEW.key = '{KEY_CHECK_SETTING}'
                   BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END;"
            ))
        })
        .unwrap();
    drop(core);

    let core = Core::open(dir.path(), &keys).expect("抽查放行了，写不进校验行也照常启动");
    assert_eq!(core.store.get_setting(KEY_CHECK_SETTING).unwrap(), None, "这次没写进去");
    assert_eq!(core.store.get_secret(id, SecretKind::RefreshToken).unwrap().as_deref(), Some("fixture-token"));
    core.store.with_conn_for_test(|conn| conn.execute_batch("DROP TRIGGER deny_check_insert; DROP TRIGGER deny_check_update;")).unwrap();
    drop(core);
    let core = Core::open(dir.path(), &keys).unwrap();
    assert!(core.store.sealed_setting::<String>(KEY_CHECK_SETTING).unwrap().is_some(), "下次打开时写上");
}
