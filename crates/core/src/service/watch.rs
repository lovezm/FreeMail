//! 等验证码：用户在界面上点了「等验证码」以后，盯着选中的几个邮箱，等一封新到的验证码或验证链接邮件。
//! 同一批里验证码优先：一次查到两种时先取带验证码的，没有才取只有链接的。等待目标为「只要验证码」时，
//! 只有链接的邮件不算等到。
//!
//! 这里只管什么时候收、收哪个、怎么判断等到了；收取和查本机由调用方传进来（见 `WatchSource`），
//! 测试里换成假的，用 tokio 的暂停时钟推进时间。
//!
//! - 每个邮箱每 5 秒收一次，上一次没收完不开新的；每秒查一次本机，别处（手动收取、自动收取、本地 API）
//!   收下来的也算。IMAP 邮箱每次收取都要登录一次，5 分钟最多约 60 次，和本地 API 的 wait 同级。
//! - 只有网络错误重试，并且按邮箱退避（5、10、20 秒，最长 30 秒）。Graph 的 5xx 和重试用完的 429 限流
//!   也报网络错误（见 `graph::get_optional`），退避免得越限越狠。授权、协议之类的错误重试也没用，
//!   反复登录还可能让服务器把账号锁住，直接把这个邮箱移出。

use std::time::Duration;

use futures::FutureExt;
use futures::future::BoxFuture;
use serde::Serialize;
use tokio::sync::watch as signal;
use tokio::task::JoinHandle;
use tokio::time::{Instant, MissedTickBehavior};

use crate::model::Account;
use crate::receive::{MailFilter, MailPage, MailRow, MailScope, Wanted};
use crate::{Error, Result};

/// 等新邮件期间，同一个邮箱每隔这么久收取一次。本地 API 的 wait 也用它。
pub const WAIT_POLL: Duration = Duration::from_secs(5);
/// 等新邮件期间，每隔这么久看一眼本机有没有（别处触发的收取也可能把它收下来）。
pub const WAIT_TICK: Duration = Duration::from_secs(1);
/// 等新邮件时只认邮件时间在开始等待前这么久以内的。
/// 没有它的话，邮箱有积压时第一次收取下载下来的旧验证码也会被当成新的。留出几分钟是为了容忍本机时钟不准。
pub const WAIT_LOOKBACK_MS: i64 = 5 * 60 * 1000;
/// 开始等待前这么久以内到达、还没读的验证码或验证链接邮件直接算等到：用户常常先在网页上点发送，过一会儿才回来点等验证码。
pub const WATCH_EARLIER_MS: i64 = 2 * 60 * 1000;
/// 网络出错时同一个邮箱最长隔这么久再收。
pub const WATCH_BACKOFF_MAX: Duration = Duration::from_secs(30);
/// 一次最多盯这么多个邮箱。
pub const WATCH_ACCOUNTS: usize = 10;
/// 可以选的等待时长（秒）。
pub const WATCH_SECONDS: [u64; 3] = [60, 180, 300];
/// 开始前要跳过的邮件（这次运行里已经复制过验证码、复制或打开过验证链接的）最多这么多封。
pub const WATCH_SKIP_LIMIT: usize = 200;
/// 开始前查"刚到的验证码或验证链接"时看最新的这么多封。
const PRECHECK_LIMIT: usize = 20;

/// 等什么：只要验证码，还是验证码或验证链接都行（默认）。
/// 不直接用 `Wanted`：等待不能只等链接，类型上就排除掉。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum WatchWant {
    Code,
    #[default]
    Any,
}

impl WatchWant {
    /// 界面传来的写法，只认 "code" 和 "any"。
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "code" => Some(Self::Code),
            "any" => Some(Self::Any),
            _ => None,
        }
    }

    /// 查本机时的条件。
    fn has(self) -> Wanted {
        match self {
            Self::Code => Wanted::Code,
            Self::Any => Wanted::Any,
        }
    }
}

