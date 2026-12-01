//! SMTP 会话：配置探测只握手；单封投递另走 submission。

pub(crate) mod submission;

use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use crate::imap::check::{ConnTestReport, failed, passed};
use crate::imap::conn::{
    BoxStream, ConnFailure, ConnFailureKind, Stage, connect_tcp, handshake, within,
};
use crate::model::{ImapSecurity, SmtpEndpoint, clean_server_host};

const REPLY_TIMEOUT: Duration = Duration::from_secs(10);
const EHLO: &[u8] = b"EHLO freemail.invalid\r\n";
type Peer = BufReader<BoxStream>;

#[derive(Default, Debug)]
struct SmtpReply {
    code: u16,
    starttls: bool,
    utf8: bool,
    auth: Vec<String>,
}

impl SmtpReply {
    fn expect(self, codes: &[u16], stage: Stage) -> Result<Self, ConnFailure> {
        if codes.contains(&self.code) {
            return Ok(self);
        }
        let kind = if stage == Stage::Login && matches!(self.code, 530 | 534 | 535) {
            ConnFailureKind::Auth
        } else {
            ConnFailureKind::Protocol
        };
        Err(ConnFailure::new(
            stage,
            kind,
            format!("SMTP 返回 {}，未接受此操作", self.code),
        ))
    }
}

/// 验证同码多行应答；只解析能力名，不在错误中返回挑战、地址或服务端自由文本。
async fn reply(peer: &mut Peer, stage: Stage) -> Result<SmtpReply, ConnFailure> {
    let invalid = |message| ConnFailure::new(stage, ConnFailureKind::Protocol, message);
    let mut line = Vec::with_capacity(512);
    let mut result = SmtpReply::default();
    for index in 0..64 {
        line.clear();
        let len = (&mut *peer)
            .take(512)
            .read_until(b'\n', &mut line)
            .await
            .map_err(|e| {
                ConnFailure::new(
                    stage,
                    ConnFailureKind::Network,
                    format!("读取 SMTP 回复失败：{e}"),
                )
            })?;
        if len == 0 {
            return Err(invalid("服务器在 SMTP 回复完成前断开连接"));
        }
        let line = line
            .strip_suffix(b"\r\n")
            .ok_or_else(|| invalid("SMTP 回复行过长或缺少行结束符"))?;
        if line.len() < 3 || !line[..3].iter().all(u8::is_ascii_digit) {
            return Err(invalid(
                "对端未返回有效的 SMTP 状态码，请核对发信服务器与端口",
            ));
        }
        let code = u16::from(line[0] - b'0') * 100
            + u16::from(line[1] - b'0') * 10
            + u16::from(line[2] - b'0');
        if index > 0 && code != result.code {
            return Err(invalid("SMTP 多行回复的状态码不一致"));
        }
        result.code = code;
        let more = match line.get(3) {
            Some(b'-') => true,
            Some(b' ') | None => false,
            _ => return Err(invalid("SMTP 回复格式不正确")),
        };
        // EHLO 的第一行是服务器标识，不是能力声明；不在描述文字中做子串匹配。
        if code == 250
            && index > 0
            && let Some(bytes) = line.get(4..)
        {
            let ext = String::from_utf8_lossy(bytes).to_ascii_uppercase();
            match ext.as_str() {
                "STARTTLS" => result.starttls = true,
                "SMTPUTF8" => result.utf8 = true,
                _ => {
                    if let Some(methods) = ext
                        .strip_prefix("AUTH ")
                        .or_else(|| ext.strip_prefix("AUTH="))
                    {
                        result
                            .auth
                            .extend(methods.split_ascii_whitespace().map(str::to_owned));
                    }
                }
            }
        }
        if !more {
            return Ok(result);
        }
    }
    Err(invalid("SMTP 多行回复超过限制"))
}

