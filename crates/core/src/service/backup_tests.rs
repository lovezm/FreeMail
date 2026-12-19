//! 整库备份与恢复的端到端测试：用 `Core::open(临时目录, MemoryKeyStore)`，不碰钥匙串和真实数据目录。

use std::collections::BTreeSet;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::SystemTime;

use rusqlite::{Connection, params};

use super::*;
use crate::alias::{AliasInput, AliasKind};
use crate::backup::tests::{PASSWORD, quiet};
use crate::backup::{self as format, BackupControl, BackupKeys, BackupPhase, BackupProgress, KdfParams};
use crate::forward::ForwardScope;
use crate::proxy::ProxyRoute;
use crate::receive::{FetchedMail, FolderKind};
use crate::secrets::{KeyStore, MemoryKeyStore};
use crate::store::KEY_CHECK_SETTING;
use crate::store::backup::create_db_at;
use crate::store::backup::tests::{
    API_KEY_PLAIN, BODY_PLAIN, MARK, MS_PASSWORD_PLAIN, PASSWORD_PLAIN, PROXY_PLAIN, RECEIVE_PROXY_PLAIN, Sample,
    TARGET_PLAIN, TOKEN_PLAIN, populate,
};

const GROUP_PROXY: &str = "http://groupuser:SECRET-group-pass@127.0.0.1:3128";
const SCOPED_TARGET: &str = "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=SECRET-scoped-key-0002";

fn fast() -> BackupOptions {
    BackupOptions { include_mail: true, kdf: KdfParams::FAST }
}

fn open(dir: &Path, keys: &dyn KeyStore) -> Core {
    Core::open(dir, keys).unwrap()
}

fn create(core: &Core, target: &Path, options: BackupOptions) -> Result<BackupReport> {
    quiet(|ctl| core.backup_create(target, PASSWORD, &options, ctl))
}

fn inspect(core: &Core, file: &Path, password: &str) -> Result<BackupInspect> {
    quiet(|ctl| core.backup_inspect(file, password, ctl))
}

fn restore_at(core: &Core, file: &Path, password: &str, created_at: i64) -> Result<RestoreReport> {
    quiet(|ctl| core.backup_restore(file, password, created_at, ctl))
}

fn restore(core: &Core, file: &Path) -> Result<RestoreReport> {
    let created = inspect(core, file, PASSWORD)?.summary.created_at;
    restore_at(core, file, PASSWORD, created)
}

/// 恢复一份备份，记下途中报的每一次进度。
fn restore_phases(core: &Core, file: &Path, created_at: i64) -> (RestoreReport, Vec<BackupProgress>) {
    let cancel = AtomicBool::new(false);
    let mut seen = Vec::new();
    let mut record = |p: BackupProgress| seen.push(p);
    let report = core
        .backup_restore(file, PASSWORD, created_at, &mut BackupControl { cancel: &cancel, progress: &mut record })
        .unwrap();
    (report, seen)
}

/// 数据目录下以这些前缀开头的条目。
fn leftovers(dir: &Path, prefixes: &[&str]) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
        .filter(|name| prefixes.iter().any(|prefix| name.starts_with(prefix)))
        .collect()
}

/// 在 `populate` 之上再加服务层的几类数据：分组和它的代理、邮箱的代理和代理池分配、别名和忽略记录、
/// 按邮箱和按分组的转发规则、收发设置里的自动收取、已用标记。
fn populate_core(core: &Core) -> (Sample, i64) {
    let sample = populate(&core.store);
    let group = core.create_group("分组甲").unwrap();
    core.store.add_proxies(&[GROUP_PROXY.into()], false).unwrap();
    let group_proxy = core.store.list_proxies(true).unwrap().into_iter().find(|p| !p.in_pool).unwrap().id;
    core.store.set_group_proxy(group.id, ProxyRoute::Fixed { proxy_id: group_proxy }).unwrap();
    core.store.set_accounts_group(&[sample.imap], Some(group.id)).unwrap();
    core.store.set_accounts_proxy(&[sample.ms], ProxyRoute::Pool).unwrap();
    assert!(core.store.resolve_proxy(sample.ms, crate::receive::DefaultRoute::Direct).unwrap().is_some(), "代理池分配");
    core.alias_save(&AliasInput { address: "box+shop@example.org".into(), account_id: sample.imap, kind: AliasKind::Plus, note: Some("购物".into()) }, false)
        .unwrap();
    core.alias_save(&AliasInput { address: "*@catch.example".into(), account_id: sample.imap, kind: AliasKind::Domain, note: None }, false)
        .unwrap();
    core.alias_dismiss(sample.imap, "skip@example.org", true).unwrap();
    for (name, scope) in [
        ("按邮箱", ForwardScope::Accounts { ids: vec![sample.imap] }),
        ("按分组", ForwardScope::Groups { ids: vec![group.id] }),
    ] {
        core.forward_rule_save(None, crate::store::forward::tests::input(name, scope, Some(SCOPED_TARGET))).unwrap();
    }
    let mut settings = core.receive_settings().unwrap();
    settings.auto_receive = true;
    settings.auto_interval_minutes = 15;
    core.save_receive_settings(settings).unwrap();
    core.set_accounts_auto_receive(&[sample.imap], true).unwrap();
    core.set_accounts_used(&[sample.imap], true).unwrap();
    (sample, group.id)
}

fn count(core: &Core, table: &str) -> i64 {
    core.store.with_conn_for_test(|conn| conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap())
}

fn user_version(core: &Core) -> i64 {
    core.store.with_conn_for_test(|conn| conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap())
}

/// 当前库里看得到的全部内容，用来核对"原库不变"。
fn fingerprint_of(core: &Core) -> Vec<String> {
    let mut out: Vec<String> = core.list_accounts().unwrap().iter().map(|a| format!("{a:?}")).collect();
    out.push(format!("mails={}", count(core, "received_mail")));
    out.push(format!("rules={:?}", core.forward_rules().unwrap()));
    out.push(format!("aliases={:?}", core.alias_list().unwrap()));
    out.push(format!("api={:?}", core.local_api_settings().unwrap().key));
    out
}