/// 为什么中途停下。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Halt {
    /// 用户点了取消
    Cancelled,
    /// 开始恢复备份了：数据库马上要被换掉
    Restoring,
}

/// 收不了、已经不再等的一个邮箱。
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchFailure {
    pub account_id: i64,
    pub email: String,
    pub message: String,
}

/// 等什么、等到什么时候。
pub struct WatchPlan {
    /// 要盯的邮箱，调用方已经核对过都还在
    pub targets: Vec<Account>,
    /// 只等寄给这个地址的（别名、加号地址或 `*@域名`）
    pub recipient: Option<String>,
    /// 开始前查到这些邮件时不算等到：这次运行里已经复制过它们的验证码，或者复制、打开过它们的验证链接了
    pub skip: Vec<i64>,
    /// 等什么
    pub want: WatchWant,
    pub deadline: Instant,
}

/// 每一拍汇报一次的进度。
pub struct WatchProgress<'a> {
    /// 离截止还有多久
    pub left: Duration,
    /// 已经移出、不再等的邮箱
    pub dropped: &'a [WatchFailure],
}

/// 等的结果。
#[derive(Debug)]
pub enum WatchOutcome {
    /// 等到了。`earlier` 表示这封在开始等待前就已经收下来了
    Found { mail: MailRow, earlier: bool },
    /// 到点了还没等到。`skipped` 是各个邮箱头一回收完以后又收下来、符合条件，但邮件时间比起点早了
    /// `WAIT_LOOKBACK_MS` 以上、没算进来的封数。头一回收取下载下来的是积压的旧邮件，那些不算；
    /// 之后刚到的还这么"旧"，多半是这台电脑的时钟不准
    Timeout { skipped: usize },
    Halted(Halt),
    Failed { reason: String, errors: Vec<WatchFailure> },
}

/// 由调用方提供：收取和查本机。
pub trait WatchSource: Send + Sync {
    /// 目前最大的邮件编号，比它大的就是之后才收下来的
    fn last_mail_id(&self) -> Result<i64>;
    /// 在目标邮箱的来信（收件箱和垃圾箱）里查，从新到旧
    fn search(&self, scope: &MailScope, filter: &MailFilter<'_>, limit: usize) -> Result<MailPage>;
    /// 增量收一次这个邮箱的来信。收了返回真；邮箱正被别处占用时不排队，返回假（别处可能正在下载积压的邮件）。
    /// 返回的任务会放到后台跑完，等待结束了也不会被中途丢下
    fn fetch(&self, account: Account) -> BoxFuture<'static, Result<bool>>;
    /// 正在恢复备份
    fn restoring(&self) -> bool {
        false
    }
}

/// 一次收取：结束时连同结束的时刻一起交回来，下一次从那时算起。
type Fetching = JoinHandle<(Result<bool>, Instant)>;

/// 一个还在等的邮箱。
struct Mailbox<'a> {
    account: &'a Account,
    running: Option<Fetching>,
    /// 最早什么时候开始下一次收取
    next: Instant,
    /// 接连出了几次网络错误
    failures: u32,
    /// 已经真正收完过一次：积压的邮件到那时都下载下来了
    caught_up: bool,
}

/// 结算一个邮箱的结果。
enum Settled {
    /// 照常等：还在收、收完了，或者网络出错要过一会儿再收
    Keep,
    /// 头一回真正收完
    CaughtUp,
    /// 收不了，要移出
    Drop(String),
}

/// 网络错误后隔多久再收：5、10、20 秒，以后都是 30 秒。
fn backoff(failures: u32) -> Duration {
    let doubled = WAIT_POLL.saturating_mul(1 << failures.saturating_sub(1).min(8));
    doubled.min(WATCH_BACKOFF_MAX)
}

