// 使用 Node 22.18+：pnpm test:commands
import test from "node:test";
import assert from "node:assert/strict";
import zh from "../src/locales/zh-CN.json" with { type: "json" };
import { allowShortcut, ariaShortcut, comboText, formatCombo, isTypingTarget, keyName, matchShortcut, MAIL_AREAS, shortcutDef, SHORTCUTS } from "../src/features/commands/shortcuts.ts";
import { ALIAS_LIMIT, arrangeResults, buildJumpIndex, matchScore, normalizeText, splitQuery, topMatches } from "../src/features/commands/commandSearch.ts";

const key = (k, extra = {}) => ({ key: k, code: "", metaKey: false, ctrlKey: false, altKey: false, shiftKey: false, ...extra });
const idOf = (e, mac, area) => matchShortcut(e, mac, area)?.def.id ?? null;
const ctx = (extra = {}) => ({ composing: false, overlay: false, typing: false, area: "none", repeat: false, ...extra });
const allowed = (e, extra) => { const m = matchShortcut(e, false, extra?.area ?? "none"); return !!m && allowShortcut(m, ctx(extra)); };

test("修饰键分平台：macOS 认 ⌘ 不认 Ctrl，其他平台反过来，Win 键不截走", () => {
  assert.equal(idOf(key("k", { metaKey: true }), true), "palette");
  assert.equal(idOf(key("k", { ctrlKey: true }), true), null, "macOS 输入框里 Ctrl+K 是删到行尾");
  assert.equal(idOf(key("k", { ctrlKey: true }), false), "palette");
  assert.equal(idOf(key("k", { metaKey: true }), false), null, "Windows 上 Win+K 是系统的");
  assert.equal(idOf(key("k", { metaKey: true, ctrlKey: true }), true), null);
  assert.equal(idOf(key("f", { metaKey: true }), true), "accountSearch");
  assert.equal(idOf(key("f", { ctrlKey: true }), false), "accountSearch");
  // 没按修饰键的 K 是上一封
  assert.equal(idOf(key("k"), true), "mailPrev");
  assert.equal(idOf(key("j", { metaKey: true }), true), null);
});

test("字母不分大小写、Shift 要对上、Alt 一律不认，符号键不看 Shift，非拉丁布局按物理键位", () => {
  assert.equal(idOf(key("J"), false), "mailNext", "CapsLock 开着也能用");
  assert.equal(idOf(key("J", { shiftKey: true }), false), null, "Shift+J 不触发");
  assert.equal(idOf(key("j", { altKey: true }), false), null);
  assert.equal(idOf(key("k", { ctrlKey: true, altKey: true }), false), null, "AltGr 组合不认");
  assert.equal(idOf(key("?", { shiftKey: true }), false), "help");
  assert.equal(idOf(key("?"), false), "help");
  assert.equal(idOf(key("/", { shiftKey: true }), false), "focusSearch", "有的布局 / 要按 Shift");
  assert.equal(idOf(key("о", { code: "KeyJ" }), false), "mailNext", "俄文布局下 J 键位");
  assert.equal(idOf(key("л", { code: "KeyK", metaKey: true }), true), "palette");
  assert.equal(idOf(key("о"), false), null, "没有键位信息时不猜");
  assert.equal(idOf(key("Delete"), false, "mailList"), "mailDelete");
  assert.equal(idOf(key("Delete", { shiftKey: true }), false, "mailList"), null);
  assert.equal(idOf(key("ArrowDown"), false, "mailList"), "mailNext");
  assert.equal(idOf(key("ArrowDown"), false, "sidebar"), "accountMove");
  assert.equal(idOf(key("ArrowDown", { shiftKey: true }), false, "mailList"), null);
});

