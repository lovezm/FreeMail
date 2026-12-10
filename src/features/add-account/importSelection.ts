// 预检表的勾选规则。纯函数，单元测试直接 import，运行时不 import 任何东西。
// 勾选按小写邮箱记住，只记用户改过的；改了文本、行号变了也不会勾错行。

import type { ImportPick, ImportRow, ImportRowStatus } from "../../ipc/types";

/** 这一行能不能勾：新账号能勾；凭据有变化的已有账号只在选择了更新时能勾 */
export function selectable(row: ImportRow, updateExisting: boolean): boolean {
  return row.status === "new" || (updateExisting && (row.status === "changed" || row.status === "rotated"));
}

/** 用户没动过时勾不勾：新账号勾；凭据有变化的随"更新"开关；本机换过令牌的不勾，免得旧令牌冲掉新的 */
export function defaultChecked(row: ImportRow, updateExisting: boolean): boolean {
  return row.status === "new" || (updateExisting && row.status === "changed");
}

/** 记勾选状态用的键 */
export function checkKey(row: ImportRow): string {
  return row.email?.toLowerCase() ?? `#${row.lineNo}`;
}

export function isChecked(row: ImportRow, checks: Record<string, boolean>, updateExisting: boolean): boolean {
  if (!selectable(row, updateExisting)) return false;
  return checks[checkKey(row)] ?? defaultChecked(row, updateExisting);
}

/** 交给后端的勾选：行号加邮箱 */
export function picksFor(rows: ImportRow[], checks: Record<string, boolean>, updateExisting: boolean): ImportPick[] {
  return rows
    .filter((row) => row.email !== null && isChecked(row, checks, updateExisting))
    .map((row) => ({ lineNo: row.lineNo, email: row.email as string }));
}

/** 勾选了几个新账号、几个要更新的已有账号 */
export function countChecked(rows: ImportRow[], checks: Record<string, boolean>, updateExisting: boolean): { add: number; update: number } {
  let add = 0;
  let update = 0;
  for (const row of rows) {
    if (!isChecked(row, checks, updateExisting)) continue;
    if (row.status === "new") add += 1;
    else update += 1;
  }
  return { add, update };
}

/** 统计条上的几类，点一下按它筛选表格。除了 all，每种状态正好归一类，各类加起来等于总行数 */
export type ImportFilter = "all" | "new" | "updatable" | "same" | "problem" | "duplicate";

const FILTERS: Record<Exclude<ImportFilter, "all">, ImportRowStatus[]> = {
  new: ["new"],
  updatable: ["changed", "rotated"],
  same: ["same"],
  problem: ["invalid", "unmatched", "conflict"],
  duplicate: ["duplicate"],
};

export function matchesFilter(row: ImportRow, filter: ImportFilter): boolean {
  return filter === "all" || FILTERS[filter].includes(row.status);
}

export function filterCounts(rows: ImportRow[]): Record<ImportFilter, number> {
  const counts: Record<ImportFilter, number> = { all: rows.length, new: 0, updatable: 0, same: 0, problem: 0, duplicate: 0 };
  for (const row of rows) {
    for (const key of Object.keys(FILTERS) as Exclude<ImportFilter, "all">[]) {
      if (FILTERS[key].includes(row.status)) counts[key] += 1;
    }
  }
  return counts;
}
