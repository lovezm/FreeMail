//! 新邮件转发规则：界面用的几个命令，以及在后台发送转发的任务。
//! 规则匹配、入队、发送都在核心库里；收取结束时核心库自己入队并叫醒这里的任务。

use std::sync::Arc;
use std::time::Duration;

use freemail_core::forward::{ForwardResult, ForwardRule, ForwardRuleInput};
use tauri::{AppHandle, Emitter, State};

use crate::dto::AppError;
use crate::state::{AppState, EVENT_FORWARD_CHANGED};

type Shared<'a> = State<'a, Arc<AppState>>;
type CommandResult<T> = Result<T, AppError>;

/// 没人叫醒时也隔这么久看一眼：漏掉的唤醒、等着的转发都能被处理。
const IDLE_CHECK: Duration = Duration::from_secs(60);
/// 后台发转发时最多每隔这么久通知界面刷新一次：一批可能要发好几分钟，不能等发完才刷新，
/// 也不必每发一条刷新一次。
const REFRESH_EVERY: Duration = Duration::from_secs(1);

#[tauri::command]
pub async fn forward_rule_list(state: Shared<'_>) -> CommandResult<Vec<ForwardRule>> {
    Ok(state.core.forward_rules()?)
}

/// 新建（`id` 为 null）或修改一条规则。`input.target` 为 null 表示保留已保存的地址。
#[tauri::command]
pub async fn forward_rule_save(
    app: AppHandle,
    state: Shared<'_>,
    id: Option<i64>,
    input: ForwardRuleInput,
) -> CommandResult<ForwardRule> {
    let rule = state.core.forward_rule_save(id, input)?;
    let _ = app.emit(EVENT_FORWARD_CHANGED, ());
    Ok(rule)
}

#[tauri::command]
pub async fn forward_rule_remove(app: AppHandle, state: Shared<'_>, ids: Vec<i64>) -> CommandResult<usize> {
    let count = state.core.forward_rules_remove(&ids)?;
    let _ = app.emit(EVENT_FORWARD_CHANGED, ());
    Ok(count)
}

#[tauri::command]
pub async fn forward_rule_set_enabled(app: AppHandle, state: Shared<'_>, id: i64, enabled: bool) -> CommandResult<()> {
    state.core.forward_rule_set_enabled(id, enabled)?;
    let _ = app.emit(EVENT_FORWARD_CHANGED, ());
    Ok(())
}

/// 用表单里的设置发一条测试消息。给了 `id`、测的又正是已保存的设置时，结果记到那条规则上。
#[tauri::command]
pub async fn forward_rule_test(
    app: AppHandle,
    state: Shared<'_>,
    id: Option<i64>,
    input: ForwardRuleInput,
) -> CommandResult<ForwardResult> {
    let (result, recorded) = state.core.forward_test(id, input).await?;
    if recorded {
        let _ = app.emit(EVENT_FORWARD_CHANGED, ());
    }
    Ok(result)
}

/// 启动时调：先把上次退出时没发完的收拾好，再起后台发送任务。
pub fn start(app: &AppHandle, state: Arc<AppState>) {
    match state.core.forward_recover() {
        Ok(0) => {}
        Ok(count) => eprintln!("上次退出时有 {count} 条转发正在发送，结果未知，已记为失败"),
        // 不写原因的原文：只写类别，免得带出地址
        Err(error) => eprintln!("整理上次没发完的转发时出错：{}", error.code()),
    }
    // 每处理完一条转发，核心库叫醒这里：通知界面刷新最近结果。发得密时攒到一秒一次
    let progress = state.core.forward_progress();
    let notify = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            progress.notified().await;
            let _ = notify.emit(EVENT_FORWARD_CHANGED, ());
            tokio::time::sleep(REFRESH_EVERY).await;
        }
    });
    let signal = state.core.forward_signal();
    tauri::async_runtime::spawn(async move {
        loop {
            // 正在恢复备份：不发，重启后按新的库重新开始
            if !state.backup.restoring()
                && let Err(error) = state.core.forward_dispatch().await
            {
                eprintln!("发送新邮件转发时出错：{}", error.code());
            }
            tokio::select! {
                _ = signal.notified() => {}
                _ = tokio::time::sleep(IDLE_CHECK) => {}
            }
        }
    });
}