#[test]
fn 往返恢复后各类数据逐项一致且换了主密钥也能解开() {
    let source_dir = tempfile::tempdir().unwrap();
    // 来源那台机器的主密钥留着：恢复以后要拿它核对恢复后的库已经不认它了
    let source_keys = MemoryKeyStore::default();
    let source = open(source_dir.path(), &source_keys);
    let (s, group) = populate_core(&source);
    let out_dir = tempfile::tempdir().unwrap();
    let file = out_dir.path().join("全部.freemail-backup");
    let report = create(&source, &file, fast()).unwrap();
    assert_eq!(report.unreadable, 0);
    assert_eq!(report.bytes, std::fs::metadata(&file).unwrap().len());
    let summary = &report.summary;
    assert_eq!(
        (summary.accounts, summary.groups, summary.proxies, summary.aliases, summary.forward_rules, summary.mails),
        (2, 1, 2, 2, 3, 1)
    );
    assert!(summary.includes_mail && summary.db_version as usize == crate::store::schema_version());

    // 另一台机器：另一个数据目录、另一把主密钥
    let target_dir = tempfile::tempdir().unwrap();
    let target_keys = MemoryKeyStore::default();
    let target = open(target_dir.path(), &target_keys);
    target.store.insert_account(&crate::model::NewAccount::microsoft("old@example.com", None), &[]).unwrap();
    let seen = inspect(&target, &file, PASSWORD).unwrap();
    assert_eq!((&seen.summary, seen.current_accounts), (summary, 1));
    let check_before = target.store.get_setting(KEY_CHECK_SETTING).unwrap().expect("打开时写过校验行");
    let (restored, phases) = restore_phases(&target, &file, seen.summary.created_at);
    assert!(phases.iter().all(|p| p.phase != BackupPhase::Upgrade), "同版本的备份不报升级阶段");
    assert_eq!(phases.last().map(|p| (p.phase, p.done, p.total)), Some((BackupPhase::Replace, 1, 1)));
    assert!(restored.local_api_disabled, "备份里开着的本地 API 恢复后关掉");
    assert_eq!(restored.unreadable, 0);
    assert!(restored.pre_restore_dir.join("freemail.db").is_file());
    assert!(restored.pre_restore_dir.starts_with(std::fs::canonicalize(target_dir.path()).unwrap()));
    assert_eq!(target.local_copies().unwrap(), LocalCopies { upgrade: 0, restore: 1 }, "恢复前另存的那份算一份恢复前副本");
    // 另存的是恢复前的库，仍用这台机器的主密钥加密
    let kept = crate::store::Store::open(
        &restored.pre_restore_dir.join("freemail.db"),
        crate::secrets::Cipher::load_or_create(&target_keys).unwrap(),
    )
    .unwrap();
    assert_eq!(kept.list_accounts().unwrap().iter().map(|a| a.email.as_str()).collect::<Vec<_>>(), ["old@example.com"]);
    drop(kept);
    // 重新打开之前：恢复后的库里的校验行是恢复时换过来的那一行（不是恢复前这台机器的），用这台机器的主密钥解得开
    let check_after = target.store.get_setting(KEY_CHECK_SETTING).unwrap().expect("恢复后的库里有校验行");
    assert_ne!(check_after, check_before, "校验行来自恢复，不是原来那一行");
    assert!(target.store.sealed_setting::<String>(KEY_CHECK_SETTING).unwrap().is_some(), "用这台机器的主密钥解得开");
    drop(target);
    // 来源那台机器的主密钥对不上恢复后的库：里面的加密内容都换成了这台机器的主密钥
    let error = Core::open(target_dir.path(), &source_keys).err().expect("来源的密钥应当对不上");
    assert!(matches!(error, Error::KeyMismatch), "{error:?}");

    // 关掉再打开（模拟重启），逐项核对
    let target = open(target_dir.path(), &target_keys);

    assert_eq!(target.list_accounts().unwrap(), source.list_accounts().unwrap());
    assert!(target.store.get_account(s.imap).unwrap().used_at.is_some(), "已用标记随备份恢复");
    assert_eq!(target.store.get_account(s.ms).unwrap().used_at, None);
    assert_eq!(target.store.get_secret(s.ms, SecretKind::RefreshToken).unwrap().as_deref(), Some(TOKEN_PLAIN));
    assert_eq!(target.store.get_secret(s.ms, SecretKind::Password).unwrap().as_deref(), Some(MS_PASSWORD_PLAIN));
    assert_eq!(target.store.get_secret(s.imap, SecretKind::Password).unwrap().as_deref(), Some(PASSWORD_PLAIN));
    assert_eq!(target.store.refresh_history(s.ms).unwrap(), (Some(111), Some(222)), "刷新记录保留");
    assert_eq!(target.list_groups().unwrap(), source.list_groups().unwrap());
    assert!(target.list_groups().unwrap().iter().any(|g| g.id == group && matches!(g.proxy, ProxyRoute::Fixed { .. })));
    assert_eq!(target.list_servers().unwrap(), source.list_servers().unwrap());
    assert_eq!(target.store.list_proxies(true).unwrap(), source.store.list_proxies(true).unwrap());
    let urls: BTreeSet<String> =
        target.store.list_proxies(true).unwrap().iter().map(|p| target.store.proxy_url(p.id).unwrap()).collect();
    assert_eq!(urls, BTreeSet::from([PROXY_PLAIN.to_string(), GROUP_PROXY.to_string()]));
    assert_eq!(
        target.store.resolve_proxy(s.ms, crate::receive::DefaultRoute::Direct).unwrap(),
        source.store.resolve_proxy(s.ms, crate::receive::DefaultRoute::Direct).unwrap(),
        "代理池的分配原样保留"
    );
    assert_eq!(target.alias_list().unwrap(), source.alias_list().unwrap());
    assert_eq!(count(&target, "alias_dismissals"), 1);
    assert_eq!(target.forward_rules().unwrap(), source.forward_rules().unwrap());
    for rule in target.forward_rules().unwrap() {
        let url = target.store.forward_target(rule.id).unwrap().unwrap().url;
        assert!(url == TARGET_PLAIN || url == SCOPED_TARGET, "{url}");
    }
    let api = target.local_api_settings().unwrap();
    assert_eq!((api.key.as_str(), api.enabled, api.port), (API_KEY_PLAIN, false, 18765), "密钥和端口保留，服务先关");
    assert!(!api.allow_claim, "备份里打开的领取开关恢复后也关掉，要在这台机器上重新打开");
    let receive = target.receive_settings().unwrap();
    assert!(receive == source.receive_settings().unwrap(), "收发设置一致");
    assert_eq!((receive.proxy_url.as_deref(), receive.concurrency, receive.auto_receive), (Some(RECEIVE_PROXY_PLAIN), 7, true));
    assert_eq!(target.mail_content(s.mail).unwrap().text, BODY_PLAIN);
    let row = target.store.mail_row_for(s.imap, None, s.mail).unwrap().unwrap();
    assert_eq!(row.code.as_deref(), Some("482913"));
    assert_eq!(row.attachment_count, Some(1));
    let attachments = target.cached_attachments(s.mail).unwrap().expect("附件清单随邮件恢复");
    assert_eq!(attachments.items[0].name, crate::store::backup::tests::ATTACHMENT_PLAIN, "换了主密钥后附件清单照样能读");
    assert_eq!(target.store.pending_seen(s.imap).unwrap().len(), 1, "待写回服务器的已读保留");
    let delivered: String = target
        .store
        .with_conn_for_test(|conn| conn.query_row("SELECT fingerprint FROM forward_deliveries", [], |r| r.get(0)).unwrap());
    assert_eq!(delivered, target.store.forward_fingerprint(&row), "投递指纹按新库的主密钥重算");
    assert_eq!(count(&target, "local_mail_deletions"), 1);
    assert_eq!(target.backup_estimate().unwrap().last_backup_at, Some(summary.created_at), "上次备份显示恢复自哪份备份");
    // 恢复后的库可以照常写
    target.set_accounts_note(&[s.imap], Some("恢复后")).unwrap();
}

