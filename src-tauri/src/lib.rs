//! FreeMail 桌面外壳。这里只做三件事：启动、把核心库的操作注册成命令、把进度推给界面。

mod commands;
mod dto;
mod state;

use freemail_core::model::AccountState;
use tauri::Manager;

use crate::state::{AppState, start_probe_job};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let mut data_dir = app.path().app_data_dir()?;
            // 开发构建的数据单独存放，不和正式安装的数据混在一起
            if cfg!(debug_assertions) {
                data_dir.push("dev");
            }
            let state = AppState::open(&data_dir, &app.config().identifier)?;
            app.manage(state.clone());

            // 上次导入后还没来得及探测的账号，启动时接着探测
            let unprobed: Vec<i64> = state
                .core
                .list_accounts()?
                .into_iter()
                .filter(|account| account.state == AccountState::New)
                .map(|account| account.id)
                .collect();
            if !unprobed.is_empty() {
                start_probe_job(app.handle().clone(), state, unprobed);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::account_list,
            commands::account_remove,
            commands::account_reprobe,
            commands::import_preview,
            commands::import_run,
            commands::ms_login_start,
            commands::ms_login_cancel,
            commands::imap_preset,
            commands::imap_test,
            commands::imap_add,
        ])
        .run(tauri::generate_context!())
        .expect("FreeMail 启动失败");
}