test("Shift+C 复制最新验证码、Shift+R 等验证码，和不按 Shift 的 C、R 互不冲突", () => {
  for (const k of ["c", "C"]) {
    assert.equal(idOf(key(k, { shiftKey: true }), false, "mailList"), "mailCopyLatestCode", "Shift+" + k);
    assert.equal(idOf(key(k, { shiftKey: true }), true, "none"), "mailCopyLatestCode", "macOS 上 Shift+" + k);
  }
  assert.equal(idOf(key("c"), false, "mailList"), "mailCopyCode", "不按 Shift 的 C 仍是复制这封的验证码");
  assert.equal(idOf(key("C"), false, "reader"), "mailCopyCode", "CapsLock 开着也是");
  assert.equal(idOf(key("c", { shiftKey: true, metaKey: true }), true, "mailList"), null, "⇧⌘C 不触发");
  // 作用于整个范围、不是当前这封：和 R 一样不限区域，在侧栏点了邮箱以后照样能按
  for (const area of [...MAIL_AREAS, "sidebar", "other"]) assert.ok(allowed(key("c", { shiftKey: true }), { area }), "Shift+C 在 " + area);
  assert.equal(idOf(key("C", { shiftKey: true }), false, "sidebar"), "mailCopyLatestCode", "侧栏里也认");
  assert.ok(!allowed(key("c"), { area: "sidebar" }), "不按 Shift 的 C 作用于当前这封，侧栏里仍不触发");
  assert.ok(!allowed(key("C", { shiftKey: true }), { typing: true, area: "list" }), "输入框里 Shift+C 是打大写字母");
  assert.ok(!allowed(key("C", { shiftKey: true }), { typing: true, area: "sidebar" }), "侧栏搜索框里也是打字");
  assert.ok(!allowed(key("C", { shiftKey: true }), { overlay: true }), "开着窗口时不触发");
  assert.ok(!allowed(key("C", { shiftKey: true }), { repeat: true }), "按住不放不连续复制");
  for (const k of ["r", "R"]) assert.equal(idOf(key(k, { shiftKey: true }), false), "mailWatch", "Shift+" + k);
  assert.equal(idOf(key("r"), false), "receive", "不按 Shift 的 R 仍是收取");
  assert.ok(allowed(key("R", { shiftKey: true }), { area: "sidebar" }), "和 R 一样不限区域");
  assert.ok(!allowed(key("R", { shiftKey: true }), { typing: true }), "输入框里不触发");
  assert.ok(!allowed(key("R", { shiftKey: true }), { repeat: true }));
  assert.equal(ariaShortcut(shortcutDef("mailCopyLatestCode"), true), "Shift+C");
  assert.equal(comboText(shortcutDef("mailCopyLatestCode").combos[0], true), "⇧C");
  assert.equal(comboText(shortcutDef("mailCopyLatestCode").combos[0], false), "Shift+C");
  assert.equal(comboText(shortcutDef("mailWatch").combos[0], false), "Shift+R");
});

test("Shift+L 复制最新验证链接：和 Shift+C 同一条规则，不按 Shift 的 L 不触发", () => {
  for (const k of ["l", "L"]) {
    assert.equal(idOf(key(k, { shiftKey: true }), false, "mailList"), "mailCopyLatestLink", "Shift+" + k);
    assert.equal(idOf(key(k, { shiftKey: true }), true, "none"), "mailCopyLatestLink", "macOS 上 Shift+" + k);
  }
  assert.equal(idOf(key("л", { code: "KeyL", shiftKey: true }), false), "mailCopyLatestLink", "俄文布局按 L 的键位认");
  for (const area of [...MAIL_AREAS, "sidebar", "other"]) assert.ok(allowed(key("L", { shiftKey: true }), { area }), "Shift+L 在 " + area);
  assert.equal(idOf(key("L", { shiftKey: true }), false, "sidebar"), "mailCopyLatestLink", "侧栏里也认");
  assert.equal(idOf(key("l"), false, "mailList"), null, "不按 Shift 的 L 不触发");
  assert.equal(idOf(key("L"), false, "sidebar"), null);
  assert.equal(idOf(key("l", { shiftKey: true, metaKey: true }), true, "mailList"), null, "⇧⌘L 不触发");
  assert.ok(!allowed(key("L", { shiftKey: true }), { typing: true, area: "list" }), "输入框里 Shift+L 是打大写字母");
  assert.ok(!allowed(key("L", { shiftKey: true }), { typing: true, area: "sidebar" }), "侧栏搜索框里也是打字");
  assert.ok(!allowed(key("L", { shiftKey: true }), { overlay: true }), "开着窗口时不触发");
  assert.ok(!allowed(key("L", { shiftKey: true }), { repeat: true }), "按住不放不连续复制");
  assert.ok(!allowed(key("L", { shiftKey: true }), { composing: true }), "输入法组字时不触发");
  assert.equal(ariaShortcut(shortcutDef("mailCopyLatestLink"), true), "Shift+L");
  assert.equal(comboText(shortcutDef("mailCopyLatestLink").combos[0], true), "⇧L");
  assert.equal(comboText(shortcutDef("mailCopyLatestLink").combos[0], false), "Shift+L");
});