#[test]
fn 恢复没有校验行且值全解不开的备份后照样能重启() {
    // 来源库：凭据是很久以前另一把密钥写的，本机已经解不开；校验行也删掉，当作旧版本做的备份
    let source_dir = tempfile::tempdir().unwrap();
    let source = open(source_dir.path(), &MemoryKeyStore::default());
    let id = source.store.insert_account(&crate::model::NewAccount::microsoft("lost@example.com", None), &[]).unwrap();
    let stale = crate::store::backup::tests::key(3).seal(format!("{id}|refresh_token").as_bytes(), b"stale-token").unwrap();
    source.store.with_conn_for_test(|conn| {
        conn.execute(
            "INSERT INTO secrets (account_id, kind, nonce, ciphertext, updated_at) VALUES (?1, 'refresh_token', ?2, ?3, 0)",
            params![id, stale.nonce, stale.ciphertext],
        )
        .unwrap();
        conn.execute("DELETE FROM settings WHERE key = ?1", [KEY_CHECK_SETTING]).unwrap();
    });
    let out = tempfile::tempdir().unwrap();
    let file = out.path().join("旧.freemail-backup");
    assert_eq!(create(&source, &file, fast()).unwrap().unreadable, 1);

    let dir = tempfile::tempdir().unwrap();
    let keys = MemoryKeyStore::default();
    let core = open(dir.path(), &keys);
    assert_eq!(restore(&core, &file).unwrap().unreadable, 1);
    drop(core);
    // 恢复后的库从此属于这台电脑的主密钥：抽查虽然一个都解不开，校验行是恢复时写的，照常启动
    let core = open(dir.path(), &keys);
    assert_eq!(core.list_accounts().unwrap().len(), 1);
    assert!(matches!(core.store.get_secret(id, SecretKind::RefreshToken), Err(Error::Crypto)), "解不开的照旧解不开");
}

#[test]
fn 备份文件和解出的快照里都找不到明文凭据和本机主密钥() {
    let dir = tempfile::tempdir().unwrap();
    let keys = MemoryKeyStore::default();
    let core = open(dir.path(), &keys);
    populate_core(&core);
    let out = tempfile::tempdir().unwrap();
    let file = out.path().join("扫描.freemail-backup");
    create(&core, &file, fast()).unwrap();
    let master = keys.load().unwrap().unwrap();
    assert_eq!(master.len(), 32);

    let bytes = std::fs::read(&file).unwrap();
    let mut cursor = Cursor::new(bytes.clone());
    let opened = format::open_backup(&mut cursor, PASSWORD).unwrap();
    let mut snapshot = Vec::new();
    quiet(|ctl| format::read_payload(&mut cursor, &opened, &mut snapshot, BackupPhase::Verify, ctl)).unwrap();
    assert!(snapshot.starts_with(b"SQLite format 3\0"), "正文是数据库快照");
    let contains = |haystack: &[u8], needle: &[u8]| haystack.windows(needle.len()).any(|w| w == needle);
    for (what, haystack) in [("备份文件", &bytes), ("解出的快照", &snapshot)] {
        assert!(!contains(haystack, MARK.as_bytes()), "{what}里出现了明文凭据");
        assert!(!contains(haystack, b"482913"), "{what}里出现了明文验证码");
        assert!(!contains(haystack, &master), "{what}里出现了本机主密钥");
    }
    // 明文的账号信息只在解出的快照里，备份文件里看不到
    assert!(contains(&snapshot, b"box@example.org"));
    assert!(!contains(&bytes, b"box@example.org"));
}

fn big_mail(core: &Core, account: i64) {
    let account = core.get_account(account).unwrap();
    let body = "大段正文 ".repeat(40_000);
    let message = FetchedMail {
        folder: "INBOX".into(),
        kind: FolderKind::Inbox,
        remote_id: "big".into(),
        subject: "大邮件".into(),
        sender: "sender@example.com".into(),
        recipients: vec![],
        received_at: crate::model::now_ms(),
        seen: false,
        body,
        html: None,
        complete: true,
        inline_images: vec![],
        attachments: None,
    };
    core.store.save_mail_page(&account, "r2", "fixture-source", &[message]).unwrap();
}

#[test]
fn 不含邮件时邮件表和文件夹状态为空其余齐全估算体积更小() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path(), &MemoryKeyStore::default());
    let (s, _) = populate_core(&core);
    big_mail(&core, s.imap);
    core.store
        .execute_for_test(&format!(
            "INSERT INTO mail_folder_state (account_id, source_key, folder, uid_validity, history_days, updated_at)
             VALUES ({}, 'fixture-source', 'INBOX', 1, 365, 0)",
            s.imap
        ))
        .unwrap();
    core.store.start_counting_fresh(s.imap).unwrap();
    let estimate = core.backup_estimate().unwrap();
    assert!(estimate.mail_bytes > 100_000 && estimate.mail_bytes < estimate.total_bytes, "{estimate:?}");

    let out = tempfile::tempdir().unwrap();
    let full = out.path().join("含邮件.freemail-backup");
    let slim = out.path().join("不含邮件.freemail-backup");
    create(&core, &full, fast()).unwrap();
    let report = create(&core, &slim, BackupOptions { include_mail: false, ..fast() }).unwrap();
    assert!(!report.summary.includes_mail && report.summary.mails == 0);
    let (full_len, slim_len) = (std::fs::metadata(&full).unwrap().len(), std::fs::metadata(&slim).unwrap().len());
    assert!(slim_len + 100_000 < full_len, "不含邮件的备份应小得多：{slim_len} / {full_len}");
    assert!(slim_len < estimate.total_bytes - estimate.mail_bytes + 64 * 1024, "和估算的大小相当");

    let target_dir = tempfile::tempdir().unwrap();
    let target = open(target_dir.path(), &MemoryKeyStore::default());
    restore(&target, &slim).unwrap();
    for table in crate::store::backup::tests::CACHE_TABLES {
        assert_eq!(count(&target, table), 0, "{table}");
    }
    let unmarked: i64 = target.store.with_conn_for_test(|conn| {
        conn.query_row("SELECT count(*) FROM accounts WHERE viewed_mail_id IS NULL AND forward_mark IS NULL", [], |r| r.get(0)).unwrap()
    });
    assert_eq!(unmarked, 2, "邮箱都标成没收过，恢复后第一次收取算积压");
    assert_eq!(count(&target, "local_mail_deletions"), 1, "本机删除记录保留");
    assert_eq!(target.list_accounts().unwrap(), core.list_accounts().unwrap());
    assert_eq!(target.store.get_secret(s.imap, SecretKind::Password).unwrap().as_deref(), Some(PASSWORD_PLAIN));
    assert_eq!(target.forward_rules().unwrap().len(), 3);
    assert_eq!(target.alias_list().unwrap().len(), 2);
}

