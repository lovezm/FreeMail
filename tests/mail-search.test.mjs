// 使用 Node 22.18+：pnpm test:mail-search
// 时段的起点按本地日历算，所以先固定成有夏令时的时区再导入；日期一律用本地时间构造，换成任何时区断言都成立。
process.env.TZ = "America/New_York";

import test from "node:test";
import assert from "node:assert/strict";

const { ADDRESS_LIMIT, NO_SEARCH, PERIODS, onlyPeriod, parseAddresses, searching, sinceFor, toMailQuery } = await import("../src/features/mail/mailSearch.ts");
const at = (...parts) => new Date(...parts).getTime();

test("从各种清单里只取邮箱地址，小写、不重复、保持先后", () => {
  assert.deepEqual(parseAddresses("a@example.test\nB@Example.TEST\n\n  c@example.test  "), ["a@example.test", "b@example.test", "c@example.test"]);
  assert.deepEqual(parseAddresses("a@example.test, b@example.test；c@example.test、d@example.test;e@example.test"),
    ["a@example.test", "b@example.test", "c@example.test", "d@example.test", "e@example.test"]);
  assert.deepEqual(parseAddresses("b@example.test a@example.test B@example.test"), ["b@example.test", "a@example.test"]);
  // 三种换行都认
  assert.deepEqual(parseAddresses("a@example.test\r\nb@example.test\rc@example.test\n"), ["a@example.test", "b@example.test", "c@example.test"]);
  assert.deepEqual(parseAddresses("user+tag@example.test first.last@sub.example.test x_y%z@xn--fsq.example.test"),
    ["user+tag@example.test", "first.last@sub.example.test", "x_y%z@xn--fsq.example.test"]);
});

test("分栏的清单一行只取到第一个地址，密码和备注不会被留下", () => {
  // 密码长得像邮箱也一样
  for (const gap of ["----", "---", "--", "-", "|", "｜", "\t", ":", "：", "/", "\\", "#", "=", "_", "~", "—", " | ", " - ", " : "]) {
    assert.deepEqual(parseAddresses("user@example.test" + gap + "p@ss.word" + gap + "备注 x@y.zz"), ["user@example.test"], "分隔符 " + JSON.stringify(gap));
  }
  assert.deepEqual(parseAddresses("user@example.test----Secret123\nnext@example.test----x"), ["user@example.test", "next@example.test"]);
  // 邮箱前面的那几栏不影响
  assert.deepEqual(parseAddresses("1\td@example.test\tp@ss.word\n序号----e@example.test----密码"), ["d@example.test", "e@example.test"]);
  // 粘在地址后面的东西不会被算进地址里
  assert.deepEqual(parseAddresses("three@example.test--Secret123 four@example.test/Secret456"), ["three@example.test"]);
  assert.deepEqual(parseAddresses("a@example.test（备用） b@example.test! c@example.test​ d@example.test…"),
    ["a@example.test", "b@example.test", "c@example.test", "d@example.test"]);
});

test("带显示名、括号、引号和标签的写法", () => {
  assert.deepEqual(parseAddresses('张三 <zhang@example.test>, "Li" (li@example.test)。'), ["zhang@example.test", "li@example.test"]);
  assert.deepEqual(parseAddresses('"Li"<li@example.test>;张三<zhang@example.test>'), ["li@example.test", "zhang@example.test"]);
  assert.deepEqual(parseAddresses("mailto:Someone@example.test. [other@example.test]"), ["someone@example.test", "other@example.test"]);
  // 标签后面的冒号在地址前面，不算分栏
  assert.deepEqual(parseAddresses("收件人：a@example.test, b@example.test\nTo: c@example.test Cc: d@example.test 10:20:30 e@example.test"),
    ["a@example.test", "b@example.test", "c@example.test", "d@example.test", "e@example.test"]);
});

test("用空格或逗号分栏时分不出密码：像邮箱的都会被认出来，由界面列给用户看", () => {
  assert.deepEqual(parseAddresses("one@example.test Abc@123.example"), ["one@example.test", "abc@123.example"]);
  assert.deepEqual(parseAddresses("13800000000----Qwe@456.example"), ["qwe@456.example"]);
  // 不像邮箱的密码不会被认出来
  assert.deepEqual(parseAddresses("one@example.test Abc@123 P@ssw0rd! x@y"), ["one@example.test"]);
});

