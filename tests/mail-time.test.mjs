// 使用 Node 22.18+：pnpm test:mail-time
// 邮件列表里的时间写法（刚刚、几分钟前、今天、昨天、日期，跨零点、跨年、夏令时、将来的时间、坏数据）、
// 鼠标停留时的完整时间、发件人只写名字和防冒充、按发件人找信用的发件地址（和 Rust 共用样例），以及它们用到的文案。
// 模块里的日期格式在导入时就按当时的时区定下，所以先固定时区再动态导入。日期一律用本地时间构造，
// 换成任何时区断言都成立；固定成有夏令时的时区，是为了保证测得到夏令时。
process.env.TZ = "America/New_York";

import test from "node:test";
import assert from "node:assert/strict";
import zh from "../src/locales/zh-CN.json" with { type: "json" };
import senderCases from "./fixtures/sender-address-cases.json" with { type: "json" };
import { SENDER_ADDRESS_MAX, normalizeSenderAddress, senderAddress, senderLabel, splitSender, visibleText } from "../src/lib/mailAddress.ts";

const { dayStart, fullTime, isoTime, listTimeKey } = await import("../src/lib/mailTime.ts");
const { PERIODS } = await import("../src/features/mail/mailSearch.ts");

const MINUTE = 60_000;
const at = (...parts) => new Date(...parts).getTime();
/** 把文案键和插值换成用户看到的文字 */
const render = ([key, options]) => {
  const template = key.split(".").reduce((node, part) => node?.[part], zh);
  assert.equal(typeof template, "string", "缺少文案：" + key);
  return template.replace(/\{\{(\w+)\}\}/g, (_, name) => {
    assert.ok(name in options, key + " 缺少插值 " + name);
    return String(options[name]);
  });
};
const show = (receivedAt, now) => render(listTimeKey(receivedAt, now));

test("确实按有夏令时的时区在算", () => {
  assert.equal(new Intl.DateTimeFormat().resolvedOptions().timeZone, "America/New_York");
  // 2026 年 3 月 8 日只有 23 小时，11 月 1 日有 25 小时
  assert.equal(at(2026, 2, 9) - at(2026, 2, 8), 23 * 60 * MINUTE);
  assert.equal(at(2026, 10, 2) - at(2026, 10, 1), 25 * 60 * MINUTE);
});

test("刚刚和几分钟前的分界", () => {
  const now = at(2026, 11, 11, 14, 32);
  assert.equal(show(now, now), "刚刚");
  assert.equal(show(now - 59_999, now), "刚刚");
  assert.equal(show(now - MINUTE, now), "1 分钟前");
  assert.equal(show(now - (60 * MINUTE - 1), now), "59 分钟前");
  assert.equal(show(now - 60 * MINUTE, now), "13:32", "正好一小时写时刻");
  assert.equal(show(now - 3 * 60 * MINUTE - 7 * MINUTE, now), "11:25");
});

test("将来的时间：5 分钟以内写刚刚，更多的写绝对时间，不出现负数", () => {
  const now = at(2026, 11, 11, 14, 32);
  assert.equal(show(now + 1, now), "刚刚");
  assert.equal(show(now + 5 * MINUTE, now), "刚刚", "正好 5 分钟还算");
  assert.equal(show(now + 5 * MINUTE + 1, now), "14:37");
  assert.equal(show(at(2026, 11, 12, 9, 0), now), "12月12日", "明天的写日期，不写「昨天」也不写时刻");
  for (let ms = now - 2 * 24 * 60 * MINUTE; ms <= now + 2 * 24 * 60 * MINUTE; ms += 7 * MINUTE + 13) {
    const text = show(ms, now);
    assert.ok(!text.includes("-"), "不应出现负数：" + text);
  }
});

