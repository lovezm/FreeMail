// 使用 Node 22.18+：pnpm test:diagnostics
// 「复制错误详情」的打码规则（邮箱、网址里的用户名密码和查询参数、不带协议的代理凭据、代理和批量导入写法里的凭据、
// 长串令牌、IPv4、用户目录、JSON 报错带出的原文、V8 报错带出的字符串值）、截断处的半截内容、超长输入的耗时、
// 调用栈行列号的保留、程序自己页面地址的处理、报告格式、出错提示的文案，错误边界按层清理窗口开关，
// 以及启动失败说明页「复制诊断信息」的内容、打码和文案。
// 样例里的地址、令牌、IP 全是虚构的（example.com、文档专用的 203.0.113.0/24 网段）。
import test from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import zh from "../src/locales/zh-CN.json" with { type: "json" };
import { buildReport, buildStartupReport, describeThrown, isUpgradeCopyName, logText, maskSensitive, maskSummary, RECENT_LIMIT } from "../src/lib/diagnostics.ts";

const TOKEN_40 = "Zx9kQ2mV7pL4tR8wB1nC6dF3gH5jK0sA2eY7uI9o";
const TELEGRAM = "123456:ABCdefGHIjklMNOpqrSTUvwxYZ0123456789";
const JWT = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiJkZW1vLXVzZXItMDAxIiwiZXhwIjoxNzAwMDAwMDAwfQ.c2lnbmF0dXJlLWZvci10ZXN0aW5nLTAxMjM0NTY3";
const REFRESH = "M.C5_BAY.0.U.-CqExampleRefreshToken0123456789AbCdEf";
const HEX_40 = "0123456789abcdef0123456789abcdef01234567";

/** 报告里某一节的各行：从小标题下一行到空行为止 */
function section(report, title) {
  const lines = report.split("\n");
  const start = lines.findIndex((line) => line.startsWith(title));
  assert.ok(start >= 0, "报告里缺少一节：" + title);
  const end = lines.indexOf("", start);
  return lines.slice(start + 1, end < 0 ? undefined : end);
}

const report = (extra = {}) => buildReport({
  area: "reader", error: new Error("出错了"), componentStack: "", version: "0.1.1", platform: "Mozilla/5.0 (测试)",
  origin: "tauri://localhost", recent: [], now: Date.UTC(2026, 11, 12, 8, 30), ...extra,
});

test("邮箱写成首字母加顶级域；不吞前面的中文；调用栈里的「函数名@地址」不当成邮箱", () => {
  assert.equal(maskSensitive("alice.smith@mail.example.com"), "a***@m***.com");
  assert.equal(maskSensitive("Bob+x@example.org"), "B***@e***.org");
  assert.equal(maskSensitive("寄给someone@example.com，抄送 cc@sub.mail.example.org"), "寄给s***@e***.com，抄送 c***@s***.org");
  assert.equal(maskSensitive("PlainLetter@tauri://localhost/assets/x.js:1:2"), "PlainLetter@tauri://localhost/assets/x.js:1:2");
  assert.equal(maskSensitive("没有地址的普通句子 user@localhost"), "没有地址的普通句子 user@localhost");
});

test("网址：去掉查询参数和井号后面的部分，用户名密码和 IP 遮掉，路径里的令牌遮掉，结尾标点保留", () => {
  assert.equal(maskSensitive("https://example.com/verify?token=abc123&uid=9#frag"), "https://example.com/verify");
  assert.equal(maskSensitive("socks5://user:secret@203.0.113.7:1080/"), "socks5://***@*.*.*.*:1080/");
  assert.equal(maskSensitive("连不上 socks5://user:secret@203.0.113.7:1080，换一个"), "连不上 socks5://***@*.*.*.*:1080，换一个");
  const telegram = maskSensitive(`请求 https://api.telegram.org/bot${TELEGRAM}/sendMessage 失败`);
  assert.ok(!telegram.includes(TELEGRAM) && !telegram.includes("ABCdefGHIjkl"), telegram);
  assert.equal(telegram, "请求 https://api.telegram.org/bot123456:***/sendMessage 失败");
  assert.equal(maskSensitive("打开 https://example.com/a?x=1。"), "打开 https://example.com/a。");
  assert.equal(maskSensitive("见 https://example.com/a?x=1, 然后"), "见 https://example.com/a, 然后");
  assert.equal(maskSensitive("路径里的地址 https://example.com/u/alice@example.org/inbox"), "路径里的地址 https://example.com/u/a***@e***.org/inbox");
});

test("不带协议的「用户名:密码@主机」遮掉凭据，主机和端口留着", () => {
  assert.equal(maskSensitive("连不上代理服务器：user:secret@proxy.example.net:8080"), "连不上代理服务器：***@proxy.example.net:8080");
  assert.equal(maskSensitive("代理 user:p%40ss@[2001:db8::1]:1080"), "代理 ***@[2001:db8::1]:1080");
});

