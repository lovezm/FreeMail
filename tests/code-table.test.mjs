// 使用 Node 22.18+：pnpm test:code-table
// 取码表的界面规则：时间窗口和种类的选项、起点、排序、每个邮箱只留一行、补上「还没收到」的邮箱、不能查的原因、复制地址的写法；
// 浏览器预览模拟层用的查询（和核心库共用 tests/fixtures/latest-code-cases.json），以及用到的文案。
import test from "node:test";
import assert from "node:assert/strict";
import zh from "../src/locales/zh-CN.json" with { type: "json" };
import fixture from "./fixtures/latest-code-cases.json" with { type: "json" };
import {
  CODE_TABLE_CHUNK, CODE_TABLE_DEFAULT_WANT, CODE_TABLE_DEFAULT_WINDOW, CODE_TABLE_LIMIT, CODE_TABLE_LOOKBACK_MS, CODE_TABLE_POLL_MS, CODE_TABLE_SETTLE_MS,
  CODE_TABLE_WANTS, CODE_TABLE_WINDOWS, addressLines, buildCodeTable, codeTableBlock, codeTableSince, latestVerifications, pickWant, pickWindow,
} from "../src/features/mail/codeTable.ts";

const box = (id) => ({ id, email: `box${id}@example.test`, usedAt: null });
const row = (id, accountId, receivedAt, over = {}) => ({
  id, accountId, email: `box${accountId}@example.test`, folder: "INBOX", kind: "inbox", subject: "登录验证", sender: "no-reply@example.test",
  recipients: [{ name: "", address: `box${accountId}@example.test`, kind: "to" }], receivedAt, seen: false, code: "123456", link: null, attachmentCount: 0, ...over,
});
const ids = (entries) => entries.map((entry) => entry.row?.id ?? entry.id);

test("选项、默认值和上限：和后端一致", () => {
  assert.deepEqual([...CODE_TABLE_WINDOWS], [5, 15, 60, 1440], "5 分钟、15 分钟、1 小时、24 小时");
  assert.equal(CODE_TABLE_DEFAULT_WINDOW, 15);
  assert.deepEqual([...CODE_TABLE_WANTS], ["any", "code", "link"]);
  assert.equal(CODE_TABLE_DEFAULT_WANT, "any", "默认验证码或链接都算");
  assert.equal(CODE_TABLE_LIMIT, 5000);
  assert.equal(CODE_TABLE_LOOKBACK_MS, 7 * 24 * 60 * 60 * 1000);
  assert.ok(CODE_TABLE_POLL_MS >= 3000 && CODE_TABLE_POLL_MS <= 5000, "每 3 到 5 秒重查一次");
  assert.ok(CODE_TABLE_SETTLE_MS >= 300 && CODE_TABLE_SETTLE_MS <= 800 && CODE_TABLE_SETTLE_MS < CODE_TABLE_POLL_MS, "行换了顺序以后约半秒内不接点击，短于一轮重查");
  assert.ok(CODE_TABLE_CHUNK > 0 && CODE_TABLE_CHUNK <= 500, "一次最多列出几百行");
  // 最大的窗口在后端允许的起点以内
  assert.ok(Math.max(...CODE_TABLE_WINDOWS) * 60_000 <= CODE_TABLE_LOOKBACK_MS);
  assert.equal(codeTableSince(15, 1_000_000_000), 1_000_000_000 - 15 * 60_000);
  assert.equal(pickWindow("60"), 60);
  assert.equal(pickWindow(1440), 1440);
  for (const bad of ["", "30", "abc", "-5"]) assert.equal(pickWindow(bad), 15, bad);
  assert.equal(pickWant("link"), "link");
  for (const bad of ["", "Code", "both"]) assert.equal(pickWant(bad), "any", bad);
});

