// 使用 Node 22.18+：pnpm test:aliases
import test from "node:test";
import assert from "node:assert/strict";
import relay from "../shared/apple-private-mail.json" with { type: "json" };
import { addressResolver, aliasCoverage, aliasVia, guessKind, matchAccountList, normalizeAlias, plusBase, plusBases, plusOwner, recipientMatches, recipientOptions, resolveAddress, splitAddress, wildcardDomain } from "../src/features/aliases/aliasMatch.ts";
import { parseAddresses } from "../src/features/mail/mailSearch.ts";

const APPLE = relay.domains;
const alias = (address, accountId, kind, note = null) => ({ address, accountId, kind, note, createdAt: 0 });
const to = (address, kind = "to") => ({ name: "", address, kind });

test("按写法猜类型", () => {
  assert.equal(guessKind(" *@CatchAll.example ", APPLE), "domain");
  assert.equal(guessKind("sample-alias9x@iCloud.com", APPLE), "apple");
  assert.equal(guessKind("x@privaterelay.appleid.com", APPLE), "apple");
  assert.equal(guessKind("x@privaterelay.appleid.com", []), "other", "苹果转发域名由调用方传进来");
  assert.equal(guessKind("owner+news@example.test", APPLE), "plus");
  assert.equal(guessKind("+news@example.test", APPLE), "other", "以加号开头的不算加号地址");
  assert.equal(guessKind("team-7@forward.example.net", APPLE), "other");
});

test("别名写法的检查和整理", () => {
  assert.equal(normalizeAlias("  Shop@Example.COM ", "other"), "shop@example.com");
  assert.equal(normalizeAlias("*@MyDomain.Example", "domain"), "*@mydomain.example");
  assert.equal(normalizeAlias("first_last+news@example.org", "plus"), "first_last+news@example.org");
  assert.equal(normalizeAlias("x@private.icloud.com", "apple", APPLE), "x@private.icloud.com");
  assert.equal(normalizeAlias("x@icloud.com", "apple"), "x@icloud.com");
  for (const [raw, kind] of [["*@mydomain.example", "other"], ["shop@mydomain.example", "domain"], ["*@localhost", "domain"], ["*@*.example", "domain"],
    ["a b@example.com", "other"], ["\"a\"@example.com", "other"], ["a..b@example.com", "other"], ["@example.com", "other"], ["a@b@example.com", "other"],
    ["名字@example.com", "other"], ["a@localhost", "other"], ["x@example.com", "apple"], ["plain@example.com", "plus"], ["+tag@example.com", "plus"], ["", "other"]]) {
    assert.equal(normalizeAlias(raw, kind, APPLE), null, raw + " " + kind);
  }
});

test("加号本体、通配和拆分", () => {
  assert.equal(plusBase("A+b+c@X.example"), "a@x.example");
  assert.equal(plusBase("+b@x.example"), null);
  assert.equal(plusBase("plain@x.example"), null);
  // 逐级去掉最后一段加号，近的在前，和后端 alias::plus_bases 一致；每一级都是筛选规则认得的本体
  assert.deepEqual(plusBases("A+b+c@X.example"), ["a+b@x.example", "a@x.example"]);
  assert.deepEqual(plusBases("a++b@x.example"), ["a+@x.example", "a@x.example"]);
  assert.deepEqual(plusBases("+b@x.example"), []);
  assert.deepEqual(plusBases("plain@x.example"), []);
  for (const base of plusBases("a+b+c@x.example")) assert.ok(recipientMatches(base, "a+b+c@x.example"), base);
  assert.equal(wildcardDomain(" *@X.example "), "x.example");
  assert.equal(wildcardDomain("*@"), null);
  assert.deepEqual(splitAddress("a@b@x.example"), ["a@b", "x.example"]);
  assert.equal(splitAddress("a@"), null);
});

