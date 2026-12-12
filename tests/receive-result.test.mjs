// 使用 Node 22.18+：pnpm test:receive-result
// 每个邮箱的上次收取结果：什么时候算"最近一次收取失败"、中栏横幅说哪个问题、什么时候不重复显示，以及用到的文案；
// 凭据失效的邮箱自动收取放慢的判定（界面标记和模拟数据的名单）与文案。
import test from "node:test";
import assert from "node:assert/strict";
import zh from "../src/locales/zh-CN.json" with { type: "json" };
import { AUTO_AUTH_RETRY_MS, accountIssue, autoReceiveDue, autoRoundsAhead, autoSlowed, issueBannerActions, receiveBadge, receiveFailed, showIssueBanner } from "../src/lib/account.ts";

const account = (fields = {}) => ({
  id: 1, email: "user@example.com", provider: "imap", state: "ok", probing: false, lastError: null,
  lastProbeAt: null, lastReceiveAt: null, lastReceiveOkAt: null, lastReceiveError: null, ...fields,
});

test("最近一次收取失败：没收过、成功都不算；失败算；失败以后检测通过就排除了", () => {
  assert.equal(receiveFailed(account()), false, "没收过");
  assert.equal(receiveFailed(account({ lastReceiveAt: 200, lastReceiveOkAt: 200 })), false, "收取成功");
  assert.equal(receiveFailed(account({ lastReceiveAt: 200, lastReceiveError: "连接超时" })), true, "失败、没检测过");
  assert.equal(receiveFailed(account({ lastProbeAt: 100, lastReceiveAt: 200, lastReceiveError: "连接超时" })), true, "检测在收取之前");
  assert.equal(receiveFailed(account({ lastProbeAt: 300, lastReceiveAt: 200, lastReceiveError: "连接超时" })), false, "失败以后又检测过");
  assert.equal(receiveFailed(account({ lastProbeAt: 200, lastReceiveAt: 200, lastReceiveError: "连接超时" })), false, "同一毫秒算检测在后");
});

test("横幅说哪个问题：状态灯异常以检测为准，收取原因不同时附上；只是收取失败时单独说", () => {
  const auth = account({ state: "auth_required", lastError: "登录被拒绝", lastProbeAt: 100 });
  assert.deepEqual(accountIssue(auth), { source: "state", kind: "auth", message: "登录被拒绝", receiveError: null });
  assert.deepEqual(accountIssue(account({ state: "error", lastError: null })),
    { source: "state", kind: "error", message: null, receiveError: null }, "没有原因时 message 为 null，由界面给默认说明");
  // 检测出错，之后收取又因为别的原因失败：两条都说
  assert.deepEqual(accountIssue({ ...auth, state: "error", lastError: "检测：连接超时", lastReceiveAt: 200, lastReceiveError: "代理拒绝连接" }),
    { source: "state", kind: "error", message: "检测：连接超时", receiveError: "代理拒绝连接" });
  // 收取确认凭据失效时两条原因一样：不重复
  assert.deepEqual(accountIssue({ ...auth, lastReceiveAt: 200, lastReceiveError: "登录被拒绝" }),
    { source: "state", kind: "auth", message: "登录被拒绝", receiveError: null });
  // 收取失败以后检测过：收取那条已经过时，不附上
  assert.deepEqual(accountIssue({ ...auth, lastProbeAt: 300, lastReceiveAt: 200, lastReceiveError: "代理拒绝连接" }).receiveError, null);
  // 状态灯可用，只是最近一次收取失败
  assert.deepEqual(accountIssue(account({ lastReceiveAt: 200, lastReceiveError: "连接超时" })), { source: "receive", message: "连接超时" });
  assert.equal(accountIssue(account({ lastReceiveAt: 200, lastReceiveOkAt: 200 })), null);
  assert.equal(accountIssue(account({ state: "new" })), null, "未检测由账号状态页说明，不算问题");
  // 正在检测：结论还没出来，什么都不说。收取确认凭据失效时检测前收取在后，一开始检测也不能改说"最近一次收取失败"
  assert.equal(accountIssue({ ...auth, probing: true }), null);
  assert.equal(accountIssue({ ...auth, lastReceiveAt: 200, lastReceiveError: "登录被拒绝", probing: true }), null, "需要重新授权、正在检测");
  assert.equal(accountIssue(account({ lastReceiveAt: 200, lastReceiveError: "连接超时", probing: true })), null, "只是收取失败、正在检测");
  assert.equal(accountIssue(account({ state: "new", lastReceiveAt: 200, lastReceiveError: "连接超时", probing: true })), null, "未检测、正在检测");
});

test("侧栏小标记和横幅同一套规则：状态灯已经说明的原因不重复标，检测中先不标", () => {
  const auth = account({ state: "auth_required", lastError: "登录被拒绝", lastProbeAt: 100 });
  assert.equal(receiveBadge(account({ lastReceiveAt: 200, lastReceiveError: "连接超时" })), true, "只是收取失败");
  assert.equal(receiveBadge({ ...auth, lastReceiveAt: 200, lastReceiveError: "登录被拒绝" }), false, "收取确认凭据失效，状态灯已经说明");
  assert.equal(receiveBadge({ ...auth, lastReceiveAt: 200, lastReceiveError: "代理拒绝连接" }), true, "原因不同照样标");
  assert.equal(receiveBadge(account({ lastReceiveAt: 200, lastReceiveError: "连接超时", probing: true })), false, "检测中");
  assert.equal(receiveBadge(auth), false, "没有收取失败");
});

