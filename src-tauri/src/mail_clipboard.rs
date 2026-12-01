//! 用户明确复制邮件链接时，直接写入系统剪贴板。网页视图没有读剪贴板的接口。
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

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};

    #[test]
    fn 独立命名剪贴板写入并读回正确链接() {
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
