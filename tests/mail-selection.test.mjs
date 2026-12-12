// 使用 Node 22.18+：pnpm test:mail-selection
import test from "node:test";
import assert from "node:assert/strict";
import { emptyMailSelection, pickMail, pruneMailSelection, mailMenuSnapshot, ownersOfSelectedMail, stepMail, currentMailId, keyboardTargets, seenToggle, openedMail, followReading, chosenMarks } from "../src/features/mail/mailSelection.ts";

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

test("J、K 走一步：走过首尾时给出翻页方向，不在本页时往下从第一行、往上从最后一行开始", () => {
  assert.deepEqual(stepMail(ids, 4, 1), { id: 19 });
  assert.deepEqual(stepMail(ids, 4, -1), { id: 82 });
  assert.deepEqual(stepMail(ids, 82, -1), { edge: -1 }, "第一行再往上：翻回上一页");
  assert.deepEqual(stepMail(ids, 77, 1), { edge: 1 }, "最后一行再往下：翻到下一页");
  assert.deepEqual(stepMail(ids, null, 1), { id: 82 });
  assert.deepEqual(stepMail(ids, null, -1), { id: 77 });
  assert.deepEqual(stepMail(ids, 1000, 1), { id: 82 }, "刷新后不在本页了，从头开始");
  assert.deepEqual(stepMail(ids, 1000, -1), { id: 77 });
  assert.equal(stepMail([], null, 1), null, "本页没有邮件（翻页后还在读取）：不拦按键");
  assert.equal(stepMail([], 4, -1, 2), null);
  assert.deepEqual(stepMail([5], 5, 1), { edge: 1 }, "只有一封时两头都是边");
  assert.deepEqual(stepMail([5], 5, -1), { edge: -1 });
});

test("当前这封从列表里消失以后，从上次所在的位置接着走", () => {
  // 开着「未读」读完第 3 行那封，它从列表里消失，后面的补了上来
  const after = [82, 4, 19, 12, 77];
  assert.deepEqual(stepMail(after, 43, 1, 3), { id: 12 }, "往下取原来那一行，就是补上来的那封");
  assert.deepEqual(stepMail(after, 43, -1, 3), { id: 19 }, "往上取前一行");
  assert.deepEqual(stepMail(after, null, 1, 3), { id: 12 }, "焦点不在列表里时一样");
  assert.deepEqual(stepMail(after, 43, 1, 0), { id: 82 });
  assert.deepEqual(stepMail(after, 43, -1, 0), { edge: -1 }, "原来在第一行：往上就是翻回上一页");
  assert.deepEqual(stepMail(after, 43, 1, 5), { edge: 1 }, "原来在最后一行：往下就是翻到下一页");
  assert.deepEqual(stepMail(after, 43, -1, 5), { id: 77 });
  assert.deepEqual(stepMail(after, 43, 1, 9), { edge: 1 }, "记下的位置超出本页：越界");
  // 当前这封还在本页时不看记下的位置
  assert.deepEqual(stepMail(after, 4, 1, 3), { id: 19 });
  assert.deepEqual(stepMail(after, 4, -1, 3), { id: 82 });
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

test("点开时顺带勾上的那一封：换一封读时清掉，不算主动勾选；主动勾的原样留着", () => {
  const pick = r => ({ ids: r.rows.map(row => row.id), batch: r.batch });
  // 点开 4：顺带勾上它，连选起点是它
  const opened = openedMail(4);
  assert.deepEqual(picked(opened), [4]);
  assert.equal(opened.anchor, 4);
  assert.equal(followReading(opened, 4), opened, "还在读这一封时不动");
  // 按 J 换成 19：顺带的勾选清掉，连选起点换成 19
  const moved = followReading(opened, 19);
  assert.deepEqual(picked(moved), []);
  assert.equal(moved.anchor, 19);
  assert.equal(moved.opened, undefined, "清掉以后就不再是顺带的勾选");
  assert.deepEqual(picked(pickMail(moved, ids, 12, false, true)), [19, 43, 12], "Shift 连选从正在读的这封算起");
  assert.deepEqual(followReading(opened, null), { ids: new Set(), anchor: null }, "阅读窗格关掉了");
  // 主动勾的：多封、Shift 连选、勾复选框，换一封读都不动
  const chosen = pickMail(opened, ids, 43, true, false);
  assert.deepEqual(picked(chosen), [4, 43]);
  assert.equal(followReading(chosen, 19), chosen);
  const ranged = pickMail(emptyMailSelection(), ids, 4, false, true);
  assert.equal(followReading(ranged, 19), ranged);
  const ticked = pickMail(emptyMailSelection(), ids, 4, true, false);
  assert.equal(followReading(ticked, 19), ticked, "只勾了一封、正好是读过的那封，也是主动勾的");
  // 翻页拦不拦、键盘操作作用于哪几封：顺带的勾选不算
  assert.equal(chosenMarks(opened).size, 0);
  assert.equal(chosenMarks(ticked), ticked.ids);
  assert.deepEqual(pick(keyboardTargets(rows, chosenMarks(opened), null, 19)), { ids: [19], batch: false }, "还没清掉时也落到正在读的那封上");
  assert.deepEqual(pick(keyboardTargets(rows, chosenMarks(ticked), null, 19)), { ids: [4], batch: true }, "主动勾的照旧作用于勾选");
  // 刷新剔除别的邮件时，顺带勾选的标记留着
  const pruned = pruneMailSelection({ ...openedMail(4), ids: new Set([4, 1000]) }, new Set(ids));
  assert.deepEqual(picked(pruned), [4]);
  assert.equal(pruned.opened, true);
  assert.equal(pruneMailSelection(opened, new Set(ids)), opened);
});

test("U 键：有未读就全部标为已读，否则全部标为未读，只列出会变的", () => {
  const mail = [{ id: 1, seen: true }, { id: 2, seen: false }, { id: 3, seen: true }];
  assert.deepEqual(seenToggle(mail), { ids: [2], seen: true });
  assert.deepEqual(seenToggle(mail.map(m => ({ ...m, seen: true }))), { ids: [1, 2, 3], seen: false });
  assert.deepEqual(seenToggle([{ id: 9, seen: false }]), { ids: [9], seen: true });
  assert.deepEqual(seenToggle([]), { ids: [], seen: false });
});