test("收件地址规则：加号变体、整个域名、下划线不当通配", () => {
  assert.ok(recipientMatches("alias@example.com", "ALIAS@example.com"));
  assert.ok(recipientMatches("alias@example.com", "alias+shop@example.com"));
  assert.ok(!recipientMatches("alias@example.com", "xalias@example.com"));
  assert.ok(!recipientMatches("alias@example.com", "alias@example.com.evil"));
  assert.ok(recipientMatches("*@catchall.example", "a+b@CATCHALL.example"));
  assert.ok(!recipientMatches("*@catchall.example", "shop@sub.catchall.example"));
  assert.ok(!recipientMatches("*@catchall.example", "shop@catchall.example.evil"));
  assert.ok(!recipientMatches("first_last@example.org", "firstxlast@example.org"));
  assert.ok(recipientMatches("  ", "anything@example.org"), "空条件认一切");
  const rules = [alias("*@catchall.example", 1, "domain"), alias("shop@catchall.example", 1, "other")];
  assert.equal(aliasCoverage("shop+x@catchall.example", "owner@example.test", rules), "shop@catchall.example");
  assert.equal(aliasCoverage("bank@catchall.example", "owner@example.test", rules), "*@catchall.example");
  assert.equal(aliasCoverage("owner+news@example.test", "Owner@example.test", rules), "owner@example.test");
  assert.equal(aliasCoverage("team@forward.example.net", "owner@example.test", rules), null);
});

test("邮件列表里标不标「寄给」", () => {
  const owner = "owner@example.test";
  const own = [alias("team@forward.example.net", 1, "other", "转发来的"), alias("*@catchall.example", 1, "domain")];
  const via = (recipients) => aliasVia({ recipients }, owner, own);
  assert.deepEqual(via([to("team@forward.example.net"), to(owner, "delivered")]), { address: "team@forward.example.net", alias: own[0] });
  assert.deepEqual(via([to("team+x@forward.example.net")]), { address: "team+x@forward.example.net", alias: own[0] }, "登记地址的加号变体也标");
  assert.deepEqual(via([to("owner+news@example.test"), to(owner, "delivered")]), { address: "owner+news@example.test", alias: null }, "邮箱自己的加号地址");
  assert.deepEqual(via([to("shop@catchall.example"), to(owner, "delivered")]), { address: "shop@catchall.example", alias: own[1] });
  assert.equal(via([to(owner), to("colleague@catchall.example", "cc")]), null, "同时收到的同域名同事不标");
  assert.deepEqual(via([to(owner), to("team@forward.example.net", "cc")]), { address: "team@forward.example.net", alias: own[0] }, "登记的完整地址照样标");
  assert.equal(via([to(owner)]), null);
  assert.equal(via(null), null, "旧缓存没有收件人");
  // 收件人先于抄送、抄送先于投递地址，不看原来的顺序
  assert.equal(via([to("owner+cc@example.test", "delivered"), to("team@forward.example.net", "cc")]).address, "team@forward.example.net");
});

test("按地址找收信邮箱的优先级和后端一致", () => {
  const accounts = [{ id: 1, email: "Owner@example.test" }, { id: 2, email: "other@example.test" }, { id: 3, email: "colleague@catchall.example" }];
  const aliases = [alias("*@catchall.example", 1, "domain"), alias("vip@catchall.example", 2, "other"), alias("list@lists.example.org", 2, "other")];
  const found = (address) => resolveAddress(address, accounts, aliases);
  assert.deepEqual(found(" OWNER@example.test "), { accountId: 1, recipient: null, via: "account" });
  assert.deepEqual(found("colleague@catchall.example"), { accountId: 3, recipient: null, via: "account" }, "整域登记不盖过真实账号");
  assert.deepEqual(found("VIP@catchall.example"), { accountId: 2, recipient: "vip@catchall.example", via: "alias" });
  assert.deepEqual(found("*@catchall.example"), { accountId: 1, recipient: "*@catchall.example", via: "domain" });
  assert.deepEqual(found("owner+news@example.test"), { accountId: 1, recipient: "owner+news@example.test", via: "plus" });
  assert.deepEqual(found("list+digest@lists.example.org"), { accountId: 2, recipient: "list+digest@lists.example.org", via: "plus" });
  assert.equal(found("vip+x@catchall.example").via, "plus", "加号先于整域");
  assert.deepEqual(found("shop@catchall.example"), { accountId: 1, recipient: "shop@catchall.example", via: "domain" });
  for (const none of ["shop@sub.catchall.example", "nobody@example.test", "*@example.test", "", "  "]) assert.equal(found(none), null, none);
});

