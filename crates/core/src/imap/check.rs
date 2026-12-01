//! 连接测试：把建立连接的每一步结果整理成给用户看的报告。

use std::time::{Duration, Instant};

use crate::imap::conn::{self, ConnFailure, ConnFailureKind, ImapAuth, ImapEndpoint, Stage};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnTestStep {
    pub stage: Stage,
    pub ok: bool,
    pub elapsed_ms: u64,
    /// 失败时的说明
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnTestReport {
    pub ok: bool,
    pub steps: Vec<ConnTestStep>,
    /// 失败的类别，调用方据此区分"密码不对"和"连不上"
    pub failure: Option<ConnFailureKind>,
    pub error: Option<String>,
    /// 成功时服务器上的文件夹名
    pub folders: Vec<String>,
}

/// 完整走一遍：连接、加密、问候、登录、列出文件夹并打开收件箱，然后登出。
pub async fn run(endpoint: &ImapEndpoint, auth: &ImapAuth) -> ConnTestReport {
    let mut steps = Vec::new();
    let mut last_step_end = Instant::now();

    let connected = conn::connect(endpoint, auth, |stage, elapsed| {
        steps.push(passed(stage, elapsed));
        last_step_end = Instant::now();
    })
    .await;

    let mut session = match connected {
        Ok(session) => session,
        Err(failure) => return failed(steps, failure, last_step_end.elapsed()),
    };

    let started = Instant::now();
    let folders = match conn::list_folders(&mut session).await {
        Ok(folders) => folders,
        Err(failure) => return failed(steps, failure, started.elapsed()),
    };
    steps.push(passed(Stage::List, started.elapsed()));

    // 测试已经完成，登出失败不影响结论
    let _ = tokio::time::timeout(Duration::from_secs(5), session.logout()).await;

    ConnTestReport {
        ok: true,
        steps,
        failure: None,
        error: None,
        folders,
    }
}

/// 只测连接、加密和问候，不登录。保存邮局配置前用它确认服务器地址填对了。
pub async fn run_handshake(endpoint: &ImapEndpoint) -> ConnTestReport {
    let mut steps = Vec::new();
    let mut last_step_end = Instant::now();

    let opened = conn::open(endpoint, |stage, elapsed| {
        steps.push(passed(stage, elapsed));
        last_step_end = Instant::now();
    })
    .await;

    match opened {
        // 连接随 client 一起关闭；没有登录，不需要登出
        Ok(_client) => ConnTestReport {
            ok: true,
            steps,
            failure: None,
            error: None,
            folders: Vec::new(),
        },
        Err(failure) => failed(steps, failure, last_step_end.elapsed()),
    }
}

pub(crate) fn passed(stage: Stage, elapsed: Duration) -> ConnTestStep {
    ConnTestStep {
        stage,
        ok: true,
        elapsed_ms: elapsed.as_millis() as u64,
        detail: None,
    }
}

pub(crate) fn failed(mut steps: Vec<ConnTestStep>, failure: ConnFailure, elapsed: Duration) -> ConnTestReport {
    steps.push(ConnTestStep {
        stage: failure.stage,
        ok: false,
        elapsed_ms: elapsed.as_millis() as u64,
        detail: Some(failure.message.clone()),
    });
    ConnTestReport {
        ok: false,
        steps,
        failure: Some(failure.kind),
        error: Some(failure.message),
        folders: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    use super::*;
    use crate::model::ImapSecurity;

    /// 最小的明文 IMAP 服务器：`accept_password` 决定登录是否成功。
    async fn server(accept_password: bool) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let (read, mut write) = socket.into_split();
            let mut lines = BufReader::new(read).lines();
            write.write_all(b"* OK ready\r\n").await.unwrap();
            while let Ok(Some(line)) = lines.next_line().await {
                let (tag, command) = line.split_once(' ').unwrap();
                let reply = if command.starts_with("LOGIN") && !accept_password {
                    format!("{tag} NO bad password\r\n")
                } else if command.starts_with("CAPABILITY") {
                    format!("* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n")
                } else if command.starts_with("LIST") {
                    format!("* LIST () \"/\" \"INBOX\"\r\n* LIST () \"/\" \"Sent\"\r\n{tag} OK\r\n")
                } else if command.starts_with("EXAMINE") {
                    format!("* 0 EXISTS\r\n{tag} OK [READ-ONLY]\r\n")
                } else {
                    format!("{tag} OK\r\n")
                };
                if write.write_all(reply.as_bytes()).await.is_err() {
                    break;
                }
            }
        });
        port
    }

    fn target(port: u16) -> (ImapEndpoint, ImapAuth) {
        (
            ImapEndpoint {
                host: "127.0.0.1".into(),
                port,
                security: ImapSecurity::None,
                accept_invalid_certs: false,
            },
            ImapAuth::Password {
                user: "u".into(),
                password: "p".into(),
            },
        )
    }

    #[tokio::test]
    async fn 全部通过时列出每一步和文件夹() {
        let (endpoint, auth) = target(server(true).await);
        let report = run(&endpoint, &auth).await;

        assert!(report.ok, "{report:?}");
        let stages: Vec<_> = report.steps.iter().map(|s| s.stage).collect();
        assert_eq!(
            stages,
            vec![Stage::Connect, Stage::Greeting, Stage::Login, Stage::List]
        );
        assert!(report.steps.iter().all(|s| s.ok && s.detail.is_none()));
        assert_eq!(report.folders, vec!["INBOX", "Sent"]);
        assert_eq!((report.failure, report.error), (None, None));
    }

    #[tokio::test]
    async fn 握手测试不需要账号也不会登录() {
        let (endpoint, _) = target(server(false).await);
        let report = run_handshake(&endpoint).await;

        assert!(report.ok, "{report:?}");
        let stages: Vec<_> = report.steps.iter().map(|s| s.stage).collect();
        assert_eq!(stages, vec![Stage::Connect, Stage::Greeting]);
    }

    #[tokio::test]
    async fn 握手测试连不上时报告失败的那一步() {
        let port = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
        let (endpoint, _) = target(port);
        let report = run_handshake(&endpoint).await;

        assert!(!report.ok);
        assert_eq!(report.failure, Some(ConnFailureKind::Network));
        assert_eq!(report.steps.last().unwrap().stage, Stage::Connect);
    }

    #[tokio::test]
    async fn 失败时最后一步标为未通过并给出原因() {
        let (endpoint, auth) = target(server(false).await);
        let report = run(&endpoint, &auth).await;

        assert!(!report.ok);
        assert_eq!(report.failure, Some(ConnFailureKind::Auth));
        let last = report.steps.last().unwrap();
        assert_eq!((last.stage, last.ok), (Stage::Login, false));
        assert!(last.detail.as_deref().unwrap().contains("登录被拒绝"));
        assert!(!last.detail.as_deref().unwrap().contains("bad password"));
        // 之前的步骤仍然显示为通过
        assert!(report.steps[..report.steps.len() - 1].iter().all(|s| s.ok));
        assert!(report.folders.is_empty());
    }
}
