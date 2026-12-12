//! 后台自动收取：到点把打开了自动收取的邮箱收一轮，有新邮件就发系统通知；
//! 设置里开了「关闭窗口后留在托盘」时，关掉主窗口程序继续在托盘里收。

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use freemail_core::model::now_ms;
use freemail_core::receive::{MailPage, MailRow, ReceiveFolders, ReceiveMode, ReceiveSettings};
use serde::Serialize;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;
use tokio::sync::Notify;

use crate::receive::{self, RoundSummary};
use crate::state::{AppState, EVENT_MAIL_OPEN, EVENT_RECEIVE_CHANGED, EVENT_RECEIVE_SETTINGS_CHANGED};

/// 隔多久看一次是不是到点了。判断到没到点用的是墙上时钟，不是累计睡了多久：
/// 电脑睡眠时计时器不走，醒来后最多等这么久就会发现早该收了，补收一轮。
const TICK: Duration = Duration::from_secs(15);
/// 启动后先等一会儿再收第一轮，让窗口先出来。
const FIRST_ROUND_DELAY: Duration = Duration::from_secs(8);
/// 判断"是不是新来的邮件"时往回多算的时间：邮件上写的时间是对方服务器的，路上也要花时间。
const SLACK_MS: i64 = 10 * 60 * 1000;
/// 一轮没有邮箱收成功、又有邮箱因网络失败以后隔多久再试，每一步都不超过正常间隔。
const RETRY_STEPS_MS: [i64; 4] = [30_000, 60_000, 120_000, 240_000];
/// 一条通知里最多列出几封邮件，再多只说还有几封。
const NOTICE_MAILS: usize = 3;
/// 记住最近多少条通知各自对应哪封邮件；更早的通知点了只回到主窗口。
const NOTICES_KEPT: usize = 64;
/// 记住最近提醒过的多少封邮件，免得同一封提醒两次。
const TOLD_KEPT: usize = 64;
/// 通知里一段文字最多多少个字。系统本来也会截断，这里只是不把超长的主题整个交出去。
const NOTICE_TEXT: usize = 80;

const TRAY_ID: &str = "main";
const MAIN_WINDOW: &str = "main";

#[derive(Default)]
pub struct AutoReceive {
    /// 设置改了、或者托盘里点了立即收取时叫醒定时任务，不用等到下一次醒来
    wake: Notify,
    /// 托盘里点了「收取全部邮箱」：下一轮不看时间也不看开关，收全部邮箱
    forced: AtomicBool,
    notices: Mutex<Notices>,
    /// 最近已经提醒过的邮件编号。等验证码和自动收取可能同时收下同一封验证码邮件：
    /// 谁先提醒谁记下，另一边就不再提它
    told: Mutex<VecDeque<i64>>,
}

/// 发出去的通知。点通知时系统只告诉我们是哪一条，要打开哪封邮件得自己记着。
#[derive(Default)]
struct Notices {
    next: i32,
    sent: VecDeque<(i32, Option<serde_json::Value>)>,
}

impl AutoReceive {
    fn remember(&self, mail: Option<serde_json::Value>) -> i32 {
        let mut notices = self.notices.lock().unwrap_or_else(|e| e.into_inner());
        notices.next = notices.next.wrapping_add(1).max(1);
        let id = notices.next;
        notices.sent.push_back((id, mail));
        while notices.sent.len() > NOTICES_KEPT {
            notices.sent.pop_front();
        }
        id
    }

    fn mail_of(&self, notice: i32) -> Option<serde_json::Value> {
        let notices = self.notices.lock().unwrap_or_else(|e| e.into_inner());
        notices.sent.iter().find(|(id, _)| *id == notice).and_then(|(_, mail)| mail.clone())
    }

    /// 记下这封已经提醒过；之前就提醒过的返回假。
    fn tell(&self, id: i64) -> bool {
        let mut told = self.told.lock().unwrap_or_else(|e| e.into_inner());
        if told.contains(&id) {
            return false;
        }
        remember_told(&mut told, id);
        true
    }