test("嵌套加号地址认最近的本体", () => {
  const accounts = [{ id: 1, email: "owner@example.test" }, { id: 4, email: "n@y.example" }];
  // a@x.example 既不是账号也没登记，a+b@x.example 登记在 1
  const aliases = [alias("a+b@x.example", 1, "plus"), alias("n+m@y.example", 4, "plus")];
  assert.deepEqual(resolveAddress("A+b+C@x.example", accounts, aliases), { accountId: 1, recipient: "a+b+c@x.example", via: "plus" });
  assert.equal(resolveAddress("a+c@x.example", accounts, aliases), null, "同一层的别的加号地址不算");
  assert.deepEqual(plusOwner("a+b+c@x.example", accounts, aliases), { base: "a+b@x.example", accountId: 1 });
  assert.deepEqual(plusOwner("n+m+k@y.example", accounts, aliases), { base: "n+m@y.example", accountId: 4 });
  assert.equal(plusOwner("plain@x.example", accounts, aliases), null);
  assert.equal(plusOwner("q+x@x.example", accounts, [alias("*@x.example", 1, "domain")]), null, "整域登记不是本体");
});

test("收件地址下拉框的选项", () => {
  const aliases = [alias("team@forward.example.net", 1, "other", "转发来的"), alias("*@catchall.example", 1, "domain"),
    alias("sample-alias9x@icloud.com", 1, "apple"), alias("x@example.org", 2, "other")];
  const label = (address) => address + "（整个域名）";
  assert.deepEqual(recipientOptions(aliases, 1, null, label), [
    { value: "*@catchall.example", label: "*@catchall.example（整个域名）" },
    { value: "sample-alias9x@icloud.com", label: "sample-alias9x@icloud.com" },
    { value: "team@forward.example.net", label: "team@forward.example.net · 转发来的" },
  ]);
  // 正在用的筛选不在别名里也列上，改回全部之前不会凭空消失
  assert.deepEqual(recipientOptions(aliases, 2, "Owner+News@example.test", label).map((o) => o.value), ["owner+news@example.test", "x@example.org"]);
  assert.deepEqual(recipientOptions(aliases, 3, null, label), []);
  assert.deepEqual(recipientOptions([], 3, "*@gone.example", label), [{ value: "*@gone.example", label: "*@gone.example（整个域名）" }]);
});

// 逐个 find 的参考实现：改成查找表以前的 resolveAddress 原样照抄，用来核对查找表的结果一条不差
function referenceResolve(address, accounts, aliases) {
  const text = address.trim().toLowerCase();
  if (!text) return null;
  const account = (email) => accounts.find((a) => a.email.toLowerCase() === email);
  const alias = (key) => aliases.find((a) => a.address.toLowerCase() === key);
  const own = account(text);
  if (own) return { accountId: own.id, recipient: null, via: "account" };
  const listed = alias(text);
  if (listed) return { accountId: listed.accountId, recipient: text, via: listed.kind === "domain" ? "domain" : "alias" };
  if (wildcardDomain(text) !== null) return null;
  let owner = null;
  for (const base of plusBases(text)) {
    const id = accounts.find((a) => a.email.toLowerCase() === base)?.id
      ?? aliases.find((a) => a.kind !== "domain" && a.address.toLowerCase() === base)?.accountId;
    if (id !== undefined) { owner = { base, accountId: id }; break; }
  }
  if (owner) return { accountId: owner.accountId, recipient: text, via: "plus" };
  const parts = splitAddress(text);
  const whole = parts ? alias(`*@${parts[1]}`) : undefined;
  return whole ? { accountId: whole.accountId, recipient: text, via: "domain" } : null;
}

test("批量查地址的查找表和逐个查的结果逐条一致", () => {
  // 大写、重复登记（先到先得）、嵌套加号、各类别名、整域登记、整域写法本身、空串和空白
  const accounts = [{ id: 1, email: "Owner@Example.test" }, { id: 2, email: "other@example.test" }, { id: 3, email: "colleague@catchall.example" },
    { id: 4, email: "n@y.example" }, { id: 5, email: "OWNER@example.test" }];
  const aliases = [alias("*@catchall.example", 1, "domain"), alias("VIP@catchall.example", 2, "other"), alias("vip@catchall.example", 4, "other"),
    alias("list@lists.example.org", 2, "other"), alias("a+b@x.example", 1, "plus"), alias("n+m@y.example", 4, "plus"),
    alias("sample-alias9x@relay.example", 3, "apple"), alias("*@X.example", 2, "domain"), alias("*@catchall.example", 4, "domain")];
  const resolve = addressResolver(accounts, aliases);
  const inputs = ["owner@example.test", " OWNER@EXAMPLE.TEST ", "other@example.test", "colleague@catchall.example", "vip@catchall.example", "VIP+x@catchall.example",
    "*@catchall.example", "*@x.example", "*@nowhere.example", "shop@catchall.example", "shop@sub.catchall.example", "owner+news@example.test",
    "owner+a+b@example.test", "list+digest@lists.example.org", "A+b+C@x.example", "a+c@x.example", "q@x.example", "n+m+k@y.example", "n+z@y.example",
    "sample-alias9x@relay.example", "sample-alias9x+t@relay.example", "nobody@example.test", "+tag@example.test", "@example.test", "plain", "", "   "];
  for (const input of inputs) {
    assert.deepEqual(resolve(input), referenceResolve(input, accounts, aliases), JSON.stringify(input));
    assert.deepEqual(resolveAddress(input, accounts, aliases), referenceResolve(input, accounts, aliases), JSON.stringify(input));
  }
  // 重复登记时先到先得：大写的那条在前
  assert.deepEqual(resolve("vip@catchall.example"), { accountId: 2, recipient: "vip@catchall.example", via: "alias" });
  assert.deepEqual(resolve("owner@example.test"), { accountId: 1, recipient: null, via: "account" });
});

