// node --test tests/mail-trash-batch.test.mjs（Node 22.18+，无第三方依赖）
import test from "node:test";
import assert from "node:assert/strict";
import { trashBatch } from "../src/features/mail/trashBatch.ts";

test("同一封只提交一次，单封错误或移动结果未知时不重发，其他目标照常处理", async () => {
  const rows = [{ id: 9, accountId: 10 }, { id: 11, accountId: 10 }, { id: 9, accountId: 10 }, { id: 33, accountId: 10 }];
  const visited = [], counts = [];
  const result = await trashBatch(rows, async id => {
    visited.push(id);
    if (id === 11) throw new Error("移动结果未知");
  }, n => counts.push(n));
  assert.deepEqual(visited, [9, 11, 33]);
  assert.deepEqual(counts, [1, 2, 3]);
  assert.deepEqual([...result.moved], [9, 33]);
  assert.deepEqual([...result.errors.keys()], [11]);
  assert.equal(result.errors.get(11).message, "移动结果未知");
});

test("并行不超过三个账号，每个账号串行，未选邮件不会被补进来", async () => {
  const targets = [1, 2, 3, 4, 5, 6].flatMap(accountId =>
    [1, 3].map(offset => ({ accountId, id: accountId * 100 + offset })));
  const liveAccounts = new Set(), visited = [];
  let peak = 0;
  const { moved, errors } = await trashBatch(targets, async id => {
    const account = Math.floor(id / 100);
    assert.ok(!liveAccounts.has(account));
    liveAccounts.add(account);
    peak = Math.max(peak, liveAccounts.size);
    await new Promise(resolve => setTimeout(resolve, 4));
    visited.push(id);
    liveAccounts.delete(account);
  }, () => {});
  assert.equal(peak, 3);
  assert.equal(errors.size, 0);
  assert.equal(moved.size, targets.length);
  assert.deepEqual(visited.sort((a, b) => a - b), targets.map(row => row.id));
});

test("空选区不执行任何操作", async () => {
  let calls = 0;
  const result = await trashBatch([], async () => { calls++; }, () => { calls++; });
  assert.equal(calls, 0); assert.equal(result.moved.size, 0); assert.equal(result.errors.size, 0);
});