test("N 取下一个未用邮箱、侧栏 ⌘C 复制地址：不冲突，输入框里、开着窗口、按住重复、组字时都不触发", () => {
  const everywhere = ["mailList", "list", "reader", "sidebar", "none", "other"];
  for (const area of everywhere) {
    assert.equal(idOf(key("n"), false, area), "accountTakeNext", "N 在 " + area);
    assert.ok(allowed(key("n"), { area }), "N 在 " + area + " 交给分发器");
  }
  assert.equal(idOf(key("N"), true), "accountTakeNext", "CapsLock 开着也认");
  assert.equal(idOf(key("т", { code: "KeyN" }), false), "accountTakeNext", "俄文布局按 N 的键位认");
  assert.equal(idOf(key("n", { shiftKey: true }), false), null, "Shift+N 不触发");
  assert.equal(idOf(key("N", { shiftKey: true }), true), null);
  assert.equal(idOf(key("n", { metaKey: true }), true), null, "⌘N 不触发");
  assert.equal(idOf(key("n", { ctrlKey: true }), false), null, "Ctrl+N 不触发");
  assert.equal(idOf(key("n", { altKey: true }), false), null);
  assert.ok(!allowed(key("n"), { typing: true }), "输入框里是打字");
  assert.ok(!allowed(key("n"), { typing: true, area: "sidebar" }), "侧栏搜索框里也是打字");
  assert.ok(!allowed(key("n"), { overlay: true }), "开着窗口时不触发");
  assert.ok(!allowed(key("n"), { repeat: true }), "按住不放不连续取号");
  assert.ok(!allowed(key("n"), { composing: true }), "组字时不触发");
  // ⌘C 只在侧栏匹配到复制地址，由账号列表自己处理，不交给分发器
  assert.equal(idOf(key("c", { metaKey: true }), true, "sidebar"), "accountCopy");
  assert.equal(idOf(key("c", { ctrlKey: true }), false, "sidebar"), "accountCopy");
  assert.equal(idOf(key("C", { ctrlKey: true }), false, "sidebar"), "accountCopy", "CapsLock 开着也认");
  assert.equal(keyName({ key: "с", code: "KeyC" }), "c", "俄文布局下 C 的键位");
  assert.ok(!allowed(key("c", { ctrlKey: true }), { area: "sidebar" }), "不交给分发器");
  for (const area of ["mailList", "list", "reader", "none", "other"]) assert.equal(idOf(key("c", { ctrlKey: true }), false, area), null, "⌘C 在 " + area + " 是浏览器原生复制");
  assert.equal(idOf(key("c", { ctrlKey: true, shiftKey: true }), false, "sidebar"), null, "Ctrl+Shift+C 不算");
  assert.equal(idOf(key("c"), false, "mailList"), "mailCopyCode", "邮件列表里不带修饰键的 C 仍是复制验证码");
  assert.equal(idOf(key("c", { shiftKey: true }), false, "sidebar"), "mailCopyLatestCode", "Shift+C 仍是复制最新验证码");
  // 按键显示和读屏写法
  const take = shortcutDef("accountTakeNext"), copy = shortcutDef("accountCopy");
  assert.equal(comboText(take.combos[0], true), "N");
  assert.equal(comboText(take.combos[0], false), "N");
  assert.equal(ariaShortcut(take, true), "N");
  assert.equal(comboText(copy.combos[0], true), "⌘C");
  assert.equal(comboText(copy.combos[0], false), "Ctrl+C");
  assert.equal(ariaShortcut(copy, true), "Meta+C");
  assert.equal(ariaShortcut(copy, false), "Control+C");
  assert.equal(take.group, "accounts");
  assert.ok(take.dispatch && !take.typing && !take.repeat && !copy.dispatch);
});

test("组字、开着窗口、输入框里、按住重复、区域不对时都不交给分发器", () => {
  assert.ok(allowed(key("j")));
  assert.ok(!allowed(key("j"), { composing: true }));
  assert.ok(!allowed(key("k", { ctrlKey: true }), { composing: true }));
  assert.ok(!allowed(key("j"), { overlay: true }));
  assert.ok(!allowed(key("k", { ctrlKey: true }), { overlay: true }), "窗口开着时 ⌘K 由面板自己处理");
  assert.ok(!allowed(key("j"), { typing: true }));
  assert.ok(!allowed(key("/"), { typing: true }));
  assert.ok(!allowed(key("?", { shiftKey: true }), { typing: true }));
  assert.ok(allowed(key("k", { ctrlKey: true }), { typing: true }), "输入框里 ⌘K 照样打开面板");
  assert.ok(allowed(key("f", { ctrlKey: true }), { typing: true }));
  assert.ok(allowed(key("j"), { repeat: true }), "按住 J 连续往下走");
  assert.ok(allowed(key("ArrowDown"), { repeat: true, area: "mailList" }));
  assert.ok(!allowed(key("Delete"), { repeat: true, area: "mailList" }), "按住 Delete 只弹一次");
  assert.ok(!allowed(key("u"), { repeat: true }));
  assert.ok(!allowed(key("r"), { repeat: true }));
  assert.ok(!allowed(key("ArrowDown"), { area: "list" }), "方向键只在邮件列表里移动");
  assert.ok(!allowed(key("ArrowDown"), { area: "reader" }), "阅读窗格里方向键照常滚动");
  assert.ok(allowed(key("ArrowDown"), { area: "mailList" }));
  assert.ok(!allowed(key("Delete"), { area: "sidebar" }), "侧栏里 Delete 删的是账号，不是邮件");
  assert.ok(!allowed(key("Backspace"), { area: "sidebar" }));
  assert.ok(!allowed(key("u"), { area: "sidebar" }));
  assert.ok(!allowed(key("c"), { area: "other" }));
  for (const area of MAIL_AREAS) assert.ok(allowed(key("Delete"), { area }), area);
  assert.ok(allowed(key("j"), { area: "sidebar" }), "J、K、R、?、/ 在侧栏照常可用");
  assert.ok(allowed(key("r"), { area: "sidebar" }));
  // 只用于说明的键不交给分发器
  assert.ok(!allowed(key("Enter"), { area: "mailList" }));
  assert.ok(!allowed(key("a", { ctrlKey: true }), { area: "mailList" }));
  assert.ok(!allowed(key("F10", { shiftKey: true }), { area: "mailList" }));
});

