// 使用 Node 22.18+：pnpm test:receive-failures
// 收取失败名单的分组、过滤已删账号、编号去重、复制文本的转义，以及停止收取和失败名单用到的文案。
import test from "node:test";
import assert from "node:assert/strict";
import zh from "../src/locales/zh-CN.json" with { type: "json" };
import { accountIndex, FAILURE_KINDS, failureIds, failureKind, failuresText, groupFailures, presentFailures, stillThere } from "../src/features/mail/receiveFailures.ts";

const fail = (accountId, code, message = "原因 " + accountId, email = `user${accountId}@example.com`) => ({ accountId, email, code, message });

test("错误类别归到哪一组：授权、网络、设置不全、服务器，其余都算其他", () => {
  assert.deepEqual([...FAILURE_KINDS], ["auth", "network", "settings", "server", "other"]);
  assert.equal(failureKind("auth"), "auth");
  assert.equal(failureKind("network"), "network");
  assert.equal(failureKind("invalid"), "settings");
  assert.equal(failureKind("protocol"), "server");
  for (const code of ["db", "keyring", "crypto", "io", "not_found", "cancelled", "", "AUTH", "unknown"]) {
    assert.equal(failureKind(code), "other", code || "空串");
  }
});

test("分组按固定先后、只出有内容的组，组里保持原来的顺序", () => {
  const errors = [fail(5, "db"), fail(1, "protocol"), fail(2, "auth"), fail(9, "network"), fail(3, "auth"), fail(7, "invalid"), fail(4, "network"), fail(8, "keyring")];
  const groups = groupFailures(errors);
  assert.deepEqual(groups.map((g) => g.kind), ["auth", "network", "settings", "server", "other"]);
  assert.deepEqual(groups.map((g) => g.items.map((e) => e.accountId)), [[2, 3], [9, 4], [7], [1], [5, 8]]);
  assert.deepEqual(groupFailures([fail(1, "network"), fail(2, "network")]).map((g) => g.kind), ["network"], "空组不出现");
  assert.deepEqual(groupFailures([]), []);
  assert.equal(groups.reduce((n, g) => n + g.items.length, 0), errors.length, "一个都不丢");
});

test("已删的账号不进重收和选中：编号和邮箱都对得上才算还在；编号去重并保持顺序", () => {
  const errors = [fail(3, "auth"), fail(1, "network"), fail(4, "auth"), fail(3, "protocol")];
  const known = accountIndex([{ id: 1, email: "user1@example.com" }, { id: 3, email: "User3@Example.COM" }]);
  assert.deepEqual(presentFailures(errors, known).map((e) => e.accountId), [3, 1, 3], "邮箱不分大小写");
  assert.deepEqual(presentFailures(errors, new Map()), []);
  // 4 删掉以后新加的账号拿到了同一个编号：编号对上、邮箱不同，当作已删，不进重收和选中
  const reused = accountIndex([{ id: 4, email: "new4@example.com" }]);
  assert.equal(stillThere(fail(4, "auth"), reused), false);
  assert.deepEqual(presentFailures(errors, reused), []);
  const back = accountIndex([{ id: 4, email: "user4@example.com" }]);
  assert.equal(stillThere(fail(4, "auth"), back), true);
  assert.deepEqual(failureIds(errors), [3, 1, 4]);
  assert.deepEqual(failureIds(presentFailures(errors, back)), [4]);
  assert.deepEqual(failureIds([]), []);
});

test("复制文本每行正好两列：制表符、换行、回车和其他控制字符都换成空格", () => {
  const errors = [
    fail(1, "auth", "授权已失效，请重新登录"),
    fail(2, "network", "连接\t超时\r\n请检查代理", "two@example.com"),
    fail(3, "protocol", "  服务器\u0000返回\u001b了\u007f意外 内容\n\n ", " \tthree@example.com\n"),
  ];
  const text = failuresText(errors);
  const lines = text.split("\n");
  assert.equal(lines.length, 3, "一个邮箱一行");
  for (const line of lines) assert.equal(line.split("\t").length, 2, "每行正好两列：" + JSON.stringify(line));
  assert.deepEqual(lines, [
    "user1@example.com\t授权已失效，请重新登录",
    "two@example.com\t连接 超时 请检查代理",
    "three@example.com\t服务器 返回 了 意外 内容",
  ]);
  assert.ok(!/[\r\u0000-\u0008\u000b-\u001f\u007f]/.test(text), "不留控制字符");
  assert.equal(failuresText([]), "", "空名单是空串");
  assert.equal(failuresText(errors.slice(0, 1)), "user1@example.com\t授权已失效，请重新登录", "只有一行时末尾不带换行");
});

test("停止收取和失败名单的文案齐全，占位都在", () => {
  const { stop, failures } = zh.mail;
  for (const key of ["button", "title", "stopping", "waiting", "stoppedTitle", "autoStoppedTitle", "left", "autoNext"]) assert.ok(stop[key], "缺少 mail.stop." + key);
  assert.ok(stop.waiting.includes("{{count}}") && stop.left.includes("{{count}}"));
  // 现有的验收脚本按「收信结束」「正在收信」整段匹配进度条：停止后的标题和上次手动收取的标题都不能含这几个字
  for (const text of [stop.stoppedTitle, stop.autoStoppedTitle, zh.mail.lastManual]) {
    assert.ok(!text.includes("收信结束") && !text.includes("正在收信"), text);
  }
  assert.ok(zh.mail.lastManual && zh.mail.dismiss);
  for (const key of ["retry", "retryBusy", "allGone", "reveal", "copy", "copied", "copyFailed", "groupReveal", "groupCopy", "revealGroup", "copyGroup", "gone"]) {
    assert.ok(failures[key], "缺少 mail.failures." + key);
  }
  assert.ok(failures.retry.includes("{{count}}") && failures.copied.includes("{{count}}"));
  assert.ok(failures.revealGroup.includes("{{kind}}") && failures.copyGroup.includes("{{kind}}"));
  assert.deepEqual(Object.keys(failures.kind).sort(), [...FAILURE_KINDS].sort(), "每一组都有名字");
  assert.deepEqual(Object.keys(failures.hint).sort(), ["auth", "network", "server", "settings"], "「其他」不写处理办法");
  assert.equal(new Set(Object.values(failures.kind)).size, FAILURE_KINDS.length, "组名互不相同");

  const { probe } = zh;
  for (const key of ["stop", "stopTitle", "stopping", "toastStopped", "toastStoppedSummary", "stoppedHint"]) assert.ok(probe[key], "缺少 probe." + key);
  for (const slot of ["{{ok}}", "{{failed}}", "{{stopped}}"]) assert.ok(probe.toastStoppedSummary.includes(slot), slot);
  const progress = zh.import.progress;
  for (const key of ["stop", "stopping", "stopped", "stoppedCount", "stoppedHint"]) assert.ok(progress[key], "缺少 import.progress." + key);
  assert.ok(progress.stoppedHint.includes("{{count}}"));
  assert.notEqual(progress.stopped, progress.finished, "停止和检测完成的标题要分得开");
  assert.ok(zh.commands.items.stopReceive.title && zh.commands.items.stopReceive.keywords);
  assert.ok(zh.backup.phase.drain.includes("停止收取"), "恢复前的排空说的是叫停收取");
});