#[test]
fn 密码错误篡改头篡改正文截断时校验和恢复分别报对应错误且当前库不变() {
    let source_dir = tempfile::tempdir().unwrap();
    let source = open(source_dir.path(), &MemoryKeyStore::default());
    populate_core(&source);
    let out = tempfile::tempdir().unwrap();
    let file = out.path().join("原件.freemail-backup");
    let created = create(&source, &file, fast()).unwrap().summary.created_at;

    let target_dir = tempfile::tempdir().unwrap();
    let target = open(target_dir.path(), &MemoryKeyStore::default());
    populate(&target.store);
    let before = fingerprint_of(&target);

    let bytes = std::fs::read(&file).unwrap();
    let variant = |name: &str, edit: &dyn Fn(&mut Vec<u8>)| -> PathBuf {
        let mut copy = bytes.clone();
        edit(&mut copy);
        let path = out.path().join(name);
        std::fs::write(&path, copy).unwrap();
        path
    };
    let header = variant("头.freemail-backup", &|b| b[140] ^= 1);
    let body = variant("正文.freemail-backup", &|b| {
        let at = b.len() - 30;
        b[at] ^= 1;
    });
    let truncated = variant("截断.freemail-backup", &|b| b.truncate(b.len() - 1));
    let not_backup = variant("不是备份.freemail-backup", &|b| b[0] = b'X');

    let check = |result: Result<()>, expect: &str, what: &str| match (result, expect) {
        (Err(Error::BackupPassword), "password") | (Err(Error::BackupCorrupt), "corrupt") => {}
        (Err(Error::Invalid(message)), "invalid") if message.contains("不是 FreeMail 备份") => {}
        (other, _) => panic!("{what}：期望 {expect}，实际 {other:?}"),
    };
    for (path, password, expect) in [
        (&file, "wrong password here", "password"),
        (&header, PASSWORD, "corrupt"),
        (&body, PASSWORD, "corrupt"),
        (&truncated, PASSWORD, "corrupt"),
        (&not_backup, PASSWORD, "invalid"),
    ] {
        let what = path.file_name().unwrap().to_string_lossy().to_string();
        check(inspect(&target, path, password).map(|_| ()), expect, &format!("校验 {what}"));
        check(restore_at(&target, path, password, created).map(|_| ()), expect, &format!("恢复 {what}"));
    }
    assert_eq!(fingerprint_of(&target), before, "当前库不变");
    target.store.set_setting("still", "writable").unwrap();
    assert!(leftovers(target_dir.path(), &["restore-tmp-", "pre-restore-"]).is_empty());
    // 确认之后文件被换掉：创建时间对不上
    match restore_at(&target, &file, PASSWORD, created + 1) {
        Err(Error::Invalid(message)) => assert!(message.contains("确认后被改动"), "{message}"),
        other => panic!("{other:?}"),
    }
}

/// 把一个数据库文件直接写成备份（不经过 `backup_create`），用来造旧版本、异常的备份。
fn write_raw_backup(db: &Path, db_version: u32, keys: &BackupKeys, out: &Path) -> i64 {
    let payload = std::fs::read(db).unwrap();
    let mut summary = crate::backup::tests::summary(payload.len() as u64);
    summary.db_version = db_version;
    let mut file = std::fs::File::create(out).unwrap();
    quiet(|ctl| format::write_backup(&mut file, keys, &summary, &mut Cursor::new(payload), ctl)).unwrap();
    summary.created_at
}

#[test]
fn 旧版本备份恢复后自动升级() {
    let work = tempfile::tempdir().unwrap();
    let keys = BackupKeys::generate(PASSWORD, KdfParams::FAST).unwrap();
    let db = work.path().join("v12.db");
    {
        let conn = create_db_at(&db, 12).unwrap();
        conn.execute(
            "INSERT INTO accounts (id, email, provider, auth_kind, state, created_at, updated_at)
             VALUES (7, 'legacy@example.com', 'microsoft', 'oauth2', 'ok', 1, 1)",
            [],
        )
        .unwrap();
        let sealed = keys.columns.seal(b"7|refresh_token", b"legacy-SECRET-token").unwrap();
        conn.execute(
            "INSERT INTO secrets (account_id, kind, nonce, ciphertext, updated_at, last_refreshed_at) VALUES (7, 'refresh_token', ?1, ?2, 1, 5)",
            params![sealed.nonce, sealed.ciphertext],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO apple_mail_aliases (address, account_id) VALUES ('hidden-1@icloud.com', 7)",
            [],
        )
        .unwrap();
        conn.pragma_update(None, "journal_mode", "DELETE").unwrap();
    }
    let file = work.path().join("旧版.freemail-backup");
    let created = write_raw_backup(&db, 12, &keys, &file);

    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path(), &MemoryKeyStore::default());
    let seen = inspect(&core, &file, PASSWORD).unwrap();
    assert_eq!((seen.summary.db_version, seen.current_db_version as usize), (12, crate::store::schema_version()));
    // 升级阶段取消：原库不变
    let cancel = AtomicBool::new(false);
    let mut stop = |p: BackupProgress| {
        if p.phase == BackupPhase::Upgrade {
            cancel.store(true, Ordering::Relaxed);
        }
    };
    let result = core.backup_restore(&file, PASSWORD, created, &mut BackupControl { cancel: &cancel, progress: &mut stop });
    assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
    assert!(core.list_accounts().unwrap().is_empty() && leftovers(dir.path(), &["restore-tmp-", "pre-restore-"]).is_empty());
    let (_, phases) = restore_phases(&core, &file, created);
    let upgrades: Vec<(u64, u64)> =
        phases.iter().filter(|p| p.phase == BackupPhase::Upgrade).map(|p| (p.done, p.total)).collect();
    let steps = (crate::store::schema_version() - 12) as u64;
    assert_eq!(upgrades, [(0, steps), (steps, steps)], "旧版本备份报升级阶段和步数");
    assert_eq!(user_version(&core) as usize, crate::store::schema_version(), "恢复后升级到最新版本");
    assert_eq!(core.store.get_secret(7, SecretKind::RefreshToken).unwrap().as_deref(), Some("legacy-SECRET-token"));
    assert_eq!(core.store.refresh_history(7).unwrap().0, Some(5));
    let aliases = core.alias_list().unwrap();
    assert_eq!(aliases.len(), 1, "第 18 版的升级把苹果隐藏地址搬进别名簿");
    assert_eq!((aliases[0].address.as_str(), aliases[0].kind), ("hidden-1@icloud.com", AliasKind::Apple));
    assert!(leftovers(dir.path(), &["pre-upgrade-", "upgrade-tmp-"]).is_empty(), "恢复时升级的是暂存库，不留升级前副本");
}