test("按逗号分栏的 .csv 文件每行只取第一个地址，辅助邮箱不算", () => {
  const csv = [
    "邮箱,密码,辅助邮箱",
    "a1@example.test,Secret@pass.example,rec1@example.org",
    "\"张三 <A2@Example.test>\",\"pw\",\"rec2@example.org\"",
    "a3@example.test rec3@example.org",
    "",
    "a1@example.test,again,rec4@example.org",
    // 第一栏不是地址时取这一行里的第一个地址
    "李四,a4@example.test,pw,rec5@example.org",
  ].join("\r\n");
  assert.deepEqual(parseAddresses(csv, true), ["a1@example.test", "a2@example.test", "a3@example.test", "a4@example.test"]);
  // 不按 .csv 读时逗号和空格不算分栏，辅助邮箱也会被认出来
  assert.ok(parseAddresses(csv).includes("rec1@example.org") && parseAddresses(csv).includes("rec3@example.org"));
});

test("不是邮箱地址的东西不算", () => {
  assert.deepEqual(parseAddresses(""), []);
  assert.deepEqual(parseAddresses("你好 @ a@b @example.test user@ user@example a@@example.test a@.test a@example..test a@-x.test a@example.t"), []);
  assert.deepEqual(parseAddresses("https://example.test/path 482913 user@example.test2 user@mail.example.9"), []);
  // 网址里的登录信息不是邮箱
  assert.deepEqual(parseAddresses("https://name:secret@example.test/path ftp://u@example.test"), []);
});

test("很长的内容也很快", () => {
  const started = Date.now();
  for (const text of ["a".repeat(200000), "@".repeat(200000), "a@".repeat(100000), "a@" + "a.".repeat(100000), ".".repeat(200000) + "@example.test", "a@" + "b-".repeat(100000) + ".test"]) {
    parseAddresses(text);
  }
  assert.ok(Date.now() - started < 2000, "耗时 " + (Date.now() - started) + " 毫秒");
});

test("没有任何条件时不带查询参数", () => {
  assert.equal(searching(NO_SEARCH), false);
  assert.equal(NO_SEARCH.period, null);
  assert.equal(toMailQuery(NO_SEARCH, null), null);
  assert.equal(toMailQuery(NO_SEARCH, 1000), null, "没选时段时传了起点也不算条件");
  assert.equal(toMailQuery({ ...NO_SEARCH, text: "   " }, null), null);
});

test("每一种条件都会生效，时段用传进来的起点", () => {
  assert.deepEqual(toMailQuery({ ...NO_SEARCH, text: "  code github " }, null),
    { text: "code github", addresses: [], unread: false, since: null, verification: false, attachments: false, from: null });
  assert.deepEqual(toMailQuery({ ...NO_SEARCH, period: "today" }, 1000), { text: "", addresses: [], unread: false, since: 1000, verification: false, attachments: false, from: null });
  assert.deepEqual(toMailQuery({ ...NO_SEARCH, unread: true }, 1000), { text: "", addresses: [], unread: true, since: null, verification: false, attachments: false, from: null },
    "不按时间筛选时即使传了起点也是 null");
  assert.equal(searching({ ...NO_SEARCH, period: "15m" }), true);
  assert.deepEqual(toMailQuery({ ...NO_SEARCH, unread: true, verification: true, addresses: ["a@example.test"] }, 1000),
    { text: "", addresses: ["a@example.test"], unread: true, since: null, verification: true, attachments: false, from: null });
  // 只看有附件的：单独开着也算有条件
  assert.equal(searching({ ...NO_SEARCH, attachments: true }), true);
  assert.deepEqual(toMailQuery({ ...NO_SEARCH, attachments: true }, 1000),
    { text: "", addresses: [], unread: false, since: null, verification: false, attachments: true, from: null });
  assert.equal(ADDRESS_LIMIT, 5000);
});