test("本程序自己认的凭据写法：批量导入的「邮箱----密码----…」，代理的「主机:端口:用户:密码」「主机:端口@用户:密码」", () => {
  assert.equal(maskSensitive("someone@example.com----hunter2"), "s***@e***.com----***");
  assert.equal(maskSensitive("someone@example.com----pass----cid"), "s***@e***.com----***");
  assert.equal(maskSensitive(`导入失败：someone@example.com----Passw0rd!----00000000-0000-0000-0000-000000000000----${REFRESH}`),
    "导入失败：s***@e***.com----***");
  // 邮箱后面紧跟的「-字母数字」还算域名的一部分
  assert.equal(maskSensitive("a@b.co-op.example"), "a***@b***.example");
  assert.equal(maskSensitive("代理 proxy.example.net:1080:user:hunter2 不可用"), "代理 proxy.example.net:1080:*** 不可用");
  assert.equal(maskSensitive("代理 203.0.113.7:1080@user:hunter2 不可用"), "代理 *.*.*.*:1080@*** 不可用");
  assert.equal(maskSensitive("代理 [2001:db8::1]:1080:user:hunter2"), "代理 [2001:db8::1]:1080:***");
  // 带了协议的也一样
  assert.equal(maskSensitive("socks5://proxy.example.net:1080:user:hunter2"), "socks5://proxy.example.net:1080:***");
  assert.equal(maskSensitive("连不上 socks5://203.0.113.7:1080@user:hunter2，换一个"), "连不上 socks5://*.*.*.*:1080@***，换一个");
  // 「用户:数字密码@主机」仍按用户名密码遮，主机留着
  assert.equal(maskSensitive("代理 user:8888@proxy.example.net:8080"), "代理 ***@proxy.example.net:8080");
  assert.equal(maskSensitive("代理 user.name:8888@proxy.example.net:8080"), "代理 ***@proxy.example.net:8080");
  assert.equal(maskSensitive("http://user.name:8888@proxy.example.net:8080/"), "http://***@proxy.example.net:8080/");
  // 调用栈、时间和普通的「主机:端口」不受影响
  for (const plain of ["    at Xe (index-Bx12abc.js:1:234567)", "plainParts@/assets/index.js:12:345", "时间 2026-12-12T08:30:00.000Z", "连接 imap.example.com:993: timed out"]) {
    assert.equal(maskSensitive(plain), plain);
  }
});

test("V8 报错原样带出的字符串值遮掉，读属性时的属性名留着", () => {
  assert.equal(maskSensitive("TypeError: Cannot create property 'x' on string '验证码 123456 主题：你好'"), "TypeError: Cannot create property 'x' on string '***'");
  assert.equal(maskSensitive("TypeError: Cannot use 'in' operator to search for 'x' in 验证码 123456\n主题：你好"), "TypeError: Cannot use 'in' operator to search for 'x' in ***");
  assert.equal(maskSensitive("TypeError: Cannot read properties of undefined (reading 'subject')"), "TypeError: Cannot read properties of undefined (reading 'subject')");
  // 用真的引擎报错走一遍报告
  let thrown;
  try { "x" in "验证码 123456 主题：你好"; } catch (error) { thrown = error; }
  const text = report({ error: thrown });
  assert.ok(text.includes("\n错误：TypeError: Cannot use 'in' operator to search for 'x' in ***\n"), text);
  assert.ok(!text.includes("验证码") && !text.includes("123456"), text);
});

test("长串令牌遮掉，组件名、函数名这类纯字母的长名字留着", () => {
  for (const secret of [TOKEN_40, "abcdefghij0123456789", JWT, REFRESH, HEX_40]) {
    const masked = maskSensitive("令牌 " + secret + " 结束");
    assert.ok(!masked.includes(secret), masked);
  }
  assert.equal(maskSensitive("令牌 " + JWT), "令牌 ***.***.***");
  assert.ok(!maskSensitive(REFRESH).includes("ExampleRefreshToken"));
  for (const name of ["ReceiveSettingsDialog", "getDerivedStateFromError", "recursivelyTraversePassiveMountEffects"]) {
    assert.equal(maskSensitive("at " + name + " (x)"), "at " + name + " (x)");
  }
  // 纯字母的串 48 个字以上才遮
  assert.equal(maskSensitive("a".repeat(47)), "a".repeat(47));
  assert.equal(maskSensitive("a".repeat(48)), "***");
  // 19 个字的不算长串
  assert.equal(maskSensitive("abcdefghij012345678"), "abcdefghij012345678");
});

test("IPv4 遮掉，本机地址、监听地址、版本号和浏览器版本不受影响", () => {
  assert.equal(maskSensitive("连到 10.1.2.3 和 203.0.113.7 失败"), "连到 *.*.*.* 和 *.*.*.* 失败");
  assert.equal(maskSensitive("本机代理 127.0.0.1:7890，监听 0.0.0.0"), "本机代理 127.0.0.1:7890，监听 0.0.0.0");
  assert.equal(maskSensitive("版本 0.1.1"), "版本 0.1.1");
  assert.equal(maskSensitive("Chrome/120.0.6099.71 Safari/537.36"), "Chrome/120.0.6099.71 Safari/537.36");
  assert.equal(maskSensitive("超过范围的 300.1.2.3 不是地址"), "超过范围的 300.1.2.3 不是地址");
  assert.equal(maskSensitive("句末的地址 10.1.2.3."), "句末的地址 *.*.*.*.");
});