    /// 编号大于 `before` 的里面提醒过几封：自动收取据此多取几封，剔掉以后才列得满。
    fn told_after(&self, before: i64) -> usize {
        self.told.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|id| **id > before).count()
    }

    /// 从一轮的新邮件里剔掉已经提醒过的，总数跟着减；最多留 `NOTICE_MAILS` 封，留下的记为提醒过。
    /// 提醒过的那封排在多取的几封以外时剔不掉，只算进"还有几封"里，不会再单独提它。
    fn untold(&self, mut page: MailPage) -> MailPage {
        let mut told = self.told.lock().unwrap_or_else(|e| e.into_inner());
        let fetched = page.items.len();
        page.items.retain(|row| !told.contains(&row.id));
        page.total = page.total.saturating_sub(fetched - page.items.len());
        page.items.truncate(NOTICE_MAILS);
        for row in &page.items {
            remember_told(&mut told, row.id);
        }
        page
    }
}

fn remember_told(told: &mut VecDeque<i64>, id: i64) {
    told.push_back(id);
    while told.len() > TOLD_KEPT {
        told.pop_front();
    }
}

/// 点了通知以后交给界面的内容。
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenMail {
    /// 要打开的邮件；通知里是好几封时为空，只回到全部邮件的列表
    mail: Option<serde_json::Value>,
}

/// 程序启动时调用一次：登记通知的点击、按设置放好托盘、起定时任务。
pub fn start(app: &AppHandle, state: Arc<AppState>) {
    // 通知的点击要在发第一条通知之前就有人接着：在那之前发出去的通知，点了不会回报
    let handle = app.clone();
    let listening = app.notification().on_action(move |performed| {
        if performed.action_id() == "tap" {
            let state = handle.state::<Arc<AppState>>();
            let mail = performed.notification().and_then(|notice| state.auto.mail_of(notice.id()));
            show_main_window(&handle);
            let _ = handle.emit(EVENT_MAIL_OPEN, OpenMail { mail });
        }
    });
    if let Err(error) = listening {
        eprintln!("登记通知的点击时出错：{error}");
    }
    match state.core.receive_settings() {
        Ok(settings) => sync_tray(app, &settings),
        Err(error) => eprintln!("读取收发设置时出错：{error}"),
    }

    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let launched = now_ms();
        // 上一轮开始的时刻；启动后还没收过时为空
        let mut last_round: Option<i64> = None;
        // 通知从哪个时刻算起：有邮箱收成功的那一轮开始的时刻，还没有时是启动的时刻（见 notify_anchor）
        let mut anchor = launched;
        let mut retry = Retry::default();
        let mut pause = FIRST_ROUND_DELAY;
        loop {
            tokio::select! {
                _ = tokio::time::sleep(pause) => {}
                _ = state.auto.wake.notified() => {}
            }
            pause = TICK;
            // 正在恢复备份：这期间不收，重启后按新的库重新开始
            if state.backup.restoring() {
                continue;
            }
            let forced = state.auto.forced.swap(false, Ordering::Relaxed);
            let settings = match state.core.receive_settings() {
                Ok(settings) => settings,
                Err(error) => {
                    eprintln!("读取收发设置时出错：{error}");
                    continue;
                }
            };
            let now = now_ms();
            let due = settings.auto_receive && next_due(last_round, retry, now, settings.auto_interval_minutes);
            if !(forced || due) {
                continue;
            }
            // 只提醒程序开着的这段时间里来的邮件：上一次有邮箱收成功的那一轮之后的，还没有时是启动之后的
            let since = anchor - SLACK_MS;
            match round(&app, &state, &settings, forced, since, now).await {
                // 到点照常从这一轮开始算；没有邮箱收成功又有网络失败时下一轮提早，有邮箱收成功才推进通知的起点
                Round::Done(summary) => {
                    last_round = Some(now);
                    retry = retry.after(&summary);
                    anchor = notify_anchor(anchor, now, &summary);
                }
                // 没有邮箱开着自动收取：不记时间，等有邮箱打开以后马上收第一轮
                Round::Idle => {}
                // 界面上正收着：等它结束，下一次醒来再试
                Round::Busy => {
                    if forced {
                        state.auto.forced.store(true, Ordering::Relaxed);
                    }
                }
            }
        }
    });
}

