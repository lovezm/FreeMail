// 使用 Node 22.18+：pnpm test:sidebar-search
// 侧栏搜索：地址、显示名、备注、服务器照旧直接对上、不标原因；名下别名按子串找到；输入完整地址时经加号规则、整域登记找到收信邮箱
// （规则和命令面板、按清单选中共用 aliasMatch 的 addressResolver）；只写了一半的地址不猜；分组名按子串找到整组，「未分组」也认，
// 指向已删分组的算未分组，组名至少输入两个字才算；按 N 取号只认直接对上和组名对上的，只靠别名、加号、整域找到的不取；
// 查找表只在数据变时建、地址解析器用到时才建；几千个邮箱、几万个别名时每次按键也很快；量占位文字用的字体串；以及用到的文案。
import test from "node:test";
import assert from "node:assert/strict";
import zh from "../src/locales/zh-CN.json" with { type: "json" };
import { GROUP_MIN_CHARS, matchesQuery, searchIndex, sidebarSearch } from "../src/lib/account.ts";
import { canvasFont } from "../src/lib/textFit.ts";
import { resolveAddress } from "../src/features/aliases/aliasMatch.ts";

const UNGROUPED = "未分组";
const alias = (address, accountId, kind = "other", note = null) => ({ address, accountId, kind, note, createdAt: 0 });
const box = (id, email, extra = {}) => ({
  id, email, groupId: null, displayName: null, note: null, serverName: null, imapHost: null, ...extra,
});

const groups = [{ id: 10, name: "采购组" }, { id: 20, name: "Overseas 仓" }, { id: 30, name: "空的" }];
const accounts = [
  box(1, "Owner@example.test", { groupId: 10, note: "主力号" }),
  box(2, "other@example.test", { groupId: 20, serverName: "示例邮局", imapHost: "imap.example.test" }),
  box(3, "third@example.org", { displayName: "Third Person" }),
  box(4, "lost@example.org", { groupId: 99 }),
  box(5, "colleague@catchall.example", { groupId: 10 }),
];
const aliases = [
  alias("shop@forward.example.net", 2, "other", "购物"),
  alias("*@catchall.example", 3, "domain"),
  alias("list@lists.example.org", 2),
  alias("a+b@x.example", 4, "plus"),
  alias("hidden-alias9x@privacy.example", 1, "apple"),
];
const index = searchIndex({ accounts, aliases, groups, ungroupedLabel: UNGROUPED });
/** 每个邮箱的结果：没找到是 null，直接对上是 "direct"，否则是原因的种类和要显示的地址 */
const results = (query, idx = index) => {
  const search = sidebarSearch(idx, query);
  return Object.fromEntries(accounts.map((a) => {
    const hit = search.hit(a);
    const r = hit?.reason;
    return [a.id, hit === null ? null : r === null ? "direct"
      : r.kind === "alias" ? `alias:${r.alias.address}` : r.kind === "plus" ? `plus:${r.address}`
      : r.kind === "domain" ? `domain:${r.rule}:${r.address}` : "group"];
  }).filter(([, value]) => value !== null));
};

test("地址、显示名、备注、服务器直接对上的和原来的 matchesQuery 一样，不标原因", () => {
  for (const query of ["owner", "  OWNER@EXAMPLE.TEST ", "主力", "示例邮局", "imap.example", "third person", "example", "@", "zzz"]) {
    const search = sidebarSearch(index, query);
    for (const a of accounts) {
      const hit = search.hit(a);
      if (matchesQuery(a, query)) assert.deepEqual(hit, { reason: null }, `${query} ${a.email}`);
      else assert.ok(hit === null || hit.reason !== null, `${query} ${a.email}：没直接对上时不能算直接对上`);
    }
  }
  // 空查询人人都算、不标原因，也没有命中的分组
  const empty = sidebarSearch(index, "   ");
  assert.ok(accounts.every((a) => empty.hit(a)?.reason === null));
  assert.equal(empty.groups.size, 0);
});