test("按清单对照邮箱", () => {
  const accounts = [{ id: 1, email: "Owner@example.test" }, { id: 2, email: "other@example.test" }, { id: 3, email: "third@example.test" }];
  const aliases = [alias("team@forward.example.net", 2, "other"), alias("*@catch.example", 3, "domain"), alias("gone@forward.example.net", 9, "other"),
    alias("*@lost.example", 9, "domain")];
  const lines = [
    "OWNER@example.test----Secret-Pass@1----refresh----client",
    "other@example.test",
    "Other@Example.test",
    "张三 <team@forward.example.net>",
    "owner+shop@example.test",
    "bank@catch.example",
    "gone@forward.example.net",
    "x@lost.example",
    "nobody@example.test Abc@123.example",
  ].join("\n");
  const found = parseAddresses(lines);
  const result = matchAccountList(found, accounts, aliases);
  assert.deepEqual(result.ids, [1, 2, 3], "去重，按第一次对上的先后");
  assert.deepEqual(result.direct, ["owner@example.test", "other@example.test"]);
  assert.deepEqual(result.viaAlias, [
    { address: "team@forward.example.net", accountId: 2, email: "other@example.test", via: "alias" },
    { address: "owner+shop@example.test", accountId: 1, email: "Owner@example.test", via: "plus" },
    { address: "bank@catch.example", accountId: 3, email: "third@example.test", via: "domain" },
  ], "同一个邮箱直接和经别名各对上一次，两个地址各记一条");
  // 别名指向已删的邮箱算没找到；空格隔开的那一行分不出密码，第二个地址也列在没找到里，看得见
  assert.deepEqual(result.missing, ["gone@forward.example.net", "x@lost.example", "nobody@example.test", "abc@123.example"]);
  assert.ok(!JSON.stringify(result).includes("Secret") && !JSON.stringify(result).includes("refresh"), "四段式里的密码不出现在结果里");
  // 输入自己去空白、转小写、去重、跳过空串
  const raw = matchAccountList([" OTHER@example.test ", "other@example.test", "", "  ", "Nobody@Example.test", "nobody@example.test"], accounts, aliases);
  assert.deepEqual(raw, { ids: [2], direct: ["other@example.test"], viaAlias: [], missing: ["nobody@example.test"] });
  assert.deepEqual(matchAccountList([], accounts, aliases), { ids: [], direct: [], viaAlias: [], missing: [] });
});

test("五千个地址对三千个邮箱两百毫秒内对完", () => {
  const accounts = Array.from({ length: 3000 }, (_, i) => ({ id: i + 1, email: `user${i}@example.test` }));
  const aliases = [...Array.from({ length: 500 }, (_, i) => alias(`alias${i}@forward.example.net`, i + 1, "other")), alias("*@catch.example", 7, "domain")];
  const addresses = Array.from({ length: 5000 }, (_, i) => i % 5 === 0 ? `alias${i % 600}@forward.example.net` : i % 7 === 0 ? `x${i}@catch.example`
    : i % 11 === 0 ? `user${i % 3000}+tag@example.test` : `USER${i}@example.test`);
  matchAccountList(addresses, accounts, aliases);
  const start = performance.now();
  const result = matchAccountList(addresses, accounts, aliases);
  const spent = performance.now() - start;
  assert.ok(spent < 200, `用了 ${spent.toFixed(1)} 毫秒`);
  assert.equal(result.direct.length + result.viaAlias.length + result.missing.length, new Set(addresses.map((a) => a.toLowerCase())).size);
});
