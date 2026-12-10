// 使用 Node 22.18+：pnpm test:mail-selection
import test from "node:test";
import assert from "node:assert/strict";
import { emptyMailSelection, pickMail, pruneMailSelection, mailMenuSnapshot, ownersOfSelectedMail, stepCursor, currentMailId, keyboardTargets, seenToggle } from "../src/features/mail/mailSelection.ts";

const ids = [82, 4, 19, 43, 12, 77];
const rows = ids.map((id, i) => ({ id, accountId: i % 2, subject: "相同标题" }));
const start = () => emptyMailSelection();
const picked = state => ids.filter(id => state.ids.has(id));

test("普通点击只选本行；独立勾选可叠加、取消，不按相同标题合并", () => {
  let s = pickMail(start(), ids, 4, false, false);
  s = pickMail(s, ids, 43, true, false);
  assert.deepEqual(picked(s), [4, 43]);
  s = pickMail(s, ids, 4, true, false);
  assert.deepEqual(picked(s), [43]);
  assert.deepEqual(picked(pickMail(s, ids, 77, false, false)), [77]);
});

test("Shift 区间按当前显示顺序取，可反向、缩小，也可与已有选择合并", () => {
  let s = pickMail(start(), ids, 43, false, false);
  s = pickMail(s, ids, 82, false, true);
  assert.deepEqual(picked(s), [82, 4, 19, 43]);
  s = pickMail(s, ids, 19, false, true);
  assert.deepEqual(picked(s), [19, 43]);
  s = pickMail(s, ids, 77, true, true);
  assert.deepEqual(picked(s), [19, 43, 12, 77]);
});

test("右键未选邮件冻结独立两套目标，列表重排或重选不改变已经打开的批量操作", () => {
  let s = pickMail(start(), ids, 4, true, false);
  s = pickMail(s, ids, 43, true, false);
  const page = [...rows], menu = mailMenuSnapshot(rows[0], page, s.ids);
  assert.equal(menu.row.id, 82);
  assert.deepEqual(menu.checked.map(r => r.id), [4, 43]);
  page.reverse(); s = pickMail(s, ids, 82, false, false);
  assert.deepEqual(menu.checked.map(r => r.id), [4, 43]);
  assert.deepEqual(picked(s), [82]);
  assert.deepEqual(mailMenuSnapshot(rows[0], rows, start().ids).checked, []);
});

test("刷新剔除不可见编号和区间锚点，不将已移除编号换成同一行号的新邮件", () => {
  const old = { ids: new Set([82, 1000]), anchor: 1000 };
  const s = pruneMailSelection(old, new Set(ids));
  assert.deepEqual(picked(s), [82]); assert.equal(s.anchor, null);
  assert.equal(pruneMailSelection(s, new Set(ids)), s);
  assert.deepEqual(picked(pickMail(old, ids, 4, false, true)), [4]);
  assert.deepEqual(mailMenuSnapshot(rows[1], rows, old.ids).checked.map(r => r.id), [82]);
});

test("导出只按选中邮件的本机所属账号去重，不使用发件人、邮件编号或整个账号列表", () => {
  const accounts = [4, 19, 82].map(id => ({ id, email: `owner${id}@example.invalid` }));
  const checked = [82, 4, 82].map(accountId => ({ id: 19, accountId, sender: accounts[1].email }));
  assert.deepEqual(ownersOfSelectedMail(checked, accounts), [accounts[2], accounts[0]]);
  assert.deepEqual(ownersOfSelectedMail([], accounts), []);
  assert.equal(ownersOfSelectedMail([...checked, { accountId: 1000 }], accounts), null);
});

test("J、K 移动光标：停在首尾，不在本页时往下从第一行、往上从最后一行开始", () => {
  assert.equal(stepCursor(ids, 4, 1), 19);
  assert.equal(stepCursor(ids, 4, -1), 82);
  assert.equal(stepCursor(ids, 82, -1), 82, "第一行再往上停住");
  assert.equal(stepCursor(ids, 77, 1), 77, "最后一行再往下停住，不自动翻页");
  assert.equal(stepCursor(ids, null, 1), 82);
  assert.equal(stepCursor(ids, null, -1), 77);
  assert.equal(stepCursor(ids, 1000, 1), 82, "刷新后不在本页了，从头开始");
  assert.equal(stepCursor(ids, 1000, -1), 77);
  assert.equal(stepCursor([], null, 1), null);
});

