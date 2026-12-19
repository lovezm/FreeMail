//! 确认本机主密钥就是这份数据库的密钥。
//!
//! 取不到主密钥时，库里已有加密数据就不生成新密钥（见 `Core::open`）。取到了主密钥，还要确认它解得开这份库：
//! 把别处的数据目录整个拷到一台装过 FreeMail 的电脑上时，钥匙串里那把是这台电脑自己的，解不开拷来的数据；
//! 以前的版本在钥匙串里那一条丢了的时候还会悄悄换一把新密钥。照常启动的话，之后写进去的设置、邮件、代理
//! 都用这把密钥，和旧数据各用一把，哪一把找回来都只能解开一半。
//!
//! 办法：`settings` 里存一行用主密钥加密的固定值（校验行）。解得开就照常启动；还没有这一行、解不开或内容不对时：
//! - 库里没有加密数据：照常启动，（重新）写入校验行，没有什么会丢；
//! - 有加密数据：抽查一部分密文，有一个解得开就照常启动并（重新）写入；一个都解不开才拦下。
//!
//! 核对在打开数据库之前、用另一条只读连接做（`check_key_before_open`）：打开时可能要升级结构、留升级前副本、
//! 清掉旧副本，对不上时这些都还没发生，库和副本原样不动。对得上再打开库，需要时写校验行；这时写不进
//! （磁盘满、库只读）也照常启动，下次打开时再写。抽查按库里实际有的表和列来：老版本的库可能还没有代理、
//! 转发规则这几张表，邮件也可能还没有 source_key 这一列。
//!
//! 校验行解不开时也按抽查定，不直接拦：以前的版本取不到密钥会悄悄换一把新的，有些库里已经新旧混杂，
//! 校验行是用新密钥写的。用户找回旧密钥放回钥匙串以后，旧密钥解不开校验行，却解得开早先的数据；
//! 这时拦下的话，新密钥已经被覆盖，只剩丢掉全部数据一条路。真要拦的那种情况（别处的库拷过来）里，
//! 本机密钥一个密文也解不开，抽查照样拦下。

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use super::forward::TARGET_CONTEXT;
use super::mail::{SETTINGS_CONTEXT, body_context, content_context};
use super::proxy::PROXY_CONTEXT;
use super::{MIGRATIONS, Store, open_read_only, sealed_data_exists, sealed_setting_context, secret_context, stored_version};
use crate::model::SecretKind;
use crate::secrets::{Cipher, Sealed};
use crate::{Error, Result};

/// 校验行在 `settings` 表里的名字。以 internal. 开头的是程序自己用的，不是用户设置。
pub(crate) const KEY_CHECK_SETTING: &str = "internal.key-check";
/// 校验行加密前的内容。
const KEY_CHECK_VALUE: &str = "freemail-key-check:1";

/// 抽查时每类取最新、最早各几个：凭据、代理、转发目标、有正文的邮件。收发设置只有一行。
/// 合起来最多 1 + 2×(4 + 2 + 2 + 1) = 19 个，不超过 20。
const SECRETS_EACH_END: i64 = 4;
const PROXIES_EACH_END: i64 = 2;
const RULES_EACH_END: i64 = 2;
const MAILS_EACH_END: i64 = 1;

/// 对得上时的两种情况。对不上直接报 `KeyMismatch`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyCheck {
    /// 校验行解得开：不用再写
    Confirmed,
    /// 库里没有加密数据，或者抽查有一个解得开：打开库以后（重新）写入校验行
    Accepted,
}

fn table_exists(conn: &Connection, table: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1)",
        [table],
        |r| r.get(0),
    )?)
}

fn column_exists(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    Ok(conn.query_row("SELECT EXISTS (SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)", [table, column], |r| r.get(0))?)
}

