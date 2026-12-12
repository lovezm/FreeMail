// 批量勾选只保存当前页的稳定编号，和阅读窗格的当前邮件相互独立。
export interface MailSelection {
  ids: ReadonlySet<number>;
  anchor: number | null;
  /**
   * 这份勾选只是点开一封时顺带勾上的那一封（不带修饰键点一行会顺带勾上它，原有行为），不是用户主动勾的。
   * 换一封读时跟着清掉（见 followReading）；翻页拦不拦、键盘操作作用于哪几封都不把它算作勾选（见 chosenMarks）
   */
  opened?: boolean;
}
export const emptyMailSelection = (): MailSelection => ({ ids: new Set(), anchor: null });
const NO_MARKS: ReadonlySet<number> = new Set();

/** 不带修饰键点一封：打开它，顺带勾上它，Shift 连选的起点也是它 */
export function openedMail(id: number): MailSelection {
  return { ids: new Set([id]), anchor: id, opened: true };
}

/**
 * 正在读的换了一封（J、K、走过页尾或页首翻页、删掉以后接着打开下一封）：
 * 勾选只是点开上一封时顺带勾上的，就清掉它，Shift 连选的起点换成正在读的这封；用户主动勾的原样留着
 */
export function followReading(prev: MailSelection, reading: number | null): MailSelection {
  if (!prev.opened || (reading !== null && prev.ids.has(reading))) return prev;
  return { ids: new Set(), anchor: reading };
}

/** 用户主动勾的那些：点开时顺带勾上的那一封不算 */
export function chosenMarks(selection: MailSelection): ReadonlySet<number> {
  return selection.opened ? NO_MARKS : selection.ids;
}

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
  // 顺带勾选的标记留着：剔除的是别的邮件时，剩下的仍是点开时顺带勾上的那一封
  return ids.size === prev.ids.size && anchor === prev.anchor ? prev : { ...prev, ids, anchor };
}

/** 菜单打开时冻结两套目标。即使右键位于选区外，也不选中它，不更改原选区。 */
export function mailMenuSnapshot<T extends { id: number }>(row: T, page: readonly T[], selected: ReadonlySet<number>) {
  return { row, checked: page.filter(r => selected.has(r.id)) };
}

// 下面几个给键盘操作用：J、K 移动的光标，以及 U、Delete 作用于哪几封。

/** J、K 走一步的结果：本页的某一封；走过首尾时是要翻页的方向；本页没有邮件时是 null */
export type CursorStep = { id: number } | { edge: 1 | -1 } | null;

/**
 * 从 from 往前或往后走一步；走过最后一行或第一行时返回 { edge }。
 * from 不在本页、但给了 lastAt（上一次所在的行号）时，从那个位置接着走：
 * 往下取 lastAt 这一行（原来那封消失后，后面的补了上来），往上取 lastAt - 1；越界同样返回 { edge }。
 * from 和 lastAt 都没有时，往下从第一行开始，往上从最后一行开始。
 */
export function stepMail(pageIds: readonly number[], from: number | null, step: 1 | -1, lastAt: number | null = null): CursorStep {
  if (!pageIds.length) return null;
  const found = from === null ? -1 : pageIds.indexOf(from);
  let at: number;
  if (found >= 0) at = found + step;
  else if (lastAt !== null) at = step > 0 ? lastAt : lastAt - 1;
  else at = step > 0 ? 0 : pageIds.length - 1;
  if (at < 0) return { edge: -1 };
  if (at >= pageIds.length) return { edge: 1 };
  return { id: pageIds[at] };
}

/** 当前邮件：焦点所在的那一行优先，其次是阅读窗格里开着的那封；都必须在本页 */
export function currentMailId(pageIds: readonly number[], focusedId: number | null, readingId: number | null): number | null {
  if (focusedId !== null && pageIds.includes(focusedId)) return focusedId;
  if (readingId !== null && pageIds.includes(readingId)) return readingId;
  return null;
}

/**
 * 键盘操作作用于哪几封。当前这封是焦点所在的那一行；焦点不在任何一行上时，是阅读窗格里开着的那封，
 * 但它不在勾选里、又勾了别的邮件时不算：macOS 上点复选框不给它焦点，按键要作用于刚勾的那几封，不能落到正在读的那封上。
 * 当前这封在勾选里、而且勾了不止一封时，作用于全部勾选；没有当前邮件但有勾选时，也作用于勾选；
 * 否则只作用于当前这封，不改原来的勾选（和右键未勾选的邮件一样）。`batch` 表示作用于勾选的那一批
 */
export function keyboardTargets<T extends { id: number }>(page: readonly T[], marked: ReadonlySet<number>, focused: number | null, reading: number | null = null): { rows: T[]; batch: boolean } {
  const checked = page.filter((row) => marked.has(row.id));
  const find = (id: number | null) => id === null ? undefined : page.find((item) => item.id === id);
  const row = find(focused) ?? (!checked.length || (reading !== null && marked.has(reading)) ? find(reading) : undefined);
  if (!row) return { rows: checked, batch: checked.length > 0 };
  if (marked.has(row.id) && checked.length > 1) return { rows: checked, batch: true };
  return { rows: [row], batch: false };
}

/** U 键：其中有未读就全部标为已读，否则全部标为未读。只列出状态真的会变的 */
export function seenToggle<T extends { id: number; seen: boolean }>(rows: readonly T[]): { ids: number[]; seen: boolean } {
  const seen = rows.some((row) => !row.seen);
  return { ids: rows.filter((row) => row.seen !== seen).map((row) => row.id), seen };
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