test("收到了的按邮件时间从新到旧，同一时间编号大的在前；还没收到的按范围里的顺序补上", () => {
  const members = [box(3), box(1), box(4), box(2), box(5)];
  const rows = [row(10, 1, 1000), row(30, 4, 3000), row(21, 2, 2000), row(20, 3, 2000)];
  const table = buildCodeTable(members, rows);
  assert.deepEqual(ids(table.found), [30, 21, 20, 10]);
  assert.deepEqual(table.found.map((entry) => entry.account.id), [4, 2, 3, 1], "每行带着对应的邮箱");
  assert.equal(table.found[0].account, members[2], "带的是范围里那个邮箱对象本身（已用标记从它读）");
  assert.deepEqual(table.waiting.map((account) => account.id), [5], "没收到的邮箱补上");
  // 一封都没有：全部算没收到，顺序不变
  assert.deepEqual(buildCodeTable(members, []).waiting.map((account) => account.id), [3, 1, 4, 2, 5]);
  assert.deepEqual(buildCodeTable(members, []).found, []);
  // 都收到了：没有没收到的
  assert.deepEqual(buildCodeTable([box(1)], [row(1, 1, 5)]).waiting, []);
  // 范围是空的
  assert.deepEqual(buildCodeTable([], [row(1, 1, 5)]), { found: [], waiting: [] });
});

test("同一个邮箱有几行时只留最新的一行；不在范围里的行丢掉", () => {
  const members = [box(1), box(2)];
  const rows = [row(5, 1, 100), row(7, 1, 300), row(6, 1, 300), row(9, 9, 999), row(8, 2, 200)];
  const table = buildCodeTable(members, rows);
  assert.deepEqual(ids(table.found), [7, 8], "邮箱 1 留时间最晚、同一时间编号大的那封；邮箱 9 不在范围里");
  assert.deepEqual(table.waiting, []);
});

test("五千个邮箱（三千多个收到了）时整理一次的耗时", () => {
  const members = Array.from({ length: 5000 }, (_, i) => box(i + 1));
  const rows = members.filter((account) => account.id % 3).map((account) => row(account.id, account.id, 1_000_000 - account.id * 7 % 5000));
  const started = performance.now();
  const table = buildCodeTable(members, rows);
  const took = performance.now() - started;
  assert.equal(table.found.length + table.waiting.length, 5000);
  assert.equal(table.waiting.length, Math.floor(5000 / 3));
  console.log(`取码表整理：5000 个邮箱、${rows.length} 行，用时 ${took.toFixed(1)} 毫秒`);
  assert.ok(took < 200, `用时 ${took} 毫秒`);
});

test("不能查的原因：范围里没有邮箱、多于 5000 个", () => {
  assert.deepEqual(codeTableBlock(0), { key: "noScope" });
  assert.equal(codeTableBlock(1), null);
  assert.equal(codeTableBlock(5000), null);
  assert.deepEqual(codeTableBlock(5001), { key: "tooMany", count: 5001 });
});

test("复制这些地址：一行一个，按给的顺序", () => {
  assert.equal(addressLines([box(2), box(1)]), "box2@example.test\nbox1@example.test");
  assert.equal(addressLines([]), "");
});

test("模拟层的查询和核心库共用样例，结果一致", () => {
  const now = 1_800_000_000_000;
  // 邮件编号按入库先后从 1 起，和核心库里自增的行号一样排
  const mails = fixture.mails.map((mail, index) => row(index + 1, mail.account, now - mail.secondsAgo * 1000, {
    kind: mail.kind, folder: mail.kind, code: mail.bits & 1 ? "246810" : null, link: mail.bits & 2 ? `https://example.test/verify?t=${mail.key}` : null,
  }));
  const keyOf = new Map(fixture.mails.map((mail, index) => [index + 1, mail.key]));
  for (const c of fixture.cases) {
    const asked = [...c.ids, ...Array.from({ length: c.pad ?? 0 }, (_, i) => 2_000_001 + i)];
    const since = now - c.sinceSeconds * 1000 + (c.sinceExtraMs ?? 0);
    if (c.expect) {
      assert.deepEqual(latestVerifications(mails, asked, since, c.want, now).map((r) => keyOf.get(r.id)), c.expect, c.name);
      continue;
    }
    assert.throws(() => latestVerifications(mails, asked, since, c.want, now), (error) => {
      assert.equal(error.code, "invalid", c.name);
      assert.ok(error.message.includes(c.error), `${c.name}：${error.message}`);
      // 报错不回显传入的值
      for (const echo of [String(since), "2000001", c.want]) assert.ok(!error.message.includes(echo), `${c.name}：${error.message}`);
      return true;
    }, c.name);
  }
  // 只看清单里的邮箱：别的邮箱的邮件再新也不混进来（模拟层先去掉了已删邮箱的邮件，剩下的靠这一条）
  const onlyB = latestVerifications(mails, [2], now - 900_000, "any", now);
  assert.deepEqual(onlyB.map((r) => keyOf.get(r.id)), ["b-junk"]);
});