test("发件人条件：单独设上也算有条件，原样传给后端，有它时不算只按时间筛选", () => {
  assert.equal(NO_SEARCH.from, null);
  assert.equal(searching({ ...NO_SEARCH, from: "news@example.invalid" }), true);
  assert.deepEqual(toMailQuery({ ...NO_SEARCH, from: "news@example.invalid" }, null),
    { text: "", addresses: [], unread: false, since: null, verification: false, attachments: false, from: "news@example.invalid" });
  // 和别的条件叠加
  assert.deepEqual(toMailQuery({ ...NO_SEARCH, from: "news@example.invalid", unread: true, text: " 周报 " }, null),
    { text: "周报", addresses: [], unread: true, since: null, verification: false, attachments: false, from: "news@example.invalid" });
  const both = toMailQuery({ ...NO_SEARCH, from: "news@example.invalid", period: "today" }, 1000);
  assert.equal(onlyPeriod(both), false, "有发件人条件时空列表要讲搜索条件，不是只讲时间");
  assert.equal(onlyPeriod(toMailQuery({ ...NO_SEARCH, period: "today" }, 1000)), true);
});

test("各时段的起点", () => {
  assert.deepEqual(PERIODS, ["15m", "1h", "today", "7d", "30d"]);
  const now = at(2026, 11, 11, 14, 32, 45, 678);
  assert.equal(sinceFor("15m", now), at(2026, 11, 11, 14, 17), "按整分钟取整再往前推");
  assert.equal(sinceFor("1h", now), at(2026, 11, 11, 13, 32));
  assert.equal(sinceFor("today", now), at(2026, 11, 11));
  assert.equal(sinceFor("7d", now), at(2026, 11, 5), "含今天一共 7 天");
  assert.equal(sinceFor("30d", now), at(2026, 10, 12), "含今天一共 30 天");
  assert.equal(sinceFor(null, now), null);
  // 同一分钟里起点不变，列表不用重查
  assert.equal(sinceFor("15m", at(2026, 11, 11, 14, 32, 0, 0)), at(2026, 11, 11, 14, 17));
  assert.equal(sinceFor("15m", at(2026, 11, 11, 14, 32, 59, 999)), at(2026, 11, 11, 14, 17));
  assert.equal(sinceFor("15m", at(2026, 11, 11, 14, 33)), at(2026, 11, 11, 14, 18), "换一分钟才往后挪");
  // 今天、7 天、30 天在一天里不变
  for (const p of ["today", "7d", "30d"]) assert.equal(sinceFor(p, at(2026, 11, 11, 0, 0)), sinceFor(p, at(2026, 11, 11, 23, 59, 59, 999)), p);
});

test("时段的起点跨零点、跨年、夏令时", () => {
  assert.equal(sinceFor("today", at(2026, 11, 11, 23, 59, 59, 999)), at(2026, 11, 11));
  assert.equal(sinceFor("today", at(2026, 11, 11, 23, 59, 59, 999) + 1), at(2026, 11, 12), "过了零点换到新的一天");
  assert.equal(sinceFor("15m", at(2026, 11, 12, 0, 5)), at(2026, 11, 11, 23, 50), "零点刚过，最近 15 分钟落到前一天");
  assert.equal(sinceFor("7d", at(2027, 0, 3, 10)), at(2026, 11, 28), "跨年");
  assert.equal(sinceFor("30d", at(2026, 2, 1, 10)), at(2026, 0, 31), "跨过二月");
  // 3 月 8 日开始夏令时，这一天只有 23 小时：用毫秒相减会错成 3 月 3 日 23 点
  assert.equal(sinceFor("7d", at(2026, 2, 10, 0, 30)), at(2026, 2, 4));
  // 11 月 1 日结束夏令时，这一天有 25 小时
  assert.equal(sinceFor("7d", at(2026, 10, 3, 12)), at(2026, 9, 28));
  assert.equal(sinceFor("today", at(2026, 10, 1, 23, 30)), at(2026, 10, 1));
});

test("只按时间筛选：没有别的条件时才算", () => {
  const query = (change) => toMailQuery({ ...NO_SEARCH, ...change }, 1000);
  assert.equal(onlyPeriod(query({ period: "15m" })), true);
  assert.equal(onlyPeriod(query({ period: "today" })), true);
  for (const extra of [{ text: "code" }, { unread: true }, { verification: true }, { attachments: true }, { addresses: ["a@example.test"] }, { from: "a@example.test" }]) {
    assert.equal(onlyPeriod(query({ period: "1h", ...extra })), false, JSON.stringify(extra));
    assert.equal(onlyPeriod(query(extra)), false, "没选时段：" + JSON.stringify(extra));
  }
});