/// 用 `cipher` 写入（覆盖）校验行。
pub(super) fn write_key_check(conn: &Connection, cipher: &Cipher) -> Result<()> {
    let plain = serde_json::to_vec(KEY_CHECK_VALUE).map_err(|_| Error::Invalid("密钥校验值无法保存".into()))?;
    let sealed = cipher.seal(&sealed_setting_context(KEY_CHECK_SETTING), &plain)?;
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![KEY_CHECK_SETTING, sealed.to_text()],
    )?;
    Ok(())
}

/// 校验行在、用 `cipher` 解得开、内容也对。
fn check_row_matches(conn: &Connection, cipher: &Cipher) -> Result<bool> {
    if !table_exists(conn, "settings")? {
        return Ok(false);
    }
    let text: Option<String> =
        conn.query_row("SELECT value FROM settings WHERE key = ?1", [KEY_CHECK_SETTING], |r| r.get(0)).optional()?;
    let Some(sealed) = text.as_deref().and_then(Sealed::from_text) else { return Ok(false) };
    let Ok(plain) = cipher.open(&sealed_setting_context(KEY_CHECK_SETTING), &sealed) else { return Ok(false) };
    Ok(serde_json::from_slice::<String>(&plain).is_ok_and(|value| value == KEY_CHECK_VALUE))
}