#[test]
fn 第十九版备份恢复后补上收取记录列() {
    let work = tempfile::tempdir().unwrap();
    let keys = BackupKeys::generate(PASSWORD, KdfParams::FAST).unwrap();
    let db = work.path().join("v19.db");
    {
        let conn = create_db_at(&db, 19).unwrap();
        conn.execute(
            "INSERT INTO accounts (id, email, provider, auth_kind, state, last_error, last_probe_at, created_at, updated_at)
             VALUES (7, 'legacy@example.com', 'microsoft', 'oauth2', 'auth_required', '令牌失效', 123, 1, 1)",
            [],
        )
        .unwrap();
        conn.pragma_update(None, "journal_mode", "DELETE").unwrap();
    }
    let file = work.path().join("第十九版.freemail-backup");
    let created = write_raw_backup(&db, 19, &keys, &file);

    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path(), &MemoryKeyStore::default());
    restore_at(&core, &file, PASSWORD, created).unwrap();
    assert_eq!(user_version(&core), crate::store::schema_version() as i64, "恢复后升级到最新版");
    // 读得出来说明新列都在；恢复后的连接是只读的，这里不写库
    let account = core.store.get_account(7).unwrap();
    assert_eq!(
        (account.state, account.last_error.as_deref(), account.last_probe_at),
        (crate::model::AccountState::AuthRequired, Some("令牌失效"), Some(123))
    );
    assert_eq!((account.last_receive_at, account.last_receive_ok_at, account.last_receive_error), (None, None, None));
    assert_eq!(account.used_at, None);
}

#[test]
fn 更新版本的备份被拒绝并提示升级() {
    let work = tempfile::tempdir().unwrap();
    let keys = BackupKeys::generate(PASSWORD, KdfParams::FAST).unwrap();
    let newest = crate::store::schema_version();
    let db = work.path().join("current.db");
    create_db_at(&db, newest).unwrap().pragma_update(None, "journal_mode", "DELETE").unwrap();

    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path(), &MemoryKeyStore::default());
    populate(&core.store);
    let before = fingerprint_of(&core);
    let says_upgrade = |result: Result<()>, what: &str| match result {
        Err(Error::Invalid(message)) => assert!(message.contains("升级"), "{what}：{message}"),
        other => panic!("{what}：{other:?}"),
    };

    // 头里写的版本更新：打开文件时就拒绝
    let header_newer = work.path().join("头更新.freemail-backup");
    let created = write_raw_backup(&db, newest as u32 + 1, &keys, &header_newer);
    says_upgrade(inspect(&core, &header_newer, PASSWORD).map(|_| ()), "校验头更新");
    says_upgrade(restore_at(&core, &header_newer, PASSWORD, created).map(|_| ()), "恢复头更新");

    // 头里写当前版本，快照本身却更新：恢复时第二道防线拒绝
    Connection::open(&db).unwrap().pragma_update(None, "user_version", newest as i64 + 1).unwrap();
    let body_newer = work.path().join("快照更新.freemail-backup");
    let created = write_raw_backup(&db, newest as u32, &keys, &body_newer);
    says_upgrade(restore_at(&core, &body_newer, PASSWORD, created).map(|_| ()), "恢复快照更新");
    assert_eq!(fingerprint_of(&core), before);
    assert!(leftovers(dir.path(), &["restore-tmp-", "pre-restore-"]).is_empty());
}

#[test]
fn 恢复中途失败时原库不变且临时目录清理干净() {
    let work = tempfile::tempdir().unwrap();
    let keys = BackupKeys::generate(PASSWORD, KdfParams::FAST).unwrap();
    let newest = crate::store::schema_version();
    let dangling = work.path().join("dangling.db");
    {
        let conn = create_db_at(&dangling, newest).unwrap();
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             INSERT INTO secrets (account_id, kind, nonce, ciphertext, updated_at) VALUES (42, 'password', x'00', x'00', 0);
             PRAGMA journal_mode = DELETE;",
        )
        .unwrap();
    }
    let broken = work.path().join("broken.db");
    {
        let conn = create_db_at(&broken, newest).unwrap();
        conn.execute_batch(
            "INSERT INTO accounts (id, email, provider, auth_kind, created_at, updated_at) VALUES
               (1, 'a@example.com', 'microsoft', 'oauth2', 1, 1), (2, 'b@example.com', 'microsoft', 'oauth2', 2, 2);
             INSERT INTO received_mail (account_id, folder, kind, remote_id, subject, sender, received_at, seen, body_nonce, body_ciphertext, round)
               VALUES (1, 'INBOX', 'inbox', 'u1', 's', 'f', 100, 0, x'00', x'00', 'r'),
                      (2, 'INBOX', 'inbox', 'u2', 's', 'f', 200, 0, x'00', x'00', 'r');
             PRAGMA writable_schema = ON;
             UPDATE sqlite_schema SET sql = 'CREATE INDEX received_mail_by_time ON received_mail(received_at ASC, id ASC)'
               WHERE name = 'received_mail_by_time';
             PRAGMA journal_mode = DELETE;",
        )
        .unwrap();
    }
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path(), &MemoryKeyStore::default());
    populate(&core.store);
    let before = fingerprint_of(&core);
    for (name, db) in [("外键", &dangling), ("完整性", &broken)] {
        let file = work.path().join(format!("{name}.freemail-backup"));
        let created = write_raw_backup(db, newest as u32, &keys, &file);
        assert!(inspect(&core, &file, PASSWORD).is_ok(), "{name}：文件本身是好的");
        assert!(matches!(restore_at(&core, &file, PASSWORD, created), Err(Error::BackupCorrupt)), "{name}");
        assert_eq!(fingerprint_of(&core), before, "{name}：原库不变");
        assert!(leftovers(dir.path(), &["restore-tmp-", "pre-restore-"]).is_empty(), "{name}：临时目录清理干净");
    }
    core.store.set_setting("still", "writable").unwrap();
}