/// 快速重试的进度。一轮没有邮箱收成功、又有邮箱因网络失败（见 `RoundSummary::outage`）时开始；
/// 0 是没在重试；1 到 4 是下一次按第几步等；再大表示次数用完，按正常间隔。
/// 只有出现收成功的邮箱才清零：同一批里总在失败的坏邮箱（本机配置出错、微软邮箱还没定下通道）不会把它清掉。
/// 次数用完后再断网也不重新开始，免得服务器真在限流（回 UNAVAILABLE）时一直快速登录。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Retry(u8);

impl Retry {
    fn after(self, round: &RoundSummary) -> Self {
        if round.any_ok() {
            Retry(0)
        } else if round.outage() || (self.0 > 0 && round.failed > 0 && !round.halted) {
            // 断网：开始重试或者往下走一步。已经在重试时，开工的全失败了、只是没有网络类的，也走一步，
            // 免得一直按短间隔去收那几个坏邮箱
            Retry(self.0.saturating_add(1))
        } else {
            // 一个都没开工、被叫停、或者没在重试时全是别的失败：不算数
            self
        }
    }

    /// 距上一轮开始要等多久
    fn wait_ms(self, interval_ms: i64) -> i64 {
        match self.0 {
            n @ 1..=4 => RETRY_STEPS_MS[usize::from(n - 1)].min(interval_ms),
            _ => interval_ms,
        }
    }
}

/// 到没到该收的时候。系统时间被往回拨过的话直接算到点，免得等上很久。
fn next_due(last_round: Option<i64>, retry: Retry, now: i64, interval_minutes: u32) -> bool {
    let Some(at) = last_round else { return true };
    now < at || now - at >= retry.wait_ms(i64::from(interval_minutes) * 60_000)
}

/// 下一轮通知从哪个时刻算起（另往回多算 SLACK_MS）。有邮箱收成功才前进到这一轮开始的时刻；
/// 全部失败或者一个都没开工时不动：睡眠期间来的邮件要等网络恢复后那一轮收下来再提醒。
fn notify_anchor(anchor: i64, round_started: i64, round: &RoundSummary) -> i64 {
    if round.any_ok() { round_started } else { anchor }
}

enum Round {
    Done(RoundSummary),
    Idle,
    Busy,
}

async fn round(app: &AppHandle, state: &Arc<AppState>, settings: &ReceiveSettings, everyone: bool, since: i64, now: i64) -> Round {
    // 托盘里的「收取全部邮箱」不看开关，也不放慢凭据失效的邮箱
    let targets = if everyone { state.core.list_accounts() } else { state.core.auto_receive_targets(now) };
    let targets = match targets {
        Ok(targets) if targets.is_empty() => return Round::Idle,
        Ok(targets) => targets,
        Err(error) => {
            eprintln!("自动收取读取邮箱列表时出错：{error}");
            return Round::Idle;
        }
    };
    let before = match state.core.last_mail_id() {
        Ok(id) => id,
        Err(error) => {
            eprintln!("自动收取读取邮件编号时出错：{error}");
            return Round::Idle;
        }
    };
    // 只收新邮件。每个邮箱隔一阵（程序刚开时马上）照常对一次账，同步已读和服务器上的删除；
    // 其余的轮次只找新邮件，间隔设得很短也不费流量
    if receive::claim(state, targets.len(), ReceiveMode::Sync, ReceiveFolders::Incoming, true).is_err() {
        return Round::Busy;
    }
    let _ = app.emit(EVENT_RECEIVE_CHANGED, ());
    let summary = receive::run(app, state, targets, settings, ReceiveFolders::Incoming, ReceiveMode::Sync, true).await;
    if settings.notify_new_mail {
        notify(app, state, before, since, settings.notify_show_code);
    }
    Round::Done(summary)
}

fn notify(app: &AppHandle, state: &AppState, before: i64, since: i64, show_code: bool) {
    // 等验证码那边已经提醒过的要剔掉：多取几封，剔掉以后才列得满
    let extra = state.auto.told_after(before);
    let page = match state.core.new_mail(before, since, NOTICE_MAILS + extra) {
        Ok(page) => page,
        Err(error) => {
            eprintln!("自动收取查新邮件时出错：{error}");
            return;
        }
    };
    let page = state.auto.untold(page);
    let Some(notice) = Notice::compose(&page, show_code) else { return };
    show_notice(app, state, notice);
}

