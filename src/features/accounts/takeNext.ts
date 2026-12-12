// 取下一个未用邮箱的规则：侧栏怎么分桶、哪些邮箱能取、在哪个范围里按什么顺序挑。
// 纯函数，Node 测试直接引用（tests/account-used.test.mjs），所以除了同样是纯函数的 lib/account.ts 只用类型导入。
// 本地 API 的领取接口在 Rust 里照同样的规则挑号（crates/core/src/take.rs），两边共用 tests/fixtures/take-next-cases.json。
import type { AccountDto } from "@/ipc/types";
import { receiveFailed } from "../../lib/account.ts";

/** 在哪里挑：全部邮箱，或者某个分组（groupId 为 null 是未分组） */
export type TakeRange = { kind: "all" } | { kind: "group"; groupId: number | null };

/** 这个邮箱在侧栏归到哪个桶：所在的分组还在时是分组编号，未分组或指向已删分组的是 null */
export function bucketOf(account: { groupId: number | null }, groups: readonly { id: number }[]): number | null {
  const id = account.groupId;
  return id !== null && groups.some((group) => group.id === id) ? id : null;
}

/**
 * 侧栏分桶：分组按 groups 的顺序，未分组排最后（指向已删分组的也算未分组），组内保持 accounts 原顺序；
 * 空分组也给出，未分组总是最后一个桶。侧栏列表和取号都按这个顺序
 */
export function bucketize<A extends { groupId: number | null }, G extends { id: number }>(
  accounts: readonly A[],
  groups: readonly G[],
): { group: G | null; members: A[] }[] {
  const buckets = new Map<number | null, A[]>(groups.map((group) => [group.id, []]));
  buckets.set(null, []);
  for (const account of accounts) {
    const id = account.groupId !== null && buckets.has(account.groupId) ? account.groupId : null;
    buckets.get(id)!.push(account);
  }
  return [...groups.map((group) => ({ group, members: buckets.get(group.id)! })), { group: null, members: buckets.get(null)! }];
}

/** 不能取的原因：已用、正在检测、待检测、状态异常、最近一次收取失败 */
export type Blocker = "used" | "probing" | "pending" | "problem" | "receiveFailed";
export const BLOCKERS: readonly Blocker[] = ["used", "probing", "pending", "problem", "receiveFailed"];

type TakeFacts = Pick<AccountDto, "usedAt" | "probing" | "state" | "lastReceiveError" | "lastReceiveAt" | "lastProbeAt">;

/**
 * 这个邮箱为什么不能取；能取时为 null。按顺序判断：已用、正在检测、待检测、状态异常、最近一次收取失败。
 * 最近一次收取失败的拿到手也收不了信，所以不取；失败以后检测通过的照样能取
 */
export function takeBlocker(account: TakeFacts): Blocker | null {
  if (account.usedAt !== null) return "used";
  if (account.probing) return "probing";
  if (account.state === "new") return "pending";
  if (account.state !== "ok") return "problem";
  if (receiveFailed(account)) return "receiveFailed";
  return null;
}

export type TakeResult<A extends TakeFacts & { id: number } = AccountDto> =
  | { kind: "found"; account: A }
  | {
      kind: "none";
      /** empty：范围里一个邮箱都没有；allUsed：全部已用；notReady：有未用的，但都不能直接用 */
      reason: "empty" | "allUsed" | "notReady";
      /** 范围里的邮箱数 */
      total: number;
      counts: Record<Blocker, number>;
      /** 检测通过以后就能取的：待检测和最近一次收取失败的，保持顺序，不含正在检测的 */
      retry: number[];
    };

/**
 * 在范围里按侧栏顺序挑第一个能取的邮箱。skip 里的编号是正在写库的，当已用算。
 * 范围是分组时只看这一个分组，取完了不跑到别的分组
 */
export function pickNext<A extends TakeFacts & { id: number; groupId: number | null }>(input: {
  accounts: readonly A[];
  groups: readonly { id: number }[];
  range: TakeRange;
  skip?: ReadonlySet<number>;
}): TakeResult<A> {
  const { accounts, groups, range, skip } = input;
  const buckets = bucketize(accounts, groups);
  const pool = range.kind === "all"
    ? buckets.flatMap((bucket) => bucket.members)
    : (buckets.find((bucket) => (bucket.group?.id ?? null) === bucketOf({ groupId: range.groupId }, groups))?.members ?? []);
  const counts: Record<Blocker, number> = { used: 0, probing: 0, pending: 0, problem: 0, receiveFailed: 0 };
  const retry: number[] = [];
  for (const account of pool) {
    const blocker = skip?.has(account.id) ? "used" : takeBlocker(account);
    if (blocker === null) return { kind: "found", account };
    counts[blocker] += 1;
    if (blocker === "pending" || blocker === "receiveFailed") retry.push(account.id);
  }
  const reason = pool.length === 0 ? "empty" : counts.used === pool.length ? "allUsed" : "notReady";
  return { kind: "none", reason, total: pool.length, counts, retry };
}
