// 邮件"收到多久了"的相对时间。纯函数，不 import 任何运行时模块，Node 测试直接引用（tests/latest-code.test.mjs）。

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
