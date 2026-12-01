//! 账号备注必须独立于邮箱身份、登录凭据和探测状态，无需任何网络服务。
use freemail_core::Result;
use freemail_core::model::{AccountState, AccountUpdate, Channel, NewAccount, SecretKind};
use freemail_core::secrets::{Cipher, MemoryKeyStore};
use freemail_core::store::Store;

#[test]
fn 批量备注去重且重启后保留其他账号字段与凭据() -> Result<()> {
    let dir =
        std::env::temp_dir().join(format!("freemail-notes-{:016x}", getrandom::u64().unwrap()));
    let keys = MemoryKeyStore::default();
    let open = || Store::open(&dir.join("test.db"), Cipher::load_or_create(&keys)?);
    let (mut before_a, mut before_b) = {
        let db = open()?;
        let group = db.create_group("组")?;
        let id = db.insert_account(
            &NewAccount::microsoft("one@example.test", Some("client".into()))
                .in_group(Some(group.id)),
            &[(SecretKind::RefreshToken, "fixture-token")],
        )?;
        db.set_probe_result(
            id,
            Some(Channel::Graph),
            AccountState::Error,
            Some("fixture-error"),
        )?;
        let office = db.find_server_by_domain("icloud.com")?.unwrap();
        let mut imap = NewAccount::password("two@example.test", office.id, AccountState::Ok);
        imap.login_name = Some("special-login".into());
        let imap_id = db.insert_account(&imap, &[(SecretKind::Password, "fixture-password")])?;
        let a = db.get_account(id)?;
        let b = db.get_account(imap_id)?;
        assert_eq!(db.set_accounts_note(&[id], Some(" 单项 "))?, 1);
        assert_eq!(db.get_account(id)?.note.as_deref(), Some("单项"));
        assert_eq!(
            db.set_accounts_note(&[id, imap_id, id], Some(" 共同备注📬 "))?,
            2
        );
        (a, b)
    };
    {
        let db = open()?;
        before_a.note = Some("共同备注📬".into());
        before_b.note = before_a.note.clone();
        assert_eq!(db.get_account(before_a.id)?, before_a);
        assert_eq!(db.get_account(before_b.id)?, before_b);
        assert_eq!(
            db.get_secret(before_a.id, SecretKind::RefreshToken)?
                .as_deref(),
            Some("fixture-token")
        );
        assert_eq!(
            db.get_secret(before_b.id, SecretKind::Password)?.as_deref(),
            Some("fixture-password")
        );
        assert_eq!(
            db.set_accounts_note(&[before_a.id, before_b.id], Some("  \t"))?,
            2
        );
    }
    {
        let db = open()?;
        assert_eq!(db.get_account(before_a.id)?.note, None);
        assert_eq!(db.get_account(before_b.id)?.note, None);
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn 选择已失效则整批回滚且长度按字符而非字节限制() -> Result<()> {
    let db = Store::open_in_memory(Cipher::load_or_create(&MemoryKeyStore::default())?)?;
    let id = db.insert_account(&NewAccount::microsoft("one@example.test", None), &[])?;
    let full = "📬".repeat(128);
    let long = format!("{full}字");
    db.set_accounts_note(&[id], Some(&full))?;
    assert!(db.set_accounts_note(&[], None).is_err());
    assert!(db.set_accounts_note(&[id, id + 1], None).is_err());
    assert!(db.set_accounts_note(&[id], Some(&long)).is_err());
    assert!(
        db.update_account(
            id,
            &AccountUpdate {
                note: Some(long),
                ..Default::default()
            }
        )
        .is_err()
    );
    assert_eq!(db.get_account(id)?.note, Some(full));
    db.set_accounts_note(&[id], None)?;
    assert_eq!(db.get_account(id)?.note, None);
    Ok(())
}
