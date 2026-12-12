// 侧栏算「留意」用的当前时刻，由侧栏提供。悬停提示里的令牌天数也按它算：
// 计数、筛选和提示用同一个时刻，不会出现提示写着已满 60 天、计数和筛选却还没算进去的情况。
import { createContext, useContext } from "react";

export const AttentionNow = createContext<number | null>(null);

/** 侧栏给的时刻；不在侧栏里（没有提供）时按当下算 */
export function useAttentionNow(): number {
  return useContext(AttentionNow) ?? Date.now();
}
