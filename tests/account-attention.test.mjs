// 使用 Node 22.18+：pnpm test:account-attention
// 侧栏「留意」的判定：令牌上次刷新距今几天、久未刷新、没有本机记录、收取失败（含收取时确认凭据失效的），
// 几项之间满足任意一项就算；批量结果里失败的账号编号（只留还在的）；以及删除确认框、留意菜单、选中失败的用到的文案。
import test from "node:test";
import assert from "node:assert/strict";
import zh from "../src/locales/zh-CN.json" with { type: "json" };
import {
  ATTENTION_KINDS, TOKEN_STALE_DAYS, attentionCounts, failedAccountIds, needsAttention, receiveBadge, tokenAgeDays, tokenStale, tokenUnknown,
} from "../src/lib/account.ts";

const DAY = 86_400_000;
const NOW = Date.UTC(2026, 11, 12, 8, 0, 0);
const ago = (days, extraMs = 0) => NOW - days * DAY - extraMs;

/** 一个已检测、状态正常的微软邮箱；extra 里覆盖要改的几项 */
const ms = (id, extra = {}) => ({
  id, email: `ms${id}@example.com`, provider: "microsoft", state: "ok", probing: false, lastError: null,
  lastProbeAt: 1_000, lastReceiveAt: null, lastReceiveError: null, createdAt: ago(5), tokenRefreshedAt: ago(1), ...extra,
});
/** 自定义邮局的邮箱 */
const imap = (id, extra = {}) => ({ ...ms(id), email: `box${id}@example.com`, provider: "imap", tokenRefreshedAt: null, ...extra });
/** 最近一次收取失败、之后没检测过 */
const failedReceive = { lastProbeAt: 1_000, lastReceiveAt: 2_000, lastReceiveError: "连接超时" };

test("令牌天数：向下取整，满 60 天才是 60，时钟往回拨算 0，没有记录或不是安全整数时为 null", () => {
  assert.equal(TOKEN_STALE_DAYS, 60);
  assert.equal(tokenAgeDays(null, NOW), null);
  for (const bad of [Number.NaN, Infinity, 1.5, 2 ** 60]) assert.equal(tokenAgeDays(bad, NOW), null, String(bad));
  assert.equal(tokenAgeDays(NOW, NOW), 0, "刚刚");
  assert.equal(tokenAgeDays(NOW - 1, NOW), 0);
  assert.equal(tokenAgeDays(NOW + 5 * DAY, NOW), 0, "未来时间：时钟往回拨了");
  assert.equal(tokenAgeDays(ago(60) + 1, NOW), 59, "差 1 毫秒满 60 天");
  assert.equal(tokenAgeDays(ago(60), NOW), 60, "正好 60 天");
  assert.equal(tokenAgeDays(ago(200, 3_600_000), NOW), 200);
});

test("久未刷新：只看微软邮箱的本机记录，满 60 天才算；没有记录、自定义邮局都不算，添加时间再早也不算", () => {
  assert.equal(tokenStale(ms(1, { tokenRefreshedAt: ago(60) + 1 }), NOW), false, "未满 60 天");
  assert.equal(tokenStale(ms(1, { tokenRefreshedAt: ago(60) }), NOW), true, "满 60 天");
  assert.equal(tokenStale(ms(1, { tokenRefreshedAt: ago(400) }), NOW), true);
  assert.equal(tokenStale(ms(1, { tokenRefreshedAt: null }), NOW), false, "没有记录不是久未刷新");
  assert.equal(tokenStale(imap(2, { tokenRefreshedAt: ago(400) }), NOW), false, "自定义邮局记录再旧也不算");
  // 添加时间不能拿来推算令牌新旧
  assert.equal(tokenStale(ms(3, { tokenRefreshedAt: null, createdAt: ago(3000) }), NOW), false);
  assert.equal(tokenStale(ms(3, { tokenRefreshedAt: ago(2), createdAt: ago(3000) }), NOW), false);
});