/// 发一条通知，记下它对应哪封邮件（点通知时打开）。
fn show_notice(app: &AppHandle, state: &AppState, notice: Notice) {
    let id = state.auto.remember(notice.mail);
    if let Err(error) = app.notification().builder().id(id).title(notice.title).body(notice.body).show() {
        eprintln!("发新邮件通知时出错：{error}");
    }
}

/// 等验证码等到的那一封：主窗口不在眼前（藏在托盘、最小化、被别的窗口挡住）时发一条通知。
/// 和自动收取的通知遵循同样的设置：新邮件通知关着就不发，关掉了显示验证码时正文里没有验证码。
/// 自动收取这一轮可能也收下了它：已经在那边的通知里提过就不再发；反过来这里记下以后，那边也不再提。
/// 窗口在眼前时界面上已经弹了提示，同样算提醒过。
pub(crate) fn notify_mail(app: &AppHandle, state: &AppState, row: &MailRow) {
    if !state.auto.tell(row.id) {
        return;
    }
    let settings = match state.core.receive_settings() {
        Ok(settings) => settings,
        Err(error) => {
            eprintln!("读取收发设置时出错：{error}");
            return;
        }
    };
    if let Some(notice) = single_notice(main_window_in_front(app), &settings, row) {
        show_notice(app, state, notice);
    }
}

/// 一封邮件的通知；窗口在眼前或者关了新邮件通知时不发。
fn single_notice(in_front: bool, settings: &ReceiveSettings, row: &MailRow) -> Option<Notice> {
    if in_front || !settings.notify_new_mail {
        return None;
    }
    Notice::compose(&MailPage { total: 1, items: vec![row.clone()] }, settings.notify_show_code)
}

/// 主窗口看得见、没最小化、正拿着焦点。哪一项判断不了（比如 Wayland 下）都当作不在眼前，照常通知。
fn main_window_in_front(app: &AppHandle) -> bool {
    app.get_webview_window(MAIN_WINDOW).is_some_and(|window| {
        window.is_visible().unwrap_or(false)
            && !window.is_minimized().unwrap_or(true)
            && window.is_focused().unwrap_or(false)
    })
}

/// 一条新邮件通知的文字。
struct Notice {
    title: String,
    body: String,
    /// 只有一封时，点通知直接打开它
    mail: Option<serde_json::Value>,
}

impl Notice {
    /// 没有新邮件时不发通知。一封时标题是发件人，正文是验证码、主题和收到它的邮箱；
    /// 多封合成一条，列出最新的几封。
    fn compose(page: &MailPage, show_code: bool) -> Option<Self> {
        let code = |row: &MailRow| row.code.as_deref().filter(|_| show_code).map(|code| format!("验证码 {code}"));
        let subject = |row: &MailRow| if row.subject.trim().is_empty() { "（无主题）".to_owned() } else { clip(&row.subject) };
        match (page.total, page.items.as_slice()) {
            (0, _) | (_, []) => None,
            (1, [row]) => {
                let mut lines: Vec<String> = code(row).into_iter().collect();
                lines.push(subject(row));
                lines.push(row.email.clone());
                Some(Self { title: sender_name(&row.sender), body: lines.join("\n"), mail: serde_json::to_value(row).ok() })
            }
            (total, rows) => {
                let mut lines: Vec<String> = rows
                    .iter()
                    .map(|row| {
                        let what = code(row).map_or_else(|| subject(row), |code| format!("{code} · {}", subject(row)));
                        format!("{}：{what}", sender_name(&row.sender))
                    })
                    .collect();
                if total > rows.len() {
                    lines.push(format!("还有 {} 封", total - rows.len()));
                }
                Some(Self { title: format!("收到 {total} 封新邮件"), body: lines.join("\n"), mail: None })
            }
        }
    }
}