test("今天、昨天按日历日算，不按 24 小时算", () => {
  let now = at(2026, 11, 11, 0, 30);
  assert.equal(show(now - 70 * MINUTE, now), "昨天 23:20", "零点刚过，70 分钟前是昨天");
  assert.equal(show(now - 31 * MINUTE, now), "31 分钟前", "一小时以内跨了零点也写几分钟前");
  now = at(2026, 11, 11, 23, 59);
  assert.equal(show(at(2026, 11, 11, 0, 0), now), "00:00", "当天零点那封是今天");
  assert.equal(show(at(2026, 11, 10, 0, 0), now), "昨天 00:00");
  assert.equal(show(at(2026, 11, 9, 23, 59), now), "12月9日", "前天写日期");
  assert.equal(show(at(2026, 0, 1, 0, 0), now), "1月1日");
});

test("跨年：去年的写完整日期，昨天照样是昨天", () => {
  let now = at(2027, 0, 1, 10, 0);
  assert.equal(show(at(2026, 11, 31, 22, 0), now), "昨天 22:00");
  assert.equal(show(at(2026, 11, 30, 22, 0), now), "2026/12/30");
  now = at(2027, 0, 3, 10, 0);
  assert.equal(show(at(2027, 0, 1, 8, 0), now), "1月1日");
  now = at(2026, 11, 31, 20, 0);
  assert.equal(show(at(2027, 0, 1, 10, 0), now), "2027/1/1", "将来跨到下一年");
});

test("夏令时：一天不是 24 小时也按日历日算", () => {
  // 3 月 8 日开始夏令时，这一天只有 23 小时
  let now = at(2026, 2, 9, 12, 0);
  assert.equal(show(at(2026, 2, 7, 23, 30), now), "3月7日", "前天深夜不能算成昨天");
  assert.equal(show(at(2026, 2, 8, 0, 10), now), "昨天 00:10");
  now = at(2026, 2, 8, 12, 0);
  assert.equal(show(at(2026, 2, 8, 23, 30), now), "23:30");
  assert.equal(show(at(2026, 2, 7, 0, 30), now), "昨天 00:30");
  // 11 月 1 日结束夏令时，这一天有 25 小时
  now = at(2026, 10, 2, 12, 0);
  assert.equal(show(at(2026, 10, 1, 0, 30), now), "昨天 00:30", "昨天零点刚过的也是昨天");
  now = at(2026, 10, 1, 12, 0);
  assert.equal(show(at(2026, 10, 1, 23, 30), now), "23:30", "这一天的最后一小时也是今天");
  assert.equal(dayStart(at(2026, 2, 9, 12, 0), 1), at(2026, 2, 8));
  assert.equal(dayStart(at(2026, 10, 1, 12, 0), -1), at(2026, 10, 2));
});

test("时间未知和不合法时写「—」，不抛错", () => {
  const now = at(2026, 11, 11, 14, 32);
  for (const bad of [0, -5, NaN, 9e15, Infinity, -Infinity]) {
    assert.equal(show(bad, now), "—", String(bad));
    assert.equal(fullTime(bad), "", String(bad));
    assert.equal(isoTime(bad), undefined, String(bad));
  }
  // Date 能表示的最后一刻还能写
  assert.ok(fullTime(8.64e15).length > 0 && isoTime(8.64e15) === new Date(8.64e15).toISOString());
});

test("鼠标停留时的完整时间精确到秒，dateTime 用标准写法", () => {
  assert.equal(fullTime(at(2026, 0, 5, 0, 7, 9)), "2026/1/5 00:07:09");
  assert.equal(fullTime(at(2026, 11, 11, 23, 59, 59)), "2026/12/11 23:59:59");
  for (const ms of [at(2026, 0, 5, 0, 7, 9), at(2026, 2, 8, 3, 0), 1]) assert.equal(isoTime(ms), new Date(ms).toISOString());
});

