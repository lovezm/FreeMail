//! 只在用户点击时翻译指定邮件的正文。原文、HTML 和凭据不交给任何远端服务。
use crate::{dto::AppError, state::AppState};
use std::sync::Arc;
use tauri::{AppHandle, State};

const MAX_BYTES: usize = 128 * 1024;
fn input(text: String) -> Result<String, AppError> {
    if text.trim().is_empty() {
        return Err(AppError::new(
            "translation_empty",
            "这封邮件没有可翻译的文字",
        ));
    }
    if text.len() > MAX_BYTES {
        return Err(AppError::new(
            "translation_large",
            "正文超过单次本机翻译上限（128 KiB），没有截断或发送原文",
        ));
    }
    Ok(text)
}

fn os_unavailable() -> AppError {
    AppError::new(
        "translation_unavailable",
        "苹果本机翻译需要 macOS 26 或更高版本，以及使用对应开发工具构建的桌面客户端",
    )
}

#[cfg(apple_translation)]
mod apple {
    use super::*;
    use std::{ffi::c_void, slice};

    type Write = extern "C" fn(*mut c_void, *const u8, usize);
    unsafe extern "C" {
        fn freemail_translate_installed(
            input: *const u8,
            count: usize,
            output: *mut c_void,
            write: Write,
        ) -> i32;
    }
    extern "C" fn write(out: *mut c_void, bytes: *const u8, len: usize) {
        if !bytes.is_null() && len > 0 {
            // The Swift bridge calls this synchronously before returning. Both
            // the temporary buffer and the unique Vec reference are valid here.
            unsafe {
                (&mut *out.cast::<Vec<u8>>()).extend_from_slice(slice::from_raw_parts(bytes, len))
            }
        }
    }
    pub(super) fn translate(text: String) -> Result<String, AppError> {
        let mut out = Vec::<u8>::new();
        // Input and output are in memory; never in command-line arguments or on disk.
        let status = unsafe {
            freemail_translate_installed(text.as_ptr(), text.len(), (&raw mut out).cast(), write)
        };
        match status {
            0 if !out.is_empty() => String::from_utf8(out)
                .map_err(|_| AppError::new("translation_failed", "系统返回的译文格式不正确")),
            1 => Err(os_unavailable()),
            2 => Err(AppError::new(
                "translation_languages_missing",
                "请到「系统设置 → 通用 → 语言与地区 → 翻译语言」，下载英语和简体中文，完成后再试。",
            )),
            3 => Err(AppError::new(
                "translation_unsupported",
                "当前系统不支持英语到简体中文这一语言组合",
            )),
            5 => Err(AppError::new(
                "translation_timeout",
                "本机翻译超时，可以稍后重试",
            )),
            _ => Err(AppError::new(
                "translation_failed",
                "系统未完成翻译，请确认离线语言已下载后重试",
            )),
        }
    }
}

#[tauri::command]
pub async fn mail_translate(state: State<'_, Arc<AppState>>, id: i64) -> Result<String, AppError> {
    let content = state.core.mail_content(id)?;
    let text = input(content.text)?;
    #[cfg(apple_translation)]
    {
        // Bound work across rapid selections and windows; never start a background queue.
        static ACTIVE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
        let permit = ACTIVE
            .try_acquire()
            .map_err(|_| AppError::new("translation_busy", "本机正在翻译另一封邮件，请稍后再试"))?;
        tauri::async_runtime::spawn_blocking(move || {
            let _permit = permit;
            apple::translate(text)
        })
        .await
        .map_err(|_| AppError::new("translation_failed", "本机翻译任务意外结束"))?
    }
    #[cfg(not(apple_translation))]
    {
        drop(text);
        Err(os_unavailable())
    }
}

#[tauri::command]
pub async fn mail_translation_settings(app: AppHandle) -> Result<(), AppError> {
    #[cfg(target_os = "macos")]
    {
        use tauri_plugin_opener::OpenerExt;
        // Fixed OS settings pane; no message content, strings or URLs from JavaScript.
        app.opener()
            .open_url(
                "x-apple.systempreferences:com.apple.Localization-Settings.extension",
                None::<&str>,
            )
            .map_err(|_| {
                AppError::new(
                    "open_settings",
                    "请打开系统设置 → 通用 → 语言与地区 → 翻译语言",
                )
            })
    }
    #[cfg(not(target_os = "macos"))]
    {
        drop(app);
        Err(os_unavailable())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn 完整正文原样输入不截断() {
        let text = " Hello\0world\n邮件 ";
        assert_eq!(input(text.into()).unwrap(), text);
        assert_eq!(input(" \n ".into()).unwrap_err().code, "translation_empty");
        assert!(input("a".repeat(MAX_BYTES)).is_ok());
        assert_eq!(
            input("a".repeat(MAX_BYTES + 1)).unwrap_err().code,
            "translation_large"
        );
    }
}
