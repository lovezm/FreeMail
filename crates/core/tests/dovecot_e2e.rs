//! 对着真实的 IMAP 服务器（本地 Dovecot 容器）验证连接代码。
//!
//! 这些测试默认不运行。先启动容器：
//!
//! ```text
//! docker run -d --rm --name freemail-dovecot -e USER_PASSWORD='{PLAIN}password' \
//!   -p 127.0.0.1:31143:31143 -p 127.0.0.1:31993:31993 dovecot/dovecot:latest
//! ```
//!
//! 然后执行 `cargo test -p freemail-core --test dovecot_e2e -- --ignored`。
//! 这个镜像接受任意用户名，密码由上面的 `USER_PASSWORD` 指定，证书是自签名的。

use freemail_core::imap::check;
use freemail_core::imap::conn::{ConnFailureKind, ImapAuth, ImapEndpoint, Stage};
use freemail_core::model::ImapSecurity;

const PLAIN_PORT: u16 = 31143;
const TLS_PORT: u16 = 31993;

fn endpoint(port: u16, security: ImapSecurity, accept_invalid_certs: bool) -> ImapEndpoint {
    ImapEndpoint {
        host: "127.0.0.1".into(),
        port,
        security,
        accept_invalid_certs,
    }
}

fn auth(password: &str) -> ImapAuth {
    ImapAuth::Password {
        user: "e2e-user".into(),
        password: password.into(),
    }
}

#[tokio::test]
#[ignore = "需要本地 Dovecot 容器"]
async fn 加密端口接受自签名证书后完整走通() {
    let report = check::run(&endpoint(TLS_PORT, ImapSecurity::Tls, true), &auth("password")).await;

    assert!(report.ok, "{report:?}");
    let stages: Vec<_> = report.steps.iter().map(|step| step.stage).collect();
    assert_eq!(
        stages,
        vec![Stage::Connect, Stage::Tls, Stage::Greeting, Stage::Login, Stage::List]
    );
    assert!(report.folders.iter().any(|name| name == "INBOX"), "{:?}", report.folders);
}

#[tokio::test]
#[ignore = "需要本地 Dovecot 容器"]
async fn 自签名证书默认被拒绝() {
    let report = check::run(&endpoint(TLS_PORT, ImapSecurity::Tls, false), &auth("password")).await;

    assert!(!report.ok);
    assert_eq!(report.failure, Some(ConnFailureKind::Tls));
    assert_eq!(report.steps.last().unwrap().stage, Stage::Tls);
    let message = report.error.unwrap();
    assert!(message.contains("接受自签名证书"), "{message}");
}

#[tokio::test]
#[ignore = "需要本地 Dovecot 容器"]
async fn 明文端口升级加密后完整走通() {
    let report =
        check::run(&endpoint(PLAIN_PORT, ImapSecurity::StartTls, true), &auth("password")).await;

    assert!(report.ok, "{report:?}");
    let stages: Vec<_> = report.steps.iter().map(|step| step.stage).collect();
    assert_eq!(
        stages,
        vec![Stage::Connect, Stage::Greeting, Stage::Tls, Stage::Login, Stage::List]
    );
}

#[tokio::test]
#[ignore = "需要本地 Dovecot 容器"]
async fn 密码错误被识别为认证失败() {
    let report = check::run(&endpoint(TLS_PORT, ImapSecurity::Tls, true), &auth("wrong")).await;

    assert!(!report.ok);
    assert_eq!(report.failure, Some(ConnFailureKind::Auth));
    assert_eq!(report.steps.last().unwrap().stage, Stage::Login);
}

#[tokio::test]
#[ignore = "需要本地 Dovecot 容器"]
async fn 对加密端口不加密连接时在问候阶段失败() {
    let report = check::run(&endpoint(TLS_PORT, ImapSecurity::None, false), &auth("password")).await;

    assert!(!report.ok);
    assert_eq!(report.steps.last().unwrap().stage, Stage::Greeting);
    assert!(report.error.unwrap().contains("端口或加密方式"));
}