test("没有本机记录：已检测过的微软邮箱才算；未检测、检测中、有记录、自定义邮局都不算", () => {
  assert.equal(tokenUnknown(ms(1, { tokenRefreshedAt: null })), true);
  assert.equal(tokenUnknown(ms(1, { tokenRefreshedAt: null, state: "auth_required" })), true, "需要重新授权的照样算");
  assert.equal(tokenUnknown(ms(1, { tokenRefreshedAt: null, state: "error" })), true);
  assert.equal(tokenUnknown(ms(1, { tokenRefreshedAt: null, state: "new" })), false, "还没检测");
  assert.equal(tokenUnknown(ms(1, { tokenRefreshedAt: null, probing: true })), false, "检测中");
  assert.equal(tokenUnknown(ms(1, { tokenRefreshedAt: ago(400) })), false, "有记录");
  assert.equal(tokenUnknown(imap(2)), false, "自定义邮局");
  assert.equal(tokenUnknown(ms(3, { tokenRefreshedAt: Number.NaN })), true, "不合法的值当作没有记录");
});

test("留意：几项之间满足任意一项就算，一项都没勾时谁都不算；收取失败只要最近一次确实失败、不在检测中就算", () => {
  assert.deepEqual([...ATTENTION_KINDS], ["receiveFailed", "tokenStale", "tokenUnknown"]);
  const stale = ms(1, { tokenRefreshedAt: ago(70) });
  const unknown = ms(2, { tokenRefreshedAt: null });
  const receive = imap(3, failedReceive);
  const fine = ms(4);
  const probing = imap(5, { ...failedReceive, probing: true });
  const stateSaysIt = imap(6, { ...failedReceive, state: "auth_required", lastError: "连接超时" });
  // 失败以后又检测过：以检测为准，检测没通过的状态灯自己会变
  const probedAfter = imap(7, { ...failedReceive, lastProbeAt: 3_000, state: "error", lastError: "连接超时" });
  for (const a of [stale, unknown, receive, fine]) assert.equal(needsAttention(a, [], NOW), false, "一项都没勾");
  assert.equal(needsAttention(stale, ["tokenStale"], NOW), true);
  assert.equal(needsAttention(stale, ["receiveFailed", "tokenUnknown"], NOW), false);
  assert.equal(needsAttention(stale, ["receiveFailed", "tokenStale"], NOW), true, "满足任意一项就算");
  assert.equal(needsAttention(unknown, ["tokenUnknown"], NOW), true);
  assert.equal(needsAttention(receive, ["receiveFailed"], NOW), true);
  assert.equal(needsAttention(fine, [...ATTENTION_KINDS], NOW), false);
  assert.equal(needsAttention(probing, ["receiveFailed"], NOW), false, "检测中先不算");
  assert.equal(needsAttention(probedAfter, ["receiveFailed"], NOW), false, "失败以后又检测过");
  // 收取时确认凭据失效：状态灯变成需要重新授权、原因和收取失败的一样。行内小三角不重复标，「留意」照样要算
  assert.equal(receiveBadge(stateSaysIt), false, "行内有状态灯，不重复标");
  assert.equal(needsAttention(stateSaysIt, ["receiveFailed"], NOW), true, "最近一次收取确实失败了");
});

test("收取时令牌被吊销的微软邮箱、登录被拒的自定义邮局：「留意」和角标都算上", () => {
  const revoked = "微软拒绝了刷新令牌：令牌已被吊销，请重新登录";
  const rejected = "登录被拒：用户名或密码不对";
  const list = [
    ms(1, { state: "auth_required", lastError: revoked, lastProbeAt: 1_000, lastReceiveAt: 2_000, lastReceiveError: revoked, tokenRefreshedAt: ago(3) }),
    imap(2, { state: "auth_required", lastError: rejected, lastProbeAt: 1_000, lastReceiveAt: 2_000, lastReceiveError: rejected }),
  ];
  for (const a of list) assert.equal(needsAttention(a, [...ATTENTION_KINDS], NOW), true, a.email);
  assert.deepEqual(attentionCounts(list, NOW), { receiveFailed: 2, tokenStale: 0, tokenUnknown: 0, any: 2 });
});

test("计数：每项各数各的，any 是并集，同一个邮箱命中两项只算一次", () => {
  const list = [
    ms(1, { tokenRefreshedAt: ago(70) }),
    ms(2, { tokenRefreshedAt: ago(90), ...failedReceive }),
    ms(3, { tokenRefreshedAt: null }),
    ms(4, { tokenRefreshedAt: null, ...failedReceive }),
    imap(5, failedReceive),
    imap(6, { ...failedReceive, probing: true }),
    ms(7, { tokenRefreshedAt: null, state: "new", lastProbeAt: null }),
    ms(8),
    imap(9),
  ];
  assert.deepEqual(attentionCounts(list, NOW), { receiveFailed: 3, tokenStale: 2, tokenUnknown: 2, any: 5 });
  assert.deepEqual(attentionCounts([], NOW), { receiveFailed: 0, tokenStale: 0, tokenUnknown: 0, any: 0 });
  // 同一份数据，时间往后挪就有更多邮箱满 60 天
  assert.equal(attentionCounts([ms(1, { tokenRefreshedAt: ago(59) })], NOW + DAY).tokenStale, 1);
});

