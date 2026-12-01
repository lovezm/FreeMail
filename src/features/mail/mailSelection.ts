// 批量勾选只保存当前页的稳定编号，和阅读窗格的当前邮件相互独立。
export interface MailSelection {
  ids: ReadonlySet<number>;
  anchor: number | null;
}
export const emptyMailSelection = (): MailSelection => ({ ids: new Set(), anchor: null });

export function pickMail(prev: MailSelection, page: readonly number[], id: number,
  toggle: boolean, range: boolean): MailSelection {
  if (!page.includes(id)) return prev;
  const ids = new Set(page.filter(i => prev.ids.has(i)));
  const start = prev.anchor === null ? -1 : page.indexOf(prev.anchor);
  if (range && start >= 0) {
    const end = page.indexOf(id);
    const selected = toggle ? ids : new Set<number>();
    for (const n of page.slice(Math.min(start, end), Math.max(start, end) + 1)) selected.add(n);
    return { ids: selected, anchor: prev.anchor };
  }
  if (!toggle) return { ids: new Set([id]), anchor: id };
  if (ids.has(id)) ids.delete(id); else ids.add(id);
  return { ids, anchor: id };
}

export function pruneMailSelection(prev: MailSelection, visible: ReadonlySet<number>): MailSelection {
  const ids = new Set([...prev.ids].filter(id => visible.has(id)));
  const anchor = prev.anchor !== null && visible.has(prev.anchor) ? prev.anchor : null;
  return ids.size === prev.ids.size && anchor === prev.anchor ? prev : { ids, anchor };
}

/** 菜单打开时冻结两套目标。即使右键位于选区外，也不选中它，不更改原选区。 */
export function mailMenuSnapshot<T extends { id: number }>(row: T, page: readonly T[], selected: ReadonlySet<number>) {
  return { row, checked: page.filter(r => selected.has(r.id)) };
}

/** 只根据本地账号主键确定归属，不使用发件人、收件人或邮件编号猜测账号。 */
export function ownersOfSelectedMail<T extends { id: number }>(
  rows: readonly { accountId: number }[], accounts: readonly T[],
): T[] | null {
  const accountsById = new Map(accounts.map(account => [account.id, account]));
  const owners: T[] = [];
  for (const id of new Set(rows.map(row => row.accountId))) {
    const owner = accountsById.get(id);
    if (!owner) return null;
    owners.push(owner);
  }
  return owners;
}
