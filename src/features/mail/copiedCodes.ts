// 本次运行里复制过验证码的邮件编号。只在内存里，不落盘，关掉程序就忘。
// 用处：列表里复制过的验证码标签变淡；Shift+C 据此提醒「这封之前复制过」；开始等验证码时跳过这些邮件。

import { create } from "zustand";

/** 最多记这么多封，超过了忘掉最早的 */
const LIMIT = 500;

/** 插入顺序就是复制的先后，最近复制的在最后 */
export const useCopiedCodes = create<{ ids: ReadonlySet<number> }>(() => ({ ids: new Set<number>() }));

export function markCodeCopied(id: number): void {
  useCopiedCodes.setState(({ ids }) => {
    const next = new Set(ids);
    // 再复制一次就挪到最后
    next.delete(id);
    next.add(id);
    for (const oldest of next) {
      if (next.size <= LIMIT) break;
      next.delete(oldest);
    }
    return { ids: next };
  });
}

export function isCodeCopied(id: number): boolean {
  return useCopiedCodes.getState().ids.has(id);
}

/** 最近复制过的若干封，给等验证码的 skip 用 */
export function recentCopiedIds(limit = 200): number[] {
  return [...useCopiedCodes.getState().ids].slice(-limit);
}
