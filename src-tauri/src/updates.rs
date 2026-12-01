//! 手动查询项目的公开正式版本。不读取账号、邮件代理或凭据，不下载安装文件。
use std::time::Duration;

use reqwest::{Client, Response, StatusCode, header::ACCEPT, redirect::Policy};
use semver::Version;
use serde::{Deserialize, Serialize};
use tauri_plugin_opener::OpenerExt;

use crate::dto::AppError;

const RELEASE_API: &str = "https://api.github.com/repos/lovezm/FreeMail/releases/latest";
const RELEASE_PAGE: &str = "https://github.com/lovezm/FreeMail/releases/latest";
const MAX_RESPONSE: usize = 1024 * 1024;

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Status {
    NoRelease,
    UpToDate,
    Available,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateCheck {
    status: Status,
    latest_version: Option<Version>,
}

impl UpdateCheck {
    fn no_release() -> Self {
        Self {
            status: Status::NoRelease,
            latest_version: None,
        }
    }
}

fn invalid_response() -> AppError {
    AppError::new("update_response", "GitHub 返回的发布信息无效，请稍后重试。")
}

fn network_error(_: reqwest::Error) -> AppError {
    AppError::new(
        "update_network",
        "连接 GitHub 失败或超时，请检查网络后重试。",
    )
}

fn compare_release(current: &Version, body: &[u8]) -> Result<UpdateCheck, AppError> {
    let release: GitHubRelease = serde_json::from_slice(body).map_err(|_| invalid_response())?;
    if release.draft || release.prerelease {
        return Ok(UpdateCheck::no_release());
    }
    let tag = release
        .tag_name
        .strip_prefix('v')
        .unwrap_or(&release.tag_name);
    let latest = Version::parse(tag).map_err(|_| invalid_response())?;
    if !latest.pre.is_empty() {
        return Ok(UpdateCheck::no_release());
    }
    // SemVer 的优先级忽略 +build 标识；不以字符串或构建号顺序建议更新。
    let status = if latest.cmp_precedence(current).is_gt() {
        Status::Available
    } else {
        Status::UpToDate
    };
    Ok(UpdateCheck {
        status,
        latest_version: Some(latest),
    })
}

async fn read_release(current: &Version, mut response: Response) -> Result<UpdateCheck, AppError> {
    match response.status() {
        StatusCode::NOT_FOUND => return Ok(UpdateCheck::no_release()),
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => {
            return Err(AppError::new(
                "update_access_limited",
                "GitHub 拒绝或限制了本次查询，请稍后重试。",
            ));
        }
        StatusCode::OK => {}
        _ => {
            return Err(AppError::new(
                "update_response",
                "GitHub 发布服务暂不可用，请稍后重试。",
            ));
        }
    }
    if response
        .content_length()
        .is_some_and(|n| n > MAX_RESPONSE as u64)
    {
        return Err(invalid_response());
    }
    let mut body = Vec::new();
    while let Some(bytes) = response.chunk().await.map_err(network_error)? {
        if bytes.len() > MAX_RESPONSE - body.len() {
            return Err(invalid_response());
        }
        body.extend_from_slice(&bytes);
    }
    compare_release(current, &body)
}

#[tauri::command]
pub(crate) async fn check_app_update(app: tauri::AppHandle) -> Result<UpdateCheck, AppError> {
    // 固定 HTTPS 地址。禁止跟随重定向，不把仓库元数据里的 URL 当作可信下载入口。
    let client = Client::builder()
        .https_only(true)
        .redirect(Policy::none())
        .timeout(Duration::from_secs(12))
        .user_agent("FreeMail-Update-Check")
        .build()
        .map_err(network_error)?;
    let response = client
        .get(RELEASE_API)
        .header(ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(network_error)?;
    read_release(&app.package_info().version, response).await
}

#[tauri::command]
pub(crate) fn open_app_releases(app: tauri::AppHandle) -> Result<(), AppError> {
    app.opener()
        .open_url(RELEASE_PAGE, None::<&str>)
        .map_err(|_| AppError::new("open_url", "系统浏览器未能打开 FreeMail 官方发布页。"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn release(tag: &str) -> Vec<u8> {
        serde_json::to_vec(&json!({"tag_name":tag,"draft":false,"prerelease":false,
            "html_url":"https://example.invalid/not-an-update-source"}))
        .unwrap()
    }

    #[test]
    fn 版本优先级与应用通信格式() {
        for (installed, tag, result) in [
            ("1.9.9", "v1.10.0", "available"),
            ("2.0.0-rc.9", "v2.0.0", "available"),
            ("1.3.0+apple", "v1.3.0+windows", "upToDate"),
            ("2.0.0", "1.0.4", "upToDate"),
            ("2.0.0", "v2.0.0", "upToDate"),
        ] {
            let r = compare_release(&Version::parse(installed).unwrap(), &release(tag)).unwrap();
            assert_eq!(
                serde_json::to_value(r).unwrap(),
                json!({
                    "status":result, "latestVersion":tag.strip_prefix('v').unwrap_or(tag)
                })
            );
        }
    }

    #[test]
    fn 草稿与预发行不会提示更新且异常不回显() {
        let current = Version::new(1, 2, 0);
        for (tag, draft, pre) in [
            ("v2.0.0", true, false),
            ("v2.0.0", false, true),
            ("v2.0.0-rc.1", false, false),
        ] {
            let bytes = serde_json::to_vec(&json!({"tag_name":tag,"draft":draft,"prerelease":pre}))
                .unwrap();
            let r = compare_release(&current, &bytes).unwrap();
            assert_eq!(
                serde_json::to_value(r).unwrap(),
                json!({"status":"noRelease","latestVersion":null})
            );
        }
        for body in [
            b"{}".to_vec(),
            release("vbad.server.fixture"),
            release(""),
            b"server.fixture".to_vec(),
        ] {
            let err = compare_release(&current, &body).unwrap_err();
            assert_eq!(err.code, "update_response");
            assert!(!err.message.contains("fixture"));
        }
    }

    // 走真实 HTTP 解析，包括无 Content-Length 的超限响应；不联系 GitHub。
    async fn local_response(status: u16, body: Vec<u8>) -> Result<UpdateCheck, AppError> {
        let listen = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listen.local_addr().unwrap());
        let serve = std::thread::spawn(move || {
            let (mut socket, _) = listen.accept().unwrap();
            let mut buf = [0; 2048];
            let _ = socket.read(&mut buf).unwrap();
            write!(
                socket,
                "HTTP/1.1 {status} status\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            let _ = socket.write_all(&body); // 检测到超限时客户端可以提前关闭连接
        });
        let response = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap()
            .get(url)
            .send()
            .await
            .unwrap();
        let result = read_release(&Version::new(1, 0, 0), response).await;
        serve.join().unwrap();
        result
    }

    #[tokio::test]
    async fn 公开端点状态与体积处理() {
        assert_eq!(
            local_response(200, release("v1.10.0"))
                .await
                .unwrap()
                .status,
            Status::Available
        );
        assert_eq!(
            local_response(404, vec![]).await.unwrap().status,
            Status::NoRelease
        );
        for status in [403, 429] {
            assert_eq!(
                local_response(status, vec![]).await.unwrap_err().code,
                "update_access_limited"
            );
        }
        for status in [301, 503] {
            assert_eq!(
                local_response(status, vec![]).await.unwrap_err().code,
                "update_response"
            );
        }
        assert_eq!(
            local_response(200, vec![b' '; MAX_RESPONSE + 1])
                .await
                .unwrap_err()
                .code,
            "update_response"
        );
    }
}
