//! 对着真实的 IMAP 服务器验证"邮局 + 二段式导入 + 登录验证"这条完整的线。
//!
//! 这些测试默认不运行。
//!
//! 第一组用本地 Dovecot 容器（启动方式见 `dovecot_e2e.rs` 开头的说明）：
//!
//! ```text
//! cargo test -p freemail-core --test import_e2e -- --ignored dovecot
//! ```
//!
//! 第二组连接任意一台真实服务器，地址和账号通过环境变量给出，不写进代码：
//!
//! ```text
//! FREEMAIL_E2E_HOST=mail.example.com FREEMAIL_E2E_PORT=993 \
//! FREEMAIL_E2E_USER=someone@example.com FREEMAIL_E2E_PASSWORD=... \
//! FREEMAIL_E2E_ACCEPT_INVALID_CERTS=1 \
//! cargo test -p freemail-core --test import_e2e -- --ignored real_server --nocapture
//! ```

use freemail_core::imap::check;
use freemail_core::imap::conn::{ImapAuth, ImapEndpoint};
use freemail_core::model::{AccountState, Channel, ImapSecurity, MailServerInput, domain_of};
use freemail_core::secrets::MemoryKeyStore;
use freemail_core::service::{Core, ImportOptions};

/// 在临时目录里打开一个全新的数据库。
fn fresh_core(name: &str) -> (Core, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("freemail-e2e-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let core = Core::open(&dir, &MemoryKeyStore::default()).unwrap();
    (core, dir)
}

fn dovecot_server(domains: &[&str]) -> MailServerInput {
    MailServerInput {
        smtp: None,
        id: None,
        name: "本地 Dovecot".into(),
        host: "127.0.0.1".into(),
        port: 31993,
        security: ImapSecurity::Tls,
        // 容器用的是自签名证书
        accept_invalid_certs: true,
        domains: domains.iter().map(|d| d.to_string()).collect(),
    }
}

async fn probe_all(core: &Core, ids: Vec<i64>) -> Vec<(String, AccountState, Option<String>)> {
    let mut results = Vec::new();
    core.probe_many(ids, 4, &std::sync::atomic::AtomicBool::new(false), |report| {
        results.push((report.email, report.outcome.state, report.outcome.error));
    })
    .await;
    results.sort_by(|a, b| a.0.cmp(&b.0));
    results
}

#[tokio::test]
#[ignore = "需要本地 Dovecot 容器"]
async fn dovecot_按域名自动匹配邮局并登录成功() {
    let (core, dir) = fresh_core("auto");
    let (server, _) = core.save_server(&dovecot_server(&["corp.test"])).unwrap();

    // 保存前先测一下连通性：不需要账号
    let handshake = core.test_server(&dovecot_server(&[])).await.unwrap();
    assert!(handshake.ok, "{handshake:?}");

    let text = "alice@corp.test----password\n\
                bob@corp.test----password\n\
                mallory@corp.test----wrong-password\n\
                carol@other.test----password";
    let auto = ImportOptions::default();

    let preview = core.import_preview(text, &auto).unwrap();
    assert_eq!(preview.valid, 3);
    assert_eq!(preview.servers[0].server_id, Some(server.id));
    assert_eq!(preview.unmatched[0].domain, "other.test");

    let inserted = core.import_insert(text, &auto).unwrap();
    assert_eq!((inserted.added.len(), inserted.unmatched), (3, 1));

    let results = probe_all(&core, inserted.added).await;
    assert_eq!(results[0].0, "alice@corp.test");
    assert_eq!(results[0].1, AccountState::Ok, "{:?}", results[0].2);
    assert_eq!(results[1].1, AccountState::Ok, "{:?}", results[1].2);
    // 密码不对的那个：要求重新填写，并带着服务器的原话
    assert_eq!(results[2].0, "mallory@corp.test");
    assert_eq!(results[2].1, AccountState::AuthRequired);
    assert!(results[2].2.as_deref().unwrap().contains("登录被拒绝"), "{:?}", results[2].2);

    let accounts = core.list_accounts().unwrap();
    assert!(accounts.iter().all(|a| a.channel == Some(Channel::Imap) && a.server_id == Some(server.id)));

    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
#[ignore = "需要本地 Dovecot 容器"]
async fn dovecot_手动指定邮局导入别的域名() {
    let (core, dir) = fresh_core("manual");
    let (server, _) = core.save_server(&dovecot_server(&[])).unwrap();
    let group = core.create_group("手动导入").unwrap();
    let manual = ImportOptions {
        server_id: Some(server.id),
        group_id: Some(group.id),
    };

    // 两个不同的域名共用同一个邮局
    let text = "dave@one.test----password\nerin@two.test----password";
    assert!(core.import_preview(text, &ImportOptions::default()).unwrap().valid == 0);

    let inserted = core.import_insert(text, &manual).unwrap();
    assert_eq!(inserted.added.len(), 2);
    let results = probe_all(&core, inserted.added.clone()).await;
    assert!(results.iter().all(|(_, state, _)| *state == AccountState::Ok), "{results:?}");
    assert!(core.list_accounts().unwrap().iter().all(|a| a.group_id == Some(group.id)));

    // 导出再导入：格式可以原样往返
    let exported = core.export(Some(&inserted.added)).unwrap();
    assert_eq!(exported.text, "dave@one.test----password\nerin@two.test----password\n");

    // 改了邮局的端口（改成一个连不上的）：两个账号都需要重新验证，并且会失败
    let mut broken = dovecot_server(&[]);
    broken.id = Some(server.id);
    broken.port = 1;
    let (_, affected) = core.save_server(&broken).unwrap();
    assert_eq!(affected.len(), 2);
    let results = probe_all(&core, affected).await;
    assert!(results.iter().all(|(_, state, _)| *state == AccountState::Error), "{results:?}");

    std::fs::remove_dir_all(dir).unwrap();
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("请设置环境变量 {name}"))
}

/// 连接环境变量指定的真实服务器，完整走一遍，并把服务器的情况打印出来。
#[tokio::test]
#[ignore = "需要通过环境变量提供真实服务器和账号"]
async fn real_server_连接登录并经由邮局导入() {
    let host = env("FREEMAIL_E2E_HOST");
    let port: u16 = std::env::var("FREEMAIL_E2E_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(993);
    let user = env("FREEMAIL_E2E_USER");
    let password = env("FREEMAIL_E2E_PASSWORD");
    let accept_invalid_certs = std::env::var("FREEMAIL_E2E_ACCEPT_INVALID_CERTS").is_ok_and(|v| v == "1");

    let endpoint = ImapEndpoint {
        host: host.clone(),
        port,
        security: ImapSecurity::Tls,
        accept_invalid_certs,
    };

    // 1. 直接做连接测试，看每一步的结果和服务器上的文件夹
    let report = check::run(
        &endpoint,
        &ImapAuth::Password {
            user: user.clone(),
            password: password.clone(),
        },
    )
    .await;
    for step in &report.steps {
        println!(
            "{:?}: {} ({} 毫秒){}",
            step.stage,
            if step.ok { "通过" } else { "失败" },
            step.elapsed_ms,
            step.detail.as_deref().map(|d| format!(" - {d}")).unwrap_or_default()
        );
    }
    println!("文件夹: {:?}", report.folders);
    assert!(report.ok, "连接测试失败：{:?}", report.error);

    // 2. 走产品里的真实路径：添加邮局并挂上域名，用二段式导入，自动匹配后登录验证
    let (core, dir) = fresh_core("real");
    let domain = domain_of(&user).expect("用户名应当是完整的邮箱地址");
    let (server, _) = core
        .save_server(&MailServerInput {
            smtp: None,
            id: None,
            name: "真实服务器".into(),
            host,
            port,
            security: ImapSecurity::Tls,
            accept_invalid_certs,
            domains: vec![domain.clone()],
        })
        .unwrap();

    let text = format!("{user}----{password}");
    let preview = core.import_preview(&text, &ImportOptions::default()).unwrap();
    assert_eq!(preview.valid, 1);
    assert_eq!(preview.servers[0].server_id, Some(server.id));

    let inserted = core.import_insert(&text, &ImportOptions::default()).unwrap();
    let results = probe_all(&core, inserted.added).await;
    println!("导入后验证: {} -> {:?} {:?}", results[0].0, results[0].1, results[0].2);
    assert_eq!(results[0].1, AccountState::Ok, "{:?}", results[0].2);

    std::fs::remove_dir_all(dir).unwrap();
}