test("中栏已经是账号状态页时状态类问题不重复，只是收取失败的照样显示", () => {
  const state = { source: "state", kind: "auth", message: "登录被拒绝", receiveError: null };
  const receive = { source: "receive", message: "连接超时" };
  assert.equal(showIssueBanner(state, false), true);
  assert.equal(showIssueBanner(state, true), false);
  assert.equal(showIssueBanner(receive, false), true);
  assert.equal(showIssueBanner(receive, true), true);
  assert.equal(showIssueBanner(null, false), false);
});

test("账号状态页自带处理按钮时横幅只写原因，同一个按钮不出现两次", () => {
  const failed = { lastReceiveAt: 200, lastReceiveError: "连接超时" };
  // 未检测的账号收取失败：状态页有「检测通道」，横幅不再给
  assert.equal(issueBannerActions(account({ state: "new", ...failed }), true), false);
  assert.equal(issueBannerActions(account({ state: "new", ...failed }), false), true, "列表里有邮件时横幅照常给按钮");
  for (const state of ["auth_required", "error"]) assert.equal(issueBannerActions(account({ state }), true), false, state);
  // 可用的状态页没有按钮：横幅的「重新检测通道」照常保留
  assert.equal(issueBannerActions(account(failed), true), true);
  assert.equal(issueBannerActions(account(failed), false), true);
});

test("文案齐全；密码账号授权失效的提示不再叫人删除账号", () => {
  const facts = zh.list.facts;
  for (const key of ["lastReceiveOk", "lastProbe", "never"]) assert.ok(facts[key], key);
  assert.match(facts.lastReceiveOkLine, /\{\{time\}\}/);
  assert.match(facts.lastProbeLine, /\{\{time\}\}/);
  assert.match(zh.list.issue.receiveTitle, /\{\{time\}\}/);
  assert.match(zh.list.issue.receiveAlso, /失败.*\{\{error\}\}/);
  assert.ok(zh.list.issue.collapse && zh.list.issue.expand);
  assert.ok(zh.accounts.receiveFailed.badge);
  assert.match(zh.accounts.receiveFailed.line, /\{\{error\}\}/);
  assert.equal(zh.accounts.menu.editPassword, "修改密码");
  assert.ok(!zh.list.auth.customHint.includes("删除账号后"), zh.list.auth.customHint);
  assert.ok(zh.list.auth.customHint.includes("修改密码"));
});

test("凭据失效的邮箱放慢：开着自动收取又需要重新授权才算", () => {
  const on = (fields = {}) => account({ autoReceive: true, ...fields });
  assert.equal(autoSlowed(on({ state: "auth_required" })), true);
  assert.equal(autoSlowed(on({ state: "auth_required", probing: true })), true, "检测中仍看库里的状态");
  for (const state of ["ok", "error", "new"]) assert.equal(autoSlowed(on({ state })), false, state);
  assert.equal(autoSlowed(account({ state: "auth_required", autoReceive: false })), false, "没开自动收取");
  // 收取条只在还有没被放慢的邮箱开着时写「下一轮照常」
  assert.equal(autoRoundsAhead([on({ state: "auth_required" }), account({ state: "ok", autoReceive: false })]), false, "只剩被放慢的");
  assert.equal(autoRoundsAhead([on({ state: "auth_required" }), on({ state: "error" })]), true);
  assert.equal(autoRoundsAhead([]), false);
  const auto = zh.mail.auto;
  assert.match(auto.slowed, /6 小时/);
  assert.ok(auto.slowedBadge.includes("放慢"));
  assert.match(auto.slowedCount, /\{\{count\}\}.*6 小时/);
  for (const text of [auto.slowed, auto.slowedBadge, auto.slowedCount]) assert.ok(!text.includes("暂停"), "放慢不是停掉：" + text);
});

test("模拟名单和后端同一条规则", () => {
  const H = 6 * 3_600_000;
  assert.equal(AUTO_AUTH_RETRY_MS, H);
  const lost = (fields = {}) => account({ autoReceive: true, state: "auth_required", ...fields });
  assert.equal(autoReceiveDue(account({ state: "ok" }), 10), false, "没开自动收取的不收");
  assert.equal(autoReceiveDue(account({ autoReceive: true, lastReceiveAt: 10, lastProbeAt: 10 }), 11), true, "状态正常的不看时间");
  assert.equal(autoReceiveDue(account({ autoReceive: true, state: "error", lastProbeAt: 10 }), 11), true, "出错的不放慢");
  assert.equal(autoReceiveDue(lost(), 5), true, "两项时刻都空的照收");
  assert.equal(autoReceiveDue(lost({ lastProbeAt: 1_000 }), 1_000 + H - 1), false, "差 1 毫秒满 6 小时");
  assert.equal(autoReceiveDue(lost({ lastProbeAt: 1_000 }), 1_000 + H), true, "正好满 6 小时");
  assert.equal(autoReceiveDue(lost({ lastProbeAt: 1_000, lastReceiveAt: 5_000 }), 1_000 + H), false, "取两项里晚的那个");
  assert.equal(autoReceiveDue(lost({ lastProbeAt: 5_000, lastReceiveAt: 1_000 }), 5_000 + H), true);
  assert.equal(autoReceiveDue(lost({ lastReceiveAt: 5_000 }), 4_999), true, "时刻在将来：系统时间往回拨过");
  assert.equal(autoReceiveDue(lost({ lastReceiveAt: 5_000 }), 5_000), false, "同一毫秒算刚试过");
  assert.equal(autoReceiveDue(lost({ lastReceiveAt: 5_000 }), 11_000, 6_000), true, "传入短间隔时按短间隔算");
  assert.equal(autoReceiveDue(lost({ lastReceiveAt: 5_000 }), 10_999, 6_000), false);
});