test("哪些元素算打字的地方", () => {
  for (const type of ["text", "search", "email", "password", "number", "url", "tel", ""]) assert.ok(isTypingTarget("INPUT", type, false), type);
  for (const type of ["checkbox", "radio", "button", "submit", "reset", "range", "color", "file", "image"]) assert.ok(!isTypingTarget("INPUT", type, false), type);
  assert.ok(isTypingTarget("TEXTAREA", "", false));
  assert.ok(isTypingTarget("SELECT", "", false));
  assert.ok(isTypingTarget("DIV", "", true));
  assert.ok(!isTypingTarget("BUTTON", "submit", false));
  assert.ok(!isTypingTarget("BODY", "", false));
});

test("按键按平台显示，读屏的写法也分平台", () => {
  const palette = shortcutDef("palette");
  assert.deepEqual(formatCombo(palette.combos[0], true), ["⌘", "K"]);
  assert.deepEqual(formatCombo(palette.combos[0], false), ["Ctrl", "K"]);
  assert.equal(comboText(palette.combos[0], true), "⌘K");
  assert.equal(comboText(palette.combos[0], false), "Ctrl+K");
  assert.equal(ariaShortcut(palette, true), "Meta+K");
  assert.equal(ariaShortcut(palette, false), "Control+K");
  assert.equal(ariaShortcut(shortcutDef("accountSearch"), true), "Meta+F");
  assert.equal(ariaShortcut(shortcutDef("mailDelete"), false), "Delete Backspace");
  assert.equal(ariaShortcut(shortcutDef("mailNext"), false), "J ArrowDown");
  assert.equal(ariaShortcut(shortcutDef("help"), true), "?");
  assert.equal(ariaShortcut(shortcutDef("mailMenu"), false), "Shift+F10 ContextMenu");
  assert.deepEqual(formatCombo({ key: "F10", shift: true }, true), ["⇧", "F10"]);
  assert.deepEqual(formatCombo({ key: "F10", shift: true }, false), ["Shift", "F10"]);
  assert.deepEqual(formatCombo({ key: "Backspace", mod: true }, true), ["⌘", "⌫"]);
  assert.deepEqual(formatCombo({ key: "Backspace", mod: true }, false), ["Ctrl", "Backspace"]);
  for (const [name, mac, other] of [["Enter", "↩", "Enter"], ["Delete", "⌦", "Delete"], ["Escape", "Esc", "Esc"], ["ArrowUp", "↑", "↑"], ["ArrowDown", "↓", "↓"], ["ContextMenu", "菜单键", "菜单键"], ["j", "J", "J"], ["?", "?", "?"]]) {
    assert.deepEqual(formatCombo({ key: name }, true), [mac], name);
    assert.deepEqual(formatCombo({ key: name }, false), [other], name);
  }
});

test("快捷键表里没有冲突：同一组按键不会在重叠的区域里有两个意思", () => {
  const all = SHORTCUTS.flatMap(def => def.combos.map(combo => ({ def, combo })));
  const ids = new Set(SHORTCUTS.map(def => def.id));
  assert.equal(ids.size, SHORTCUTS.length, "编号不能重复");
  const everywhere = ["mailList", "list", "reader", "sidebar", "none", "other"];
  for (let i = 0; i < all.length; i++) {
    for (let j = i + 1; j < all.length; j++) {
      const a = all[i], b = all[j];
      if (a.combo.key !== b.combo.key || !!a.combo.mod !== !!b.combo.mod || !!a.combo.shift !== !!b.combo.shift) continue;
      const areasA = a.combo.areas ?? everywhere, areasB = b.combo.areas ?? everywhere;
      const overlap = areasA.filter(area => areasB.includes(area));
      assert.deepEqual(overlap, [], `${a.def.id} 和 ${b.def.id} 在 ${overlap.join("、")} 里冲突`);
    }
  }
  // 带修饰键的才能在输入框里用，否则打字会被截走
  for (const def of SHORTCUTS) if (def.typing) assert.ok(def.combos.every(combo => combo.mod), def.id);
  // 每组按键都要能被 matchShortcut 找回自己
  for (const { def, combo } of all) {
    const event = key(combo.key, { ctrlKey: !!combo.mod, shiftKey: !!combo.shift });
    assert.equal(idOf(event, false, combo.areas?.[0]), def.id, def.id + " " + combo.key);
  }
});

