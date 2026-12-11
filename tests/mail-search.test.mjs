// 使用 Node 22.18+：pnpm test:mail-search
import test from "node:test";
import assert from "node:assert/strict";
import { ADDRESS_LIMIT, NO_SEARCH, parseAddresses, searching, toMailQuery } from "../src/features/mail/mailSearch.ts";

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
  assert.deepEqual(parseAddresses("one@example.test Abc@123.com"), ["one@example.test", "abc@123.com"]);
  assert.deepEqual(parseAddresses("13800000000----Qwe@456.net"), ["qwe@456.net"]);
  // 不像邮箱的密码不会被认出来
  assert.deepEqual(parseAddresses("one@example.test Abc@123 P@ssw0rd! x@y"), ["one@example.test"]);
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
  assert.equal(toMailQuery(NO_SEARCH, 1000), null);
  assert.equal(toMailQuery({ ...NO_SEARCH, text: "   " }, 1000), null);
});

test("每一种条件都会生效，今天从零点算起", () => {
  assert.deepEqual(toMailQuery({ ...NO_SEARCH, text: "  code github " }, 1000),
    { text: "code github", addresses: [], unread: false, since: null, verification: false, attachments: false });
  assert.deepEqual(toMailQuery({ ...NO_SEARCH, today: true }, 1000), { text: "", addresses: [], unread: false, since: 1000, verification: false, attachments: false });
  assert.deepEqual(toMailQuery({ ...NO_SEARCH, unread: true, verification: true, addresses: ["a@example.test"] }, 1000),
    { text: "", addresses: ["a@example.test"], unread: true, since: null, verification: true, attachments: false });
  // 只看有附件的：单独开着也算有条件
  assert.equal(searching({ ...NO_SEARCH, attachments: true }), true);
  assert.deepEqual(toMailQuery({ ...NO_SEARCH, attachments: true }, 1000),
    { text: "", addresses: [], unread: false, since: null, verification: false, attachments: true });
  assert.equal(ADDRESS_LIMIT, 5000);
});
