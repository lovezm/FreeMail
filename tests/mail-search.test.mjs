// 使用 Node 22.18+：pnpm test:mail-search
import test from "node:test";
import assert from "node:assert/strict";
import { ADDRESS_LIMIT, NO_SEARCH, parseAddresses, searching, toMailQuery } from "../src/features/mail/mailSearch.ts";

test("从各种清单里只取邮箱地址，小写、不重复、保持先后", () => {
  assert.deepEqual(parseAddresses("a@example.test\nB@Example.TEST\n\n  c@example.test  "), ["a@example.test", "b@example.test", "c@example.test"]);
  assert.deepEqual(parseAddresses("a@example.test, b@example.test；c@example.test、d@example.test;e@example.test"),
    ["a@example.test", "b@example.test", "c@example.test", "d@example.test", "e@example.test"]);
  assert.deepEqual(parseAddresses("a@example.test\r\nb@example.test\r\n"), ["a@example.test", "b@example.test"]);
  assert.deepEqual(parseAddresses("b@example.test a@example.test B@example.test"), ["b@example.test", "a@example.test"]);
});

test("导入格式里的密码和备注不会被留下", () => {
  assert.deepEqual(parseAddresses("user@example.test----p@ss.word----备注\nnext@example.test----x"), ["user@example.test", "next@example.test"]);
  assert.deepEqual(parseAddresses("user@example.test---secret"), ["user@example.test"]);
  // 竖线、制表符、冒号分栏的也一样：邮箱后面的那几栏不要
  assert.deepEqual(parseAddresses("a@example.test|p@ss.word|x@y.zz\nb@example.test\tq@w.er\nc@example.test:r@t.yu"), ["a@example.test", "b@example.test", "c@example.test"]);
  assert.deepEqual(parseAddresses("1\td@example.test\tp@ss.word"), ["d@example.test"]);
  // 分栏符在邮箱前面时只是个标签，后面整行照常取
  assert.deepEqual(parseAddresses("收件人：a@example.test, b@example.test\nTo: c@example.test d@example.test"),
    ["a@example.test", "b@example.test", "c@example.test", "d@example.test"]);
  // 两个连字符是国际化域名的一部分，不当分隔符
  assert.deepEqual(parseAddresses("user@xn--fsq.example.test"), ["user@xn--fsq.example.test"]);
});

test("带显示名、括号、引号和句末标点的写法", () => {
  assert.deepEqual(parseAddresses('张三 <zhang@example.test>, "Li" (li@example.test)。'), ["zhang@example.test", "li@example.test"]);
  assert.deepEqual(parseAddresses("mailto:Someone@example.test. [other@example.test]"), ["someone@example.test", "other@example.test"]);
  assert.deepEqual(parseAddresses("user+tag@example.test first.last@sub.example.test"), ["user+tag@example.test", "first.last@sub.example.test"]);
});

test("不是邮箱地址的东西不算", () => {
  assert.deepEqual(parseAddresses(""), []);
  assert.deepEqual(parseAddresses("你好 @ a@b @example.test user@ user@example a@@example.test a@.test a@example..test"), []);
  assert.deepEqual(parseAddresses("https://example.test/path 482913"), []);
});

test("没有任何条件时不带查询参数", () => {
  assert.equal(searching(NO_SEARCH), false);
  assert.equal(toMailQuery(NO_SEARCH, 1000), null);
  assert.equal(toMailQuery({ ...NO_SEARCH, text: "   " }, 1000), null);
});

test("每一种条件都会生效，今天从零点算起", () => {
  assert.deepEqual(toMailQuery({ ...NO_SEARCH, text: "  code github " }, 1000),
    { text: "code github", addresses: [], unread: false, since: null, verification: false });
  assert.deepEqual(toMailQuery({ ...NO_SEARCH, today: true }, 1000), { text: "", addresses: [], unread: false, since: 1000, verification: false });
  assert.deepEqual(toMailQuery({ ...NO_SEARCH, unread: true, verification: true, addresses: ["a@example.test"] }, 1000),
    { text: "", addresses: ["a@example.test"], unread: true, since: null, verification: true });
  assert.equal(ADDRESS_LIMIT, 5000);
});