async fn exchange(
    peer: &mut Peer,
    command: Option<&[u8]>,
    stage: Stage,
) -> Result<SmtpReply, ConnFailure> {
    within(stage, REPLY_TIMEOUT, async {
        if let Some(command) = command {
            peer.write_all(command).await.map_err(|e| {
                ConnFailure::new(
                    stage,
                    ConnFailureKind::Network,
                    format!("写入 SMTP 连接失败：{e}"),
                )
            })?;
            peer.flush().await.map_err(|e| {
                ConnFailure::new(
                    stage,
                    ConnFailureKind::Network,
                    format!("写入 SMTP 连接失败：{e}"),
                )
            })?;
        }
        reply(peer, stage).await
    })
    .await?
}

fn check_endpoint(endpoint: &SmtpEndpoint) -> crate::Result<String> {
    if endpoint.port == 0 {
        return Err(crate::Error::Invalid(
            "SMTP 端口号应在 1 到 65535 之间".into(),
        ));
    }
    clean_server_host(&endpoint.host)
}

async fn open_session(
    host: &str,
    endpoint: &SmtpEndpoint,
    accept_invalid_certs: bool,
    mut success: impl FnMut(Stage),
) -> Result<(Peer, SmtpReply), ConnFailure> {
    let tcp = connect_tcp(host, endpoint.port).await?;
    success(Stage::Connect);
    let stream: BoxStream = if endpoint.security == ImapSecurity::Tls {
        let encrypted = handshake(host, accept_invalid_certs, tcp).await?;
        success(Stage::Tls);
        Box::new(encrypted)
    } else {
        Box::new(tcp)
    };
    let mut peer = BufReader::new(stream);
    exchange(&mut peer, None, Stage::Greeting)
        .await?
        .expect(&[220], Stage::Greeting)?;
    let mut capabilities = exchange(&mut peer, Some(EHLO), Stage::Greeting)
        .await?
        .expect(&[250], Stage::Greeting)?;
    success(Stage::Greeting);
    if endpoint.security == ImapSecurity::StartTls {
        if !capabilities.starttls {
            return Err(ConnFailure::new(
                Stage::Tls,
                ConnFailureKind::Protocol,
                "服务器没有声明支持 STARTTLS，已停止连接",
            ));
        }
        exchange(&mut peer, Some(b"STARTTLS\r\n"), Stage::Tls)
            .await?
            .expect(&[220], Stage::Tls)?;
        if !peer.buffer().is_empty() {
            return Err(ConnFailure::new(
                Stage::Tls,
                ConnFailureKind::Protocol,
                "服务器在开始加密前返回了多余的数据",
            ));
        }
        let encrypted = handshake(host, accept_invalid_certs, peer.into_inner()).await?;
        peer = BufReader::new(Box::new(encrypted));
        // RFC 3207 §4.2：升级后重新 EHLO，不沿用明文阶段的能力或身份。
        capabilities = exchange(&mut peer, Some(EHLO), Stage::Tls)
            .await?
            .expect(&[250], Stage::Tls)?;
        success(Stage::Tls);
    }
    Ok((peer, capabilities))
}

async fn quit(peer: &mut Peer) {
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        peer.write_all(b"QUIT\r\n").await?;
        peer.flush().await
    })
    .await;
}

pub async fn run_handshake(
    endpoint: &SmtpEndpoint,
    accept_invalid_certs: bool,
) -> crate::Result<ConnTestReport> {
    let host = check_endpoint(endpoint)?;
    let mut steps = Vec::new();
    let mut last = Instant::now();
    let success = |stage| {
        steps.push(passed(stage, last.elapsed()));
        last = Instant::now();
    };
    let result = open_session(&host, endpoint, accept_invalid_certs, success).await;
    Ok(match result {
        Ok((mut peer, _)) => {
            quit(&mut peer).await;
            ConnTestReport {
                ok: true,
                steps,
                failure: None,
                error: None,
                folders: vec![],
            }
        }
        Err(failure) => failed(steps, failure, last.elapsed()),
    })
}

#[cfg(test)]
mod tests;
