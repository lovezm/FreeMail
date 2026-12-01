//! 分组侧栏的持久化约定：每次重新打开磁盘库，都从数据库读取分组和账号归属。

use freemail_core::model::{NewAccount, SecretKind};
use freemail_core::secrets::{Cipher, MemoryKeyStore};
use freemail_core::store::Store;

#[test]
fn 重新打开数据库后保留分组归属且删除分组不删除账号() -> freemail_core::Result<()> {
    let dir = std::env::temp_dir().join(format!(
        "freemail-groups-{:016x}",
        getrandom::u64().unwrap()
    ));
    std::fs::create_dir(&dir)?;
    let key_store = MemoryKeyStore::default();
    let open = || {
        Store::open(
            &dir.join("freemail.db"),
            Cipher::load_or_create(&key_store)?,
        )
    };

    let (ids, renamed) = {
        let store = open()?;
        let mut ids = Vec::new();
        for email in ["a@example.test", "b@example.test"] {
            ids.push(store.insert_account(
                &NewAccount::microsoft(email, None),
                &[(SecretKind::Password, "test-only")],
            )?);
        }
        let group = store.create_group("测试分组")?;
        assert_eq!(store.set_accounts_group(&ids, Some(group.id))?, ids.len());
        (ids, store.rename_group(group.id, "已归档")?)
    };

    {
        let store = open()?;
        assert_eq!(store.list_groups()?, [renamed.clone()]);
        for &id in &ids {
            assert_eq!(store.get_account(id)?.group_id, Some(renamed.id));
        }
        store.delete_group(renamed.id)?;
    }

    {
        let store = open()?;
        assert!(store.list_groups()?.is_empty());
        for id in ids {
            assert_eq!(store.get_account(id)?.group_id, None);
            assert_eq!(
                store.get_secret(id, SecretKind::Password)?.as_deref(),
                Some("test-only")
            );
        }
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