test("每个快捷键和命令的文案都写了", () => {
  for (const def of SHORTCUTS) {
    assert.ok(zh.shortcuts.items[def.id], "缺少快捷键说明：" + def.id);
    assert.ok(zh.shortcuts.groups[def.group], "缺少分组名：" + def.group);
  }
  const commands = ["receiveCurrent", "receiveAll", "stopReceive", "readAll", "copyLatestCode", "copyLatestLink", "codeTable", "watchCode", "watchCancel", "takeNextUnused", "allInboxes", "folderAll", "folderInbox", "folderJunk", "folderSent",
    "filterUnread", "filterToday", "filterLast15m", "filterLast1h", "filterLast7d", "filterVerification", "filterAttachments", "filterClear", "focusMailSearch", "focusAccountSearch",
    "addAccount", "addMicrosoft", "importAccounts", "createGroup", "selectByList", "markUsed", "unmarkUsed",
    "openServers", "openAliases", "openLocalApi", "openForward", "openProxyPool", "openReceiveSettings", "openBackup", "showShortcuts"];
  for (const id of commands) {
    assert.ok(zh.commands.items[id]?.title, "缺少命令标题：" + id);
    assert.ok(zh.commands.items[id]?.keywords, "缺少检索词：" + id);
  }
  assert.deepEqual(Object.keys(zh.commands.items).sort(), [...commands].sort(), "文案里有多余或缺少的命令");
  for (const k of ["mail", "view", "manage", "commands", "accounts", "groups", "aliases"]) assert.ok(zh.commands.sections[k], k);
  for (const k of ["noMail", "noCode", "noMailCode", "noScope", "receiveBusy", "watchBusy", "title", "description", "or"]) assert.ok(zh.shortcuts[k], k);
  assert.ok(zh.shortcuts.noMailCode.includes("{{key}}"), "按平台填入按键");
  assert.notEqual(zh.shortcuts.noMail, zh.shortcuts.noMailCode, "U 键和 Delete 键的提示不变");
  assert.ok(zh.commands.disabled.watching && zh.commands.disabled.tooManyForWatch.includes("{{count}}"));
  assert.ok(zh.commands.disabled.noSelection, "标为已用没有选中时的原因");
  assert.ok(zh.mail.deleteModes.local.confirmCurrent && zh.mail.deleteModes.purge.confirmCurrent);
  assert.ok(zh.reading.shortcutHint.includes("{{palette}}"));
  // 说明窗口点名的「输入框里也能用的」就是表里标了 typing 的那两个
  assert.deepEqual(SHORTCUTS.filter(def => def.typing).map(def => def.id), ["palette", "accountSearch"]);
  assert.ok(zh.shortcuts.description.includes("{{palette}}") && zh.shortcuts.description.includes("{{search}}"));
  assert.ok(zh.commands.on && zh.commands.current && zh.commands.moreGroups.includes("{{count}}") && zh.commands.moreAliases.includes("{{count}}"));
  assert.ok(zh.commands.viewMailTo.includes("{{address}}"));
});