/// 发件人的称呼：有名字用名字，没有就用地址。缓存里的发件人是「名字 <地址>」或者只有地址。
fn sender_name(sender: &str) -> String {
    let sender = sender.trim();
    let name = match sender.strip_suffix('>').and_then(|rest| rest.rsplit_once('<')) {
        Some((name, address)) => {
            let name = name.trim().trim_matches('"').trim();
            if name.is_empty() { address.trim() } else { name }
        }
        None => sender,
    };
    if name.is_empty() { "新邮件".to_owned() } else { clip(name) }
}

fn clip(text: &str) -> String {
    let text = text.trim();
    match text.char_indices().nth(NOTICE_TEXT) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// 把主窗口叫出来：藏在托盘里、最小化了、被别的窗口挡住，都回到眼前。
pub fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// 关主窗口时是不是改成藏起来。托盘没放成的话不藏：藏起来就再也找不回窗口了。
pub fn keeps_in_tray(app: &AppHandle) -> bool {
    app.tray_by_id(TRAY_ID).is_some()
        && app.state::<Arc<AppState>>().core.receive_settings().is_ok_and(|settings| settings.keep_in_tray)
}

/// 收发设置改了以后调用：托盘跟着设置走，定时任务马上按新的间隔重新算。
pub fn settings_changed(app: &AppHandle, state: &AppState, settings: &ReceiveSettings) {
    sync_tray(app, settings);
    state.auto.wake.notify_one();
}

/// 让托盘和设置一致：开了「留在托盘」就放上图标，关了就收起来。
fn sync_tray(app: &AppHandle, settings: &ReceiveSettings) {
    if let Err(error) = place_tray(app, settings) {
        eprintln!("放置托盘图标时出错：{error}");
    }
}

fn place_tray(app: &AppHandle, settings: &ReceiveSettings) -> tauri::Result<()> {
    let existing = app.tray_by_id(TRAY_ID);
    if !settings.keep_in_tray {
        if let Some(tray) = existing {
            tray.set_visible(false)?;
        }
        return Ok(());
    }
    let menu = Menu::with_items(
        app,
        &[
            &MenuItem::with_id(app, "show", "显示主窗口", true, None::<&str>)?,
            &MenuItem::with_id(app, "receive", "收取全部邮箱", true, None::<&str>)?,
            &MenuItem::with_id(app, "toggle", if settings.auto_receive { "暂停自动收取" } else { "恢复自动收取" }, true, None::<&str>)?,
            &MenuItem::with_id(app, "quit", "退出 FreeMail", true, None::<&str>)?,
        ],
    )?;
    if let Some(tray) = existing {
        tray.set_menu(Some(menu))?;
        return tray.set_visible(true);
    }
    let mut tray = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("FreeMail")
        .menu(&menu)
        // macOS 的习惯是点图标出菜单；别的系统左键回到窗口，右键出菜单
        .show_menu_on_left_click(cfg!(target_os = "macos"))
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => show_main_window(app),
            "receive" => {
                let state = app.state::<Arc<AppState>>();
                state.auto.forced.store(true, Ordering::Relaxed);
                state.auto.wake.notify_one();
            }
            "toggle" => toggle_auto_receive(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event
                && !cfg!(target_os = "macos")
            {
                show_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

/// 托盘菜单里的暂停或恢复：改的就是收发设置里的总开关，界面上看到的是同一个。
fn toggle_auto_receive(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    // 正在恢复备份时数据库不再写入
    if state.backup.restoring() {
        return;
    }
    let saved = state.core.receive_settings().and_then(|mut settings| {
        settings.auto_receive = !settings.auto_receive;
        state.core.save_receive_settings(settings)
    });
    match saved {
        Ok(settings) => {
            settings_changed(app, &state, &settings);
            let _ = app.emit(EVENT_RECEIVE_SETTINGS_CHANGED, ());
        }
        Err(error) => eprintln!("切换自动收取时出错：{error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freemail_core::receive::FolderKind;

    fn row(id: i64, sender: &str, subject: &str, code: Option<&str>) -> MailRow {
        MailRow {
            id,
            account_id: 1,
            email: "me@example.test".into(),
            folder: "INBOX".into(),
            kind: FolderKind::Inbox,
            subject: subject.into(),
            sender: sender.into(),
            recipients: None,
            received_at: 1,
            seen: false,
            code: code.map(String::from),
            link: None,
            attachment_count: None,
        }
    }

    fn text(page: &MailPage, show_code: bool) -> Option<(String, String, Option<i64>)> {
        Notice::compose(page, show_code).map(|notice| (notice.title, notice.body, notice.mail.map(|mail| mail["id"].as_i64().unwrap())))
    }

    #[test]
    fn 没有新邮件不发通知() {
        assert!(text(&MailPage { total: 0, items: vec![] }, true).is_none());
    }

    #[test]
    fn 一封新邮件的通知写出发件人验证码主题和邮箱() {
        let page = MailPage { total: 1, items: vec![row(7, "Example 账号 <no-reply@example.test>", "你的登录验证码", Some("604815"))] };
        assert_eq!(
            text(&page, true).unwrap(),
            ("Example 账号".into(), "验证码 604815\n你的登录验证码\nme@example.test".into(), Some(7))
        );
        // 设置里关掉以后通知里不出现验证码
        assert_eq!(text(&page, false).unwrap().1, "你的登录验证码\nme@example.test");
        let plain = MailPage { total: 1, items: vec![row(8, "news@example.test", "  ", None)] };
        assert_eq!(text(&plain, true).unwrap(), ("news@example.test".into(), "（无主题）\nme@example.test".into(), Some(8)));
    }

    #[test]
    fn 多封新邮件合成一条并说明还有几封() {
        let page = MailPage {
            total: 5,
            items: vec![
                row(3, "\"A\" <a@example.test>", "第一封", None),
                row(2, "<b@example.test>", "登录", Some("123456")),
                row(1, "", "第三封", None),
            ],
        };
        let (title, body, mail) = text(&page, true).unwrap();
        assert_eq!(title, "收到 5 封新邮件");
        assert_eq!(body, "A：第一封\nb@example.test：验证码 123456 · 登录\n新邮件：第三封\n还有 2 封");
        assert_eq!(mail, None, "好几封的通知点了只回到列表");
        assert!(!text(&page, false).unwrap().1.contains("123456"));
        // 正好列得完时不写还有几封
        let two = MailPage { total: 2, items: vec![row(2, "a@example.test", "甲", None), row(1, "b@example.test", "乙", None)] };
        assert_eq!(text(&two, true).unwrap().1, "a@example.test：甲\nb@example.test：乙");
    }

    #[test]
    fn 等到的验证码在窗口在眼前或关了通知时不发通知() {
        let settings = ReceiveSettings::default();
        assert!(settings.notify_new_mail && settings.notify_show_code, "缺省开着通知、显示验证码");
        let mail = row(9, "Example 账号 <no-reply@example.test>", "登录验证码", Some("482913"));
        assert!(single_notice(true, &settings, &mail).is_none(), "窗口在眼前时不打扰");
        let notice = single_notice(false, &settings, &mail).unwrap();
        assert_eq!((notice.title.as_str(), notice.mail.unwrap()["id"].as_i64()), ("Example 账号", Some(9)));
        assert!(notice.body.contains("验证码 482913"));
        let hidden = ReceiveSettings { notify_show_code: false, ..settings.clone() };
        assert!(!single_notice(false, &hidden, &mail).unwrap().body.contains("482913"), "关掉显示验证码时正文里没有");
        let off = ReceiveSettings { notify_new_mail: false, ..settings };
        assert!(single_notice(false, &off, &mail).is_none(), "关了新邮件通知就不发");
    }

    #[test]
    fn 等验证码和自动收取同一封邮件只提醒一次() {
        let ids = |page: &MailPage| page.items.iter().map(|row| row.id).collect::<Vec<_>>();
        let auto = AutoReceive::default();
        // 等验证码先等到了 9：自动收取这一轮的通知里不再提它
        assert!(auto.tell(9));
        assert!(!auto.tell(9), "已经提醒过的不再发");
        assert_eq!((auto.told_after(8), auto.told_after(9)), (1, 0), "编号不大于收取前的不会出现在这一轮里");
        let code = row(9, "Example 账号 <no-reply@example.test>", "登录验证码", Some("482913"));
        let page = auto.untold(MailPage { total: 2, items: vec![row(10, "a@example.test", "甲", None), code.clone()] });
        assert_eq!((page.total, ids(&page)), (1, vec![10]));
        assert_eq!(text(&page, true).unwrap().2, Some(10), "只剩一封时照常是单封的通知");
        // 这一轮只有它一封：不发通知
        assert!(text(&auto.untold(MailPage { total: 1, items: vec![code] }), true).is_none());
        // 反过来：自动收取先在通知里列出了 10，等验证码随后等到它时不再发
        assert!(!auto.tell(10));
        // 多取的那一封补上，列满三封；列不下的不算提醒过
        let many = [14, 13, 9, 12, 11].map(|id| row(id, "a@example.test", "新邮件", None));
        let page = auto.untold(MailPage { total: 6, items: many.to_vec() });
        assert_eq!((page.total, ids(&page)), (5, vec![14, 13, 12]));
        assert_eq!(text(&page, true).unwrap().1.lines().last(), Some("还有 2 封"));
        assert!(!auto.tell(12) && auto.tell(11), "列出来的算提醒过，没列出来的不算");
        // 只记最近的一批
        for id in 100..100 + TOLD_KEPT as i64 {
            auto.tell(id);
        }
        assert!(auto.tell(9), "太早的不再记着");
    }

    #[test]
    fn 超长的主题只取开头一段() {
        let long = "长".repeat(500);
        let page = MailPage { total: 1, items: vec![row(1, "a@example.test", &long, None)] };
        let body = text(&page, true).unwrap().1;
        assert_eq!(body.lines().next().unwrap().chars().count(), NOTICE_TEXT + 1);
    }

    #[test]
    fn 到点的判断按墙上时钟算() {
        let minute = 60_000;
        let is_due = |last, now, interval| next_due(last, Retry::default(), now, interval);
        assert!(is_due(None, 0, 5), "启动后第一轮马上收");
        assert!(!is_due(Some(1_000), 1_000 + 5 * minute - 1, 5));
        assert!(is_due(Some(1_000), 1_000 + 5 * minute, 5));
        // 睡了一夜醒来：早就过了间隔
        assert!(is_due(Some(1_000), 1_000 + 600 * minute, 5));
        // 系统时间被往回拨了
        assert!(is_due(Some(10 * minute), minute, 5));
    }

    fn summary(ok: usize, failed: usize, network: usize, halted: bool) -> RoundSummary {
        RoundSummary { ok, failed, network, halted }
    }

    #[test]
    fn 一轮因网络失败时按退避快速重试且次数用完不再重来() {
        let second = 1_000;
        let minute = 60 * second;
        let down = summary(0, 3, 3, false);
        // 连着六轮全部断网：每一步等多久
        let steps = |round: RoundSummary, interval_minutes: i64, rounds: usize| {
            let mut retry = Retry::default();
            (0..rounds).map(|_| { retry = retry.after(&round); retry.wait_ms(interval_minutes * minute) }).collect::<Vec<_>>()
        };
        assert_eq!(steps(down, 5, 6), [30 * second, minute, 2 * minute, 4 * minute, 5 * minute, 5 * minute], "四步以后回到正常间隔");
        assert_eq!(steps(down, 1, 5), [30 * second, minute, minute, minute, minute], "每一步都不超过正常间隔");
        // 十个邮箱里一个总因本机配置出错（或者是还没定下通道的微软邮箱），其余九个断网：照样快速重试
        let with_broken = summary(0, 10, 9, false);
        assert_eq!(steps(with_broken, 5, 5), [30 * second, minute, 2 * minute, 4 * minute, 5 * minute], "一个坏邮箱挡不住重试");
        // 次数用完以后再断网也不重新开始
        let mut spent = Retry::default();
        for _ in 0..300 {
            spent = spent.after(&down);
        }
        assert_eq!(spent.wait_ms(5 * minute), 5 * minute, "加到头也不回绕");
        assert_eq!(Retry(5).after(&with_broken), Retry(6), "用完以后夹着坏邮箱也不重新开始");

        // 到点的边界按退避算
        let first = Retry::default().after(&down);
        assert!(!next_due(Some(1_000), first, 1_000 + 30 * second - 1, 5));
        assert!(next_due(Some(1_000), first, 1_000 + 30 * second, 5));
        assert!(next_due(Some(10 * minute), first, minute, 5), "系统时间往回拨过：算到点");

        // 有一个收成功才清零；网络失败夹着别的失败仍往下走
        assert_eq!(Retry(5).after(&summary(1, 2, 2, false)), Retry(0));
        assert_eq!(Retry(2).after(&summary(0, 2, 1, false)), Retry(3));
        // 没在重试时全是别的失败：不开始
        assert_eq!(Retry(0).after(&summary(0, 2, 0, false)), Retry(0));
        // 已经在重试时全是别的失败（比如断网的邮箱刚被放慢，只剩坏邮箱）：也走一步，不会一直按短间隔收
        assert_eq!(Retry(2).after(&summary(0, 2, 0, false)), Retry(3));
        let mut stuck = Retry(1);
        for _ in 0..4 {
            stuck = stuck.after(&summary(0, 1, 0, false));
        }
        assert_eq!(stuck.wait_ms(5 * minute), 5 * minute, "四步以内回到正常间隔");
        // 叫停的、一个都没开工的：不算数
        assert_eq!(Retry(2).after(&summary(0, 1, 1, true)), Retry(2));
        assert_eq!(Retry(2).after(&summary(0, 1, 0, true)), Retry(2));
        assert_eq!(Retry(2).after(&summary(0, 0, 0, true)), Retry(2));
        assert_eq!(Retry(2).after(&summary(0, 0, 0, false)), Retry(2));
        // 叫停了但开工的有收成功的：照样清零
        assert_eq!(Retry(2).after(&summary(1, 1, 1, true)), Retry(0));
    }

    #[test]
    fn 通知起算点只在有邮箱收成功的轮次前进() {
        let anchor = 1_000;
        assert_eq!(notify_anchor(anchor, 9_000, &summary(0, 2, 2, false)), anchor, "全部失败不前进");
        assert_eq!(notify_anchor(anchor, 9_000, &summary(0, 2, 1, false)), anchor, "别的失败也一样");
        assert_eq!(notify_anchor(anchor, 9_000, &summary(0, 0, 0, true)), anchor, "一个都没开工不前进");
        assert_eq!(notify_anchor(anchor, 9_000, &summary(2, 1, 1, false)), 9_000, "有一个成功就前进");
        assert_eq!(notify_anchor(anchor, 9_000, &summary(1, 0, 0, true)), 9_000, "叫停了但开工的收成功了");

        // 睡醒：睡前那一轮成功；醒来那一轮全部断网，半分钟后重试成功。重试那一轮的通知仍从睡前那一轮算起
        let minute = 60_000;
        let slept = 100 * minute;
        let mut anchor = notify_anchor(0, slept, &summary(2, 0, 0, false));
        let mut retry = Retry::default();
        let woke = slept + 600 * minute;
        let down = summary(0, 2, 2, false);
        let since = anchor - SLACK_MS;
        assert_eq!(since, slept - SLACK_MS);
        retry = retry.after(&down);
        anchor = notify_anchor(anchor, woke, &down);
        let again = woke + 30_000;
        assert!(next_due(Some(woke), retry, again, 30), "间隔 30 分钟也只等半分钟");
        assert_eq!(anchor - SLACK_MS, since, "重试那一轮的通知起点还是睡前那一轮");
        let back = summary(2, 0, 0, false);
        retry = retry.after(&back);
        anchor = notify_anchor(anchor, again, &back);
        assert_eq!((retry, anchor), (Retry(0), again), "恢复以后回到正常节奏，起点前进到这一轮");
    }

    #[test]
    fn 通知对应的邮件只记最近的一批() {
        let auto = AutoReceive::default();
        let first = auto.remember(Some(serde_json::json!({ "id": 1 })));
        let several = auto.remember(None);
        assert_ne!(first, several);
        assert_eq!(auto.mail_of(first).unwrap()["id"], 1);
        assert!(auto.mail_of(several).is_none());
        assert!(auto.mail_of(9_999).is_none());
        for _ in 0..NOTICES_KEPT {
            auto.remember(None);
        }
        assert!(auto.mail_of(first).is_none(), "太早的通知不再记着");
    }
}
