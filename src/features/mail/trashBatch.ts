// 每个账号内串行移动；不同账号最多同时三个。只执行打开确认框时冻结的邮件编号，失败不重发。
export async function trashBatch<T extends { id: number; accountId: number }>(
  snapshot: readonly T[],
  move: (id: number) => Promise<void>,
  progress: (finished: number) => void,
) {
  const accounts = new Map<number, T[]>();
  const unique = new Set<number>();
  for (const row of snapshot) {
    if (unique.has(row.id)) continue;
    unique.add(row.id);
    const rows = accounts.get(row.accountId);
    if (rows) rows.push(row);
    else accounts.set(row.accountId, [row]);
  }
  const queues = [...accounts.values()];
  const moved = new Set<number>();
  const errors = new Map<number, unknown>();
  let next = 0;
  let finished = 0;
  async function worker() {
    while (next < queues.length) {
      const queue = queues[next++];
      for (const row of queue) {
        try { await move(row.id); moved.add(row.id); }
        catch (error) { errors.set(row.id, error); }
        progress(++finished);
      }
    }
  }
  await Promise.all(Array.from({ length: Math.min(3, queues.length) }, worker));
  return { moved, errors };
}