/// 这个邮箱的收取结束了就记下结果，算好下一次什么时候收。
fn settle(mailbox: &mut Mailbox<'_>) -> Settled {
    let Some(mut handle) = mailbox.running.take_if(|handle| handle.is_finished()) else {
        return Settled::Keep;
    };
    match (&mut handle).now_or_never() {
        // 已经结束但这次没轮到取结果：下一拍再看
        None => {
            mailbox.running = Some(handle);
            Settled::Keep
        }
        Some(Ok((Ok(received), ended))) => {
            mailbox.failures = 0;
            mailbox.next = ended + WAIT_POLL;
            // 被别处占着、这次没真去收的不算收完：别处可能正在下载积压的邮件
            if received && !mailbox.caught_up {
                mailbox.caught_up = true;
                Settled::CaughtUp
            } else {
                Settled::Keep
            }
        }
        Some(Ok((Err(Error::Network(_)), ended))) => {
            mailbox.failures += 1;
            mailbox.next = ended + backoff(mailbox.failures);
            Settled::Keep
        }
        // 授权、协议、邮箱中途被删（NotFound）、密钥、数据库……重试也没用
        Some(Ok((Err(error), _))) => Settled::Drop(error.to_string()),
        Some(Err(_)) => Settled::Drop("收取任务意外结束".to_owned()),
    }
}

fn read_failed(error: Error) -> WatchOutcome {
    WatchOutcome::Failed { reason: format!("读取本机邮件时出错：{error}"), errors: Vec::new() }
}

/// 开始前查到的几封里挑一封：去掉跳过的，先取第一封有验证码的，没有再取第一封只有链接的。
/// `rows` 已经按等待目标筛过：只要验证码时这里不会有只带链接的。
fn pick(rows: Vec<MailRow>, skip: &[i64]) -> Option<MailRow> {
    let (codes, links): (Vec<MailRow>, Vec<MailRow>) =
        rows.into_iter().filter(|row| !skip.contains(&row.id)).partition(|row| row.code.is_some());
    codes.into_iter().next().or_else(|| links.into_iter().next())
}

/// 全部邮箱都收不了时的说明。只等一个邮箱是最常见的用法，不能写成"这几个"。
fn all_dropped(count: usize) -> String {
    if count == 1 { "这个邮箱收不了".to_owned() } else { format!("这 {count} 个邮箱都收不了") }
}

