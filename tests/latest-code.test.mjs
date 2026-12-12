// 使用 Node 22.18+：pnpm test:latest-code
// 一键复制最新验证码和最新验证链接的取数规则、复制记录（等验证码的跳过名单）、相对时间、等验证码的几条界面规则，以及它们用到的文案。
import test from "node:test";
import assert from "node:assert/strict";
import zh from "../src/locales/zh-CN.json" with { type: "json" };
import { LATEST_CODE_WINDOW, NoRecentCode, NoRecentLink, codeSource, findLatestCode, findLatestLink, latestCodeRequest, pickLatestCode, pickLatestLink } from "../src/features/mail/latestCode.ts";
import { STALE_CODE_MS, ageKey, isStaleCode, mailAge } from "../src/lib/mailTime.ts";
import { WATCH_ACCOUNTS, WATCH_DEFAULT, WATCH_SECONDS, formatLeft, pickSeconds, watchBlock } from "../src/features/mail/codeWatch.ts";
import { isCodeCopied, markCodeCopied, markLinkUsed, recentCopiedIds, useCopiedCodes } from "../src/features/mail/copiedCodes.ts";

const scope = { kind: "accounts", ids: [3] };
const row = (id, over = {}) => ({
  id, accountId: 3, email: "me@example.com", folder: "INBOX", kind: "inbox", subject: "主题 " + id, sender: "no-reply@example.com",
  recipients: [{ name: "", address: "me@example.com", kind: "to" }], receivedAt: 1_000_000, seen: false, code: null, link: null, attachmentCount: 0, ...over,
});
const EMPTY = { text: "", addresses: [], unread: false, since: null, verification: false, attachments: false, from: null };

test("查邮件的参数：叠加验证码筛选、保留搜索条件、已发送改查来信、只取最新 20 封", () => {
  assert.equal(LATEST_CODE_WINDOW, 20);
  assert.deepEqual(latestCodeRequest({ scope, folder: "all", recipient: null, query: null }),
    [scope, "all", 0, 20, null, { ...EMPTY, verification: true }], "没有搜索条件时补一个完整的条件");
  const query = { text: "example", addresses: ["a@example.com"], unread: true, since: 1234, verification: false, attachments: true };
  assert.deepEqual(latestCodeRequest({ scope, folder: "junk", recipient: "shop@example.com", query }),
    [scope, "junk", 0, 20, "shop@example.com", { ...query, verification: true }], "原有的搜索条件、收件地址原样传下去");
  assert.equal(query.verification, false, "不改调用方的条件");
  assert.equal(latestCodeRequest({ scope, folder: "sent", recipient: null, query: null })[1], "all", "已发送里不识别验证码，改查来信");
  assert.equal(latestCodeRequest({ scope, folder: "inbox", recipient: null, query: null })[1], "inbox");
  // 开着「只看这个发件人」时取的是这个发件人最新的验证码
  const from = { ...EMPTY, from: "no-reply@example.com" };
  assert.deepEqual(latestCodeRequest({ scope, folder: "all", recipient: null, query: from })[5], { ...from, verification: true }, "发件人条件原样传下去");
});

test("取第一封认出了验证码的，只有验证链接的跳过；一封都没有时抛 NoRecentCode，不翻页", async () => {
  const rows = [row(9, { link: "https://example.com/verify" }), row(8), row(7, { code: "604815" }), row(6, { code: "111111" })];
  assert.equal(pickLatestCode(rows)?.id, 7);
  assert.equal(pickLatestCode([]), null);
  const calls = [];
  const list = async (...args) => { calls.push(args); return { total: 99, items: rows }; };
  const args = { scope, folder: "sent", recipient: null, query: null };
  const found = await findLatestCode(list, args);
  assert.equal(found.code, "604815");
  assert.deepEqual(calls, [latestCodeRequest(args)], "只查一次");
  for (const items of [[], [row(1, { link: "https://example.com/a" }), row(2)]]) {
    const pages = [];
    await assert.rejects(findLatestCode(async (...a) => { pages.push(a); return { total: 500, items }; }, args), (error) => error instanceof NoRecentCode && error.message === "没有找到验证码");
    assert.equal(pages.length, 1, "20 封里没有就不再往后翻");
  }
});

