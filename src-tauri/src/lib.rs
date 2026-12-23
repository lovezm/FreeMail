//! FreeMail 桌面外壳。这里只做三件事：启动、把核心库的操作注册成命令、把进度推给界面。
//! 启动时数据目录、数据库或钥匙串打不开，不再直接退出：跳过所有后台任务，只照常开窗显示说明页（见 `startup.rs`）。

mod attachments;
mod auto_receive;
mod backup;
mod commands;
mod mail_clipboard;
mod translation;
mod receive;
mod dto;
mod forward;
mod local_api;
mod startup;
mod state;
mod updates;
mod watch;

use std::path::PathBuf;

use freemail_core::model::AccountState;
use tauri::Manager;

use crate::startup::StartupFailure;
use crate::state::{AppState, start_probe_job};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    // 只允许运行一个实例：程序已经开着（包括藏在托盘里）时再打开，新进程把原来的窗口叫出来后自己退出。
    // 必须是第一个插件：插件在 build() 里按添加顺序初始化，早于 setup，所以第二个进程会在打开数据库、
    // 整理上次没发完的转发、启动本地 API 之前就退出。锁在 cleanup_before_exit 里释放，
    // 恢复备份后的重启（先清理再拉起新进程）不会被自己挡住。启动参数和工作目录一律不看。
    // 只在正式构建注册，和下面开发数据单独存放用的是同一个条件：锁名取自 identifier，开发构建也注册的话
    // 会和已安装的正式版互相挡住；不给开发构建换标识，因为那样会连带改掉数据目录和钥匙串服务名。
    // 用运行期判断而不是 cfg 属性，调试构建的 check、clippy 也会编译这段。
    // 平台条件必须和 Cargo.toml 里这个插件的依赖条件一字不差：插件只实现了这三个平台，
    // 而 tauri 的 desktop 别名在 FreeBSD 这类平台上也成立，写 desktop 会在那里找不到依赖、编译失败。
    // 其余平台只是没有单实例保护，照样能编译
    #[cfg(any(target_os = "macos", windows, target_os = "linux"))]
    let builder = if cfg!(debug_assertions) {
        builder
    } else {
        builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            auto_receive::show_main_window(app)
        }))
    };
    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            // 打不开数据时登记说明页要用的情况，跳过后面所有后台任务，只照常开窗。说明里的家目录已换成 ~
            let home = app.path().home_dir().ok();
            let version = app.package_info().version.to_string();
            let fail = |app: &mut tauri::App, failure: StartupFailure| {
                eprintln!("启动失败（{}）：{}", failure.code, failure.detail);
                app.manage(failure);
            };
            let app_data_dir = match app.path().app_data_dir() {
                Ok(dir) => dir,
                Err(error) => {
                    fail(app, StartupFailure::without_data_dir(&error.to_string(), home.as_deref(), &version));
                    return Ok(());
                }
            };
            // 开发构建的数据单独存放，不和正式安装的数据混在一起。
            // 开发构建另外认 FREEMAIL_DEV_DATA_DIR：指向临时目录，方便在那里造出各种打不开的情况点验说明页
            let data_dir = if cfg!(debug_assertions) {
                std::env::var_os("FREEMAIL_DEV_DATA_DIR")
                    .filter(|dir| !dir.is_empty())
                    .map(PathBuf::from)
                    .unwrap_or_else(|| app_data_dir.join("dev"))
            } else {
                app_data_dir
            };
            let state = match AppState::open(&data_dir, &app.config().identifier) {
                Ok(state) => state,
                Err(error) => {
                    let key_file = state::uses_key_file(&data_dir);
                    fail(app, StartupFailure::from_error(&error, &data_dir, key_file, home.as_deref(), &version));
                    return Ok(());
                }
            };
            app.manage(state.clone());

            // 上次导入后还没来得及探测的账号，启动时接着探测。读不出账号列表时只跳过这一步
            match state.core.list_accounts() {
                Ok(accounts) => {
                    let unprobed: Vec<i64> = accounts
                        .into_iter()
                        .filter(|account| account.state == AccountState::New)
                        .map(|account| account.id)
                        .collect();
                    if !unprobed.is_empty() {
                        start_probe_job(app.handle().clone(), state.clone(), unprobed);
                    }
                }
                Err(error) => eprintln!("读取账号列表失败，跳过补测：{error}"),
            }
            // 升级前收下来的旧邮件还没识别过验证码，在后台补上
            receive::backfill_verifications(app.handle().clone(), state.clone());
            // 本地 API 服务：设置里开着就开始监听。端口被占用之类的问题只记在状态里，不影响启动
            local_api::start(app.handle(), state.clone());
            // 新邮件转发：收取时核心库入队，这里的后台任务负责发
            forward::start(app.handle(), state.clone());
            // 后台自动收取、新邮件通知和托盘
            auto_receive::start(app.handle(), state);
            Ok(())
        })
        .on_window_event(|window, event| {
            // 设置里开了「留在托盘」时，关主窗口只是把它藏起来，程序接着在后台收取。
            // 恢复完备份、等着重启时不藏：留在托盘里的程序数据库只读、后台全停，没有意义。
            // 启动失败时没有登记状态，按「没恢复备份」处理；那时托盘也没放，照常关窗退出
            if let tauri::WindowEvent::CloseRequested { api, .. } = event
                && window.label() == "main"
                && !window
                    .app_handle()
                    .try_state::<std::sync::Arc<AppState>>()
                    .is_some_and(|state| state.backup.restored())
                && auto_receive::keeps_in_tray(window.app_handle())
            {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            startup::startup_failure,
            startup::startup_restart,
            startup::startup_reveal_data_dir,
            startup::startup_quit,
            backup::backup_estimate,
            backup::local_copies,
            commands::data_dir_reveal,
            backup::backup_create,
            backup::backup_cancel,
            backup::backup_pick,
            backup::backup_inspect,
            backup::backup_restore,
            backup::app_restart,
            updates::check_app_update,
            updates::open_app_releases,
            receive::receive_start,
            receive::receive_status,
            receive::receive_cancel,
            receive::receive_settings,
            receive::receive_settings_save,
            receive::mail_list,
            receive::mail_latest_verifications,
            receive::mail_body,
            receive::mail_content,
            receive::mail_set_seen,
            receive::mail_mark_all_read,
            receive::account_mark_viewed,
            receive::mail_delete_local,
            receive::mail_purge,
            receive::mail_open_link,
            mail_clipboard::mail_copy_link,
            mail_clipboard::account_export_copy,
            mail_clipboard::copy_sensitive_text,
            translation::mail_translate,
            translation::mail_translation_settings,
            receive::mail_image,
            attachments::mail_attachments,
            attachments::attachment_save,
            attachments::attachment_save_all,
            attachments::attachment_cancel,
            attachments::attachment_reveal,
            attachments::mail_inline_images,
            receive::mail_translate_local,
            receive::mail_send,
            watch::mail_watch_start,
            watch::mail_watch_cancel,
            watch::mail_watch_status,
            local_api::local_api_state,
            local_api::local_api_save,
            local_api::local_api_new_key,
            local_api::local_api_token,
            forward::forward_rule_list,
            forward::forward_rule_save,
            forward::forward_rule_remove,
            forward::forward_rule_set_enabled,
            forward::forward_rule_test,
            commands::alias_list,
            commands::alias_save,
            commands::alias_remove,
            commands::alias_discover,
            commands::alias_dismiss,
            commands::account_list,
            commands::account_remove,
            commands::account_reprobe,
            commands::probe_cancel,
            commands::account_update,
            commands::account_secrets,
            commands::account_token_status,
            commands::account_token_refresh,
            commands::account_set_group,
            commands::account_set_note,
            commands::account_set_auto_receive,
            commands::account_set_used,
            commands::account_take,
            commands::account_set_proxy,
            commands::account_export,
            commands::account_export_save,
            commands::group_list,
            commands::group_create,
            commands::group_rename,
            commands::group_remove,
            commands::group_set_proxy,
            commands::proxy_list,
            commands::proxy_import,
            commands::proxy_update,
            commands::proxy_remove,
            commands::proxy_pool_reset,
            commands::proxy_test,
            commands::server_list,
            commands::server_save,
            commands::server_remove,
            commands::server_test,
            commands::import_preview,
            commands::import_run,
            commands::ms_login_start,
            commands::ms_login_cancel,
            commands::imap_preset,
            commands::imap_test,
            commands::imap_add,
        ])
        .build(tauri::generate_context!())
        .expect("FreeMail 启动失败")
        .run(|_app, _event| {
            // macOS：窗口藏起来以后点 Dock 上的图标，把它叫回来
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { has_visible_windows: false, .. } = _event {
                auto_receive::show_main_window(_app);
            }
        });
}
