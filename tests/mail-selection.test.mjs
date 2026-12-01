// 使用 Node 22.18+：pnpm test:mail-selection
import test from "node:test";
import assert from "node:assert/strict";
import { emptyMailSelection, pickMail, pruneMailSelection, mailMenuSnapshot, ownersOfSelectedMail } from "../src/features/mail/mailSelection.ts";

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