test("调用栈：程序自己页面的地址只留路径和行列号，行列号原样保留；别的地址留主机、去掉查询参数", () => {
  const chrome = "    at Xe (tauri://localhost/assets/index-Bx12abc.js:1:234567)";
  assert.equal(maskSensitive(chrome, "tauri://localhost"), "    at Xe (/assets/index-Bx12abc.js:1:234567)");
  assert.equal(maskSensitive("    at Xe (http://tauri.localhost/assets/index-Bx12abc.js:1:234567)", "http://tauri.localhost"),
    "    at Xe (/assets/index-Bx12abc.js:1:234567)");
  assert.equal(maskSensitive("plainParts@tauri://localhost/assets/index.js:12:345", "tauri://localhost"), "plainParts@/assets/index.js:12:345");
  assert.equal(maskSensitive("    at plainParts (http://localhost:1431/src/features/mail/MailLinks.tsx?t=1712345678901:75:43)", "http://localhost:1431"),
    "    at plainParts (/src/features/mail/MailLinks.tsx:75:43)");
  // 不分大小写
  assert.equal(maskSensitive("at x (TAURI://localhost/assets/a.js:1:2)", "tauri://localhost"), "at x (/assets/a.js:1:2)");
  // 对不上时主机留着、查询参数去掉，行列号照样保留
  assert.equal(maskSensitive("    at Xe (https://cdn.example.com/lib.js?v=3:10:20)", "tauri://localhost"), "    at Xe (https://cdn.example.com/lib.js:10:20)");
  assert.equal(maskSensitive(chrome), "    at Xe (tauri://localhost/assets/index-Bx12abc.js:1:234567)");
  assert.equal(maskSensitive("    at Xe (http://localhost:1431/src/x.tsx:1:2)", "http://localhost:1420"), "    at Xe (http://localhost:1431/src/x.tsx:1:2)");
});

test("JSON 报错里带出来的原文和用户目录名遮掉", () => {
  const v8 = maskSensitive(`SyntaxError: Unexpected token 'a', "alice 的验证码"... is not valid JSON`);
  assert.equal(v8, `SyntaxError: Unexpected token 'a', "***" is not valid JSON`);
  const webkit = maskSensitive(`SyntaxError: JSON Parse error: Unexpected identifier "alice"`);
  assert.equal(webkit, `SyntaxError: JSON Parse error: Unexpected identifier "***"`);
  assert.ok(!maskSensitive(`Unexpected token 'b', "{"a": bob}" is not valid JSON`).includes("bob"));
  assert.equal(maskSensitive("打不开 /Users/alice/Library/Application Support/x.db"), "打不开 /Users/***/Library/Application Support/x.db");
  assert.equal(maskSensitive("C:\\Users\\张三\\AppData\\Roaming"), "C:\\Users\\***\\AppData\\Roaming");
  assert.equal(maskSensitive("C:\\\\Users\\\\张三\\\\AppData"), "C:\\\\Users\\\\***\\\\AppData");
  assert.equal(maskSensitive("/home/bob/.local/share"), "/home/***/.local/share");
  assert.equal(maskSensitive("file:///Users/alice/x.txt"), "file:///Users/***/x.txt");
});

test("打码过的文字再打一遍不变", () => {
  const samples = [
    "alice.smith@mail.example.com", "https://example.com/verify?token=abc123#x", "socks5://user:secret@203.0.113.7:1080/",
    "连不上代理服务器：user:secret@proxy.example.net:8080", "10.1.2.3 127.0.0.1", `令牌 ${TOKEN_40} ${JWT}`,
    `https://api.telegram.org/bot${TELEGRAM}/getMe`,
    "someone@example.com----hunter2", `导入失败：someone@example.com----Passw0rd!----${REFRESH}`, "a@b.co-op.example",
    "代理 proxy.example.net:1080:user:hunter2 不可用", "代理 203.0.113.7:1080@user:hunter2 不可用", "代理 [2001:db8::1]:1080:user:hunter2",
    "socks5://proxy.example.net:1080:user:hunter2", "socks5://203.0.113.7:1080@user:hunter2", "代理 user:8888@proxy.example.net:8080",
    "Cannot create property 'x' on string '验证码 123456'", "Cannot use 'in' operator to search for 'x' in 验证码 123456",
  ];
  for (const sample of samples) {
    const once = maskSensitive(sample);
    assert.equal(maskSensitive(once), once, sample);
  }
});

