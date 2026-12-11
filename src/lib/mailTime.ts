// 邮件"收到多久了"的相对时间、邮件列表里的时间写法。纯函数，不 import 任何运行时模块，
// Node 测试直接引用（tests/latest-code.test.mjs、tests/mail-time.test.mjs）。
// 日期格式在模块加载时按当时的时区定下：程序运行中改了系统时区，要重启以后才按新时区写。

/** 收到多久了：时间未知、刚刚，或者若干秒、分钟、小时、天以前（向下取整） */
export type MailAge = { unit: "unknown" } | { unit: "now" } | { unit: "seconds" | "minutes" | "hours" | "days"; count: number };

/** 验证码收到超过这么久，提示里提醒一句「这是较早的验证码」 */
export const STALE_CODE_MS = 10 * 60_000;
/** 这么短以内都算「刚刚收到」 */
const JUST_NOW_MS = 5_000;

/**
 * 邮件时间 `receivedAt` 离现在 `now` 多久。时间为 0（不知道）时是 unknown；
 * 差值很小或者是负的（本机时钟比对方服务器慢）时是 now。
 */
export function mailAge(receivedAt: number, now: number): MailAge {
  if (!(receivedAt > 0)) return { unit: "unknown" };
  const diff = now - receivedAt;
  if (diff < JUST_NOW_MS) return { unit: "now" };
  const seconds = Math.floor(diff / 1000);
  if (seconds < 60) return { unit: "seconds", count: seconds };
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return { unit: "minutes", count: minutes };
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return { unit: "hours", count: hours };
  return { unit: "days", count: Math.floor(hours / 24) };
}

/** 文案键和插值，例如 ["mail.age.minutes", { count: 3 }] */
export function ageKey(age: MailAge): [string, { count?: number }] {
  return ["mail.age." + age.unit, "count" in age ? { count: age.count } : {}];
}

/** 是不是较早的验证码：超过 10 分钟（正好 10 分钟不算）。时间未知时不算 */
export function isStaleCode(receivedAt: number, now: number): boolean {
  return receivedAt > 0 && now - receivedAt > STALE_CODE_MS;
}

const MINUTE = 60_000;
/** 邮件时间比本机晚这么多以内都写「刚刚」：对方服务器时钟快一点很常见，共用时钟也最多落后约一分半 */
const FUTURE_SLACK_MS = 5 * MINUTE;
/** Date 能表示的最大毫秒数，超出时 Intl 会抛错 */
const MAX_TIME = 8.64e15;
/** 能当成时间显示的：为 0（不知道）、负数、NaN、超出 Date 范围的都不算 */
const valid = (ms: number) => ms > 0 && ms <= MAX_TIME;
// 小时一律用 hourCycle: "h23"：有的 ICU 在 hour12: false 下会写出「24:05」
const CLOCK = new Intl.DateTimeFormat("zh-CN", { hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
const MONTH_DAY = new Intl.DateTimeFormat("zh-CN", { month: "long", day: "numeric" });
const DATE = new Intl.DateTimeFormat("zh-CN", { year: "numeric", month: "numeric", day: "numeric" });
const FULL = new Intl.DateTimeFormat("zh-CN", { year: "numeric", month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23" });

/** `now` 那天往前推 daysBack 天（负数往后）的本地零点。用 setDate 按日历推，跨夏令时也对 */
export function dayStart(now: number, daysBack = 0): number {
  const d = new Date(now);
  d.setDate(d.getDate() - daysBack);
  return d.setHours(0, 0, 0, 0);
}

/**
 * 邮件列表里的时间：文案键和插值。一分钟以内（含比本机晚 5 分钟以内的）写「刚刚」，一小时以内写「N 分钟前」，
 * 今天写时刻，昨天写「昨天」加时刻，今年写月日，更早或更晚的年份写完整日期。今天、昨天按本地日历日算
 */
export function listTimeKey(receivedAt: number, now: number): [string, Record<string, string | number>] {
  if (!valid(receivedAt)) return ["mail.time.unknown", {}];
  const diff = now - receivedAt;
  if (diff >= -FUTURE_SLACK_MS && diff < MINUTE) return ["mail.time.justNow", {}];
  if (diff >= MINUTE && diff < 60 * MINUTE) return ["mail.age.minutes", { count: Math.floor(diff / MINUTE) }];
  const today = dayStart(now);
  if (receivedAt >= today && receivedAt < dayStart(now, -1)) return ["mail.time.today", { time: CLOCK.format(receivedAt) }];
  if (receivedAt >= dayStart(now, 1) && receivedAt < today) return ["mail.time.yesterday", { time: CLOCK.format(receivedAt) }];
  const sameYear = new Date(receivedAt).getFullYear() === new Date(now).getFullYear();
  return ["mail.time.date", { date: (sameYear ? MONTH_DAY : DATE).format(receivedAt) }];
}

/** 精确到秒的完整时间，例如「2026/1/5 00:07:09」，鼠标停留时显示；时间不合法时是空串 */
export function fullTime(receivedAt: number): string {
  return valid(receivedAt) ? FULL.format(receivedAt) : "";
}

/** 给 time 元素的 dateTime 用的标准写法；时间不合法时不写 */
export function isoTime(receivedAt: number): string | undefined {
  return valid(receivedAt) ? new Date(receivedAt).toISOString() : undefined;
}
