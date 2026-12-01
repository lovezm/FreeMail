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

#[cfg(target_os = "macos")]
fn copy_export(
    data: freemail_core::export::Exported,
    board: &objc2_app_kit::NSPasteboard,
) -> Result<crate::dto::ExportCopyDto, AppError> {
    use objc2_app_kit::{NSPasteboardContentsOptions, NSPasteboardTypeString};
    use objc2_foundation::NSString;

    if data.exported > 0 {
        // 禁止通过通用剪贴板同步到其他设备；向支持该约定的剪贴板管理器标记敏感内容。
        board.prepareForNewContentsWithOptions(NSPasteboardContentsOptions::CurrentHostOnly);
        let text = NSString::from_str(data.text.strip_suffix('\n').unwrap_or(&data.text));
        board.setString_forType(
            &NSString::from_str(""),
            &NSString::from_str("org.nspasteboard.ConcealedType"),
        );
        if !board.setString_forType(&text, unsafe { NSPasteboardTypeString }) {
            return Err(AppError::new(
                "clipboard_write",
                "系统剪贴板未接受凭据，请重试",
            ));
        }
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

    #[test]
    fn 凭据复制使用本机命名板且无有效行时保留原内容() {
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