test("报告格式：版本、平台、区域、时间；摘要截到 500 字；调用栈去掉和摘要重复的开头、最多 15 行；组件栈最多 20 行", () => {
  const error = new TypeError("text.matchAll is not a function");
  error.stack = [error.toString(), ...Array.from({ length: 20 }, (_, i) => `    at f${i} (tauri://localhost/assets/index-Bx12abc.js:1:${100000 + i})`)].join("\n");
  const componentStack = ["", ...Array.from({ length: 25 }, (_, i) => `    at Part${i} (tauri://localhost/assets/index-Bx12abc.js:2:${i})`), ""].join("\n\n");
  const text = report({ error, componentStack });
  const lines = text.split("\n");
  assert.deepEqual(lines.slice(0, 5), ["FreeMail 错误详情", "版本：0.1.1", "平台：Mozilla/5.0 (测试)", "出错的区域：reader", "时间：2026-12-12T08:30:00.000Z"]);
  assert.ok(text.includes("\n错误：TypeError: text.matchAll is not a function\n"));
  const stack = section(text, "调用栈：");
  assert.equal(stack.length, 15);
  assert.equal(stack[0], "    at f0 (/assets/index-Bx12abc.js:1:100000)");
  assert.equal(stack[14], "    at f14 (/assets/index-Bx12abc.js:1:100014)");
  const parts = section(text, "组件栈：");
  assert.equal(parts.length, 20);
  assert.equal(parts[0], "    at Part0 (/assets/index-Bx12abc.js:2:0)");
  // 摘要和每行的长度上限
  const long = report({ error: new Error("长".repeat(800)), componentStack: "    at X (" + "a/".repeat(400) + ")" });
  const summary = long.split("\n").find((line) => line.startsWith("错误："));
  assert.equal(summary, "错误：Error: " + "长".repeat(493) + "…");
  assert.ok(section(long, "组件栈：")[0].length <= 301);
  // 没有调用栈、组件栈和全局错误时写「（无）」
  const bare = report({ error: { code: "db", message: "数据库坏了" } });
  assert.ok(bare.includes("\n错误：db: 数据库坏了\n"));
  assert.deepEqual(section(bare, "调用栈："), ["（无）"]);
  assert.deepEqual(section(bare, "组件栈："), ["（无）"]);
  assert.deepEqual(section(bare, "最近的全局错误（0 条）："), ["（无）"]);
});

test("先截到 4000 字再打码：截断处落在邮箱或令牌中间时，剩下的半截也遮掉", () => {
  // 摘要是「Error: 」加消息；前面放一个很长、打码后会缩短的网址，让第 4000 字落在后面那段中间
  const cutInside = (secret, kept) => new Error("https://example.net/?q=" + "x".repeat(4000 - 7 - 23 - 1 - kept) + " " + secret + " 后面的字");
  for (const [secret, kept, pieces] of [["someone@example.com", 10, ["someone", "example.c", "@ex"]], [TOKEN_40, 19, [TOKEN_40.slice(0, 8)]]]) {
    const error = cutInside(secret, kept);
    const summary = report({ error }).split("\n").find((line) => line.startsWith("错误："));
    assert.equal(summary, "错误：Error: https://example.net/ ***");
    assert.equal(logText(error, "").split("\n")[0], "Error: https://example.net/ ***");
    assert.equal(maskSummary(error, ""), "Error: https://example.net/ ***");
    for (const piece of pieces) {
      assert.ok(!summary.includes(piece) && !logText(error, "").includes(piece) && !maskSummary(error, "").includes(piece), piece);
    }
  }
  // 截断处正好在空白后面时不多遮；没有空格的长中文消息不被整段换掉
  const boundary = new Error("https://example.net/?q=" + "x".repeat(4000 - 7 - 23 - 3) + " 长 abcdef");
  assert.equal(maskSummary(boundary, ""), "Error: https://example.net/ 长 ");
  const spaced = new Error("长".repeat(3992) + " 尾巴");
  assert.equal(maskSummary(spaced, ""), "Error: " + "长".repeat(293) + "…");
  assert.ok(logText(new Error("长".repeat(5000)), "").startsWith("Error: 长长长"));
});

