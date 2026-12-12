// 使用 Node 22.18+：pnpm test:account-used
import test from "node:test";
import assert from "node:assert/strict";
import zh from "../src/locales/zh-CN.json" with { type: "json" };
import shared from "./fixtures/take-next-cases.json" with { type: "json" };
import { BLOCKERS, bucketOf, bucketize, pickNext, takeBlocker } from "../src/features/accounts/takeNext.ts";

const groups = [{ id: 10, name: "注册" }, { id: 20, name: "备用" }, { id: 30, name: "空的" }];
/** 能取的邮箱；extra 里覆盖要改的几项 */
const box = (id, groupId, extra = {}) => ({
  id, email: `box${id}@example.test`, groupId, usedAt: null, probing: false, state: "ok",
  lastProbeAt: 1_000, lastReceiveAt: null, lastReceiveError: null, ...extra,
});
const ids = (list) => list.map((a) => a.id);

test("分桶顺序和侧栏一致：分组按分组列表的顺序、未分组最后、指向已删分组的算未分组、组内保持原顺序、空分组也给出", () => {
  const accounts = [box(1, null), box(2, 20), box(3, 10), box(4, 99), box(5, 20), box(6, 10)];
  const buckets = bucketize(accounts, groups);
  assert.deepEqual(buckets.map((b) => b.group?.id ?? null), [10, 20, 30, null]);
  assert.deepEqual(buckets.map((b) => ids(b.members)), [[3, 6], [2, 5], [], [1, 4]]);
  assert.equal(bucketOf(box(7, 20), groups), 20);
  assert.equal(bucketOf(box(8, 99), groups), null, "指向已删分组的算未分组");
  assert.equal(bucketOf(box(9, null), groups), null);
  // 没有分组时只有未分组一个桶
  assert.deepEqual(bucketize([box(1, 5)], []).map((b) => [b.group, ids(b.members)]), [[null, [1]]]);
});

test("按分桶顺序挑：跳过已用、异常、待检测、检测中、最近一次收取失败的；失败以后检测通过的照样能取", () => {
  const all = { kind: "all" };
  const accounts = [
    box(1, null),
    box(2, 10, { usedAt: 5 }),
    box(3, 10, { state: "error" }),
    box(4, 10, { state: "new", lastProbeAt: null }),
    box(5, 10, { probing: true }),
    box(6, 10, { lastReceiveAt: 2_000, lastReceiveError: "连接超时" }),
    box(7, 10, { state: "auth_required" }),
    box(8, 20, { lastReceiveAt: 500, lastReceiveError: "旧的失败" }),
    box(9, 20),
  ];
  assert.deepEqual(accounts.map(takeBlocker), [null, "used", "problem", "pending", "probing", "receiveFailed", "problem", null, null]);
  const result = pickNext({ accounts, groups, range: all });
  assert.equal(result.kind, "found");
  // 分组 10 里都不能取，分组 20 的第一个是收取失败以后又检测通过的
  assert.equal(result.account.id, 8, "按侧栏顺序：分组在前，未分组排最后");
  // 检测中优先于状态：正在检测的旧状态不可信
  assert.equal(takeBlocker(box(1, null, { probing: true, state: "error" })), "probing");
  // 已用优先于一切
  assert.equal(takeBlocker(box(1, null, { usedAt: 1, state: "new" })), "used");
  // 失败以后没检测过（上次检测为空）也算收取失败
  assert.equal(takeBlocker(box(1, null, { lastProbeAt: null, lastReceiveAt: 1, lastReceiveError: "x" })), "receiveFailed");
});