test("取第一封认出了验证链接的，同时带验证码的也算；一封都没有时抛 NoRecentLink，不翻页", async () => {
  const rows = [row(9, { code: "604815" }), row(8), row(7, { code: "111111", link: "https://example.com/both" }), row(6, { link: "https://example.com/only" })];
  assert.equal(pickLatestLink(rows)?.id, 7, "只有验证码的跳过，同时带验证码的也算");
  assert.equal(pickLatestLink(rows.slice(3))?.link, "https://example.com/only");
  assert.equal(pickLatestLink([]), null);
  const calls = [];
  const list = async (...args) => { calls.push(args); return { total: 99, items: rows }; };
  const args = { scope, folder: "sent", recipient: "shop@example.com", query: null };
  const found = await findLatestLink(list, args);
  assert.equal(found.link, "https://example.com/both");
  assert.deepEqual(calls, [latestCodeRequest(args)], "和复制最新验证码查同一批，只查一次");
  for (const items of [[], [row(1, { code: "222222" }), row(2)]]) {
    const pages = [];
    await assert.rejects(findLatestLink(async (...a) => { pages.push(a); return { total: 500, items }; }, args), (error) => error instanceof NoRecentLink && error.message === "没有找到验证链接");
    assert.equal(pages.length, 1, "20 封里没有就不再往后翻");
  }
});

test("复制或打开过验证链接的邮件进等待的跳过名单，但不算复制过验证码", () => {
  useCopiedCodes.setState({ ids: new Set(), handled: new Set() });
  markLinkUsed(11);
  markCodeCopied(12);
  markLinkUsed(13);
  assert.deepEqual(recentCopiedIds(), [11, 12, 13], "等验证码时三封都跳过，按先后排");
  assert.equal(isCodeCopied(11), false, "只复制了链接：验证码标签不变淡，Shift+C 不提醒之前复制过");
  assert.equal(isCodeCopied(12), true);
  // 再记一次挪到最后；只取最近的若干封
  markLinkUsed(11);
  assert.deepEqual(recentCopiedIds(), [12, 13, 11]);
  assert.deepEqual(recentCopiedIds(2), [13, 11]);
  // 每份最多记 500 封，超过了忘掉最早的
  for (let id = 1000; id < 1600; id++) markLinkUsed(id);
  assert.equal(useCopiedCodes.getState().handled.size, 500);
  assert.equal(recentCopiedIds(1)[0], 1599);
  assert.equal(isCodeCopied(12), true, "跳过名单满了不影响验证码那份");
});

test("提示里的来自：寄给别名或加号地址时写那个地址，寄给邮箱本身时不写", () => {
  const aliases = [{ address: "shop@alias.example", accountId: 3, kind: "alias", note: null }, { address: "shop@alias.example", accountId: 4, kind: "alias", note: null }];
  const toAlias = row(1, { recipients: [{ name: "", address: "shop@alias.example", kind: "to" }, { name: "", address: "me@example.com", kind: "delivered" }] });
  assert.deepEqual(codeSource(toAlias, aliases), { mailbox: "me@example.com", via: "shop@alias.example" });
  assert.deepEqual(codeSource(toAlias, aliases.slice(1)), { mailbox: "me@example.com", via: null }, "别的邮箱登记的别名不算");
  const plus = row(2, { recipients: [{ name: "", address: "me+news@example.com", kind: "to" }] });
  assert.deepEqual(codeSource(plus, []), { mailbox: "me@example.com", via: "me+news@example.com" });
  assert.deepEqual(codeSource(row(3), aliases), { mailbox: "me@example.com", via: null });
  assert.deepEqual(codeSource(row(4, { recipients: null }), aliases), { mailbox: "me@example.com", via: null }, "旧缓存不知道收件人");
});

test("收到多久了，和超过 10 分钟算较早的验证码", () => {
  const now = 1_800_000_000_000;
  const age = (ms) => mailAge(now - ms, now);
  assert.deepEqual(mailAge(0, now), { unit: "unknown" }, "时间为 0 是不知道");
  assert.deepEqual(age(0), { unit: "now" });
  assert.deepEqual(age(4_999), { unit: "now" });
  assert.deepEqual(age(-60_000), { unit: "now" }, "本机时钟慢、邮件时间在未来时算刚刚");
  assert.deepEqual(age(5_000), { unit: "seconds", count: 5 });
  assert.deepEqual(age(59_999), { unit: "seconds", count: 59 });
  assert.deepEqual(age(60_000), { unit: "minutes", count: 1 });
  assert.deepEqual(age(10 * 60_000), { unit: "minutes", count: 10 });
  assert.deepEqual(age(59 * 60_000 + 59_999), { unit: "minutes", count: 59 });
  assert.deepEqual(age(3 * 3600_000 + 5), { unit: "hours", count: 3 });
  assert.deepEqual(age(50 * 3600_000), { unit: "days", count: 2 });
  assert.deepEqual(ageKey(age(180_000)), ["mail.age.minutes", { count: 3 }]);
  assert.deepEqual(ageKey(mailAge(0, now)), ["mail.age.unknown", {}]);
  assert.equal(STALE_CODE_MS, 10 * 60_000);
  assert.equal(isStaleCode(now - 59_000, now), false);
  assert.equal(isStaleCode(now - STALE_CODE_MS, now), false, "正好 10 分钟不算较早");
  assert.equal(isStaleCode(now - STALE_CODE_MS - 1, now), true, "10 分钟零 1 毫秒算较早");
  assert.equal(isStaleCode(0, now), false, "时间未知时不提醒");
  assert.equal(isStaleCode(now + 60_000, now), false);
});