test("名下登记的地址按子串找到，标出是哪个别名；地址本身也对上时不标", () => {
  assert.deepEqual(results("shop"), { 2: "alias:shop@forward.example.net" });
  assert.deepEqual(results("FORWARD.example"), { 2: "alias:shop@forward.example.net" }, "不分大小写");
  assert.deepEqual(results("hidden-alias9x"), { 1: "alias:hidden-alias9x@privacy.example" }, "苹果隐藏地址也是别名");
  // 整域登记的 *@域名 也是登记的地址；同域名的真实账号直接对上
  assert.deepEqual(results("catchall"), { 3: "alias:*@catchall.example", 5: "direct" });
  assert.deepEqual(results("*@catchall.example"), { 3: "alias:*@catchall.example" }, "输入 *@域名 按子串认，不去解析");
  // 地址、备注直接对上的照旧不标原因，哪怕别名里也有这段文字
  assert.deepEqual(results("example.org"), { 2: "alias:list@lists.example.org", 3: "direct", 4: "direct" });
  // 别名的备注不算：侧栏只认地址
  assert.deepEqual(results("购物"), {});
});

test("输入完整地址时经加号规则、整域登记找到收信邮箱，规则和 resolveAddress 一样", () => {
  assert.deepEqual(results("owner+news@example.test"), { 1: "plus:owner+news@example.test" }, "邮箱自己的加号地址");
  assert.deepEqual(results(" List+Digest@Lists.Example.org "), { 2: "plus:list+digest@lists.example.org" }, "登记地址的加号地址");
  assert.deepEqual(results("a+b+c@x.example"), { 4: "plus:a+b+c@x.example" }, "嵌套加号认最近的本体");
  assert.deepEqual(results("shop@catchall.example"), { 3: "domain:*@catchall.example:shop@catchall.example" });
  assert.deepEqual(results("colleague@catchall.example"), { 5: "direct" }, "整域登记不盖过真实账号");
  assert.deepEqual(results("shop@forward.example.net"), { 2: "alias:shop@forward.example.net" }, "登记过的完整地址就是别名");
  assert.deepEqual(results("shop+x@forward.example.net"), { 2: "plus:shop+x@forward.example.net" });
  for (const address of ["owner+news@example.test", "list+digest@lists.example.org", "a+b+c@x.example", "shop@catchall.example", "shop+x@forward.example.net"]) {
    const want = resolveAddress(address, accounts, aliases);
    assert.deepEqual(Object.keys(results(address)).map(Number), [want.accountId], address);
  }
  // 找不到的、子域名不算整域
  assert.deepEqual(results("nobody@example.test"), {});
  assert.deepEqual(results("shop@sub.catchall.example"), {});
});

test("只写了一半的加号地址不猜，免得一下子命中一大片", () => {
  for (const query of ["owner+", "owner+news", "owner+news@", "owner+news@example", "owner+news@example.tes", "a+b+c", "+news@example.test"]) {
    assert.deepEqual(results(query), {}, query);
  }
});

test("分组名按子串找到整组，「未分组」也认，指向已删分组的算未分组", () => {
  assert.deepEqual(results("采购"), { 1: "group", 5: "group" });
  const search = sidebarSearch(index, "采购");
  assert.deepEqual([...search.groups], [10]);
  assert.deepEqual(results("overseas"), { 2: "group" }, "不分大小写");
  assert.deepEqual(results("未分组"), { 3: "group", 4: "group" }, "编号 99 的分组已删，算未分组");
  assert.deepEqual([...sidebarSearch(index, "未分组").groups], [null]);
  // 「分组」只对上「未分组」，「购组」只对上「采购组」
  assert.deepEqual(results("分组"), { 3: "group", 4: "group" });
  assert.deepEqual(results("购组"), { 1: "group", 5: "group" });
  // 空分组对上了也只是组头标出来
  assert.deepEqual(results("空的"), {});
  assert.deepEqual([...sidebarSearch(index, "空的").groups], [30]);
  // 组里直接对上的照旧不标原因，别名优先于组名
  assert.deepEqual(results("owner"), { 1: "direct" });
  const withAlias = searchIndex({ accounts, aliases: [...aliases, alias("overseas@shop.example", 2)], groups, ungroupedLabel: UNGROUPED });
  assert.deepEqual(results("overseas", withAlias), { 2: "alias:overseas@shop.example" });
});

