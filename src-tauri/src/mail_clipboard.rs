//! 用户主动复制时写入本机剪贴板；不读取用户的剪贴板。
use crate::{dto::AppError, receive::external_mail_url};

#[cfg(target_os = "macos")]
fn write(board: &objc2_app_kit::NSPasteboard, url: tauri::Url) -> Result<(), AppError> {
    use objc2_app_kit::NSPasteboardTypeString;
    use objc2_foundation::NSString;
    let text = NSString::from_str(url.as_str());
    // Apple 公开的常量，由 AppKit 初始化，整个进程生命周期内保持不变。
    let kind = unsafe { NSPasteboardTypeString };
    board.clearContents();
    if board.setString_forType(&text, kind) {
        Ok(())
    } else {
        Err(AppError::new(
            "clipboard_write",
            "系统剪贴板未接受这个链接，请再试一次",
        ))
    }
}

#[tauri::command]
pub fn mail_copy_link(url: String) -> Result<(), AppError> {
    // 校验先于接触系统剪贴板；不读取或保留用户旧的剪贴板内容。
    let target = external_mail_url(&url)?;
    #[cfg(target_os = "macos")]
    {
        write(&objc2_app_kit::NSPasteboard::generalPasteboard(), target)
    }
    #[cfg(not(target_os = "macos"))]
    {
        drop(target);
        Err(AppError::new(
            "clipboard_unavailable",
            "当前平台使用网页视图复制链接",
        ))
    }
}

/// 写入一段敏感内容：不经通用剪贴板同步到其他设备，并向支持该约定的剪贴板管理器标记为敏感。
#[cfg(target_os = "macos")]
fn write_concealed(board: &objc2_app_kit::NSPasteboard, text: &str) -> bool {
    use objc2_app_kit::{NSPasteboardContentsOptions, NSPasteboardTypeString};
    use objc2_foundation::NSString;
    board.prepareForNewContentsWithOptions(NSPasteboardContentsOptions::CurrentHostOnly);
    board.setString_forType(
        &NSString::from_str(""),
        &NSString::from_str("org.nspasteboard.ConcealedType"),
    );
    board.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString })
}

/// 能交给 `copy_sensitive_text` 的内容：一行以内的短文本（访问密钥、令牌、带令牌的地址）。
fn sensitive_text(text: &str) -> Result<&str, AppError> {
    if text.is_empty() || text.len() > 4096 || text.chars().any(char::is_control) {
        return Err(AppError::new("invalid", "要复制的内容不合法"));
    }
    Ok(text)
}

/// 把敏感的短文本写进系统剪贴板（带敏感标记、只留在本机）。只在 macOS 上由原生代码写，别的平台返回 `clipboard_unavailable`。
/// 等验证码等到以后也从后台调它：用户主动开始的等待，等到的就是要复制的那一个。
pub(crate) fn write_sensitive(text: &str) -> Result<(), AppError> {
    let text = sensitive_text(text)?;
    #[cfg(target_os = "macos")]
    {
        if write_concealed(&objc2_app_kit::NSPasteboard::generalPasteboard(), text) {
            Ok(())
        } else {
            Err(AppError::new("clipboard_write", "系统剪贴板未接受这段内容，请再试一次"))
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = text;
        Err(AppError::new(
            "clipboard_unavailable",
            "当前平台使用网页视图复制",
        ))
    }
}

/// 复制访问密钥、令牌这类敏感的短文本。只在 macOS 上由原生代码写：
/// 那里的网页视图要求在点击的当下写剪贴板，等过后端的计算结果就写不进去了。
#[tauri::command]
pub fn copy_sensitive_text(text: String) -> Result<(), AppError> {
    write_sensitive(&text)
}

#[cfg(target_os = "macos")]
fn copy_export(
    data: freemail_core::export::Exported,
    board: &objc2_app_kit::NSPasteboard,
) -> Result<crate::dto::ExportCopyDto, AppError> {
    if data.exported > 0
        && !write_concealed(board, data.text.strip_suffix('\n').unwrap_or(&data.text))
    {
        return Err(AppError::new(
            "clipboard_write",
            "系统剪贴板未接受凭据，请重试",
        ));
    }
    Ok(crate::dto::ExportCopyDto {
        exported: data.exported,
        skipped: crate::dto::skipped(data.skipped),
    })
}

#[tauri::command]
pub async fn account_export_copy(
    state: tauri::State<'_, std::sync::Arc<crate::state::AppState>>,
    ids: Vec<i64>,
) -> Result<crate::dto::ExportCopyDto, AppError> {
    #[cfg(target_os = "macos")]
    {
        let data = state.core.export(Some(&ids))?;
        copy_export(data, &objc2_app_kit::NSPasteboard::generalPasteboard())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (state, ids);
        Err(AppError::new(
            "clipboard_unavailable",
            "当前平台使用网页视图复制凭据",
        ))
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};

    /// 系统剪贴板接口没说多个线程同时用是安全的，测试又默认并行跑：这几个排队，免得偶发崩溃
    static BOARD: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn queue() -> std::sync::MutexGuard<'static, ()> {
        BOARD.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn 凭据复制使用本机命名板且无有效行时保留原内容() {
        let _queue = queue();
        use freemail_core::export::Exported;
        use objc2_foundation::NSString;
        let board = NSPasteboard::pasteboardWithUniqueName();
        let data = Exported {
            text: "test-fixture\n".into(),
            exported: 1,
            skipped: vec![],
        };
        assert_eq!(copy_export(data, &board).unwrap().exported, 1);
        assert!(
            board
                .stringForType(&NSString::from_str("org.nspasteboard.ConcealedType"))
                .is_some()
        );
        assert_eq!(
            copy_export(Exported::default(), &board).unwrap().exported,
            0
        );
        assert!(
            board
                .stringForType(unsafe { NSPasteboardTypeString })
                .is_some_and(|text| text.to_string() == "test-fixture")
        );
        board.clearContents();
    }

    #[test]
    fn 敏感内容写进命名板时带着敏感标记而不合法的内容不收() {
        let _queue = queue();
        use objc2_foundation::NSString;
        // 只操作全新命名的测试板；绝不访问通用剪贴板。
        let board = NSPasteboard::pasteboardWithUniqueName();
        let url = "http://127.0.0.1:18765/api/mails/latest?email=user@example.com&token=fixture";
        assert!(write_concealed(&board, sensitive_text(url).unwrap()));
        assert!(
            board
                .stringForType(&NSString::from_str("org.nspasteboard.ConcealedType"))
                .is_some()
        );
        assert_eq!(
            board
                .stringForType(unsafe { NSPasteboardTypeString })
                .unwrap()
                .to_string(),
            url
        );
        board.clearContents();
        for bad in ["", "two\nlines", "tab\there", &"x".repeat(4097)] {
            assert_eq!(sensitive_text(bad).unwrap_err().code, "invalid");
        }
    }

    #[test]
    fn 独立命名剪贴板写入并读回正确链接() {
        let _queue = queue();
        // 这个测试只操作全新命名的测试板；绝不访问通用剪贴板。
        let board = NSPasteboard::pasteboardWithUniqueName();
        let url = external_mail_url("https://fixture.invalid/mail?q=A%2BB#part").unwrap();
        write(&board, url.clone()).unwrap();
        assert_eq!(
            board
                .stringForType(unsafe { NSPasteboardTypeString })
                .unwrap()
                .to_string(),
            url.as_str()
        );
        board.clearContents();
    }
}