test("文案", () => {
  const c = zh.mail.codeTable;
  for (const key of ["menu", "button", "buttonHint", "title", "scopeAll", "description", "window", "want", "receive", "receiving", "receiveHint", "loading", "error",
    "copyWaiting", "direct", "markUsed", "used", "none", "allFound", "clockHint", "noScope"]) {
    assert.match(c[key], /\p{Script=Han}/u, "mail.codeTable." + key);
  }
  for (const key of ["scopeMany", "waiting", "waitingCopied", "showMore", "hidden", "tooMany"]) assert.ok(c[key].includes("{{count}}"), key);
  assert.ok(c.summary.includes("{{total}}") && c.summary.includes("{{found}}"));
  for (const key of ["copyAddress", "addressCopied", "markUsedNamed"]) assert.ok(c[key].includes("{{email}}"), key);
  assert.deepEqual(Object.keys(c.windows).map(Number).sort((a, b) => a - b), [...CODE_TABLE_WINDOWS]);
  assert.deepEqual(Object.keys(c.wants).sort(), [...CODE_TABLE_WANTS].sort());
  assert.equal(c.windows["15"], "最近 15 分钟");
  for (const key of ["mailbox", "via", "code", "age", "used"]) assert.ok(c.columns[key], key);
  // 时钟提示：照等验证码那边，说清按邮件上的时间算、本机时钟不准会漏
  assert.match(c.clockHint, /邮件上写的时间/);
  assert.match(c.clockHint, /时钟不准/);
  assert.ok(c.tooMany.includes(String(CODE_TABLE_LIMIT)), "上限写对");
  assert.ok(zh.commands.items.codeTable.title === c.title && zh.commands.items.codeTable.keywords.includes("取码表"));
});

test("打开取码表：范围固定在打开那一刻，选中的邮箱一个都没有时不打开，对话框那一层出错时一起关掉", async () => {
  const memory = new Map();
  globalThis.window ??= { localStorage: {
    getItem: (key) => memory.get(key) ?? null, setItem: (key, value) => memory.set(key, String(value)), removeItem: (key) => memory.delete(key),
  } };
  const { useUi } = await import("../src/stores/ui.ts");
  const ui = () => useUi.getState();
  ui().openCodeTable({ kind: "accounts", ids: [] });
  assert.equal(ui().codeTable, null, "没有选中的邮箱时不打开");
  const picked = [3, 1];
  ui().openCodeTable({ kind: "accounts", ids: picked });
  picked.push(9);
  assert.deepEqual(ui().codeTable, { scope: { kind: "accounts", ids: [3, 1] } }, "之后侧栏怎么选都不影响");
  ui().closeCodeTable();
  assert.equal(ui().codeTable, null);
  ui().openCodeTable({ kind: "group", groupId: null });
  assert.deepEqual(ui().codeTable, { scope: { kind: "group", groupId: null } });
  ui().closeLayerWindows("list");
  assert.notEqual(ui().codeTable, null, "邮件列表那一层出错不关它");
  ui().closeLayerWindows("dialogs");
  assert.equal(ui().codeTable, null, "它挂在 App 的对话框那一层");
});