test("等验证码：时长只认三种、什么时候不能开始、倒计时的写法", () => {
  assert.deepEqual([...WATCH_SECONDS], [60, 180, 300]);
  assert.equal(WATCH_ACCOUNTS, 10);
  assert.equal(pickSeconds("60"), 60);
  assert.equal(pickSeconds("300"), 300);
  for (const raw of [null, "", "90", "abc", "180.5", "-60"]) assert.equal(pickSeconds(raw), WATCH_DEFAULT, String(raw));
  assert.equal(WATCH_DEFAULT, 180);
  assert.deepEqual(watchBlock(0, false), { key: "noScope" });
  assert.deepEqual(watchBlock(0, true), { key: "noScope" });
  assert.equal(watchBlock(1, false), null);
  assert.equal(watchBlock(10, false), null);
  assert.deepEqual(watchBlock(11, false), { key: "tooMany", count: 11 });
  assert.deepEqual(watchBlock(3, true), { key: "busy" });
  assert.deepEqual(watchBlock(42, true), { key: "busy" }, "正在等时先说正在等");
  assert.equal(formatLeft(42), "0:42");
  assert.equal(formatLeft(180), "3:00");
  assert.equal(formatLeft(61), "1:01");
  assert.equal(formatLeft(0), "0:00");
  assert.equal(formatLeft(-3), "0:00");
  assert.equal(formatLeft(9.2), "0:10", "向上取整");
});

test("用到的文案都写了，需要插值的地方带着变量", () => {
  for (const unit of ["unknown", "now", "seconds", "minutes", "hours", "days"]) assert.ok(zh.mail.age[unit], "mail.age." + unit);
  for (const unit of ["seconds", "minutes", "hours", "days"]) assert.ok(zh.mail.age[unit].includes("{{count}}"), unit);
  const latest = zh.mail.latestCode;
  for (const k of ["button", "none", "noneHint", "stale", "repeat", "receive"]) assert.ok(latest[k], "mail.latestCode." + k);
  assert.ok(latest.buttonHint.includes("{{key}}"));
  assert.ok(latest.from.includes("{{address}}") && latest.from.includes("{{age}}"));
  assert.ok(latest.fromAlias.includes("{{address}}") && latest.fromAlias.includes("{{email}}") && latest.fromAlias.includes("{{age}}"));
  assert.notEqual(latest.receive, zh.mail.fetchShort, "提示里的按钮和工具条上的收取按钮叫法不同，读屏和验收脚本分得清");
  const watch = zh.mail.watch;
  for (const k of ["menu", "hint", "waiting", "cancel", "earlier", "copy", "timeout", "timeoutHint", "failed", "retry", "startFailed"]) assert.ok(watch[k], "mail.watch." + k);
  for (const k of ["minutes", "tooMany", "many", "dropped", "clockHint", "clockHintCode"]) assert.ok(watch[k].includes("{{count}}"), "mail.watch." + k);
  assert.ok(watch.left.includes("{{time}}") && watch.found.includes("{{code}}"));
  assert.ok(zh.mail.codeCopiedBefore && zh.mail.codeCopyNamedAgain.includes("{{code}}") && zh.mail.codeCopied.includes("{{code}}"));
  // 验证链接：一键复制和等到链接时的提示
  const link = zh.mail.latestLink;
  for (const k of ["copied", "none", "noneHint", "stale"]) assert.ok(link[k], "mail.latestLink." + k);
  assert.notEqual(link.stale, latest.stale, "较早的提醒写明是链接");
  for (const k of ["waitingAny", "foundLink", "copyLink", "waitCode", "timeoutAny", "timeoutAnyHint"]) assert.ok(watch[k], "mail.watch." + k);
  assert.ok(watch.waitingAny.includes("验证链接") && !watch.waiting.includes("验证链接"), "只等验证码时等待条不提链接");
  assert.ok(watch.hint.includes("验证链接") && watch.clockHint.includes("验证链接"));
  // 超时的提示按等的是什么写：验证码或验证链接都等时提链接，只等验证码时不提
  assert.ok(watch.timeoutAny.includes("验证链接") && watch.timeoutAnyHint.includes("验证链接"), "等验证码或验证链接超时时提链接");
  for (const k of ["timeout", "timeoutHint", "clockHintCode"]) assert.ok(!watch[k].includes("验证链接"), "只等验证码超时时不提链接：mail.watch." + k);
  assert.ok(!zh.commands.items.copyLatestLink.keywords.includes("otp"), "otp 只指验证码");
});