/// 抽查用的密文和各自的关联数据。每类取最新和最早的几个：新旧两把密钥混着的库里，
/// 当前这把可能是后来换的（只解得开最近写的），也可能是找回来的旧的（只解得开最早的）。
/// `has_sealed_data` 计入的每张表这里都抽，所以库里有加密数据时抽到的一定不是空的。
/// 只抽库里有的表：收发设置和邮件第 5 版起才有，代理第 14 版起，转发规则第 17 版起；
/// 邮件的 source_key 第 7 版起才有，之前的正文都按很早的写法算。
fn samples(conn: &Connection) -> Result<Vec<(Vec<u8>, Sealed)>> {
    let mut out = Vec::new();
    if table_exists(conn, "receive_settings")? {
        let settings = conn
            .prepare("SELECT nonce, ciphertext FROM receive_settings")?
            .query_map([], |r| Ok(Sealed { nonce: r.get(0)?, ciphertext: r.get(1)? }))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        out.extend(settings.into_iter().map(|sealed| (SETTINGS_CONTEXT.to_vec(), sealed)));
    }

    if table_exists(conn, "secrets")? {
        let secrets = conn
            .prepare(
                "SELECT account_id, kind, nonce, ciphertext FROM
                   (SELECT * FROM secrets ORDER BY updated_at DESC, account_id DESC, kind DESC LIMIT ?1)
                 UNION
                 SELECT account_id, kind, nonce, ciphertext FROM
                   (SELECT * FROM secrets ORDER BY updated_at, account_id, kind LIMIT ?1)",
            )?
            .query_map([SECRETS_EACH_END], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, Sealed { nonce: r.get(2)?, ciphertext: r.get(3)? }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (account, kind, sealed) in secrets {
            // 种类认不出来的行不抽：表上有约束，正常不会有
            if let Ok(kind) = SecretKind::parse(&kind) {
                out.push((secret_context(account, kind), sealed));
            }
        }
    }

    for (table, nonce, ciphertext, each, context) in [
        ("proxies", "nonce", "ciphertext", PROXIES_EACH_END, PROXY_CONTEXT),
        ("forward_rules", "target_nonce", "target_ciphertext", RULES_EACH_END, TARGET_CONTEXT),
    ] {
        if !table_exists(conn, table)? {
            continue;
        }
        let rows = conn
            .prepare(&format!(
                "SELECT {nonce}, {ciphertext} FROM (SELECT * FROM {table} ORDER BY id DESC LIMIT ?1)
                 UNION
                 SELECT {nonce}, {ciphertext} FROM (SELECT * FROM {table} ORDER BY id LIMIT ?1)"
            ))?
            .query_map([each], |r| Ok(Sealed { nonce: r.get(0)?, ciphertext: r.get(1)? }))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        out.extend(rows.into_iter().map(|sealed| (context.to_vec(), sealed)));
    }

    // 邮件正文：source_key 为空的是很早的版本存下的纯文本，关联数据不一样（见 `open_content`）
    if table_exists(conn, "received_mail")? {
        let source = if column_exists(conn, "received_mail", "source_key")? { "source_key" } else { "NULL" };
        let mails = conn
            .prepare(&format!(
                "SELECT account_id, folder, remote_id, {source}, body_nonce, body_ciphertext FROM
                   (SELECT * FROM received_mail WHERE length(body_ciphertext) > 0 ORDER BY id DESC LIMIT ?1)
                 UNION
                 SELECT account_id, folder, remote_id, {source}, body_nonce, body_ciphertext FROM
                   (SELECT * FROM received_mail WHERE length(body_ciphertext) > 0 ORDER BY id LIMIT ?1)"
            ))?
            .query_map([MAILS_EACH_END], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    Sealed { nonce: r.get(4)?, ciphertext: r.get(5)? },
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (account, folder, remote, source, sealed) in mails {
            let context = match source {
                Some(source) => content_context(account, &folder, &remote, &source),
                None => body_context(account, &folder, &remote),
            };
            out.push((context, sealed));
        }
    }
    Ok(out)
}

/// 判断 `cipher` 对不对得上 `conn` 这份库，规则见模块说明。只读，不写任何东西；对不上时报 `KeyMismatch`。
fn judge(conn: &Connection, cipher: &Cipher) -> Result<KeyCheck> {
    if check_row_matches(conn, cipher)? {
        return Ok(KeyCheck::Confirmed);
    }
    if sealed_data_exists(conn)? && !samples(conn)?.iter().any(|(context, sealed)| cipher.open(context, sealed).is_ok()) {
        return Err(Error::KeyMismatch);
    }
    Ok(KeyCheck::Accepted)
}

/// 打开（必要时升级）数据库之前，另开一条只读连接核对主密钥：对不上时报 `KeyMismatch`，
/// 这时还没有升级、没有留升级前副本、也没有清旧副本。文件不在或是空文件时当作没有加密数据。
/// 库比程序新时不核对，交给打开时报 `SchemaNewer`：这个版本认不全那样的结构。
pub(crate) fn check_key_before_open(path: &Path, cipher: &Cipher) -> Result<KeyCheck> {
    let Some(conn) = open_read_only(path)? else { return Ok(KeyCheck::Accepted) };
    if stored_version(&conn)? > MIGRATIONS.len() {
        return Ok(KeyCheck::Accepted);
    }
    judge(&conn, cipher)
}

impl Store {
    /// 用本机主密钥（重新）写入校验行。`check_key_before_open` 放行、结果是 `Accepted` 时，打开库以后调。
    pub(crate) fn save_key_check(&self) -> Result<()> {
        write_key_check(&self.conn(), &self.cipher)
    }

    /// 测试用：在已经打开的库上照 `check_key_before_open` 的规则核对一遍，放行时需要就写入校验行。
    #[cfg(test)]
    pub(crate) fn verify_key(&self) -> Result<()> {
        let conn = self.conn();
        match judge(&conn, &self.cipher)? {
            KeyCheck::Confirmed => Ok(()),
            KeyCheck::Accepted => write_key_check(&conn, &self.cipher),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rusqlite::Connection;

    use super::*;
    use crate::model::NewAccount;
    use crate::receive::ReceiveSettings;
    use crate::store::backup::create_db_at;
    use crate::store::backup::tests::{key, populate};
    use crate::store::has_sealed_data;

    const HOOK: &str = "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=fixture-hook-key";

    /// 往库里写一类数据
    type Fill = dyn Fn(&Store);

    fn open(dir: &Path, cipher: Cipher) -> Store {
        Store::open(&dir.join("freemail.db"), cipher).unwrap()
    }

    /// 校验行的原文（"随机数.密文"），没有时为空。
    fn check_row(store: &Store) -> Option<String> {
        store.get_setting(KEY_CHECK_SETTING).unwrap()
    }

    /// 一个没有凭据的账号：账号本身不加密，邮件要挂在账号下面。
    fn bare_account(store: &Store, email: &str) -> i64 {
        store.insert_account(&NewAccount::microsoft(email, None), &[]).unwrap()
    }

    fn insert_mail(store: &Store, account: i64, remote: &str, body: &str) {
        store
            .execute_for_test(&format!(
                "INSERT INTO received_mail (account_id, folder, kind, remote_id, subject, sender, received_at, seen,
                   body_nonce, body_ciphertext, round) VALUES ({account}, 'INBOX', 'inbox', '{remote}', 's', 'f', 0, 0, x'', {body}, 'r')"
            ))
            .unwrap();
    }

    #[test]
    fn 有没有加密数据只看凭据收发设置代理转发目标和邮件正文() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("freemail.db");
        assert!(!has_sealed_data(&path).unwrap(), "文件不在");
        std::fs::write(&path, b"").unwrap();
        assert!(!has_sealed_data(&path).unwrap(), "空文件");
        assert!(path.exists() && std::fs::metadata(&path).unwrap().len() == 0, "只读，不往空文件里写东西");
        std::fs::remove_file(&path).unwrap();

        let store = open(dir.path(), key(1));
        store.save_sealed_setting("local-api", &"fixture-api").unwrap();
        store.verify_key().unwrap();
        assert!(check_row(&store).is_some());
        assert!(!has_sealed_data(&path).unwrap(), "本地 API 那一行和校验行都不算");
        let account = bare_account(&store, "a@example.com");
        insert_mail(&store, account, "uid-empty", "x''");
        assert!(!has_sealed_data(&path).unwrap(), "账号本身不加密，正文为空的邮件也不算");
        store.put_secret(account, SecretKind::RefreshToken, "fixture-token").unwrap();
        assert!(has_sealed_data(&path).unwrap(), "有了凭据就算");
        drop(store);

        // 其余几类各自单独也算
        let fill: [(&str, &Fill); 4] = [
            ("收发设置", &|s| drop(s.save_receive_settings(ReceiveSettings::default()).unwrap())),
            ("代理", &|s| {
                s.add_proxies(&["socks5://127.0.0.1:1080".into()], true).unwrap();
            }),
            ("转发目标", &|s| {
                let input = crate::store::forward::tests::input("规则", crate::forward::ForwardScope::All, Some(HOOK));
                s.save_forward_rule(None, &input).unwrap();
            }),
            ("邮件正文", &|s| {
                let account = bare_account(s, "b@example.com");
                insert_mail(s, account, "uid-1", "x'01'");
            }),
        ];
        for (what, fill) in fill {
            let dir = tempfile::tempdir().unwrap();
            let store = open(dir.path(), key(1));
            assert!(!has_sealed_data(&dir.path().join("freemail.db")).unwrap(), "{what}：写入前");
            fill(&store);
            assert!(has_sealed_data(&dir.path().join("freemail.db")).unwrap(), "{what}");
        }
    }

    #[test]
    fn 老版本的库缺表时照样判断() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("freemail.db");
        // 第 4 版还没有邮件、代理、转发规则这几张表
        let conn = create_db_at(&path, 4).unwrap();
        drop(conn);
        assert!(!has_sealed_data(&path).unwrap());
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "INSERT INTO accounts (id, email, provider, auth_kind, created_at, updated_at)
               VALUES (1, 'old@example.com', 'microsoft', 'oauth2', 0, 0);
             INSERT INTO secrets (account_id, kind, nonce, ciphertext, updated_at) VALUES (1, 'refresh_token', x'00', x'00', 0);",
        )
        .unwrap();
        drop(conn);
        assert!(has_sealed_data(&path).unwrap());
        assert_eq!(Connection::open(&path).unwrap().pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)).unwrap(), 4, "不升级");
    }

    #[test]
    fn 还在日志文件里没写回的数据也看得到() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path(), key(1));
        let account = bare_account(&store, "a@example.com");
        store.put_secret(account, SecretKind::Password, "fixture-password").unwrap();
        // 程序还开着（或者上次没正常退出）：数据在 -wal 里，主文件里还没有。只拷主文件和 -wal，不拷 -shm
        let copy = tempfile::tempdir().unwrap();
        for name in ["freemail.db", "freemail.db-wal"] {
            std::fs::copy(dir.path().join(name), copy.path().join(name)).unwrap();
        }
        assert!(has_sealed_data(&copy.path().join("freemail.db")).unwrap(), "读得到 -wal 里的数据");
        let main_only = tempfile::tempdir().unwrap();
        std::fs::copy(dir.path().join("freemail.db"), main_only.path().join("freemail.db")).unwrap();
        assert!(!has_sealed_data(&main_only.path().join("freemail.db")).unwrap(), "主文件里确实还没有，上面看到的是 -wal 里的");
        assert!(has_sealed_data(&dir.path().join("freemail.db")).unwrap(), "程序开着时另开只读连接也看得到");
    }

    #[test]
    fn 校验行解得开就放行解不开且有数据时一个都解不开才拦下() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path(), key(1));
        store.verify_key().unwrap();
        let first = check_row(&store).expect("空库也写入校验行");
        store.verify_key().unwrap();
        assert_eq!(check_row(&store), Some(first.clone()), "解得开时不重写");
        drop(store);

        // 库里没有加密数据：换一把密钥也放行，用新密钥重写校验行
        let store = open(dir.path(), key(2));
        store.verify_key().unwrap();
        let second = check_row(&store).unwrap();
        assert_ne!(second, first);
        assert_eq!(store.sealed_setting::<String>(KEY_CHECK_SETTING).unwrap().as_deref(), Some(KEY_CHECK_VALUE));
        let s = populate(&store);
        drop(store);

        // 有加密数据：别的密钥解不开校验行，抽查也一个都解不开，拦下且什么都不改
        let other = open(dir.path(), key(3));
        assert!(matches!(other.verify_key(), Err(Error::KeyMismatch)));
        assert_eq!(check_row(&other), Some(second.clone()), "拦下时不动校验行");
        drop(other);

        // 没有校验行（老版本升级上来）、数据解得开：写入
        let store = open(dir.path(), key(2));
        store.execute_for_test(&format!("DELETE FROM settings WHERE key = '{KEY_CHECK_SETTING}'")).unwrap();
        store.verify_key().unwrap();
        assert!(check_row(&store).is_some(), "抽查解得开就写入校验行");
        assert_eq!(store.get_secret(s.imap, SecretKind::Password).unwrap().as_deref(), Some(crate::store::backup::tests::PASSWORD_PLAIN));
        store.execute_for_test(&format!("DELETE FROM settings WHERE key = '{KEY_CHECK_SETTING}'")).unwrap();
        drop(store);

        // 没有校验行、一个都解不开：拦下，也不写校验行
        let other = open(dir.path(), key(3));
        assert!(matches!(other.verify_key(), Err(Error::KeyMismatch)));
        assert_eq!(check_row(&other), None);
        drop(other);

        // 校验行坏了（内容被改过）也按抽查定
        let store = open(dir.path(), key(2));
        store.set_setting(KEY_CHECK_SETTING, "not-a-sealed-value").unwrap();
        store.verify_key().unwrap();
        assert_eq!(store.sealed_setting::<String>(KEY_CHECK_SETTING).unwrap().as_deref(), Some(KEY_CHECK_VALUE), "重写成解得开的");
    }

    #[test]
    fn 每一类加密数据单独存在时都能证明密钥对得上() {
        let fills: [(&str, &Fill); 5] = [
            ("凭据", &|s| {
                let id = bare_account(s, "a@example.com");
                s.put_secret(id, SecretKind::Password, "fixture-password").unwrap();
            }),
            ("收发设置", &|s| drop(s.save_receive_settings(ReceiveSettings::default()).unwrap())),
            ("代理", &|s| {
                s.add_proxies(&["socks5://127.0.0.1:1080".into()], true).unwrap();
            }),
            ("转发目标", &|s| {
                let input = crate::store::forward::tests::input("规则", crate::forward::ForwardScope::All, Some(HOOK));
                s.save_forward_rule(None, &input).unwrap();
            }),
            ("邮件正文", &|s| {
                // populate 写的那封邮件正文是新版本的写法，再写一封很早版本的纯文本正文（source_key 为空）
                let id = bare_account(s, "b@example.com");
                let sealed = s.cipher.seal(&body_context(id, "INBOX", "uid-9"), b"old body").unwrap();
                s.conn()
                    .execute(
                        "INSERT INTO received_mail (account_id, folder, kind, remote_id, subject, sender, received_at, seen,
                           body_nonce, body_ciphertext, round) VALUES (?1, 'INBOX', 'inbox', 'uid-9', 's', 'f', 0, 0, ?2, ?3, 'r')",
                        params![id, sealed.nonce, sealed.ciphertext],
                    )
                    .unwrap();
            }),
        ];
        for (what, fill) in fills {
            let dir = tempfile::tempdir().unwrap();
            let store = open(dir.path(), key(1));
            fill(&store);
            assert!(sealed_data_exists(&store.conn()).unwrap(), "{what}");
            assert_eq!(samples(&store.conn()).unwrap().len(), 1, "{what}：抽到一个");
            store.verify_key().unwrap();
            drop(store);
            let other = open(dir.path(), key(2));
            assert!(matches!(other.verify_key(), Err(Error::KeyMismatch)), "{what}：换一把密钥拦下");
        }
        // 新版本写法的邮件正文（带 source_key）
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path(), key(1));
        populate(&store);
        for table in ["secrets", "receive_settings", "proxies", "forward_rules"] {
            store.execute_for_test(&format!("DELETE FROM {table}")).unwrap();
        }
        let only_mail = samples(&store.conn()).unwrap();
        assert_eq!(only_mail.len(), 1);
        assert!(store.cipher.open(&only_mail[0].0, &only_mail[0].1).is_ok(), "按 source_key 算对了关联数据");
    }

    #[test]
    fn 新旧混杂的库当前密钥解得开最新或最早的数据就放行() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path(), key(2));
        let ids: Vec<i64> = (0..12)
            .map(|i| {
                let id = bare_account(&store, &format!("user{i}@example.com"));
                store.put_secret(id, SecretKind::Password, "fixture-password").unwrap();
                id
            })
            .collect();
        // 前 8 个是以前那把密钥（key 1）写的；后来那把（key 2）只写了最近的 4 个
        for (n, id) in ids.iter().enumerate() {
            let cipher = if n < 8 { key(1) } else { key(2) };
            let sealed = cipher.seal(&secret_context(*id, SecretKind::Password), b"fixture-password").unwrap();
            store
                .conn()
                .execute(
                    "UPDATE secrets SET nonce = ?2, ciphertext = ?3, updated_at = ?4 WHERE account_id = ?1",
                    params![id, sealed.nonce, sealed.ciphertext, 1000 + n as i64],
                )
                .unwrap();
        }
        drop(store);
        for (cipher, what) in [(key(2), "当前是后来换的那把：最近的解得开"), (key(1), "找回了以前那把：最早的解得开")] {
            let store = open(dir.path(), cipher);
            store.verify_key().unwrap_or_else(|e| panic!("{what}：{e:?}"));
            assert!(check_row(&store).is_some(), "{what}");
            store.execute_for_test(&format!("DELETE FROM settings WHERE key = '{KEY_CHECK_SETTING}'")).unwrap();
        }
        // 校验行是后来那把写的、用户又找回了以前那把：校验行解不开，抽查放行，校验行改用找回的这把重写
        let store = open(dir.path(), key(2));
        store.verify_key().unwrap();
        drop(store);
        let store = open(dir.path(), key(1));
        store.verify_key().unwrap();
        assert_eq!(store.sealed_setting::<String>(KEY_CHECK_SETTING).unwrap().as_deref(), Some(KEY_CHECK_VALUE));
        drop(store);
        let stranger = open(dir.path(), key(3));
        assert!(matches!(stranger.verify_key(), Err(Error::KeyMismatch)), "两把都不是：拦下");
    }

    #[test]
    fn 抽查最多二十个且每类都抽到() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path(), key(1));
        populate(&store);
        for i in 0..30 {
            let id = bare_account(&store, &format!("many{i}@example.com"));
            store.put_secret(id, SecretKind::Password, "fixture-password").unwrap();
            insert_mail(&store, id, &format!("uid-{i}"), "x'01'");
        }
        let urls: Vec<String> = (0..30).map(|i| format!("socks5://127.0.0.1:{}", 2000 + i)).collect();
        store.add_proxies(&urls, true).unwrap();
        for i in 0..30 {
            let input = crate::store::forward::tests::input(&format!("规则{i}"), crate::forward::ForwardScope::All, Some(HOOK));
            store.save_forward_rule(None, &input).unwrap();
        }
        let picked = samples(&store.conn()).unwrap();
        assert_eq!(picked.len(), 19, "1 + 2×(4 + 2 + 2 + 1)");
        assert!(picked.len() <= 20);
        let count = |prefix: &[u8]| picked.iter().filter(|(context, _)| context.starts_with(prefix)).count();
        assert_eq!(count(SETTINGS_CONTEXT), 1);
        assert_eq!(count(PROXY_CONTEXT), 4);
        assert_eq!(count(TARGET_CONTEXT), 4);
        assert_eq!(count(b"mail-"), 2);
        assert_eq!(picked.len() - 1 - 4 - 4 - 2, 8, "凭据两头各 4 个");
        // 最早那条（populate 写的）和最新那条都在里面
        assert!(picked.iter().any(|(context, _)| context == &secret_context(1, SecretKind::RefreshToken)));
    }

    /// 只用前 `version` 个升级脚本建库，写一个账号和一项用 `cipher` 加密的凭据。
    fn old_db(path: &Path, version: usize, cipher: &Cipher) {
        let conn = create_db_at(path, version).unwrap();
        conn.execute(
            "INSERT INTO accounts (id, email, provider, auth_kind, created_at, updated_at) VALUES (1, 'old@example.com', 'microsoft', 'oauth2', 0, 0)",
            [],
        )
        .unwrap();
        let sealed = cipher.seal(&secret_context(1, SecretKind::RefreshToken), b"fixture-token").unwrap();
        conn.execute(
            "INSERT INTO secrets (account_id, kind, nonce, ciphertext, updated_at) VALUES (1, 'refresh_token', ?1, ?2, 0)",
            params![sealed.nonce, sealed.ciphertext],
        )
        .unwrap();
    }

    fn version_of(path: &Path) -> i64 {
        Connection::open(path).unwrap().pragma_query_value(None, "user_version", |r| r.get(0)).unwrap()
    }

    #[test]
    fn 打开之前核对兼容各版本的老结构且不改动库() {
        // 第 1 版只有凭据；第 5 版起有邮件和收发设置，第 7 版起邮件有 source_key，第 14 版起有代理，第 17 版起有转发规则
        for version in [1, 4, 6, 13, 16, 20, MIGRATIONS.len()] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("freemail.db");
            old_db(&path, version, &key(1));
            let before = std::fs::read(&path).unwrap();
            assert_eq!(check_key_before_open(&path, &key(1)).unwrap(), KeyCheck::Accepted, "第 {version} 版：抽查解得开");
            assert!(matches!(check_key_before_open(&path, &key(2)), Err(Error::KeyMismatch)), "第 {version} 版：别的密钥拦下");
            assert_eq!(version_of(&path), version as i64, "第 {version} 版：不升级");
            assert_eq!(std::fs::read(&path).unwrap(), before, "第 {version} 版：库文件不变");
        }
        // 第 6 版的库只有很早写法的邮件正文（还没有 source_key 这一列）
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("freemail.db");
        old_db(&path, 6, &key(1));
        let conn = Connection::open(&path).unwrap();
        conn.execute("DELETE FROM secrets", []).unwrap();
        let body = key(1).seal(&body_context(1, "INBOX", "uid-1"), b"old body").unwrap();
        conn.execute(
            "INSERT INTO received_mail (account_id, folder, kind, remote_id, subject, sender, received_at, seen, body_nonce, body_ciphertext, round)
             VALUES (1, 'INBOX', 'inbox', 'uid-1', 's', 'f', 0, 0, ?1, ?2, 'r')",
            params![body.nonce, body.ciphertext],
        )
        .unwrap();
        drop(conn);
        assert!(has_sealed_data(&path).unwrap());
        assert_eq!(check_key_before_open(&path, &key(1)).unwrap(), KeyCheck::Accepted);
        assert!(matches!(check_key_before_open(&path, &key(2)), Err(Error::KeyMismatch)));
        // 文件不在、空文件：当作没有加密数据
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(check_key_before_open(&empty.path().join("freemail.db"), &key(1)).unwrap(), KeyCheck::Accepted);
        std::fs::write(empty.path().join("freemail.db"), b"").unwrap();
        assert_eq!(check_key_before_open(&empty.path().join("freemail.db"), &key(1)).unwrap(), KeyCheck::Accepted);
    }

    #[test]
    fn 打开之前核对时校验行解得开就不用再写() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("freemail.db");
        let store = open(dir.path(), key(1));
        populate(&store);
        drop(store);
        assert_eq!(check_key_before_open(&path, &key(1)).unwrap(), KeyCheck::Confirmed);
        // 库比程序新：不按认不全的结构抽查，交给打开时报版本
        Connection::open(&path).unwrap().pragma_update(None, "user_version", 999).unwrap();
        assert_eq!(check_key_before_open(&path, &key(2)).unwrap(), KeyCheck::Accepted);
    }

    #[test]
    fn 校验行解得开但内容不对时按抽查定() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path(), key(1));
        populate(&store);
        store.save_sealed_setting(KEY_CHECK_SETTING, &"something-else").unwrap();
        assert!(!check_row_matches(&store.conn(), &key(1)).unwrap(), "解得开，但不是那个固定值");
        store.verify_key().unwrap();
        assert!(check_row_matches(&store.conn(), &key(1)).unwrap(), "抽查放行后重写成固定值");
        drop(store);

        // 本机密钥写的、内容不对的校验行不能当作对得上：库里的数据用的是另一把，抽查一个都解不开就拦下
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path(), key(1));
        let id = bare_account(&store, "a@example.com");
        let sealed = key(2).seal(&secret_context(id, SecretKind::Password), b"fixture-password").unwrap();
        store
            .conn()
            .execute(
                "INSERT INTO secrets (account_id, kind, nonce, ciphertext, updated_at) VALUES (?1, 'password', ?2, ?3, 0)",
                params![id, sealed.nonce, sealed.ciphertext],
            )
            .unwrap();
        store.save_sealed_setting(KEY_CHECK_SETTING, &"something-else").unwrap();
        assert!(matches!(store.verify_key(), Err(Error::KeyMismatch)));
    }
}
