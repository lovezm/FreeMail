// 本次运行里复制过验证码、复制或打开过验证链接的邮件编号。只在内存里，不落盘，关掉程序就忘。
// 分两份记：
//   · ids：复制过验证码的。列表里复制过的验证码标签变淡；Shift+C 据此提醒「这封之前复制过」。
//   · handled：复制过验证码，或者复制、打开过验证链接的，以及等到链接以后点了「接着等验证码」的。开始等验证码时跳过这些邮件。
// 只复制了链接的邮件不进 ids：同一封既有验证码又有链接时，验证码标签不该变淡，Shift+C 也不该误报。

import { create } from "zustand";

/** 每份最多记这么多封，超过了忘掉最早的 */
const LIMIT = 500;

/** 插入顺序就是复制的先后，最近复制的在最后 */
export const useCopiedCodes = create<{ ids: ReadonlySet<number>; handled: ReadonlySet<number> }>(() => ({
  ids: new Set<number>(),
  handled: new Set<number>(),
}));

/** 记下一封：再记一次就挪到最后，超过上限忘掉最早的 */
function remember(set: ReadonlySet<number>, id: number): Set<number> {
  const next = new Set(set);
  next.delete(id);
  next.add(id);
  for (const oldest of next) {
    if (next.size <= LIMIT) break;
    next.delete(oldest);
  }
  return next;
}

/** 复制过这封的验证码 */
export function markCodeCopied(id: number): void {
  useCopiedCodes.setState(({ ids, handled }) => ({ ids: remember(ids, id), handled: remember(handled, id) }));
}

/** 复制或打开过这封的验证链接（或者等到它以后点了「接着等验证码」）：只进等待的跳过名单，不影响验证码标签和「之前复制过」的提醒 */
export function markLinkUsed(id: number): void {
  useCopiedCodes.setState(({ handled }) => ({ handled: remember(handled, id) }));
}

export function isCodeCopied(id: number): boolean {
  return useCopiedCodes.getState().ids.has(id);
}

/** 最近复制过验证码、复制或打开过验证链接的若干封，给等验证码的 skip 用 */
export function recentCopiedIds(limit = 200): number[] {
  return [...useCopiedCodes.getState().handled].slice(-limit);
}