test("用界面上按钮的叫法和快捷键说明里的叫法都搜得到对应的命令", () => {
  const { items } = zh.commands;
  const entry = (id, title = items[id].title, keywords = items[id].keywords) => ({ id, primary: normalizeText(title), secondary: normalizeText(keywords) });
  // 「收取当前范围」列出来时标题换成收取按钮提示的说法，原来的标题并进检索词（和 useCommands.ts 一样）
  const receiveCurrent = title => entry("receiveCurrent", title, items.receiveCurrent.title + " " + items.receiveCurrent.keywords);
  const commands = [...Object.keys(items).filter(id => id !== "receiveCurrent").map(id => entry(id)),
    receiveCurrent(zh.mail.fetch.accounts), receiveCurrent(zh.mail.fetch.group), receiveCurrent(zh.mail.fetchSent)];
  const found = q => arrangeResults({ commands, accounts: [], groups: [] }, q).sections.flatMap(s => s.items.map(c => c.id));
  const cases = [
    [zh.accounts.add, ["addAccount", "addMicrosoft"]], ["新增账号", ["addAccount", "addMicrosoft"]], [zh.add.tabs.imap, ["addAccount"]],
    [zh.add.tabs.microsoft, ["addMicrosoft"]], ["导入账号", ["importAccounts"]], ["批量导入账号", ["importAccounts"]], [zh.add.tabs.import, ["importAccounts"]],
    [zh.mail.fetchShort, ["receiveAll", "receiveCurrent"]], ["收取当前范围", ["receiveCurrent"]], [zh.mail.readAll.button, ["readAll"]], ["全部已读", ["readAll"]],
    [zh.groups.createTitle, ["createGroup"]], [zh.mail.settings, ["openReceiveSettings"]], [zh.serverManager.title, ["openServers"]],
    [zh.localApi.title, ["openLocalApi"]], [zh.forward.title, ["openForward"]], [zh.proxy.pool.title, ["openProxyPool"]], [zh.shortcuts.title, ["showShortcuts"]],
    [zh.aliases.title, ["openAliases"]], ["隐藏地址", ["openAliases"]], ["hide my email", ["openAliases"]], ["加号", ["openAliases"]],
    [zh.shortcuts.items.receive, ["receiveCurrent"]], [zh.shortcuts.items.help, ["showShortcuts"]], [zh.shortcuts.items.focusSearch, ["focusMailSearch"]],
    [zh.shortcuts.items.accountSearch, ["focusAccountSearch"]],
    [zh.mail.search.attachments, ["filterAttachments"]], ["附件", ["filterAttachments"]],
    ["最新验证码", ["copyLatestCode"]], [zh.mail.latestCode.button, ["copyLatestCode"]], [zh.shortcuts.items.mailCopyLatestCode, ["copyLatestCode"]],
    ["最新验证链接", ["copyLatestLink"]], [zh.shortcuts.items.mailCopyLatestLink, ["copyLatestLink"]], ["激活链接", ["copyLatestLink"]],
    ["等验证码", ["watchCode"]], [zh.mail.watch.menu, ["watchCode"]], ["otp", ["copyLatestCode", "watchCode", "codeTable"]], ["取消等待", ["watchCancel"]],
    ["取码表", ["codeTable"]], [zh.mail.codeTable.menu, ["codeTable"]], ["多邮箱", ["codeTable"]], ["批量取码", ["codeTable"]], ["每个邮箱 验证码", ["codeTable"]],
    ["停止收取", ["stopReceive"]], ["中止收取", ["stopReceive"]], ["停止收信", ["stopReceive"]], ["stop receive", ["stopReceive"]],
    ["最近一小时", ["filterLast1h"]], ["15 分钟", ["filterLast15m"]], ["一周", ["filterLast7d"]], ["今天", ["filterToday"]],
    [zh.mail.search.period.short["1h"], ["filterLast1h"]], [zh.mail.search.period.short["15m"], ["filterLast15m"]], [zh.mail.search.period.short["7d"], ["filterLast7d"]],
    // 时间下拉按钮上写的「时间」能找到全部四条时段命令
    [zh.mail.search.period.label, ["filterToday", "filterLast15m", "filterLast1h", "filterLast7d"]], ["时段", ["filterToday", "filterLast15m", "filterLast1h", "filterLast7d"]],
    ["筛选 时间", ["filterToday", "filterLast15m", "filterLast1h", "filterLast7d"]], ["时间 今天", ["filterToday"]], ["当天", ["filterToday"]],
    ["取号", ["takeNextUnused"]], ["下一个未用", ["takeNextUnused"]], [zh.shortcuts.items.accountTakeNext, ["takeNextUnused"]],
    ["按清单", ["selectByList"]], ["批量选中", ["selectByList"]], [zh.accounts.selectByList.title, ["selectByList"]],
    ["标为已用", ["markUsed", "takeNextUnused"]], [zh.accounts.used.mark, ["markUsed"]], [zh.accounts.used.unmark, ["unmarkUsed"]],
  ];
  for (const [q, ids] of cases) {
    const ids2 = found(q);
    for (const id of ids) assert.ok(ids2.includes(id), `搜「${q}」应找到 ${id}：${ids2.join("、") || "没有结果"}`);
  }
});

const item = (primary, secondary = "") => ({ primary: normalizeText(primary), secondary: normalizeText(secondary) });