test("组名至少输入两个字才算，「未分组」也一样；单字照样搜地址、备注和别名", () => {
  assert.equal(GROUP_MIN_CHARS, 2);
  for (const single of ["未", "分", "组", "采", "空", "o", "  组  "]) {
    assert.equal(sidebarSearch(index, single).groups.size, 0, single);
    assert.ok(Object.values(results(single)).every((value) => value !== "group"), single + " 不按组名列出整组");
  }
  assert.deepEqual(results("未分"), { 3: "group", 4: "group" });
  assert.deepEqual(results("ov"), { 2: "group" });
  // 单字照样按备注找：「主」在 1 号的备注「主力号」里
  assert.deepEqual(results("主"), { 1: "direct" });
  // 两个字按字符数算，不按编码长度：一个表情符号算一个字
  const emoji = searchIndex({ accounts, aliases, groups: [...groups, { id: 40, name: "🚀组" }], ungroupedLabel: UNGROUPED });
  assert.equal(sidebarSearch(emoji, "🚀").groups.size, 0);
  assert.deepEqual([...sidebarSearch(emoji, "🚀组").groups], [40]);
});

test("按 N 取号只认直接对上和组名对上的，只靠别名、加号、整域找到的不取", () => {
  const takeable = (query, idx = index) => {
    const search = sidebarSearch(idx, query);
    return accounts.filter((a) => search.takeable(a)).map((a) => a.id);
  };
  // 列出来了，但只是别名、加号、整域找到的：不取
  assert.deepEqual(results("shop"), { 2: "alias:shop@forward.example.net" });
  assert.deepEqual(takeable("shop"), []);
  assert.deepEqual(takeable("hidden-alias9x"), [], "只因苹果隐藏地址列出的邮箱不取");
  assert.deepEqual(takeable("owner+news@example.test"), []);
  assert.deepEqual(takeable("shop@catchall.example"), []);
  // 直接对上的、组名对上的照样取；空查询谁都能取
  assert.deepEqual(takeable("catchall"), [5], "同一次搜索里直接对上的照样取，只靠整域登记列出的 3 号不取");
  assert.deepEqual(takeable("采购"), [1, 5]);
  assert.deepEqual(takeable(""), [1, 2, 3, 4, 5]);
  // 组名对上的邮箱哪怕列出的原因写的是别名，也在这个组里，照样取
  const withAlias = searchIndex({ accounts, aliases: [...aliases, alias("overseas@shop.example", 2)], groups, ungroupedLabel: UNGROUPED });
  assert.deepEqual(results("overseas", withAlias), { 2: "alias:overseas@shop.example" });
  assert.deepEqual(takeable("overseas", withAlias), [2]);
  // 列出的一定包含能取的
  for (const query of ["shop", "catchall", "采购", "未分组", "example", "owner+news@example.test", "o"]) {
    const search = sidebarSearch(index, query);
    assert.ok(accounts.every((a) => !search.takeable(a) || search.hit(a) !== null), query);
  }
});

test("查找表只在数据变时建，地址解析器输入完整地址时才建、建一次", () => {
  let reads = 0;
  // 数一数别名清单被整个读了几遍：按邮箱分组读一遍，建地址解析器再读一遍
  const counted = new Proxy(aliases, {
    get(target, key, receiver) {
      if (key === Symbol.iterator) reads += 1;
      return Reflect.get(target, key, receiver);
    },
  });
  const lazy = searchIndex({ accounts, aliases: counted, groups, ungroupedLabel: UNGROUPED });
  assert.equal(reads, 1);
  for (const query of ["owner", "采购", "owner+", "*@catchall.example"]) sidebarSearch(lazy, query);
  assert.equal(reads, 1, "没输入完整地址时不建地址解析器");
  assert.deepEqual(results("owner+news@example.test", lazy), { 1: "plus:owner+news@example.test" });
  assert.equal(reads, 2);
  results("shop@catchall.example", lazy);
  assert.equal(reads, 2, "建好以后接着用");
});

