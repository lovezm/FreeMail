//! 单封、单收件人提交。不追发、不切换通道重试；只有 DATA 末端 250 才代表邮局已受理。
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use lettre::{Address, Message, message::SinglePart};
use tokio::{io::AsyncWriteExt, time::timeout};

use super::{Peer, SmtpReply, check_endpoint, exchange, open_session, quit, reply};
use crate::{
    Error, Result,
    imap::conn::{ImapAuth, Stage, direct_loopback},
    model::{ImapSecurity, SmtpEndpoint},
};

const MAX_BODY: usize = 1024 * 1024;

fn address(raw: &str) -> Result<Address> {
    let bad = || Error::Invalid("请填写单个完整邮箱地址，不要包含姓名、分隔符或换行".into());
    if raw.len() > 254
        || raw
            .chars()
            .any(|c| c.is_control() || matches!(c, '<' | '>' | ',' | ';'))
    {
        return Err(bad());
    }
    raw.trim().parse().map_err(|_| bad())
}

pub fn draft(from: &str, to: &str, subject: &str, body: &str) -> Result<Message> {
    let from = address(from)?;
    let to = address(to)?;
    if subject.len() > 900 || subject.chars().any(char::is_control) {
        return Err(Error::Invalid(
            "主题请控制在 900 字节内，不要包含换行或控制字符".into(),
        ));
    }
    if body.len() > MAX_BODY || body.contains('\0') {
        return Err(Error::Invalid("邮件正文仅支持 1 MiB 以内的纯文本".into()));
    }
    if subject.trim().is_empty() && body.trim().is_empty() {
        return Err(Error::Invalid("请填写邮件主题或正文".into()));
    }
    // 先统一行尾，避免撰写内容中的孤立 CR 干扰 SMTP 分行。
    let body = body
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "\r\n");
    Message::builder()
        .from(from.into())
        .to(to.into())
        .subject(subject)
        .message_id(None)
        .singlepart(SinglePart::plain(body))
        .map_err(|_| Error::Invalid("邮件格式不正确，请检查地址和主题".into()))
}

async fn expect(peer: &mut Peer, wire: &[u8], accepted: &[u16], stage: Stage) -> Result<()> {
    exchange(peer, Some(wire), stage)
        .await?
        .expect(accepted, stage)?;
    Ok(())
}

async fn authenticate(peer: &mut Peer, caps: &SmtpReply, auth: &ImapAuth) -> Result<()> {
    let supported = |name| caps.auth.iter().any(|m| m == name);
    let step = |v: String| format!("{}\r\n", STANDARD.encode(v));
    let (mechanism, responses) = match auth {
        ImapAuth::Password { user, password }
            if supported("PLAIN") && !user.contains('\0') && !password.contains('\0') =>
        {
            ("PLAIN", vec![step(format!("\0{user}\0{password}"))])
        }
        ImapAuth::Password { user, password } if supported("LOGIN") => {
            ("LOGIN", vec![step(user.clone()), step(password.clone())])
        }
        ImapAuth::XOAuth2 { user, access_token }
            if supported("XOAUTH2")
                && !user
                    .chars()
                    .chain(access_token.chars())
                    .any(char::is_control) =>
        {
            (
                "XOAUTH2",
                vec![step(format!(
                    "user={user}\x01auth=Bearer {access_token}\x01\x01"
                ))],
            )
        }
        _ => {
            return Err(Error::Auth(
                "SMTP 服务器未提供与账号匹配的登录方式，请检查 SMTP 授权与服务器设置".into(),
            ));
        }
    };
    expect(
        peer,
        format!("AUTH {mechanism}\r\n").as_bytes(),
        &[334],
        Stage::Login,
    )
    .await?;
    for (i, response) in responses.iter().enumerate() {
        let code = if i + 1 == responses.len() { 235 } else { 334 };
        expect(peer, response.as_bytes(), &[code], Stage::Login).await?;
    }
    Ok(())
}

/// RFC 5321 §4.5.2：行首点号加倍，再写入唯一的 DATA 终止符。
fn data_bytes(message: &Message) -> Vec<u8> {
    let raw = message.formatted();
    let mut wire = Vec::with_capacity(raw.len() + 8);
    for line in raw.split_inclusive(|&b| b == b'\n') {
        if line.starts_with(b".") {
            wire.push(b'.');
        }
        wire.extend_from_slice(line);
    }
    if !wire.ends_with(b"\r\n") {
        wire.extend_from_slice(b"\r\n");
    }
    wire.extend_from_slice(b".\r\n");
    wire
}

pub async fn submit(
    endpoint: &SmtpEndpoint,
    accept_invalid_certs: bool,
    auth: &ImapAuth,
    draft: &Message,
) -> Result<()> {
    let host = check_endpoint(endpoint)?;
    if endpoint.security == ImapSecurity::None && !direct_loopback(&host) {
        return Err(Error::Invalid(
            "SMTP 发信须使用 TLS 或 STARTTLS；只有直连本机环回地址允许明文测试".into(),
        ));
    }
    let envelope = draft.envelope();
    let Some(from) = envelope.from() else {
        return Err(Error::Invalid("发件人地址为空".into()));
    };
    let [to] = envelope.to() else {
        return Err(Error::Invalid("一次只能指定一个收件人".into()));
    };
    let (mut peer, caps) = open_session(&host, endpoint, accept_invalid_certs, |_| {}).await?;
    let utf8 = !from.to_string().is_ascii() || !to.to_string().is_ascii();
    if utf8 && !caps.utf8 {
        return Err(Error::Invalid(
            "服务器不支持含非 ASCII 字符的邮箱地址".into(),
        ));
    }
    authenticate(&mut peer, &caps, auth).await?;
    let extra = if utf8 { " SMTPUTF8" } else { "" };
    // 此处不使用 Login 阶段，以免将信封拒绝误报为凭据失效。
    let stage = Stage::Greeting;
    expect(
        &mut peer,
        format!("MAIL FROM:<{from}>{extra}\r\n").as_bytes(),
        &[250],
        stage,
    )
    .await?;
    expect(
        &mut peer,
        format!("RCPT TO:<{to}>\r\n").as_bytes(),
        &[250, 251, 252],
        stage,
    )
    .await?;
    expect(&mut peer, b"DATA\r\n", &[354], stage).await?;
    let wire = data_bytes(draft);
    let ambiguous = || {
        Error::Network("未收到 SMTP 最终受理确认，邮件状态未知。请先核实，再决定是否重发".into())
    };
    timeout(Duration::from_secs(60), async {
        peer.write_all(&wire).await?;
        peer.flush().await
    })
    .await
    .map_err(|_| ambiguous())?
    .map_err(|_| ambiguous())?;
    let result = timeout(Duration::from_secs(90), reply(&mut peer, stage))
        .await
        .map_err(|_| ambiguous())?
        .map_err(|_| ambiguous())?;
    if result.code != 250 {
        return if (400..600).contains(&result.code) {
            Err(Error::Protocol(format!(
                "发信服务器未受理此邮件（SMTP {}）",
                result.code
            )))
        } else {
            Err(ambiguous())
        };
    }
    quit(&mut peer).await;
    Ok(())
}