test("出错提示的那一行原因：先截短再打码，超长输入也很快返回", () => {
  for (const value of ["A".repeat(200000), '"'.repeat(200000), new Error("x9".repeat(100000)), "a.".repeat(100000)]) {
    const start = performance.now();
    const summary = maskSummary(value, "");
    const spent = performance.now() - start;
    assert.ok(spent < 1000, "耗时 " + Math.round(spent) + " 毫秒");
    assert.ok(summary.length <= 301, String(summary.length));
  }
  assert.equal(maskSummary(new Error("连不上 someone@example.com"), ""), "Error: 连不上 s***@e***.com");
  assert.equal(maskSummary(Object.create(null), ""), "（无法读取的错误对象）");
  // diagnostics.ts 以外不直接调 maskSensitive：它不截断，交给它整段报错会卡住界面
  const files = readdirSync(new URL("../src", import.meta.url), { recursive: true })
    .filter((file) => /\.tsx?$/.test(file) && !file.endsWith("diagnostics.ts"));
  for (const file of files) {
    assert.ok(!/\bmaskSensitive\(/.test(readFileSync(new URL("../src/" + file, import.meta.url), "utf8")), "直接调了 maskSensitive：" + file);
  }
});

test("最近的全局错误逐条带时间、来源、区域和重复次数，从旧到新最多 20 条，不再重复打码", () => {
  const entries = Array.from({ length: 25 }, (_, i) => ({ id: i + 1, at: Date.UTC(2026, 11, 12, 8, i), source: "error", text: "第 " + (i + 1) + " 条", repeat: 1 }));
  entries[23] = { id: 24, at: Date.UTC(2026, 11, 12, 8, 23), source: "render", area: "sidebar", text: "Error: x\n    at Y (/assets/index-Bx12abc.js:1:2)", repeat: 3 };
  entries[24] = { id: 25, at: Date.UTC(2026, 11, 12, 8, 24), source: "rejection", text: "network: 请求失败", repeat: 1 };
  const text = report({ recent: entries });
  const recent = section(text, `最近的全局错误（${RECENT_LIMIT} 条）：`);
  assert.equal(recent[0], "[2026-12-12T08:05:00.000Z 页面错误] 第 6 条");
  assert.ok(recent.includes("[2026-12-12T08:23:00.000Z 界面渲染错误·sidebar（×3）] Error: x"));
  // 记录时已经打过码：程序自己页面的路径原样，不被长串规则遮掉
  assert.ok(recent.includes("      at Y (/assets/index-Bx12abc.js:1:2)"), recent.join("\n"));
  assert.equal(recent[recent.length - 1], "[2026-12-12T08:24:00.000Z 未处理的 Promise 拒绝] network: 请求失败");
  assert.equal(recent.filter((line) => line.startsWith("[")).length, 20);
});

test("错误记录的文字：摘要加前 5 行调用栈，打过码，最长 1000 字", () => {
  const error = new Error("连不上 socks5://user:secret@203.0.113.7:1080，收件人 someone@example.com");
  error.stack = [error.toString(), ...Array.from({ length: 8 }, (_, i) => `    at g${i} (http://localhost:1431/src/a.tsx?t=1:${i + 1}:9)`)].join("\n");
  const text = logText(error, "http://localhost:1431");
  assert.deepEqual(text.split("\n"), [
    "Error: 连不上 socks5://***@*.*.*.*:1080，收件人 s***@e***.com",
    ...Array.from({ length: 5 }, (_, i) => `    at g${i} (/src/a.tsx:${i + 1}:9)`),
  ]);
  assert.equal(logText(new Error("长".repeat(2000)), "").length, 1001);
  assert.equal(logText(Object.create(null), ""), "（无法读取的错误对象）");
});

test("报告不带错误对象上的其他内容；抛出什么都照样出报告，不往外抛", () => {
  const error = Object.assign(new TypeError("text.matchAll is not a function"), { subject: "机密主题 · 2", text: "正文内容", email: "owner@example.com" });
  const text = report({ error });
  for (const secret of ["机密主题", "正文内容", "owner@example.com", "o***@e***.com"]) assert.ok(!text.includes(secret), secret);
  // 测试自己的调用栈里有本机路径，用户目录名也遮掉了
  assert.ok(!/\/Users\/(?!\*\*\*)/.test(text));

  const throwing = { get message() { throw Error("读不了"); } };
  const proxy = new Proxy({}, { get() { throw Error("读不了"); }, has() { throw Error("读不了"); } });
  const odd = ["字符串错误", { code: "network", message: "连不上" }, null, undefined, Object.create(null), throwing, proxy, Symbol("坏数据"), 42];
  const expected = ["字符串错误", "network: 连不上", "null", "undefined", "（无法读取的错误对象）", "（无法读取的错误对象）", "（无法读取的错误对象）", "Symbol(坏数据)", "42"];
  odd.forEach((value, i) => {
    assert.equal(describeThrown(value).summary, expected[i]);
    const text = report({ error: value });
    assert.ok(text.includes("\n错误：" + expected[i] + "\n"), String(expected[i]));
  });
  // 调用方传进来的东西本身是坏的也不抛
  assert.doesNotThrow(() => buildReport({ area: "root", error: proxy, componentStack: 42, version: undefined, platform: null, origin: null, recent: null, now: NaN }));
  assert.ok(buildReport({ area: "root", error: null, version: "1", platform: "p", origin: "", recent: null, now: NaN }).includes("时间：（时间未知）"));
});

test("出错提示的文案齐全，都是中文", () => {
  const keys = ["title", "dialogTitle", "windowTitle", "paneHint", "dialogHint", "windowHint", "backgroundSafe", "copy", "copied", "copyFailed", "details", "reload"];
  for (const key of keys) {
    assert.equal(typeof zh.crash[key], "string", "缺少文案：crash." + key);
    assert.match(zh.crash[key], /\p{Script=Han}/u, "crash." + key);
  }
  for (const area of ["sidebar", "list", "reader", "dialogs", "root"]) {
    assert.match(zh.crash.area[area], /\p{Script=Han}/u, "crash.area." + area);
  }
  assert.equal(zh.common.retry, "重试");
  assert.equal(zh.common.close, "关闭");
});

const startupReport = (extra = {}) => buildStartupReport({
  version: "0.1.1", os: "macos", arch: "aarch64", kind: "schema_newer", code: "schema_newer", foundVersion: 22, supportedVersion: 21,
  keptCopy: null, detail: "数据库由更新版本的 FreeMail 创建（结构版本 22），当前程序只认识到版本 21", now: Date.UTC(2026, 11, 13, 2, 15), ...extra,
});

test("启动失败诊断信息：结构化字段原样保留，原始说明里的邮箱、用户目录、令牌遮掉，不带数据目录", () => {
  const text = startupReport({
    kind: "other", code: "network", foundVersion: null,
    detail: `读取 /Users/someone/Library/x 和 C:\\Users\\someone\\AppData\\y 时带出 someone@example.com 和 ${TOKEN_40}`,
  });
  const lines = text.split("\n");
  assert.equal(lines[0], "FreeMail 启动失败详情");
  assert.deepEqual(lines.slice(1, 6), ["版本：0.1.1", "系统：macos aarch64", "类别：other", "错误码：network", "结构版本：程序支持到第 21 版"]);
  assert.equal(lines[6], "时间：2026-12-13T02:15:00.000Z");
  assert.ok(lines[7].startsWith("原始说明：读取 /Users/***/Library/x 和 C:\\Users\\***\\AppData"), lines[7]);
  for (const secret of ["someone@example.com", "/Users/someone", "C:\\Users\\someone", TOKEN_40]) assert.ok(!text.includes(secret), secret);
  assert.ok(text.includes("s***@e***.com"), text);
  assert.ok(!text.includes("数据目录") && !text.includes("Application Support"), text);
  assert.equal(lines.length, 8);
  // 库比程序新：两边的版本都写
  assert.ok(startupReport().includes("\n结构版本：库第 22 版，程序支持到第 21 版\n"));
  // 原始说明最长 500 字
  assert.ok(startupReport({ detail: "长".repeat(2000) }).split("\n").at(-1).length <= "原始说明：".length + 501);
  // 外壳把原始说明里的数据目录换成「[数据目录]」，打码时原样留着
  assert.equal(startupReport({ detail: "数据库错误：unable to open database file: [数据目录]/freemail.db" }).split("\n").at(-1),
    "原始说明：数据库错误：unable to open database file: [数据目录]/freemail.db");
});

test("启动失败诊断信息：升级前副本名只在严格合格时单独写一行", () => {
  const kept = "pre-upgrade-v20-20261213-101500";
  const text = startupReport({ kind: "upgrade_failed", code: "upgrade_failed", foundVersion: 20, keptCopy: kept, detail: "升级前的副本在数据目录的 " + kept + " 文件夹" });
  assert.ok(text.includes("\n升级前副本：" + kept + "\n"), text);
  assert.ok(!text.split("\n").at(-1).includes(kept), "原始说明里的副本名被长串规则遮掉，所以单独列");
  for (const name of [kept + "-2", kept + "-99", "pre-upgrade-v7-20250101-000000"]) assert.ok(isUpgradeCopyName(name), name);
  for (const bad of [kept + "-1", kept + "-100", kept + "-02", "pre-upgrade-v020-20261213-101500", "pre-upgrade-v20-2026121-101500",
    "pre-upgrade-v20-bad", "../pre-upgrade-v20-20261213-101500", kept + "\n原始说明：伪造", "someone@example.com", 42, null]) {
    assert.ok(!isUpgradeCopyName(bad), String(bad));
    assert.ok(!startupReport({ keptCopy: bad }).includes("升级前副本："), String(bad));
  }
});

test("启动失败诊断信息：输入是空的、取值会出错、类型不对时照样出报告，不往外抛", () => {
  const throwing = new Proxy({}, { get() { throw Error("读不了"); } });
  const inputs = [null, undefined, throwing, {}, { version: 1, os: null, foundVersion: "22", supportedVersion: -1, keptCopy: 5, detail: { x: 1 }, now: "x" }];
  inputs.forEach((input, i) => {
    let text = "";
    assert.doesNotThrow(() => { text = buildStartupReport(input); }, "第 " + i + " 个输入");
    assert.ok(text.startsWith("FreeMail 启动失败详情\n"), text);
  });
  const odd = buildStartupReport({ foundVersion: "22", supportedVersion: 1.5, now: NaN });
  assert.ok(odd.includes("结构版本：（未知）") && odd.includes("时间：（时间未知）"), odd);
});

test("启动失败说明页的文案齐全：每一类都有标题、原因和处理办法，三个系统都有钥匙串说明", () => {
  const kinds = ["keyring", "key_file", "key_missing", "key_file_missing", "key_mismatch",
    "schema_newer", "upgrade_copy", "upgrade_failed", "db_busy", "db_corrupt", "storage", "other"];
  assert.deepEqual(Object.keys(zh.startup.kind).sort(), [...kinds].sort());
  for (const kind of kinds) {
    const { title, reason, steps } = zh.startup.kind[kind];
    assert.match(title, /\p{Script=Han}/u, kind + ".title");
    assert.match(reason, /\p{Script=Han}/u, kind + ".reason");
    assert.ok(Array.isArray(steps) && steps.length > 0 && steps.every((step) => /\p{Script=Han}/u.test(step)), kind + ".steps");
  }
  assert.match(zh.startup.kind.schema_newer.reason, /\{\{found\}\}.*\{\{supported\}\}/);
  for (const kind of ["upgrade_copy", "upgrade_failed"]) assert.match(zh.startup.kind[kind].reason, /\{\{found\}\}.*\{\{supported\}\}/, kind);
  assert.match(zh.startup.kind.upgrade_copy.steps.join(""), /磁盘空间/);
  assert.match(zh.startup.kind.upgrade_copy.steps.join(""), /有损坏/);
  assert.match(zh.startup.kind.upgrade_copy.steps.join(""), /upgrade-tmp-/);
  // 密钥文件出问题时说 master.key，不提系统的密钥存储，并提醒别删
  const keyFile = Object.values(zh.startup.kind.key_file).flat().join("");
  assert.match(keyFile, /master\.key/);
  assert.match(keyFile, /不要随手删掉/);
  assert.doesNotMatch(keyFile, /钥匙串|凭据管理器|密钥服务/);
  assert.match(zh.startup.kind.upgrade_failed.reason, /整体撤回/);
  assert.match(zh.startup.keyring.macos, /钥匙串/);
  assert.match(zh.startup.keyring.macos, /再弹一次授权框/);
  assert.match(zh.startup.keyring.windows, /凭据管理器/);
  assert.match(zh.startup.keyring.linux, /密钥服务/);
  assert.match(zh.startup.keyring.onlyWithData, /只有已有数据时/);
  // 主密钥找不到、对不上：写明没有生成新密钥、没改数据；按系统写主密钥在哪；换电脑走备份与恢复；从头开始只改名不删
  for (const kind of ["key_missing", "key_file_missing"]) {
    assert.match(zh.startup.kind[kind].reason, /没有生成新密钥/, kind);
    assert.match(zh.startup.kind[kind].reason, /没有改动任何数据/, kind);
  }
  assert.match(zh.startup.kind.key_mismatch.reason, /没有改动任何数据/);
  assert.match(zh.startup.kind.key_missing.steps.join(""), /master\.key/);
  const keyFileMissing = Object.values(zh.startup.kind.key_file_missing).flat().join("");
  assert.match(keyFileMissing, /master\.key/);
  assert.doesNotMatch(keyFileMissing, /钥匙串|凭据管理器|密钥服务|密钥环/);
  assert.match(keyFileMissing, /只拷了 freemail\.db/, "只拷了数据库、没拷密钥文件的情况单独写");
  assert.match(zh.startup.kind.key_mismatch.reason, /悄悄换过一把新密钥/, "对不上的原因也写以前的版本悄悄换过密钥");
  // 主密钥位置：技术名称用反引号括起来（界面上等宽、不折行），写的是各系统工具里实际看到的名字
  const stores = {
    macos: [/钥匙串访问/, /`com\.freemail\.desktop`/, /`master-key`/],
    windows: [/凭据管理器/, /「Windows 凭据」下的「普通凭据」/, /`master-key\.com\.freemail\.desktop`/],
    linux: [/密钥环/, /`keyring:master-key@com\.freemail\.desktop`/],
    other: [/`com\.freemail\.desktop`/, /`master-key`/],
  };
  for (const [os, patterns] of Object.entries(stores)) {
    for (const pattern of patterns) assert.match(zh.startup.keyStore[os], pattern, os);
    assert.equal(zh.startup.keyStore[os].split("`").length % 2, 1, os + " 的反引号成对");
    assert.match(zh.startup.keyStoreMissing[os], /换电脑或从头开始/, os + " 找不到时指向下面两条");
  }
  assert.match(zh.startup.keyStoreMissing.macos, /搜不到说明这一条已经不在了/);
  assert.match(zh.startup.keyStoreMissing.macos, /时间机器/);
  assert.doesNotMatch(zh.startup.keyStore.macos + zh.startup.keyStoreMissing.macos, /凭据管理器|密钥环/);
  assert.doesNotMatch(zh.startup.keyStore.windows + zh.startup.keyStoreMissing.windows, /钥匙串|密钥环/);
  assert.doesNotMatch(zh.startup.keyStore.linux + zh.startup.keyStoreMissing.linux, /钥匙串|凭据管理器/);
  assert.match(zh.startup.keyHelp.migrate, /备份与恢复/);
  // 从头开始：先点「显示数据目录」再点「退出」，改名的是 freemail.db 所在的文件夹；只改名不删
  assert.match(zh.startup.keyHelp.fresh, /先点「显示数据目录」.*再点「退出」.*改个名字/);
  assert.match(zh.startup.keyHelp.fresh, /所在的那个文件夹/);
  assert.match(zh.startup.keyHelp.fresh, /没有删掉/);
  // 从头开始以后：放回旧密钥前先导出新数据（密钥文件那一类是别换掉新的 master.key）
  for (const kind of ["key_missing", "key_file_missing", "key_mismatch"]) {
    assert.match(zh.startup.kind[kind].afterFresh, /「备份与恢复」把新数据导出来/, kind);
  }
  assert.match(zh.startup.kind.key_missing.afterFresh, /新的主密钥/);
  assert.match(zh.startup.kind.key_file_missing.afterFresh, /改了名的旧文件夹/);
  assert.match(zh.startup.kind.key_mismatch.afterFresh, /这台电脑现在的主密钥/);
  const keyTexts = [zh.startup.keyHelp.migrate, zh.startup.keyHelp.fresh, ...Object.values(zh.startup.keyStore), ...Object.values(zh.startup.keyStoreMissing),
    ...["key_missing", "key_file_missing", "key_mismatch"].map((kind) => zh.startup.kind[kind].afterFresh)];
  for (const text of keyTexts) {
    assert.match(text, /\p{Script=Han}/u);
    assert.doesNotMatch(text, /覆盖/);
  }
  // 退回、换用副本：三个文件一起挪走另存，不覆盖、不删除；提醒看不到副本之后的新数据、挪走的别删
  const corruptSteps = zh.startup.kind.db_corrupt.steps.join("");
  for (const text of [zh.startup.copies.howTo, corruptSteps]) {
    assert.match(text, /freemail\.db、freemail\.db-wal、freemail\.db-shm 三个文件一起挪进去/);
    assert.match(text, /拷到数据目录/);
    assert.doesNotMatch(text, /覆盖|删掉/);
  }
  assert.match(zh.startup.copies.loseNewer, /副本之后的新数据/);
  assert.match(zh.startup.copies.loseNewer, /别删/);
  assert.match(corruptSteps, /很久以前.*副本之后的新数据.*别删/);
  assert.match(zh.startup.kind.db_corrupt.steps[0], /先不要删除/);
  // 「下面列出的」只在真列出副本时由界面另加，「没找到」的说法不再绝对
  assert.doesNotMatch(zh.startup.kind.schema_newer.steps.join(""), /下面列出的/);
  assert.match(zh.startup.copies.step, /下面列出的/);
  assert.match(zh.startup.copies.none, /挤掉/);
  assert.doesNotMatch(zh.startup.copies.none, /不留副本/);
  // 升级没成功时刚留的副本：重试也最多两份，空间紧张时可以删
  assert.match(zh.startup.kept, /\{\{name\}\}/);
  assert.match(zh.startup.kept, /最多保留最近两份/);
  assert.match(zh.startup.kept, /可以先删掉 pre-upgrade- 开头的文件夹/);
  // 页底说明如实列全诊断信息里的各项
  for (const item of ["版本", "系统", "类别", "错误码", "结构版本", "副本名", "复制时间", "打过码的原始说明"]) {
    assert.ok(zh.startup.copyHint.includes(item), "copyHint 缺少「" + item + "」");
  }
  for (const key of ["retry", "reveal", "copy", "copied", "copyFailed", "quit", "reportLabel", "dataDir", "dataDirUnknown", "detail", "kept", "steps", "copyHint"]) {
    assert.match(zh.startup[key], /\p{Script=Han}/u, "startup." + key);
  }
});

test("错误边界按层清理：每一层只关自己画的窗口，别的层开着的不动", async () => {
  // 界面仓库会把栏宽写进 window.localStorage，Node 里给一个内存里的替身，免得每改一次状态打一条警告
  const memory = new Map();
  globalThis.window ??= { localStorage: {
    getItem: (key) => memory.get(key) ?? null, setItem: (key, value) => memory.set(key, String(value)), removeItem: (key) => memory.delete(key),
  } };
  const { useUi } = await import("../src/stores/ui.ts");
  const account = { id: 1, email: "someone@example.com", note: null, provider: "imap", proxy: null };
  const group = { id: 2, name: "分组" };
  const openAll = () => {
    const ui = useUi.getState();
    ui.openAddDialog("import"); ui.requestRemove([1]); ui.openNoteDialog([account]); ui.openAccountAction("export", [account]);
    ui.openAccountEditor(1, "password"); ui.openGroupRename(group); ui.requestRemoveGroup(group); ui.openProxyRoute({ kind: "accounts", accounts: [account] });
    ui.openProxyPool(); ui.openPalette(); ui.openShortcutHelp(); ui.openCodeTable({ kind: "group", groupId: 2 });
    ui.openServerManager(); ui.openLocalApi(); ui.openForward(); ui.openAliasBook({ search: "x" }); ui.openBackup(); ui.openSelectByList();
    ui.openReceiveSettings();
  };
  const open = (state) => ({
    addDialog: state.addDialog.open, removeTarget: state.removeTarget !== null, noteTargets: state.noteTargets !== null,
    accountAction: state.accountAction !== null, editingAccountId: state.editingAccountId !== null, editingFocus: state.editingFocus !== null,
    groupDialog: state.groupDialog !== null, removeGroupTarget: state.removeGroupTarget !== null, proxyRoute: state.proxyRoute !== null,
    proxyPoolOpen: state.proxyPoolOpen, paletteOpen: state.paletteOpen, shortcutHelpOpen: state.shortcutHelpOpen,
    serverManagerOpen: state.serverManagerOpen, localApiOpen: state.localApiOpen, forwardOpen: state.forwardOpen, aliasBook: state.aliasBook !== null,
    backupOpen: state.backupOpen, selectByListOpen: state.selectByListOpen, receiveSettingsOpen: state.receiveSettingsOpen,
    codeTable: state.codeTable !== null,
  });
  const layers = {
    // App.tsx 里对话框那一层画的
    dialogs: ["addDialog", "removeTarget", "noteTargets", "accountAction", "editingAccountId", "editingFocus", "groupDialog", "removeGroupTarget",
      "proxyRoute", "proxyPoolOpen", "paletteOpen", "shortcutHelpOpen", "codeTable"],
    // AccountSidebar.tsx 画的
    sidebar: ["serverManagerOpen", "localApiOpen", "forwardOpen", "aliasBook", "backupOpen", "selectByListOpen"],
    // MessageListPane.tsx 画的
    list: ["receiveSettingsOpen"],
  };
  for (const [layer, keys] of Object.entries(layers)) {
    openAll();
    const before = open(useUi.getState());
    assert.ok(Object.values(before).every(Boolean), JSON.stringify(before));
    const { sidebarWidth, listWidth, selectedIds } = useUi.getState();
    useUi.getState().closeLayerWindows(layer);
    const after = open(useUi.getState());
    const closed = Object.keys(after).filter((key) => !after[key]);
    assert.deepEqual(closed.sort(), [...keys].sort(), layer);
    assert.equal(useUi.getState().addDialog.tab, "import");
    assert.deepEqual([useUi.getState().sidebarWidth, useUi.getState().listWidth, useUi.getState().selectedIds], [sidebarWidth, listWidth, selectedIds]);
  }
  // 三层合起来正好是所有窗口开关，互不重叠
  const all = Object.values(layers).flat();
  assert.equal(new Set(all).size, all.length);
  assert.deepEqual([...all].sort(), Object.keys(open(useUi.getState())).sort());
});