#[test]
fn 取消备份不留文件取消恢复不改原库() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path(), &MemoryKeyStore::default());
    populate_core(&core);
    let out = tempfile::tempdir().unwrap();
    let target = out.path().join("取消.freemail-backup");

    // 每个阶段的第一次进度回调里取消，各试一遍
    for stop_at in [BackupPhase::Snapshot, BackupPhase::Prepare, BackupPhase::Write] {
        let cancel = AtomicBool::new(false);
        let mut progress = |p: BackupProgress| {
            if p.phase == stop_at {
                cancel.store(true, Ordering::Relaxed);
            }
        };
        let result = core.backup_create(&target, PASSWORD, &fast(), &mut BackupControl { cancel: &cancel, progress: &mut progress });
        assert!(matches!(result, Err(Error::Cancelled)), "{stop_at:?}：{result:?}");
        assert!(!target.exists(), "{stop_at:?}：不留下备份文件");
        assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0, "{stop_at:?}：也不留下临时文件");
        assert!(leftovers(dir.path(), &["backup-tmp-"]).is_empty(), "{stop_at:?}：工作目录删掉");
    }
    assert_eq!(core.backup_estimate().unwrap().last_backup_at, None, "取消的备份不算上次备份");

    let file = out.path().join("好的.freemail-backup");
    create(&core, &file, fast()).unwrap();
    let created = inspect(&core, &file, PASSWORD).unwrap().summary.created_at;
    let target_dir = tempfile::tempdir().unwrap();
    let other = open(target_dir.path(), &MemoryKeyStore::default());
    other.store.insert_account(&crate::model::NewAccount::microsoft("keep@example.com", None), &[]).unwrap();
    let before = fingerprint_of(&other);
    // 同版本的备份没有升级阶段；升级阶段取消见「旧版本备份恢复后自动升级」
    for stop_at in [BackupPhase::Decrypt, BackupPhase::Prepare, BackupPhase::Check] {
        let cancel = AtomicBool::new(false);
        let mut progress = |p: BackupProgress| {
            if p.phase == stop_at {
                cancel.store(true, Ordering::Relaxed);
            }
        };
        let result =
            other.backup_restore(&file, PASSWORD, created, &mut BackupControl { cancel: &cancel, progress: &mut progress });
        assert!(matches!(result, Err(Error::Cancelled)), "{stop_at:?}：{result:?}");
        assert_eq!(fingerprint_of(&other), before, "{stop_at:?}：原库不变");
        assert!(leftovers(target_dir.path(), &["restore-tmp-", "pre-restore-"]).is_empty(), "{stop_at:?}");
    }
    other.store.set_setting("still", "writable").unwrap();
}

/// 记下保存了几次主密钥的密钥存储。
#[derive(Default)]
struct Counting {
    inner: MemoryKeyStore,
    saves: AtomicUsize,
    loads: AtomicUsize,
}

impl KeyStore for Counting {
    fn load(&self) -> Result<Option<Vec<u8>>> {
        self.loads.fetch_add(1, Ordering::SeqCst);
        self.inner.load()
    }

    fn save(&self, key: &[u8]) -> Result<()> {
        self.saves.fetch_add(1, Ordering::SeqCst);
        self.inner.save(key)
    }
}

#[test]
fn 恢复不读写密钥存储() {
    let source_dir = tempfile::tempdir().unwrap();
    let source = open(source_dir.path(), &MemoryKeyStore::default());
    populate_core(&source);
    let out = tempfile::tempdir().unwrap();
    let file = out.path().join("密钥.freemail-backup");
    create(&source, &file, fast()).unwrap();

    let dir = tempfile::tempdir().unwrap();
    let keys = Counting::default();
    let core = open(dir.path(), &keys);
    let master = keys.inner.load().unwrap();
    let (saves, loads) = (keys.saves.load(Ordering::SeqCst), keys.loads.load(Ordering::SeqCst));
    assert_eq!(saves, 1, "第一次启动生成主密钥");
    restore(&core, &file).unwrap();
    assert_eq!(keys.saves.load(Ordering::SeqCst), saves, "恢复不写密钥存储");
    assert_eq!(keys.loads.load(Ordering::SeqCst), loads, "恢复也不读密钥存储");
    assert_eq!(keys.inner.load().unwrap(), master, "本机主密钥没变");
}

#[test]
fn 恢复后关掉再打开数据完整() {
    let source_dir = tempfile::tempdir().unwrap();
    let source = open(source_dir.path(), &MemoryKeyStore::default());
    let (s, _) = populate_core(&source);
    let out = tempfile::tempdir().unwrap();
    let file = out.path().join("重启.freemail-backup");
    create(&source, &file, fast()).unwrap();

    let dir = tempfile::tempdir().unwrap();
    let keys = MemoryKeyStore::default();
    let core = open(dir.path(), &keys);
    restore(&core, &file).unwrap();
    assert!(core.store.set_setting("k", "v").is_err(), "替换后到重启为止只读");
    drop(core);
    let core = open(dir.path(), &keys);
    assert_eq!(fingerprint_of(&core), fingerprint_of(&source));
    assert_eq!(core.store.get_secret(s.ms, SecretKind::RefreshToken).unwrap().as_deref(), Some(TOKEN_PLAIN));
    assert_eq!(core.mail_content(s.mail).unwrap().text, BODY_PLAIN);
    core.store.set_setting("k", "v").unwrap();
    let quick: String = core.store.with_conn_for_test(|conn| conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap());
    assert_eq!(quick, "ok");
}

#[test]
fn 备份不能存进数据目录() {
    let dir = tempfile::tempdir().unwrap();
    let keys = MemoryKeyStore::default();
    let core = open(dir.path(), &keys);
    populate(&core.store);
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    for target in [dir.path().join("freemail.db"), dir.path().join("备份.freemail-backup"), dir.path().join("sub/../x.freemail-backup"), dir.path().join("sub/y.freemail-backup")] {
        match create(&core, &target, fast()) {
            Err(Error::Invalid(message)) => assert!(message.contains("数据目录"), "{message}"),
            other => panic!("{}：{other:?}", target.display()),
        }
    }
    assert_eq!(core.list_accounts().unwrap().len(), 2, "数据库没被覆盖");
    drop(core);
    assert_eq!(open(dir.path(), &keys).list_accounts().unwrap().len(), 2);
    assert!(leftovers(dir.path(), &["backup-tmp-", "备份"]).is_empty());
}

#[test]
fn 启动时清理一小时前的残留临时目录且不动恢复前的副本() {
    let dir = tempfile::tempdir().unwrap();
    let old = SystemTime::now() - Duration::from_secs(2 * 3600);
    let make = |name: &str, aged: bool| -> PathBuf {
        let path = dir.path().join(name);
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("freemail.db"), b"x").unwrap();
        if aged {
            std::fs::File::open(&path).unwrap().set_modified(old).unwrap();
        }
        path
    };
    let stale_backup = make("backup-tmp-aaaa", true);
    let stale_restore = make("restore-tmp-bbbb", true);
    let fresh = make("backup-tmp-cccc", false);
    let stale_upgrade = make("upgrade-tmp-dddd", true);
    let kept = make("pre-restore-20261211-153045", true);
    let upgrade_copy = make("pre-upgrade-v20-20261211-153045", true);
    let other = make("unrelated-dir", true);
    let core = open(dir.path(), &MemoryKeyStore::default());
    assert!(!stale_backup.exists() && !stale_restore.exists() && !stale_upgrade.exists(), "一小时前的残留删掉");
    assert!(fresh.exists(), "刚建的可能正在用，不动");
    assert!(kept.join("freemail.db").exists() && other.exists(), "恢复前的副本和别的目录不动");
    assert!(upgrade_copy.join("freemail.db").exists(), "升级前的副本不动");
    drop(core);
}