test("检索：规范化、拆词、打分先后", () => {
  assert.equal(normalizeText("  Ｑｕｉｃｋ　  Proxy\t池 "), "quick proxy 池");
  assert.equal(normalizeText("ＡＢＣ＠ＥＸＡＭＰＬＥ．ＣＯＭ"), "abc@example.com");
  assert.deepEqual(splitQuery("  Local   API local  "), ["local", "api"]);
  assert.deepEqual(splitQuery(""), []);
  assert.equal(splitQuery("a b c d e f g h i j k").length, 8);
  assert.equal(splitQuery("x".repeat(300))[0].length, 100);
  const exact = item("代理池"), start = item("代理池设置"), word = item("默认 代理"), middle = item("默认代理"), second = item("收发设置", "默认代理");
  const score = (it, q) => matchScore(it, splitQuery(q));
  assert.equal(score(exact, "代理池"), 100);
  assert.ok(score(exact, "代理池") > score(start, "代理池"));
  assert.ok(score(start, "代理") > score(word, "代理"));
  assert.ok(score(word, "代理") > score(middle, "代理"));
  assert.ok(score(middle, "代理") > score(second, "代理"), "主要文字优先于次要文字");
  assert.ok(score(second, "代理") > 0);
  assert.ok(score(item("代理池"), "代理") > 0, "中文子串也能命中");
  assert.equal(score(item("本地 API 服务"), "本地 api"), 80 + 60, "多个词各自计分");
  assert.equal(score(item("本地 API 服务"), "本地 http"), 0, "每个词都要命中");
  assert.equal(score(item("本地 API 服务", "接口 http"), "本地 http"), 80 + 30);
  assert.ok(score(item("first.last@example.com"), "last") > score(item("firstlast@example.com"), "last"), "点后面算词首");
  assert.equal(score(item("dl"), "代理"), 0, "不做拼音匹配");
  assert.equal(score(item("proxy pool"), "ppl"), 0, "不做子序列匹配");
});

test("取前几名：上限、总数、同分保持原来的先后", () => {
  const items = ["b-代理", "代理a", "代理b", "x代理", "代理", "代理c"].map(text => ({ ...item(text), text }));
  const top = topMatches(items, ["代理"], 3);
  assert.equal(top.total, 6);
  assert.deepEqual(top.items.map(it => it.text), ["代理", "代理a", "代理b"]);
  assert.deepEqual(topMatches(items, ["代理"], Infinity).items.map(it => it.text), ["代理", "代理a", "代理b", "代理c", "b-代理", "x代理"]);
  assert.deepEqual(topMatches(items, ["没有"], 3), { items: [], total: 0 });
});

const accounts = [
  { id: 1, email: "alpha.one@example.com", note: "主号", displayName: null, groupId: 1 },
  { id: 2, email: "beta.two@example.com", note: null, displayName: "Beta", groupId: 3 },
  { id: 3, email: "alphaone2@example.org", note: null, displayName: null, groupId: null },
  { id: 4, email: "lost@example.net", note: null, displayName: null, groupId: 99 },
];
const groups = [{ id: 1, name: "采购组" }, { id: 3, name: "海外仓" }, { id: 4, name: "待清理" }];

test("跳转索引与结果排列", () => {
  const index = buildJumpIndex(accounts, groups, "未分组");
  assert.deepEqual(index.groups.map(g => [g.id, g.count]), [[1, 1], [3, 1], [4, 0], [null, 2]], "指向已删除分组的邮箱算未分组");
  assert.equal(index.accounts[0].detail, "主号 · 采购组");
  assert.equal(index.accounts[3].detail, "未分组");
  const commands = [{ id: "openProxyPool", ...item("代理池", "代理 proxy") }, { id: "createGroup", ...item("新建分组", "分组 group") }];
  const input = { commands, accounts: index.accounts, groups: index.groups };
  assert.deepEqual(arrangeResults(input, "  ").sections.map(s => s.key), ["commands"], "查询为空时只列命令");
  assert.equal(arrangeResults(input, "").sections[0].items.length, 2);
  const byAt = arrangeResults(input, "ALPHA.ONE@");
  assert.deepEqual(byAt.sections.map(s => s.key), ["accounts"]);
  assert.equal(byAt.sections[0].items[0].id, 1);
  const plain = arrangeResults(input, "example");
  assert.deepEqual(plain.sections.map(s => s.key), ["accounts"]);
  const mixed = arrangeResults(input, "group");
  assert.deepEqual(mixed.sections.map(s => s.key), ["commands"]);
  assert.deepEqual(arrangeResults(input, "海外").sections.map(s => [s.key, s.items[0].id]), [["groups", 3]]);
  assert.deepEqual(arrangeResults(input, "未分组").sections.map(s => [s.key, s.items[0].id]), [["groups", null]]);
  assert.deepEqual(arrangeResults(input, "主号").sections.map(s => [s.key, s.items[0].id]), [["accounts", 1]], "备注也能找到邮箱");
  assert.deepEqual(arrangeResults(input, "采购").sections.map(s => s.key), ["groups"], "组名不会刷出组里的邮箱");
  assert.deepEqual(arrangeResults(input, "nobody@example.invalid").sections, []);
  // 有 @ 时邮箱排在前面
  const many = Array.from({ length: 30 }, (_, n) => ({ id: 100 + n, email: `user${n}@shop.example`, note: null, displayName: null, groupId: null }));
  const big = buildJumpIndex(many, [{ id: 5, name: "shop@example 组" }], "未分组");
  const arranged = arrangeResults({ commands: [{ id: "x", ...item("shop 命令") }], accounts: big.accounts, groups: big.groups }, "shop @");
  assert.deepEqual(arranged.sections.map(s => s.key), ["accounts", "groups"]);
  assert.equal(arranged.sections[0].items.length, 8);
  assert.equal(arranged.moreAccounts, 22);
  const noAt = arrangeResults({ commands: [{ id: "x", ...item("shop 命令") }], accounts: big.accounts, groups: big.groups }, "shop");
  assert.deepEqual(noAt.sections.map(s => s.key), ["commands", "groups", "accounts"]);
  assert.equal(noAt.moreGroups, 0);
  // 分组最多列 5 个，多出来的也要说还有几个
  const manyGroups = buildJumpIndex([], Array.from({ length: 9 }, (_, n) => ({ id: n + 1, name: "华东仓 " + n })), "未分组");
  const grouped = arrangeResults({ commands: [], accounts: manyGroups.accounts, groups: manyGroups.groups }, "华东");
  assert.equal(grouped.sections[0].items.length, 5);
  assert.equal(grouped.moreGroups, 4);
  assert.equal(grouped.moreAccounts, 0);
  assert.deepEqual(arrangeResults(input, "").moreGroups, 0);
});