test("范围：分组里、未分组里、全部；分组里取完了不跑到别的分组", () => {
  const accounts = [box(1, null), box(2, 99), box(3, 10, { usedAt: 1 }), box(4, 20), box(5, 10)];
  const take = (range) => {
    const result = pickNext({ accounts, groups, range });
    return result.kind === "found" ? result.account.id : result.reason;
  };
  assert.equal(take({ kind: "all" }), 5);
  assert.equal(take({ kind: "group", groupId: 10 }), 5);
  assert.equal(take({ kind: "group", groupId: 20 }), 4);
  assert.equal(take({ kind: "group", groupId: null }), 1, "未分组");
  assert.equal(take({ kind: "group", groupId: 30 }), "empty", "空分组不跑到别的分组");
  const used = accounts.map((a) => (a.groupId === 10 ? { ...a, usedAt: 9 } : a));
  const inGroup = pickNext({ accounts: used, groups, range: { kind: "group", groupId: 10 } });
  assert.equal(inGroup.kind, "none");
  assert.equal(inGroup.reason, "allUsed", "分组里都已用，不跑到别的分组");
  assert.equal(inGroup.total, 2);
  // 指向已删分组的范围按未分组算
  assert.equal(take({ kind: "group", groupId: 99 }), 1);
});

test("正在写库的当已用跳过", () => {
  const accounts = [box(1, 10), box(2, 10), box(3, 20)];
  const first = pickNext({ accounts, groups, range: { kind: "all" }, skip: new Set([1]) });
  assert.equal(first.account.id, 2);
  const none = pickNext({ accounts, groups, range: { kind: "group", groupId: 10 }, skip: new Set([1, 2]) });
  assert.deepEqual([none.reason, none.counts.used], ["allUsed", 2]);
});

test("三种取不到的原因、各项计数，以及检测后能取的只含待检测和收取失败的并保持顺序", () => {
  assert.deepEqual(pickNext({ accounts: [], groups, range: { kind: "all" } }), {
    kind: "none", reason: "empty", total: 0, counts: { used: 0, probing: 0, pending: 0, problem: 0, receiveFailed: 0 }, retry: [],
  });
  const usedUp = pickNext({ accounts: [box(1, 10, { usedAt: 1 }), box(2, null, { usedAt: 2 })], groups, range: { kind: "all" } });
  assert.deepEqual([usedUp.reason, usedUp.total, usedUp.retry], ["allUsed", 2, []]);
  const accounts = [
    box(1, null, { lastReceiveAt: 3_000, lastReceiveError: "网络错误" }),
    box(2, 10, { usedAt: 7 }),
    box(3, 10, { state: "new", lastProbeAt: null }),
    box(4, 10, { probing: true, state: "new" }),
    box(5, 20, { state: "auth_required" }),
    box(6, 20, { state: "new", lastProbeAt: null }),
  ];
  const result = pickNext({ accounts, groups, range: { kind: "all" } });
  assert.equal(result.kind, "none");
  assert.equal(result.reason, "notReady");
  assert.equal(result.total, 6);
  assert.deepEqual(result.counts, { used: 1, probing: 1, pending: 2, problem: 1, receiveFailed: 1 });
  assert.deepEqual(result.retry, [3, 6, 1], "按侧栏顺序，不含正在检测和异常的");
  assert.deepEqual(BLOCKERS, ["used", "probing", "pending", "problem", "receiveFailed"]);
});

test("和 Rust 共用的取号样例：找到的编号，或者取不到的原因、总数和各项计数一致", () => {
  // 同一份样例也由 crates/core/src/take.rs 的测试跑一遍，本地 API 的领取和界面按 N 取号规则一致
  const sharedGroups = shared.groups.map((id) => ({ id }));
  assert.ok(shared.cases.length >= 10);
  for (const { name, accounts, range, expect } of shared.cases) {
    const result = pickNext({ accounts, groups: sharedGroups, range });
    if ("found" in expect) {
      assert.equal(result.kind, "found", name);
      assert.equal(result.account.id, expect.found, name);
    } else {
      assert.equal(result.kind, "none", name);
      assert.deepEqual([result.reason, result.total, result.counts], [expect.reason, expect.total, expect.counts], name);
    }
  }
});

