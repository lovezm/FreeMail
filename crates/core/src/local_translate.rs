//! 可选的自托管翻译：用户明确选择后才连接自己机器的服务，不经邮件代理，不重定向。
use crate::{Error, Result};
use serde::Deserialize;
use std::{net::SocketAddrV4, time::Duration};

const TEXT_LIMIT: usize = 128 * 1024;
const PORT: u16 = 15000;
const SETUP: &str =
    "本机翻译服务尚未就绪。请先在 127.0.0.1:15000 启动 LibreTranslate 并安装英语和简体中文语言包。";

pub async fn english_to_chinese(text: &str) -> Result<String> {
    translate_at(SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, PORT), text).await
}

async fn limited(mut r: reqwest::Response, max: usize) -> Result<Vec<u8>> {
    if !r.status().is_success() {
        return Err(Error::Protocol(
            "本机翻译服务未接受请求，请核对语言包和服务设置".into(),
        ));
    }
    let mut out = Vec::new();
    while let Some(c) = r
        .chunk()
        .await
        .map_err(|_| Error::Network("读取本机译文失败".into()))?
    {
        if c.len() > max - out.len() {
            return Err(Error::Protocol("本机翻译响应过大".into()));
        }
        out.extend_from_slice(&c);
    }
    Ok(out)
}

async fn translate_at(addr: SocketAddrV4, text: &str) -> Result<String> {
    if !addr.ip().is_loopback() {
        return Err(Error::Invalid("仅支持本机翻译服务".into()));
    }
    if text.trim().is_empty() || text.len() > TEXT_LIMIT {
        return Err(Error::Invalid(
            "仅支持非空且不超过 128 KiB 的邮件文字".into(),
        ));
    }
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(90))
        .build()
        .map_err(|_| Error::Network(SETUP.into()))?;
    // 先用不含任何邮件信息的请求核对服务和语言方向。
    let langs = client
        .get(format!("http://{addr}/languages"))
        .send()
        .await
        .map_err(|_| Error::Network(SETUP.into()))?;
    #[derive(Deserialize)]
    struct Language {
        code: String,
        targets: Vec<String>,
    }
    let languages: Vec<Language> = serde_json::from_slice(&limited(langs, 64 * 1024).await?)
        .map_err(|_| Error::Protocol(SETUP.into()))?;
    if !languages
        .iter()
        .any(|l| l.code == "en" && l.targets.iter().any(|t| t == "zh"))
    {
        return Err(Error::Invalid(SETUP.into()));
    }
    let r = client
        .post(format!("http://{addr}/translate"))
        .json(&serde_json::json!({"q":text,"source":"en","target":"zh","format":"text"}))
        .send()
        .await
        .map_err(|_| Error::Network("本机翻译超时或中断，请确认服务仍在运行".into()))?;
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Translation {
        translated_text: String,
    }
    let data: Translation = serde_json::from_slice(&limited(r, 512 * 1024).await?)
        .map_err(|_| Error::Protocol("本机服务未返回有效译文".into()))?;
    if data.translated_text.trim().is_empty() {
        return Err(Error::Protocol("本机服务返回了空译文".into()));
    }
    Ok(data.translated_text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    #[tokio::test]
    async fn 验证本机语言方向再提交正文_未安装不泄露正文() {
        for supported in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let a = listener.local_addr().unwrap();
            let serv = tokio::spawn(async move {
                for n in 0..if supported { 2 } else { 1 } {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let mut req = Vec::new();
                    loop {
                        let mut b = [0; 2048];
                        let read = socket.read(&mut b).await.unwrap();
                        assert!(read > 0);
                        req.extend_from_slice(&b[..read]);
                        if req.windows(4).any(|v| v == b"\r\n\r\n")
                            && (n == 0 || req.ends_with(b"}"))
                        {
                            break;
                        }
                    }
                    let msg = String::from_utf8(req).unwrap();
                    let body = if n == 0 {
                        assert!(msg.starts_with("GET /languages "));
                        assert!(!msg.contains("Hello"));
                        if supported {
                            r#"[{"code":"en","targets":["zh"]}]"#
                        } else {
                            "[]"
                        }
                    } else {
                        assert!(msg.starts_with("POST /translate "));
                        assert!(msg.contains("Hello"));
                        r#"{"translatedText":"你好"}"#
                    };
                    socket.write_all(format!("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
                }
            });
            let value = translate_at(
                SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, a.port()),
                "Hello",
            )
            .await;
            assert_eq!(value.ok().as_deref(), supported.then_some("你好"));
            serv.await.unwrap();
        }
    }
}