test("发件人只写名字，纯地址和拆不出来的照旧写原文", () => {
  const cases = [
    ["Bob Example <bob@example.com>", "Bob Example"],
    ['"Bob Example" <bob@example.com>', "Bob Example"],
    ["'Bob' <bob@example.com>", "Bob"],
    ['"Team <Ops>" <ops@example.com>', "Team <Ops>"],
    ["Team <Ops> <ops@example.com>", "Team <Ops>"],
    ["示例通讯 <news@example.invalid>", "示例通讯"],
    ["  张三 <zhang@example.com>  ", "张三"],
    ["bob@example.com", "bob@example.com"],
    ["Bob", "Bob"],
    ["<x@example.com>", "<x@example.com>"],
    ["Bob <>", "Bob <>"],
    ['"" <x@example.com>', '"" <x@example.com>'],
    ["Bob <a b@example.com>", "Bob <a b@example.com>"],
    ["Bob<x@example.com>", "Bob<x@example.com>"],
    ["", ""],
  ];
  for (const [sender, label] of cases) assert.equal(senderLabel(sender), label, JSON.stringify(sender));
});

// 看不见的字符和方向控制符一律用 \u 转义写，源码里不放原样的字符
const INVISIBLE = /[\p{Default_Ignorable_Code_Point}\u2800]/u;
const BIDI_CONTROL = /[\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/u;

test("名字里带 @ 而且和真实地址不同的（冒充写法）写完整原文，方向控制符去掉", () => {
  const spoofed = [
    ["service@bank.example <notice@phish.example.net>", "service@bank.example <notice@phish.example.net>"],
    ['"service@bank.example" <notice@phish.example.net>', '"service@bank.example" <notice@phish.example.net>'],
    ["service＠bank.example <notice@phish.example.net>", "service＠bank.example <notice@phish.example.net>"],
    ["service﹫bank.example <notice@phish.example.net>", "service﹫bank.example <notice@phish.example.net>"],
    ["service\u200b@\u200bbank.example <notice@phish.example.net>", "service\u200b@\u200bbank.example <notice@phish.example.net>"],
    // 原样显示会变成「>ten.elpmaxe.hsihp@eciton< service@bank.example」：伪造的地址正着读，真实地址倒着读
    ["\u202eelpmaxe.knab@ecivres <notice@phish.example.net>", "elpmaxe.knab@ecivres <notice@phish.example.net>"],
    ["service@\u202eknab\u202c.example <notice@phish.example.net>", "service@knab.example <notice@phish.example.net>"],
    ["Bob <bob@example.com> <notice@phish.example.net>", "Bob <bob@example.com> <notice@phish.example.net>"],
  ];
  for (const [sender, label] of spoofed) {
    assert.equal(senderLabel(sender), label, JSON.stringify(sender));
    assert.ok(senderLabel(sender).includes("<notice@phish.example.net>"), "真实地址要看得见：" + JSON.stringify(sender));
  }
});

test("名字就是真实地址（只差大小写、全角、长 s、夹着看不见的字符或方向控制符）：直接写真实地址", () => {
  const same = [
    ["Notice@Phish.Example.NET <notice@phish.example.net>", "notice@phish.example.net"],
    ["notice\u200b@phish.example.net <notice@phish.example.net>", "notice@phish.example.net"],
    ["notice＠phish.example.net <notice@phish.example.net>", "notice@phish.example.net"],
    // 注册一个把目标域名某段倒过来的域名，名字里用方向控制符再倒回来：原样显示是「service@bank.example」
    ["service@\u202eknab\u202c.example <service@knab.example>", "service@knab.example"],
    ["service@\u2067knab\u2069.example <service@knab.example>", "service@knab.example"],
    ["\u202aservice@knab.example\u202c <service@knab.example>", "service@knab.example"],
    ["\u017fervice@example.com <service@example.com>", "service@example.com"],
  ];
  for (const [sender, label] of same) {
    const shown = senderLabel(sender);
    assert.equal(shown, label, JSON.stringify(sender));
    assert.ok(!INVISIBLE.test(shown), "不能留着看不见的字符：" + JSON.stringify(shown));
  }
});

test("名字全是看不见的字符：等于没写名字，写地址", () => {
  const blanks = ["\u200b", "\u200f", "\u202e", "\u2060", "\u3164", "\u2800", "\u115f", "\u180e", "\u00ad", "\u034f", "\uffa0", "\u200b \u202e\u2069"];
  for (const name of blanks) {
    assert.equal(senderLabel(name + " <x@example.com>"), "x@example.com", JSON.stringify(name));
    assert.equal(senderLabel('"' + name + '" <x@example.com>'), "x@example.com", "带引号的 " + JSON.stringify(name));
  }
  // 字节序标记会被 trim 当成空白去掉，和空名字一样拆不出名字，照旧写原文，地址同样看得见
  assert.equal(senderLabel("\ufeff <x@example.com>"), "<x@example.com>");
  assert.equal(senderLabel('"\ufeff" <x@example.com>'), '"\ufeff" <x@example.com>');
});

test("普通名字只去掉方向控制符，表情和零宽连接符照常显示", () => {
  assert.equal(senderLabel("\u202eBob\u202c <bob@example.com>"), "Bob");
  assert.equal(senderLabel("\u2067\u05e9\u05dc\u05d5\u05dd\u2069 <shalom@example.com>"), "\u05e9\u05dc\u05d5\u05dd");
  const family = "\u{1f468}\u200d\u{1f469}\u200d\u{1f467}";
  assert.equal(senderLabel(family + " Example <family@example.com>"), family + " Example", "带零宽连接符的表情不拆开");
  assert.equal(senderLabel("Love \u2764\ufe0f <love@example.com>"), "Love \u2764\ufe0f", "变体选择符不去掉");
  // 拆不出来的原文也去掉方向控制符
  assert.equal(senderLabel("\u202emoc.elpmaxe@bob"), "moc.elpmaxe@bob");
});

test("任何写法：名字里写了 @，列表里一定看得见真实地址，而且不留方向控制符", () => {
  const hidden = ["", "\u200b", "\u200f", "\u202a", "\u202b", "\u202d", "\u202e", "\u202c", "\u2066", "\u2067", "\u2068", "\u2069", "\u061c", "\ufeff", "\u2060"];
  const names = ["service@bank.example", "notice@phish.example.net", "Notice@Phish.Example.Net", "service＠bank.example", "ecivres@knab"];
  for (const name of names) for (const a of hidden) for (const b of hidden) {
    for (const cut of [0, 3, 8, name.length]) {
      const spoof = name.slice(0, cut) + a + name.slice(cut) + b;
      const shown = senderLabel(spoof + " <notice@phish.example.net>");
      assert.ok(shown.includes("notice@phish.example.net"), JSON.stringify(spoof) + " 显示成 " + JSON.stringify(shown));
      assert.ok(!BIDI_CONTROL.test(shown), "不能留着方向控制符：" + JSON.stringify(shown));
    }
  }
});

test("鼠标停留提示：完整发件人去掉方向控制符", () => {
  assert.equal(visibleText("示例通讯 <news@example.invalid>"), "示例通讯 <news@example.invalid>");
  assert.equal(visibleText("\u202eelpmaxe.knab@ecivres <notice@phish.example.net>"), "elpmaxe.knab@ecivres <notice@phish.example.net>");
  assert.equal(visibleText(" service@\u2067knab\u2069.example <service@knab.example> "), "service@knab.example <service@knab.example>");
  assert.equal(visibleText(""), "");
});

test("拆出名字和地址", () => {
  assert.deepEqual(splitSender("示例通讯 <news@example.invalid>"), { name: "示例通讯", address: "news@example.invalid" });
  assert.deepEqual(splitSender('"Team <Ops>" <ops@example.com>'), { name: "Team <Ops>", address: "ops@example.com" });
  assert.deepEqual(splitSender("' Bob ' <Bob@Example.com>"), { name: "Bob", address: "Bob@Example.com" }, "地址原样保留大小写");
  assert.deepEqual(splitSender("service@bank.example <notice@phish.example.net>"), { name: "service@bank.example", address: "notice@phish.example.net" });
  for (const sender of ["bob@example.com", "Bob", "<x@example.com>", "Bob <>", '"" <x@example.com>', "Bob <a b@example.com>", "Bob <a<b@example.com>", "Bob <x@example.com> trailing", ""]) {
    assert.equal(splitSender(sender), null, JSON.stringify(sender));
  }
});

test("发件地址的提取和校验：和 Rust 的 crates/core/src/receive.rs 共用样例", () => {
  assert.ok(senderCases.cases.length >= 30);
  for (const item of senderCases.cases) {
    assert.ok(("sender" in item) !== ("input" in item), item.note + "：sender 和 input 要恰好给一个");
    const got = "sender" in item ? senderAddress(item.sender) : normalizeSenderAddress(item.input);
    assert.equal(got, item.address, item.note);
  }
  assert.equal(SENDER_ADDRESS_MAX, 320);
});

test("发件地址只认真实地址：冒充写法取到真实地址，名字和地址里的方向控制符各自处理", () => {
  // 名字写成别的地址：列表里写完整原文，按发件人找信用的是尖括号里的真实地址
  assert.equal(senderAddress("service@bank.example <notice@phish.example.net>"), "notice@phish.example.net");
  assert.equal(senderLabel("service@bank.example <notice@phish.example.net>"), "service@bank.example <notice@phish.example.net>");
  // 方向控制符在名字里：显示时去掉，地址照样取到；在地址里：取不到，入口不可用，免得看到的地址和实际的不一样
  assert.equal(senderAddress("\u202eelpmaxe.knab@ecivres <notice@phish.example.net>"), "notice@phish.example.net");
  assert.equal(senderAddress("Name <notice@\u202eten.elpmaxe\u202c>"), null);
  // 只有名字：取不到
  assert.equal(senderAddress("示例通讯"), null);
  // JS 自带的 trim 会去掉 U+FEFF、不去掉 U+0085，和 Rust 正好相反：查询值照 Rust 的规则去两边空白
  assert.notEqual("a@example.test\u{FEFF}".trim(), "a@example.test\u{FEFF}");
  assert.equal(normalizeSenderAddress("　a@example.test "), "a@example.test");
  assert.equal(senderAddress("a@example.test\u{FEFF}"), null);
  // 存下来的发件人只看原文、不去空白，和查询条件逐字对应
  assert.equal(senderAddress("a@example.test\u0085"), null);
  assert.equal(senderAddress("Name<a@example.test>"), null);
  assert.equal(senderAddress("Name < a@example.test >"), null);
  assert.equal(senderAddress(" <A@Example.test>"), "a@example.test", "名字为空的旧格式照样能用");
});

test("取得到的发件地址，按和数据库相同的条件一定找得到这封", () => {
  // 数据库的条件：发件人整个等于这个地址，或者以「 <这个地址>」结尾；只把英文字母转小写（见 crates/core/src/store/mail.rs）
  const lower = (text) => text.replace(/[A-Z]+/g, (letters) => letters.toLowerCase());
  const found = (sender, address) => lower(sender) === address || lower(sender).endsWith(" <" + address + ">");
  let checked = 0;
  for (const item of senderCases.cases.filter((item) => "sender" in item)) {
    const address = senderAddress(item.sender);
    if (address === null) continue;
    assert.ok(found(item.sender, address), item.note);
    checked++;
  }
  assert.ok(checked >= 6, "样例里要有足够多取得到地址的：" + checked);
});

test("文案都写了，并带着对应的占位符", () => {
  assert.equal(zh.mail.time.unknown, "—");
  assert.equal(zh.mail.time.justNow, "刚刚");
  assert.ok(zh.mail.time.today.includes("{{time}}"));
  assert.ok(zh.mail.time.yesterday.includes("{{time}}") && zh.mail.time.yesterday.includes("昨天"));
  assert.ok(zh.mail.time.date.includes("{{date}}"));
  assert.ok(zh.mail.age.minutes.includes("{{count}}"));
  const { period } = zh.mail.search;
  for (const key of ["label", "hint", "menu", "any", "clear"]) assert.ok(period[key], "缺少 mail.search.period." + key);
  assert.deepEqual(Object.keys(period.options).sort(), [...PERIODS].sort());
  assert.deepEqual(Object.keys(period.short).sort(), [...PERIODS].sort());
  for (const p of PERIODS) assert.ok(period.options[p] && period.short[p], p);
  // 「今天」不再是单独的开关
  assert.equal(zh.mail.search.today, undefined);
  assert.equal(zh.mail.search.todayHint, undefined);
});