#[test]
fn 数据库打不开时也先清掉残留的临时目录() {
    let dir = tempfile::tempdir().unwrap();
    let old = SystemTime::now() - Duration::from_secs(2 * 3600);
    let stale: Vec<PathBuf> = ["backup-tmp-aaaa", "restore-tmp-bbbb", "upgrade-tmp-cccc"]
        .iter()
        .map(|name| {
            let path = dir.path().join(name);
            std::fs::create_dir(&path).unwrap();
            std::fs::write(path.join("freemail.db"), b"x").unwrap();
            std::fs::File::open(&path).unwrap().set_modified(old).unwrap();
            path
        })
        .collect();
    // 库比程序新，打开一定失败
    Connection::open(dir.path().join("freemail.db")).unwrap().pragma_update(None, "user_version", 999).unwrap();
    let error = Core::open(dir.path(), &MemoryKeyStore::default()).err().unwrap();
    assert!(matches!(error, Error::SchemaNewer { found: 999, .. }), "{error:?}");
    for path in &stale {
        assert!(!path.exists(), "打开数据库之前就清掉：{}", path.display());
    }
}

#[test]
fn 从旧版本库启动时留下升级前副本() {
    let dir = tempfile::tempdir().unwrap();
    {
        let conn = create_db_at(&dir.path().join("freemail.db"), 20).unwrap();
        conn.execute(
            "INSERT INTO accounts (id, email, provider, auth_kind, state, created_at, updated_at)
             VALUES (7, 'legacy@example.com', 'microsoft', 'oauth2', 'ok', 1, 1)",
            [],
        )
        .unwrap();
    }
    let core = open(dir.path(), &MemoryKeyStore::default());
    assert_eq!(user_version(&core) as usize, crate::store::schema_version(), "升级到最新");
    assert_eq!(core.list_accounts().unwrap().len(), 1);
    let copies = leftovers(dir.path(), &["pre-upgrade-"]);
    assert_eq!(copies.len(), 1, "{copies:?}");
    assert!(copies[0].starts_with("pre-upgrade-v20-"), "{copies:?}");
    assert_eq!(core.local_copies().unwrap(), LocalCopies { upgrade: 1, restore: 0 }, "升级时留下的副本算一份升级前副本");
    let copy = Connection::open_with_flags(
        dir.path().join(&copies[0]).join("freemail.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let version: i64 = copy.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
    assert_eq!(version, 20, "副本是升级前的版本");
    assert!(leftovers(dir.path(), &["upgrade-tmp-"]).is_empty());
    drop((core, copy));
    // 再打开一次：已经是最新的，不再留
    drop(open(dir.path(), &MemoryKeyStore::default()));
    assert_eq!(leftovers(dir.path(), &["pre-upgrade-"]), copies);
}

/// 目录下每一项（不跟随链接）：相对路径、种类和内容（文件的字节、链接指向哪里）。前后一比就知道动没动过。
fn tree(root: &Path) -> BTreeSet<(PathBuf, String, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeSet<(PathBuf, String, Vec<u8>)>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            let kind = entry.file_type().unwrap();
            let rel = path.strip_prefix(root).unwrap().to_path_buf();
            if kind.is_symlink() {
                out.insert((rel, "link".into(), std::fs::read_link(&path).unwrap().into_os_string().into_encoded_bytes()));
            } else if kind.is_dir() {
                out.insert((rel, "dir".into(), Vec::new()));
                walk(root, &path, out);
            } else {
                out.insert((rel, "file".into(), std::fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = BTreeSet::new();
    walk(root, root, &mut out);
    out
}

#[test]
fn 本地副本只数名字合格且有数据库文件的真目录并且什么都不动() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path(), &MemoryKeyStore::default());
    assert_eq!(core.local_copies().unwrap(), LocalCopies::default(), "新的数据目录里没有副本");
    // SQLite 记的是规范化以后的路径（macOS 上临时目录在 /private 下），两边都规范化再比
    assert_eq!(
        std::fs::canonicalize(core.data_dir().unwrap()).unwrap(),
        std::fs::canonicalize(dir.path()).unwrap(),
        "数据目录就是数据库文件所在的目录"
    );
    let make = |name: &str, files: &[&str]| -> PathBuf {
        let path = dir.path().join(name);
        std::fs::create_dir(&path).unwrap();
        for file in files {
            std::fs::write(path.join(file), format!("{name}/{file}")).unwrap();
        }
        path
    };
    // 算数的：多出别的文件也算，里面的数据库还在
    make("pre-upgrade-v20-20261201-080000", &["freemail.db"]);
    make("pre-upgrade-v19-20261202-080000-2", &["freemail.db", "freemail.db-wal", "说明.txt"]);
    make("pre-restore-20261211-153045", &["freemail.db"]);
    make("pre-restore-20261211-153045-2", &["freemail.db", "freemail.db-shm"]);
    make("pre-restore-改过名的", &["freemail.db"]);
    // 名字不合格的
    for name in [
        "pre-upgrade-v20-bad",
        "pre-upgrade-v20-20261301-000000",
        "pre-upgrade-v020-20261201-000000",
        "pre-upgrade-v20-20261201-000000-1",
        "pre-upgrade-v20-20261201-000000.bak",
        "Pre-Upgrade-v20-20261201-000000-3",
        "pre-upgrade-20261201-000000",
        "pre-restore",
        "release-backup-v12",
        "restore-tmp-abcd",
        "upgrade-tmp-abcd",
        "backup-tmp-abcd",
    ] {
        make(name, &["freemail.db"]);
    }
    // 名字合格、里面没有 freemail.db 这个普通文件的
    make("pre-upgrade-v20-20261203-000000", &["freemail.db-wal"]);
    make("pre-restore-20261212-000000", &[]);
    std::fs::create_dir(make("pre-restore-20261213-000000", &[]).join("freemail.db")).unwrap();
    // 名字合格、却是文件的
    std::fs::write(dir.path().join("pre-upgrade-v20-20261204-000000"), b"x").unwrap();
    std::fs::write(dir.path().join("pre-restore-20261214-000000"), b"x").unwrap();
    // 链接：指向数据目录外面的真副本也不算，也不经过它去读
    let outside = tempfile::tempdir().unwrap();
    let real = outside.path().join("real");
    std::fs::create_dir(&real).unwrap();
    std::fs::write(real.join("freemail.db"), b"outside").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(&real, dir.path().join("pre-upgrade-v20-20261205-000000")).unwrap();
        symlink(&real, dir.path().join("pre-restore-20261215-000000")).unwrap();
        symlink(real.join("freemail.db"), make("pre-upgrade-v20-20261206-000000", &[]).join("freemail.db")).unwrap();
        symlink(real.join("freemail.db"), make("pre-restore-20261216-000000", &[]).join("freemail.db")).unwrap();
    }
    let (before, outside_before) = (tree(dir.path()), tree(outside.path()));
    assert_eq!(core.local_copies().unwrap(), LocalCopies { upgrade: 2, restore: 3 });
    assert_eq!(super::backup::count_local_copies(dir.path()).unwrap(), LocalCopies { upgrade: 2, restore: 3 });
    assert_eq!(tree(dir.path()), before, "只读：数据目录里一项都没变");
    assert_eq!(tree(outside.path()), outside_before);
    assert_eq!(
        serde_json::to_value(LocalCopies { upgrade: 2, restore: 1 }).unwrap(),
        serde_json::json!({ "upgrade": 2, "restore": 1 }),
        "界面按这两个字段名读"
    );
    drop(core);
    // 数据目录读不了时报错，不当成没有副本
    assert!(super::backup::count_local_copies(&dir.path().join("不存在")).is_err());
}

#[test]
fn 恢复前的另存目录按时间命名且重名时加序号() {
    use chrono::TimeZone;
    let dir = tempfile::tempdir().unwrap();
    let at = chrono::Local.with_ymd_and_hms(2026, 12, 11, 15, 30, 45).unwrap();
    let names: Vec<String> = (0..3)
        .map(|_| super::backup::pre_restore_dir(dir.path(), at).unwrap().file_name().unwrap().to_string_lossy().to_string())
        .collect();
    assert_eq!(names, ["pre-restore-20261211-153045", "pre-restore-20261211-153045-2", "pre-restore-20261211-153045-3"]);
}

#[test]
fn 备份进行中另一线程持续写库不受影响() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path(), &MemoryKeyStore::default());
    let (s, _) = populate_core(&core);
    big_mail(&core, s.imap);
    let store = core.store.clone();
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let writer = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            let mut writes = 0u64;
            while !stop.load(Ordering::Relaxed) || writes < 20 {
                store.set_setting("writer", &writes.to_string()).unwrap();
                writes += 1;
            }
            writes
        })
    };
    let out = tempfile::tempdir().unwrap();
    let file = out.path().join("并发.freemail-backup");
    let report = create(&core, &file, fast());
    stop.store(true, Ordering::Relaxed);
    let writes = writer.join().unwrap();
    report.unwrap();
    assert!(writes >= 20);
    assert!(inspect(&core, &file, PASSWORD).is_ok());
}

