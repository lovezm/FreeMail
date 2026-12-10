// 使用 Node 22.18+：pnpm test:aliases
import test from "node:test";
import assert from "node:assert/strict";
import relay from "../shared/apple-private-mail.json" with { type: "json" };
import { aliasCoverage, aliasVia, guessKind, normalizeAlias, plusBase, plusBases, plusOwner, recipientMatches, recipientOptions, resolveAddress, splitAddress, wildcardDomain } from "../src/features/aliases/aliasMatch.ts";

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