test("当前邮件：焦点所在的行优先，其次是正在读的那封，都要在本页", () => {
  assert.equal(currentMailId(ids, 19, 4), 19);
  assert.equal(currentMailId(ids, null, 4), 4, "macOS 上点按钮不给焦点，退回到正在读的那封");
  assert.equal(currentMailId(ids, 1000, 4), 4, "焦点所在的行刷新后不见了");
  assert.equal(currentMailId(ids, null, 1000), null);
  assert.equal(currentMailId([], 19, 4), null);
});

test("键盘操作的对象：当前这封在多封勾选里时作用于勾选，否则只动它自己，不改原来的勾选", () => {
  const marked = new Set([4, 43]);
  const pick = r => ({ ids: r.rows.map(row => row.id), batch: r.batch });
  assert.deepEqual(pick(keyboardTargets(rows, marked, 43)), { ids: [4, 43], batch: true });
  assert.deepEqual(pick(keyboardTargets(rows, marked, 19)), { ids: [19], batch: false }, "当前这封不在勾选里");
  assert.deepEqual(pick(keyboardTargets(rows, new Set([19]), 19)), { ids: [19], batch: false }, "只勾了它自己");
  assert.deepEqual(pick(keyboardTargets(rows, marked, null)), { ids: [4, 43], batch: true }, "没有当前邮件时作用于勾选");
  assert.deepEqual(pick(keyboardTargets(rows, new Set(), null)), { ids: [], batch: false });
  assert.deepEqual(pick(keyboardTargets(rows, new Set([4, 1000]), null)), { ids: [4], batch: true }, "不在本页的勾选不算");
  assert.deepEqual([...marked], [4, 43], "不改原来的勾选");
});

test("焦点不在任何一行上时：勾了别的邮件就作用于勾选，不落到正在读的那封上（macOS 上点复选框不给它焦点）", () => {
  const pick = r => ({ ids: r.rows.map(row => row.id), batch: r.batch });
  const marked = new Set([4, 43]);
  assert.deepEqual(pick(keyboardTargets(rows, marked, null, 19)), { ids: [4, 43], batch: true }, "正在读的那封不在勾选里");
  assert.deepEqual(pick(keyboardTargets(rows, new Set([19, 4]), null, 19)), { ids: [4, 19], batch: true }, "正在读的那封在多封勾选里");
  assert.deepEqual(pick(keyboardTargets(rows, new Set([19]), null, 19)), { ids: [19], batch: false }, "只勾了正在读的那封：就是它自己");
  assert.deepEqual(pick(keyboardTargets(rows, new Set(), null, 19)), { ids: [19], batch: false }, "没有勾选时退回正在读的那封");
  assert.deepEqual(pick(keyboardTargets(rows, new Set(), null, 1000)), { ids: [], batch: false }, "正在读的那封不在本页");
  assert.deepEqual(pick(keyboardTargets(rows, marked, 19, 43)), { ids: [19], batch: false }, "焦点在某一行上时以那一行为准");
  assert.deepEqual(pick(keyboardTargets(rows, marked, 1000, 19)), { ids: [4, 43], batch: true }, "焦点所在的行刷新后不见了");
});

test("U 键：有未读就全部标为已读，否则全部标为未读，只列出会变的", () => {
  const mail = [{ id: 1, seen: true }, { id: 2, seen: false }, { id: 3, seen: true }];
  assert.deepEqual(seenToggle(mail), { ids: [2], seen: true });
  assert.deepEqual(seenToggle(mail.map(m => ({ ...m, seen: true }))), { ids: [1, 2, 3], seen: false });
  assert.deepEqual(seenToggle([{ id: 9, seen: false }]), { ids: [9], seen: true });
  assert.deepEqual(seenToggle([]), { ids: [], seen: false });
});