/// 存一封刚收到、带验证码的邮件，返回行号。主题带上编号，各封的指纹不同。
fn arrive(core: &Core, account: i64, uid: &str) -> i64 {
    let account = core.get_account(account).unwrap();
    let message = FetchedMail {
        folder: "INBOX".into(),
        kind: FolderKind::Inbox,
        remote_id: uid.into(),
        subject: format!("新验证码 {uid}"),
        sender: "sender@example.com".into(),
        recipients: vec![],
        received_at: crate::model::now_ms(),
        seen: false,
        body: "你的验证码是 135790".into(),
        html: None,
        complete: true,
        inline_images: vec![],
        attachments: None,
    };
    core.store.save_mail_page(&account, "r-new", "fixture-source", &[message]).unwrap();
    core.store.last_mail_id().unwrap()
}

/// 等着发的投递（规则, 邮件行号）。
fn pending(core: &Core) -> Vec<(i64, Option<i64>)> {
    let mut out: Vec<(i64, Option<i64>)> = core
        .store
        .take_pending_forwards(crate::model::now_ms(), 5, 100)
        .unwrap()
        .iter()
        .map(|p| (p.rule_id, p.mail_id))
        .collect();
    out.sort();
    out
}

#[test]
fn 恢复后不接着发备份时进行到一半的转发且第一次收取只记不发() {
    let source_dir = tempfile::tempdir().unwrap();
    let source = open(source_dir.path(), &MemoryKeyStore::default());
    let (s, _) = populate_core(&source);
    source.store.start_counting_fresh(s.imap).unwrap();
    // populate 里那条等着发的投递，认领成正在发
    let queued = source.store.take_pending_forwards(crate::model::now_ms(), 5, 100).unwrap();
    assert_eq!(queued.len(), 1);
    assert!(source.store.claim_forward(queued[0].rule_id, &queued[0].fingerprint).unwrap());
    // 旧机一轮收取进行到一半：起点记下了，新邮件存下了，还没入队
    let watch = source.forward_watch(s.imap).unwrap();
    let arrived = arrive(&source, s.imap, "uid-2");
    let out = tempfile::tempdir().unwrap();
    let file = out.path().join("换电脑.freemail-backup");
    create(&source, &file, fast()).unwrap();
    // 旧机这一轮在拍完快照以后才结束：三条规则都要发这封新邮件
    source.queue_forwards(s.imap, watch);
    let rules: Vec<i64> = source.forward_rules().unwrap().iter().map(|r| r.id).collect();
    assert_eq!(pending(&source), rules.iter().map(|&r| (r, Some(arrived))).collect::<Vec<_>>(), "旧机照常发");

    let target_dir = tempfile::tempdir().unwrap();
    let keys = MemoryKeyStore::default();
    let target = open(target_dir.path(), &keys);
    restore(&target, &file).unwrap();
    drop(target);
    let target = open(target_dir.path(), &keys);
    assert!(pending(&target).is_empty(), "备份时等着发的、正在发的都不再发");
    assert_eq!(target.store.forward_states_for_test(), [(queued[0].rule_id, "dropped".to_string())], "记录留着，照样去重");
    assert_eq!(target.forward_recover().unwrap(), 0, "没有正在发的，不会记成中断失败");
    assert!(target.forward_rules().unwrap().iter().all(|r| r.last.is_none()), "规则的最近结果不受影响");
    let marks: Vec<(Option<i64>, Option<i64>)> = target.store.with_conn_for_test(|conn| {
        conn.prepare("SELECT forward_mark, viewed_mail_id FROM accounts")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    });
    assert!(marks.iter().all(|m| *m == (None, None)), "收取起点清掉，邮箱都标成没收过：{marks:?}");
    assert_eq!(target.store.forward_watch_begin(s.imap).unwrap(), Some((arrived, false)), "起点从当前最大行号算，第一次收取算积压");

    // 恢复后第一次收取：快照里起点之后的邮件不再算新到的，这一轮新到的也只记指纹
    let watch = target.forward_watch(s.imap).unwrap();
    arrive(&target, s.imap, "uid-3");
    target.queue_forwards(s.imap, watch);
    assert!(pending(&target).is_empty(), "第一次收取不转发");
    target.store.start_counting_fresh(s.imap).unwrap();
    // 之后照常转发
    let watch = target.forward_watch(s.imap).unwrap();
    let later = arrive(&target, s.imap, "uid-4");
    target.queue_forwards(s.imap, watch);
    assert_eq!(pending(&target), rules.iter().map(|&r| (r, Some(later))).collect::<Vec<_>>(), "第二次收取起照常转发");
}
