// 等验证码在界面上的几条规则：可选的时长、什么时候不能开始、倒计时怎么写。
// 纯函数，不 import 任何运行时模块，Node 测试直接引用（tests/latest-code.test.mjs）。上限和后端一致。

/** 可以选的等待时长（秒） */
export const WATCH_SECONDS = [60, 180, 300] as const;
/** 一次最多盯这么多个邮箱 */
export const WATCH_ACCOUNTS = 10;
/** 没选过时用 3 分钟 */
export const WATCH_DEFAULT = 180;

/** 记住的时长；不合法（没存过、被改坏了）时回到 3 分钟 */
export function pickSeconds(raw: string | null): number {
  const seconds = Number(raw);
  return (WATCH_SECONDS as readonly number[]).includes(seconds) ? seconds : WATCH_DEFAULT;
}

/** 不能开始的原因：范围里没有邮箱、正在等、邮箱太多 */
export type WatchBlock = { key: "noScope" } | { key: "busy" } | { key: "tooMany"; count: number };

export function watchBlock(count: number, watching: boolean): WatchBlock | null {
  if (count <= 0) return { key: "noScope" };
  if (watching) return { key: "busy" };
  if (count > WATCH_ACCOUNTS) return { key: "tooMany", count };
  return null;
}

/** 剩余时间，例如 42 → "0:42"，180 → "3:00" */
export function formatLeft(seconds: number): string {
  const total = Math.max(0, Math.ceil(seconds));
  return `${Math.floor(total / 60)}:${String(total % 60).padStart(2, "0")}`;
}