test("批量结果里失败的账号：去重、保持先后顺序、忽略成功的", () => {
  const r = (accountId, ok) => ({ accountId, email: `box${accountId}@example.com`, ok });
  assert.deepEqual(failedAccountIds([r(3, false), r(1, true), r(2, false), r(3, false), r(5, true), r(4, false)]), [3, 2, 4]);
  assert.deepEqual(failedAccountIds([r(1, true), r(2, true)]), []);
  assert.deepEqual(failedAccountIds([]), []);
});

test("批量结果里失败的账号：给了现有账号清单时只留编号和地址都对得上的", () => {
  const r = (accountId, email, ok = false) => ({ accountId, email, ok });
  const results = [r(1, "Box1@Example.com"), r(2, "box2@example.com"), r(3, "box3@example.com"), r(4, "box4@example.com", true)];
  const accounts = [
    { id: 1, email: "box1@example.com" },
    // 2 号删掉以后编号给了新加的另一个邮箱
    { id: 2, email: "other@example.com" },
    { id: 4, email: "box4@example.com" },
  ];
  assert.deepEqual(failedAccountIds(results, accounts), [1], "已删的、编号被重复使用的都不算，地址不分大小写");
  assert.deepEqual(failedAccountIds(results, []), [], "全删光了");
  assert.deepEqual(failedAccountIds(results, undefined), [1, 2, 3], "清单还没读到时先当它们都在");
});

test("文案：门槛天数和计数都有占位，删除确认框分条写后果并提到备份与恢复，选中失败的带数量", () => {
  const a = zh.accounts.attention;
  assert.match(a.tokenStale, /\{\{days\}\}/);
  assert.match(a.tokenStale, /\{\{count\}\}/);
  for (const key of ["receiveFailed", "tokenUnknown", "trigger", "triggerActive"]) assert.match(a[key], /\{\{count\}\}/, key);
  assert.ok(a.hint.includes("不是到期日"), "提示里说明不是到期日");
  assert.ok(!/90/.test(JSON.stringify(a)) && !/90/.test(JSON.stringify(zh.accounts.token)), "界面上不提 90 天");
  assert.match(zh.accounts.token.refreshedDays, /\{\{count\}\}/);
  assert.match(zh.accounts.token.staleHint, /\{\{days\}\}/);
  // 天数按满 24 小时算，不按日历日：不满一天时不能说「今天」
  assert.ok(zh.accounts.token.refreshedToday.includes("24 小时内") && !zh.accounts.token.refreshedToday.includes("今天"));
  const remove = zh.accounts.remove;
  assert.deepEqual(Object.keys(remove.consequences), ["local", "mail", "links", "reimport"]);
  for (const text of Object.values(remove.consequences)) assert.ok(text.length > 10);
  // 重新添加只按收取设置的时间窗收：不能无条件承诺「可以再收」，要说清更早的回不来、本机删掉的会重新出现
  const mail = remove.consequences.mail;
  assert.ok(mail.includes("「只收最近的邮件」") && mail.includes(zh.mail.history) && mail.includes("不会自动回来") && mail.includes("重新出现"), mail);
  assert.ok(!mail.includes("可以再收"), mail);
  assert.ok(remove.consequences.reimport.includes("新账号") && !remove.consequences.reimport.includes("一行"), "不用「一行」这种说法");
  assert.ok(zh.probe.failedGone);
  assert.ok(remove.exportFirst);
  assert.ok(remove.exportNote.includes("备份与恢复"));
  assert.ok(remove.consequencesLabel);
  assert.match(zh.probe.selectFailed, /\{\{count\}\}/);
  assert.match(zh.import.progress.selectFailed, /\{\{count\}\}/);
  assert.match(zh.groups.menu.selectAll, /\{\{count\}\}/);
  assert.match(zh.groups.menu.selectListed, /\{\{count\}\}/);
});