test("几千个邮箱、几万个别名时每次按键也很快", () => {
  const many = Array.from({ length: 5000 }, (_, i) => box(i + 1, `user${i}@bulk${i % 50}.example`, { groupId: (i % 7) + 1 }));
  const manyGroups = Array.from({ length: 7 }, (_, i) => ({ id: i + 1, name: `批次 ${i + 1}` }));
  const manyAliases = Array.from({ length: 50_000 }, (_, i) => alias(`alias${i}@forward${i % 200}.example`, (i % 5000) + 1));
  let start = performance.now();
  const big = searchIndex({ accounts: many, aliases: manyAliases, groups: manyGroups, ungroupedLabel: UNGROUPED });
  const built = performance.now() - start;
  start = performance.now();
  const queries = ["u", "us", "use", "user4", "user49", "alias4999", "forward17", "批次 3", "user12+x@bulk12.example", "alias7+tag@forward7.example"];
  let listed = 0;
  for (const query of queries) {
    const search = sidebarSearch(big, query);
    listed += many.filter((a) => search.hit(a) !== null).length;
  }
  const each = (performance.now() - start) / queries.length;
  assert.ok(listed > 0);
  assert.ok(built < 300, `建查找表用了 ${built.toFixed(1)} 毫秒`);
  assert.ok(each < 60, `每次查询平均 ${each.toFixed(1)} 毫秒`);
});

test("量占位文字用的字体串：取不到简写时用各项自己拼", () => {
  const style = (font) => ({ font, fontStyle: "normal", fontWeight: "400", fontSize: "12.5px", fontFamily: '"IBM Plex Sans Variable", sans-serif' });
  assert.equal(canvasFont(style('400 12.5px / 18px "IBM Plex Sans Variable", sans-serif')), '400 12.5px / 18px "IBM Plex Sans Variable", sans-serif', "有简写时照用");
  // macOS 的 WKWebView 上简写可能是空串：不能交给 canvas（会被忽略，仍按默认的 10px 量）
  for (const empty of ["", "  "]) assert.equal(canvasFont(style(empty)), 'normal 400 12.5px "IBM Plex Sans Variable", sans-serif');
  assert.equal(canvasFont({ font: "", fontStyle: "", fontWeight: "500", fontSize: "11px", fontFamily: "monospace" }), "500 11px monospace", "空的分项不拼进去");
});

test("文案：占位文字、命中原因、页签读屏名称、删除确认框里的副本提醒", () => {
  const accountsText = zh.accounts;
  assert.equal(accountsText.searchPlaceholder, "搜索邮箱、别名、备注、分组或服务器");
  assert.ok(accountsText.searchPlaceholderShort.length < accountsText.searchPlaceholder.length, "短的占位文字更短");
  for (const key of ["alias", "plus", "domain", "group"]) assert.ok(accountsText.searchHit[key].length <= 2, `${key} 标记只有两个字`);
  assert.ok(accountsText.searchHit.aliasTitle.includes("{{address}}") && accountsText.searchHit.plusTitle.includes("{{address}}"));
  assert.ok(accountsText.searchHit.domainVia.includes("{{rule}}") && accountsText.searchHit.domainVia.includes("{{address}}"));
  assert.ok(accountsText.filter.allCount.startsWith("全部") && accountsText.filter.allCount.includes("{{count}}"), "读屏名称以「全部」开头");
  const copies = accountsText.remove.copies;
  for (const kind of ["upgrade", "restore", "both"]) {
    const text = copies[kind];
    // 副本是留下那一刻整份数据的拷贝：说「那时已经在的账号」，不说「这些账号删除前的」；不说「最多留两份」这种绝对的话
    for (const part of ["整份数据的拷贝", "那时已经在的账号", "退出 FreeMail", "「显示数据目录」", "freemail.db", "导出的备份"]) assert.ok(text.includes(part), kind + "：" + part);
    assert.ok(!text.includes("删除前") && !text.includes("两份"), kind);
    assert.ok(text.includes("{{count}}") || (text.includes("{{upgrade}}") && text.includes("{{restore}}")), kind);
  }
  // 只有一种副本时只写这一种的规则和前缀
  assert.ok(copies.upgrade.includes("pre-upgrade-") && !copies.upgrade.includes("pre-restore-") && copies.upgrade.includes("自动清掉较旧的") && !copies.upgrade.includes("不会自动清理"));
  assert.ok(copies.restore.includes("pre-restore-") && !copies.restore.includes("pre-upgrade-") && copies.restore.includes("不会自动清理") && !copies.restore.includes("自动清掉"));
  assert.ok(copies.both.includes("pre-upgrade-") && copies.both.includes("pre-restore-"));
  assert.equal(copies.reveal, "显示数据目录");
  assert.ok(zh.accounts.take.filtering.includes("别名"), "取号说明写明只靠别名找到的不取");
});