test("别名跳转：收信邮箱、排序、数量上限", () => {
  const aliases = [
    { address: "team-1@forward.example.net", accountId: 1, note: "转发来的" },
    { address: "*@catchall.example", accountId: 2, note: null },
    { address: "gone@example.org", accountId: 404, note: null },
    ...Array.from({ length: 9 }, (_, n) => ({ address: `shop${n}@alias.example`, accountId: 1, note: null })),
  ];
  const index = buildJumpIndex(accounts, groups, "未分组", aliases);
  assert.equal(index.aliases.length, 11, "收信邮箱已不在的别名不列");
  const team = index.aliases[0];
  assert.deepEqual([team.kind, team.id, team.label, team.address, team.detail], ["alias", 1, "team-1@forward.example.net", "team-1@forward.example.net", "转发来的 · → alpha.one@example.com"]);
  const input = { commands: [{ id: "openAliases", ...item("别名簿", "别名 alias") }], accounts: index.accounts, groups: index.groups, aliases: index.aliases };
  // 有 @ 时依次是邮箱、别名、分组、命令
  assert.deepEqual(arrangeResults(input, "team-").sections.map(s => [s.key, s.items[0].label ?? s.items[0].id]), [["aliases", "team-1@forward.example.net"]]);
  const withAt = arrangeResults(input, "example @");
  assert.deepEqual(withAt.sections.map(s => s.key), ["accounts", "aliases"]);
  // 没有 @ 时别名排最后
  assert.deepEqual(arrangeResults(input, "alias").sections.map(s => s.key), ["commands", "aliases"]);
  // 备注和收信邮箱也能找到别名，但收信邮箱只算次要文字
  assert.deepEqual(arrangeResults(input, "转发来的").sections.map(s => [s.key, s.items[0].label]), [["aliases", "team-1@forward.example.net"]]);
  const many = arrangeResults(input, "shop");
  assert.equal(many.sections.find(s => s.key === "aliases").items.length, ALIAS_LIMIT);
  assert.equal(many.moreAliases, 9 - ALIAS_LIMIT);
  assert.equal(arrangeResults(input, "").moreAliases, 0);
  // 不传别名时和原来一样
  assert.deepEqual(buildJumpIndex(accounts, groups, "未分组").aliases, []);
});

test("性能：两万个邮箱建索引和反复查询都够快", () => {
  const domains = ["example.com", "example.org", "mail.example.net", "shop.example"];
  const many = Array.from({ length: 20000 }, (_, n) => ({
    id: n + 1, email: `user.${n.toString(36)}${n % 7}@${domains[n % 4]}`, note: n % 5 ? null : "备注" + n, displayName: null, groupId: n % 3 ? n % 3 : null,
  }));
  let started = performance.now();
  const index = buildJumpIndex(many, groups, "未分组");
  const built = performance.now() - started;
  assert.ok(built < 300, "建索引用了 " + built.toFixed(1) + " 毫秒");
  const commands = Array.from({ length: 30 }, (_, n) => ({ id: "c" + n, ...item("命令" + n, "keyword" + n) }));
  const queries = ["user", "example.org", "USER.A", "备注1", "shop", "@example", "zzz", "user 3@", "代理", "mail example"];
  started = performance.now();
  for (let n = 0; n < 500; n++) arrangeResults({ commands, accounts: index.accounts, groups: index.groups }, queries[n % queries.length] + (n % 3 ? "" : n));
  const spent = performance.now() - started;
  assert.ok(spent < 1500, "500 次查询用了 " + spent.toFixed(1) + " 毫秒");
});