/// 等一封新到的验证码或验证链接邮件（同一批里验证码优先），直到等到、到点、被叫停，或者全部邮箱都收不了。
///
/// 第 0 秒先收一次；之后每一拍（1 秒）依次：看停没停、结算收完的、查本机、看还有没有邮箱能收、
/// 看到没到点、开始到时间的收取、汇报进度。`now` 是现在的毫秒时间戳，测试里换成固定的值。
pub async fn watch_code(
    plan: &WatchPlan,
    source: &dyn WatchSource,
    mut stop: signal::Receiver<Option<Halt>>,
    now: fn() -> i64,
    mut report: impl FnMut(WatchProgress<'_>),
) -> WatchOutcome {
    // 被移出的邮箱也照样查本机：它的邮件可能被别处收下来
    let scope = MailScope::Accounts { ids: plan.targets.iter().map(|account| account.id).collect() };
    let recipient = plan.recipient.as_deref();
    let started = now();
    // 先记起点、再预检：两步之间到的邮件编号比起点大，后面照样看得到；反过来会漏掉
    let newer_than = match source.last_mail_id() {
        Ok(id) => id,
        Err(error) => return read_failed(error),
    };
    let earlier = MailFilter {
        recipient,
        has: Some(plan.want.has()),
        unseen: true,
        after: Some(started - WATCH_EARLIER_MS),
        ..MailFilter::default()
    };
    match source.search(&scope, &earlier, PRECHECK_LIMIT) {
        Ok(page) => {
            if let Some(mail) = pick(page.items, &plan.skip) {
                let earlier = mail.id <= newer_than;
                return WatchOutcome::Found { mail, earlier };
            }
        }
        Err(error) => return read_failed(error),
    }

    // 不要求未读：别处读过了也算等到。时间早于起点几分钟以前的不算，见 `WAIT_LOOKBACK_MS`。
    // 每一拍先查带验证码的；没有、而且也等链接时，再查带链接的。验证码那一查为空时，查到的一定只有链接
    let fresh_code = MailFilter {
        recipient,
        has: Some(Wanted::Code),
        newer_than: Some(newer_than),
        after: Some(started - WAIT_LOOKBACK_MS),
        ..MailFilter::default()
    };
    let fresh = match plan.want {
        WatchWant::Code => vec![fresh_code],
        WatchWant::Any => vec![fresh_code, MailFilter { has: Some(Wanted::Link), ..fresh_code }],
    };
    let begin = Instant::now();
    let mut boxes: Vec<Mailbox<'_>> = plan
        .targets
        .iter()
        .map(|account| Mailbox { account, running: None, next: begin, failures: 0, caught_up: false })
        .collect();
    let mut dropped: Vec<WatchFailure> = Vec::new();
    // 各个邮箱头一回收完时库里最大的邮件编号：比它大的才是之后刚到的，用来数时间太早的邮件
    let mut caught_up: Vec<(i64, i64)> = Vec::new();
    // 不用 interval：它的第一拍立刻返回，第 0 秒会多跑一轮
    let mut ticks = tokio::time::interval_at(begin + WAIT_TICK, WAIT_TICK);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);

    loop {
        let halted = *stop.borrow_and_update();
        if let Some(why) = halted {
            return WatchOutcome::Halted(why);
        }
        if source.restoring() {
            return WatchOutcome::Halted(Halt::Restoring);
        }

        // 结算已经收完的；收不了的移出
        let mut kept = Vec::with_capacity(boxes.len());
        for mut mailbox in boxes {
            match settle(&mut mailbox) {
                Settled::Keep => kept.push(mailbox),
                Settled::CaughtUp => {
                    match source.last_mail_id() {
                        Ok(id) => caught_up.push((mailbox.account.id, id)),
                        Err(error) => return read_failed(error),
                    }
                    kept.push(mailbox);
                }
                Settled::Drop(message) => dropped.push(WatchFailure {
                    account_id: mailbox.account.id,
                    email: mailbox.account.email.clone(),
                    message,
                }),
            }
        }
        boxes = kept;

        for filter in &fresh {
            match source.search(&scope, filter, 1) {
                Ok(page) => {
                    if let Some(mail) = page.items.into_iter().next() {
                        return WatchOutcome::Found { mail, earlier: false };
                    }
                }
                Err(error) => return read_failed(error),
            }
        }
        // 上面已经查过本机，相当于看了最后一眼
        if boxes.is_empty() {
            return WatchOutcome::Failed { reason: all_dropped(dropped.len()), errors: dropped };
        }
        let at = Instant::now();
        if at >= plan.deadline {
            // 刚才查过，符合条件、时间也够新的一封都没有：这里数到的都是时间太早的
            let mut skipped = 0;
            for &(id, from) in &caught_up {
                let since =
                    MailFilter { after: None, newer_than: Some(from), has: Some(plan.want.has()), ..fresh_code };
                match source.search(&MailScope::Accounts { ids: vec![id] }, &since, 1) {
                    Ok(page) => skipped += page.total,
                    Err(error) => return read_failed(error),
                }
            }
            return WatchOutcome::Timeout { skipped };
        }
        for mailbox in boxes.iter_mut().filter(|mailbox| mailbox.running.is_none() && at >= mailbox.next) {
            let fetch = source.fetch(mailbox.account.clone());
            mailbox.running = Some(tokio::spawn(async move {
                let result = fetch.await;
                (result, Instant::now())
            }));
        }
        report(WatchProgress { left: plan.deadline - at, dropped: &dropped });

        tokio::select! {
            _ = ticks.tick() => {}
            _ = tokio::time::sleep_until(plan.deadline) => {}
            changed = stop.changed() => {
                // 发信号的一方没了：当作取消
                if changed.is_err() {
                    return WatchOutcome::Halted(Halt::Cancelled);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "watch_tests.rs"]
mod tests;