test("取号、已用标记、按清单选中的文案和插值占位都在", () => {
  const { take, used, selectByList, filter, menu } = zh.accounts;
  // 写库失败的提示写明是哪个邮箱：连取时先前那次失败，不会让人以为是后来取的那个没标上
  for (const k of ["taken", "undone", "markFailed"]) assert.ok(take[k].includes("{{email}}"), k);
  for (const k of ["copied", "copyFailed", "copy", "undo", "undoneHint", "undoFailed", "noAccounts", "filtering", "takeAll", "rangeUngrouped"]) assert.ok(take[k], k);
  for (const k of ["empty", "allUsed", "notReady"]) assert.ok(take[k].includes("{{range}}"), k);
  // 范围以「里」结尾，数字前要有空格：「分组「X」里全部 5 个邮箱都已用过」
  assert.ok(take.allUsed.includes("{{range}}全部 {{count}} 个") && take.allUsed.includes("都已用过"));
  assert.ok(take.probe.includes("{{count}}") && take.rangeGroup.includes("{{name}}"));
  for (const k of BLOCKERS.filter((b) => b !== "used")) assert.ok(take.parts[k].includes("{{count}}"), "parts." + k);
  assert.ok(take.parts.receiveFailed.startsWith("最近一次收取失败") && take.parts.pending.startsWith("待检测"));
  for (const k of ["badge", "mark", "unmark", "failed"]) assert.ok(used[k], k);
  assert.ok(used.tooltip.includes("{{time}}") && used.marked.includes("{{count}}") && used.unmarked.includes("{{count}}"));
  assert.ok(filter.unused && filter.unusedHint.includes("{{count}}") && filter.unusedHint.includes("N"));
  for (const k of ["menu", "title", "description", "input", "placeholder", "checking", "aliasLoading", "aliasFailed", "copy", "dropHere", "noAddress", "empty", "noneFound"]) assert.ok(selectByList[k], k);
  for (const k of ["count", "matched", "alias", "missing"]) assert.ok(selectByList.summary.includes(`{{${k}}}`), "summary " + k);
  // 经别名换算的有别名、加号地址、整域登记三种，摘要和清单标题用同一个说法
  assert.ok(selectByList.summary.includes("经别名换算") && selectByList.viaAliasTitle.startsWith("经别名换算"));
  // 窗口是读入清单、不是导入账号；说明和实现一致：分栏的行和 .csv 只取第一个地址，逗号、空格隔开的都算
  assert.ok(selectByList.fileTooLarge.includes("读入") && !selectByList.fileTooLarge.includes("导入"));
  assert.ok(selectByList.description.includes(".csv") && selectByList.description.includes("每个地址都算"));
  assert.ok(selectByList.tooMany.includes("{{limit}}") && selectByList.tooMany.includes("{{count}}"));
  assert.ok(selectByList.fileTooMany.includes("{{limit}}") && selectByList.fileMultiple.includes("{{name}}"));
  for (const k of ["viaAliasTitle", "missingTitle", "more", "copiedAlias", "copiedMissing", "confirm"]) assert.ok(selectByList[k].includes("{{count}}"), k);
  for (const k of ["alias", "plus", "domain"]) assert.ok(selectByList.via[k], "via." + k);
  assert.ok(selectByList.placeholder.includes("example.com"), "占位里只用虚构地址");
  assert.equal(menu.selectByList, selectByList.menu);
  // 界面文案里不写英文
  const strings = [];
  const walk = (value) => (typeof value === "string" ? strings.push(value) : Object.values(value).forEach(walk));
  walk({ take, used, selectByList, unused: filter.unused, unusedHint: filter.unusedHint });
  for (const value of strings) {
    // 文件扩展名和「MB」是技术名词，不算
    const words = value.replace(/\{\{\w+\}\}/g, "").replace(/[a-z]@example\.com/g, "").replace(/\.(?:txt|csv|tsv)\b|\d+ MB/g, "").match(/[A-Za-z]{2,}/g);
    assert.equal(words, null, "文案里不应有英文单词：" + value);
  }
});
