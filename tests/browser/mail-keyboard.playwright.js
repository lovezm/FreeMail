// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号。
// 覆盖：R 收取当前邮箱；J、K、方向键在邮件列表里移动并直接打开（按住不放只挪焦点，松开后才打开停下的那封、只读一次正文），
// 焦点不在列表时从正在读的那封接着走；走过页尾翻到下一页并打开第一封、走过页首翻回上一页并打开最后一封，
// 按住不放时到页尾停住，本页有勾选时不翻页并提示；
// U 标为已读或未读（勾了多封时一起变；焦点在阅读窗格里时作用于正在读的那封，标回未读后不会又被自动标成已读；
// 勾了别的邮件、焦点停在列表容器上时作用于勾选的那几封，这是 macOS 上点复选框以后的情形）；C 复制验证码、没有验证码时的提示；
// Shift+C 复制当前范围最新的验证码（按 C 复制过的同样算复制过、提示之前复制过；只看当前文件夹、已发送改查来信、尊重搜索条件；
// 较早的验证码提醒核对并给收取按钮、点了收一轮来信（看着已发送时也收收件箱和垃圾箱）；没找到时说明只看最新 20 封带验证码或验证链接的邮件、给收取按钮；
// 复制过的标签变淡；没有选中邮件时按 C 提示按 Shift+C；在侧栏点了邮箱以后直接按也行；命令面板、工具条按钮；搜索框里不触发）；
// Delete 和 Backspace 仅本地删除（先确认、默认焦点在取消、确认框开着时再按不重复弹、取消后焦点回到这一行、删完焦点落到原位置的下一封、
// 勾了两封时列两封；删完以后列表没刷新出来、焦点去了搜索框，刷新好了也不抢回来）；焦点在侧栏的按钮上按 Delete 不删邮件；
// 删掉正在读的那封以后接着打开下一封（键盘删、右键删，删的是本页最后一封时往上找）；
// 点开一封会顺带勾上它，按 J 换一封读以后顺带的勾选清掉：一路按 J 走过页尾照样翻页，焦点离开列表（页面上、正文框架里）时
// U、Delete 作用于正在读的那封，主动勾的勾选照旧留着；
// 焦点在 HTML 正文的框架里时 J、K、U、Delete 照样起作用，⌘A / Ctrl+A 仍归正文，合成的按键不算；
// 在搜索框和侧栏搜索框里打字不触发、组字时不触发、右键菜单和窗口开着时不触发；/ 聚焦邮件搜索框；? 打开快捷键说明；
// R 在空分组里和正在收取时的提示。
// 启动 pnpm dev 后，在项目根目录运行（脚本会自己刷新页面，从空的模拟数据开始）：
//   npx --package @playwright/cli playwright-cli -s=mail-keyboard open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=mail-keyboard run-code --filename=tests/browser/mail-keyboard.playwright.js
//   npx --package @playwright/cli playwright-cli -s=mail-keyboard close
async (p) => {
  const assert = (ok, message) => { if (!ok) throw Error(message); };
  const guard = async () => {
    assert(["localhost", "127.0.0.1"].includes(new URL(p.url()).hostname), "仅限本地开发预览");
    await p.getByText("预览模式：", { exact: false }).waitFor();
    assert(await p.evaluate(() => !("__TAURI_INTERNALS__" in window)), "禁止在真实桌面邮箱运行");
  };
  const origin = new URL(p.url()).origin;
  const call = (name, ...args) => p.evaluate(async ([name, args]) => {
    const { api } = await import("/src/ipc/index.ts");
    return api[name](...args);
  }, [name, args]);
  // 反复查到条件成立为止。这里的 waitForFunction 不等异步的判断函数出结果，所以自己轮询
  const until = async (check, what, timeout = 15000) => {
    for (const end = Date.now() + timeout; ;) {
      const value = await check();
      if (value) return value;
      assert(Date.now() < end, "等待超时：" + what);
      await p.waitForTimeout(100);
    }
  };
  const focusedMail = () => p.evaluate(() => {
    const id = document.activeElement?.getAttribute("data-mail-id");
    return id === null || id === undefined ? null : Number(id);
  });
  const focusIs = (id, what) => until(async () => (await focusedMail()) === id, what + "：焦点应在邮件 " + id, 3000);
  const button = id => p.locator('button[data-mail-id="' + id + '"]');
  const rowOf = id => p.locator('li[data-mail-row="' + id + '"]');
  const pageIds = () => p.locator("button[data-mail-id]").evaluateAll(els => els.map(el => Number(el.dataset.mailId)));
  const toBody = () => p.evaluate(() => { if (document.activeElement instanceof HTMLElement) document.activeElement.blur(); });
  const alert = p.getByRole("alertdialog");
  const toast = text => p.locator("[data-sonner-toast]").filter({ hasText: text }).first().waitFor();
  const jobId = async () => (await call("receiveStatus"))?.id ?? null;
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("R 收取当前邮箱");
  await p.goto(origin + "/?fail=0");
  await guard();
  // 剪贴板换成记录，不碰系统剪贴板
  await p.evaluate(() => {
    window.__copied = [];
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (text) => { window.__copied.push(text); } } });
  });
  await p.locator("[data-account-id]").first().waitFor();
  const visible = await p.locator("[data-account-id]").evaluateAll(els => els.map(el => Number(el.dataset.accountId)));
  const owner = (await call("accountList")).find(a => visible.includes(a.id) && a.state !== "error" && a.state !== "auth_required");
  assert(owner, "模拟数据里没有可用的账号");
  await p.locator('[data-account-id="' + owner.id + '"]').click();
  assert(await p.getByRole("button", { name: "收取邮件", exact: true }).getAttribute("aria-keyshortcuts") === "R", "收取按钮应写明快捷键");
  const before = await jobId();
  await p.keyboard.press("r");
  const job = await until(async () => {
    const current = await call("receiveStatus");
    return current && current.id !== before && !current.running ? current : null;
  }, "收取结束");
  assert(job.total === 1, "R 只收当前选中的邮箱：" + job.total);
  await p.getByText("收信结束", { exact: true }).waitFor();
  await p.locator("button[data-mail-id]").first().waitFor();

  at("列表导航与打开");
  const ids = await pageIds();
  assert(ids.length === 50, "第一页应有 50 封：" + ids.length);
  const subjectOf = id => button(id).locator("span.block").first().innerText();
  const heading = () => p.locator("article h2").innerText().catch(() => "");
  // 阅读窗格打开的是这一封：这一行标出来、正文标题对上
  const opened = async (id, what) => {
    const subject = await subjectOf(id);
    await until(async () => await button(id).getAttribute("aria-pressed") === "true" && await heading() === subject, what + "：应打开邮件 " + id, 5000);
  };
  const pageText = text => p.locator("footer").getByText(text, { exact: true });
  await p.locator("main").click({ position: { x: 40, y: 200 } });
  await toBody();
  await p.keyboard.press("j");
  await focusIs(ids[0], "按 j 从第一封开始");
  await opened(ids[0], "按 j 直接打开");
  await p.keyboard.press("j");
  await focusIs(ids[1], "再按 j");
  await opened(ids[1], "再按 j 打开下一封");
  await p.keyboard.press("k");
  await focusIs(ids[0], "按 k");
  await opened(ids[0], "按 k 打开上一封");
  await p.keyboard.press("ArrowDown");
  await focusIs(ids[1], "邮件列表里按方向键");
  await opened(ids[1], "方向键同样直接打开");
  await p.keyboard.press("Enter");
  await opened(ids[1], "回车打开这封");
  await p.locator("article h2").click();
  await toBody();
  await p.keyboard.press("j");
  await focusIs(ids[2], "焦点不在列表时从正在读的那封往下走");
  await opened(ids[2], "焦点不在列表时也直接打开");

  // 按住不放：焦点跟着走，阅读窗格先不变；松开以后只打开停下的那封，正文只读一次
  await p.evaluate(async () => {
    const { api } = await import("/src/ipc/index.ts");
    window.__contentCalls = [];
    window.__realMailContent ??= api.mailContent;
    api.mailContent = (id) => { window.__contentCalls.push(id); return window.__realMailContent(id); };
  });
  await p.evaluate(() => { for (let n = 0; n < 5; n++) document.activeElement.dispatchEvent(new KeyboardEvent("keydown", { key: "j", repeat: true, bubbles: true, cancelable: true })); });
  assert(await focusedMail() === ids[7], "按住时焦点跟着走：" + await focusedMail());
  assert(await button(ids[2]).getAttribute("aria-pressed") === "true" && await button(ids[7]).getAttribute("aria-pressed") === "false", "按住时阅读窗格先不换");
  await p.waitForTimeout(400);
  await opened(ids[7], "松开以后打开停下的那封");
  const contentCalls = await p.evaluate(() => window.__contentCalls);
  assert(contentCalls.length === 1 && contentCalls[0] === ids[7], "连按翻过的不读正文，只读停下的那封：" + contentCalls.join("、"));
  await p.evaluate(async () => { const { api } = await import("/src/ipc/index.ts"); api.mailContent = window.__realMailContent; });

  // 走到本页最后一封：按住不放时到页尾停住；本页有勾选时不翻页
  const last = ids[ids.length - 1];
  await button(last).focus();
  await p.keyboard.press("Enter");
  await opened(last, "打开本页最后一封");
  await p.evaluate(() => document.activeElement.dispatchEvent(new KeyboardEvent("keydown", { key: "j", repeat: true, bubbles: true, cancelable: true })));
  await p.waitForTimeout(300);
  await pageText("1 / 2").waitFor();
  assert(await focusedMail() === last, "按住不放时停在页尾");
  await rowOf(ids[3]).locator("input[type=checkbox]").check();
  await button(last).focus();
  await p.keyboard.press("j");
  await toast("本页勾选了邮件，翻页会清掉勾选");
  await p.waitForTimeout(300);
  await pageText("1 / 2").waitFor();
  assert(await rowOf(ids[3]).locator("input[type=checkbox]").isChecked(), "勾选还在");
  await p.getByRole("button", { name: "清除选择" }).click();

  // 走过页尾：翻到第 2 页，打开第一封并把焦点放过去；走过页首：翻回第 1 页，打开最后一封
  const second = (await call("mailList", { kind: "accounts", ids: [owner.id] }, "all", 50, 50)).items;
  assert(second.length > 0, "第 2 页应有邮件");
  await button(last).focus();
  await p.keyboard.press("j");
  await pageText("2 / 2").waitFor();
  await focusIs(second[0].id, "翻到下一页以后焦点在第一封");
  await opened(second[0].id, "翻到下一页以后打开第一封");
  await p.keyboard.press("k");
  await pageText("1 / 2").waitFor();
  await focusIs(last, "翻回上一页以后焦点在最后一封");
  await opened(last, "翻回上一页以后打开最后一封");
  // 点开一封再一路按 J：点开时顺带勾上的那一封跟着换掉，不挡翻页
  const nearEnd = ids[ids.length - 2];
  await button(nearEnd).click();
  await opened(nearEnd, "点开倒数第二封");
  assert(await rowOf(nearEnd).locator("input[type=checkbox]").isChecked(), "点开会顺带勾上它（原有行为）");
  await p.keyboard.press("j");
  await opened(last, "按 j 打开最后一封");
  assert(!(await rowOf(nearEnd).locator("input[type=checkbox]").isChecked()), "换一封读以后，点开时顺带的勾选清掉");
  await p.keyboard.press("j");
  await pageText("2 / 2").waitFor();
  await opened(second[0].id, "点开一封再一路按 j 走过页尾也翻页");
  await p.keyboard.press("k");
  await pageText("1 / 2").waitFor();
  await opened(last, "翻回上一页");
  // 直接点开最后一封再按 J：顺带勾上的就是它自己，同样翻页
  await button(last).click();
  await opened(last, "点开最后一封");
  assert(await rowOf(last).locator("input[type=checkbox]").isChecked(), "点开会顺带勾上最后一封");
  await p.keyboard.press("j");
  await pageText("2 / 2").waitFor();
  await opened(second[0].id, "点开最后一封再按 j 翻到下一页");
  await p.keyboard.press("k");
  await pageText("1 / 2").waitFor();
  await opened(last, "再翻回上一页");
  // 键盘翻到的这封停留够了才标已读：等它定下来，后面挑未读邮件时不受影响
  await p.waitForTimeout(1300);

  at("U 与 C");
  const page = await call("mailList", { kind: "accounts", ids: [owner.id] }, "all", 0, 50);
  const seenOf = async id => (await call("mailList", { kind: "accounts", ids: [owner.id] }, "all", 0, 50)).items.find(r => r.id === id).seen;
  const unread = page.items.filter(r => !r.seen && r.id !== last);
  assert(unread.length >= 2, "要两封未读邮件");
  const [u1, u2] = unread;
  await button(u1.id).focus();
  await p.keyboard.press("u");
  await until(async () => await seenOf(u1.id) === true, "按 u 标为已读");
  await rowOf(u1.id).locator('[aria-label="已读"]').waitFor();
  await p.keyboard.press("u");
  await until(async () => await seenOf(u1.id) === false, "再按 u 标回未读");
  await rowOf(u1.id).locator('[aria-label="未读"]').waitFor();
  await rowOf(u1.id).locator("input[type=checkbox]").check();
  await rowOf(u2.id).locator("input[type=checkbox]").check();
  await button(u2.id).focus();
  await p.keyboard.press("u");
  await until(async () => await seenOf(u1.id) === true && await seenOf(u2.id) === true, "勾了两封时一起标为已读");
  await p.keyboard.press("u");
  await until(async () => await seenOf(u1.id) === false && await seenOf(u2.id) === false, "勾了两封时一起标回未读");
  await p.getByRole("button", { name: "清除选择" }).click();
  const withCode = page.items.find(r => r.code);
  const noCode = page.items.find(r => !r.code);
  assert(withCode && noCode, "要一封有验证码、一封没有的");
  await button(withCode.id).focus();
  await p.keyboard.press("c");
  await until(() => p.evaluate((code) => window.__copied.at(-1) === code, withCode.code), "按 c 复制验证码");
  await toast("已复制验证码 " + withCode.code);
  await button(noCode.id).focus();
  await p.keyboard.press("c");
  await toast("这封邮件里没有认出验证码");
  results.code = withCode.code;

  at("Shift+C 复制最新验证码");
  // 预期值按同样的条件直接查：当前范围、当前文件夹（已发送改查来信）、叠加验证码筛选的最新 20 封里第一封有验证码的
  const noQuery = { text: "", addresses: [], unread: false, since: null, verification: true, attachments: false };
  const latestIn = async (folder, text = "") => (await call("mailList", { kind: "accounts", ids: [owner.id] }, folder, 0, 20, null, { ...noQuery, text })).items.find(r => r.code);
  const copiedCount = () => p.evaluate(() => window.__copied.length);
  const lastCopied = () => p.evaluate(() => window.__copied.at(-1));
  const codeToast = text => p.locator("[data-sonner-toast]").filter({ has: p.locator("[data-code-toast]") }).filter({ hasText: text }).first();
  // 记下每次开始收取的参数：提示里的「收取」收的是哪些文件夹
  await p.evaluate(async () => {
    const { api } = await import("/src/ipc/index.ts");
    window.__starts = [];
    const start = api.receiveStart;
    api.receiveStart = (...args) => { window.__starts.push(args); return start(...args); };
  });
  const lastStart = () => p.evaluate(() => window.__starts.at(-1) ?? null);
  // 鼠标停在提示上时提示不会消失，叠起来的几条还会盖住文件夹按钮。点了提示里的按钮、那条提示随即收起时，
  // 提示区收不到"鼠标离开"，也会一直停着：先在剩下的提示上划过一下再挪开，等提示都收起
  const settleToasts = async () => {
    const left = p.locator("[data-sonner-toast]").first();
    if (await left.count()) await left.hover({ force: true }).catch(() => {});
    await p.mouse.move(700, 500);
    await until(async () => await p.locator("[data-sonner-toast]").count() === 0, "提示都收起");
  };
  // 点提示里的「收取」，等这一轮收完，交回开始收取的参数
  const receiveFromToast = async (toastLocator, what) => {
    const from = await jobId();
    const starts = await p.evaluate(() => window.__starts.length);
    await toastLocator.getByRole("button", { name: "收取", exact: true }).click();
    const job = await until(async () => { const s = await call("receiveStatus"); return s && s.id !== from && !s.running ? s : null; }, what);
    assert(await p.evaluate(() => window.__starts.length) === starts + 1, what + "：只开始了一次收取");
    return { job, args: await lastStart() };
  };
  const latestAll = await latestIn("all");
  assert(latestAll && latestAll.id === withCode.id, "第一页最新的验证码就是刚才按 C 复制的那封");
  let copies = await copiedCount();
  await toBody();
  await p.keyboard.press("Shift+C");
  await until(async () => await copiedCount() === copies + 1, "Shift+C 写了剪贴板");
  assert(await lastCopied() === latestAll.code, "复制到最新的验证码");
  // 按 C 复制过的也记着：提示同一封、给收取按钮
  const repeatToast = codeToast("这封之前复制过，新邮件可能还没收到");
  await repeatToast.waitFor();
  const repeatText = await repeatToast.innerText();
  assert(repeatText.includes("已复制验证码 " + latestAll.code) && repeatText.includes("来自 " + owner.email + " · "), "提示里写验证码和来自哪个邮箱：" + repeatText);
  assert(!repeatText.includes("这是较早的验证码"), "复制过的只提醒复制过");
  assert(await repeatToast.getByRole("button", { name: "收取", exact: true }).count() === 1, "复制过的给收取按钮");
  assert(await rowOf(latestAll.id).locator("button[data-mail-code]").getAttribute("data-copied") === "true", "按 C 复制过的标签已经变淡");

  // 垃圾箱里：没有选中邮件时按 C 告诉人按哪个键；Shift+C 只看当前文件夹
  await p.getByRole("group", { name: "邮件文件夹" }).getByRole("button", { name: "垃圾箱", exact: true }).click();
  await p.locator("button[data-mail-id]").first().waitFor();
  const onMac = await p.evaluate(() => /Mac OS X|Macintosh/.test(navigator.userAgent));
  await toBody();
  await p.keyboard.press("c");
  await toast("没有选中邮件，按 " + (onMac ? "⇧C" : "Shift+C") + " 复制最新验证码");
  const latestJunk = await latestIn("junk");
  assert(latestJunk && latestJunk.id !== latestAll.id, "垃圾箱里另有一封验证码邮件");
  const junkChip = rowOf(latestJunk.id).locator("button[data-mail-code]");
  assert(await junkChip.getAttribute("data-copied") === null && await junkChip.getAttribute("title") === "复制验证码", "还没复制过");
  copies = await copiedCount();
  await p.keyboard.press("Shift+C");
  await until(async () => await copiedCount() === copies + 1 && await lastCopied() === latestJunk.code, "复制垃圾箱里最新的验证码");
  const staleToast = codeToast("这是较早的验证码，请核对");
  await staleToast.waitFor();
  assert((await staleToast.innerText()).includes("已复制验证码 " + latestJunk.code), "示例邮件都是几小时前的，提醒核对");
  assert(/小时前|天前/.test(await staleToast.innerText()), "写收到多久了");
  await until(async () => await junkChip.getAttribute("data-copied") === "true", "复制过的标签变淡");
  assert(await junkChip.getAttribute("title") === "已复制过", "悬停提示写已复制过");
  assert(await junkChip.getAttribute("aria-label") === "复制验证码 " + latestJunk.code + "（已复制过）", "读屏也说已复制过");
  copies = await copiedCount();
  await p.keyboard.press("Shift+C");
  await until(async () => await copiedCount() === copies + 1, "再按一次照样复制");
  const again = codeToast("这封之前复制过");
  await again.waitFor();
  assert(await p.locator("[data-sonner-toast]").filter({ has: p.locator("[data-code-toast]") }).count() === 1, "连按时替换上一条提示，不叠加");
  // 提示里的收取按钮：收当前范围的来信
  const fromToast = await receiveFromToast(again, "提示里点收取以后收完一轮");
  assert(fromToast.job.total === 1, "收的是当前范围：" + fromToast.job.total);
  assert(JSON.stringify(fromToast.args) === JSON.stringify([{ kind: "accounts", ids: [owner.id] }, "incoming", "sync"]), "增量收来信：" + JSON.stringify(fromToast.args));

  // 搜索结果里没有验证码：提示最近没有，剪贴板不动
  await p.getByRole("group", { name: "邮件文件夹" }).getByRole("button", { name: "全部邮件", exact: true }).click();
  const searchInput = p.getByRole("searchbox", { name: "搜索邮件" });
  await searchInput.fill("周报");
  await searchInput.press("Enter");
  await until(async () => (await pageIds()).length > 0 && (await p.locator("li[data-mail-row] button[data-mail-code]").count()) === 0, "搜出来的都是周报");
  assert(!(await latestIn("all", "周报")), "周报里没有验证码");
  copies = await copiedCount();
  await toBody();
  await p.keyboard.press("Shift+C");
  await toast("没有找到验证码");
  const noneToast = p.locator("[data-sonner-toast]").filter({ hasText: "没有找到验证码" }).first();
  assert((await noneToast.innerText()).includes("只看当前范围最新的 20 封带验证码或验证链接的邮件"), "说明只看最新 20 封带验证码或验证链接的邮件：" + await noneToast.innerText());
  assert(await noneToast.getByRole("button", { name: "收取", exact: true }).count() === 1, "没找到时给收取按钮");
  await p.waitForTimeout(300);
  assert(await copiedCount() === copies, "没有验证码时不写剪贴板");
  await searchInput.focus();
  await p.keyboard.press("Escape");
  await until(async () => await searchInput.inputValue() === "", "清除搜索");

  // 已发送里不识别验证码：改查来信；提示里的收取也收来信，不像 R 那样只收已发送
  await settleToasts();
  await p.getByRole("group", { name: "邮件文件夹" }).getByRole("button", { name: "已发送", exact: true }).click();
  await toBody();
  copies = await copiedCount();
  await p.keyboard.press("Shift+C");
  await until(async () => await copiedCount() === copies + 1 && await lastCopied() === latestAll.code, "已发送里照样复制来信里最新的验证码");
  const sentToast = codeToast("这封之前复制过");
  await sentToast.waitFor();
  const fromSent = await receiveFromToast(sentToast, "已发送里点提示的收取以后收完一轮");
  assert(fromSent.args[1] === "incoming", "已发送里点提示的收取，收的是收件箱和垃圾箱：" + JSON.stringify(fromSent.args));
  await settleToasts();
  await p.getByRole("group", { name: "邮件文件夹" }).getByRole("button", { name: "全部邮件", exact: true }).click();
  await p.locator("button[data-mail-id]").first().waitFor();

  // 在侧栏点了邮箱以后不挪焦点，直接按 Shift+C
  await p.locator('[data-account-id="' + owner.id + '"]').click();
  assert(await p.evaluate(() => document.activeElement?.closest("[data-shortcut-area]")?.getAttribute("data-shortcut-area")) === "sidebar", "焦点在侧栏");
  copies = await copiedCount();
  await p.keyboard.press("Shift+C");
  await until(async () => await copiedCount() === copies + 1 && await lastCopied() === latestAll.code, "侧栏里按 Shift+C 照样复制");

  // 命令面板：选中后当下就复制，面板关掉
  copies = await copiedCount();
  await toBody();
  await p.keyboard.press("ControlOrMeta+k");
  const latestPalette = p.locator("[data-command-palette]");
  await latestPalette.waitFor();
  await latestPalette.getByRole("combobox").fill("最新验证码");
  await until(async () => await latestPalette.locator('[data-command="copyLatestCode"]').count() > 0, "面板里找到复制最新验证码");
  assert(await latestPalette.locator('[data-command="copyLatestCode"]').getAttribute("aria-keyshortcuts") === "Shift+C", "面板里写明快捷键");
  await p.keyboard.press("Enter");
  await latestPalette.waitFor({ state: "detached" });
  await until(async () => await copiedCount() === copies + 1 && await lastCopied() === latestAll.code, "从命令面板复制");

  // 工具条按钮
  const latestButton = p.locator("[data-copy-latest-code]");
  assert(await latestButton.getAttribute("aria-label") === "复制最新验证码", "按钮有名字");
  assert(await latestButton.getAttribute("title") === "复制最新验证码（" + (onMac ? "⇧C" : "Shift+C") + "）", "悬停提示按平台写按键");
  assert(await latestButton.getAttribute("aria-keyshortcuts") === "Shift+C");
  copies = await copiedCount();
  await latestButton.click();
  await until(async () => await copiedCount() === copies + 1 && await lastCopied() === latestAll.code, "点工具条按钮复制");

  // 搜索框里按 Shift+C 是打大写字母
  copies = await copiedCount();
  await searchInput.click();
  await p.keyboard.press("Shift+C");
  assert(await searchInput.inputValue() === "C", "字母打进搜索框：" + await searchInput.inputValue());
  await p.waitForTimeout(300);
  assert(await copiedCount() === copies, "搜索框里不复制");
  await p.keyboard.press("Escape");
  await until(async () => await searchInput.inputValue() === "", "清空搜索框");
  assert((await p.locator("[data-mail-list]").getAttribute("aria-keyshortcuts")).split(" ").includes("Shift+C"), "列表上写明 Shift+C");
  results.latestCode = latestAll.code;

  at("阅读窗格里按 U");
  // 打开一封本来就是已读的邮件，焦点放到阅读窗格的按钮上：U 作用于正在读的那封，标回未读以后不会又被自动标成已读
  const read = (await call("mailList", { kind: "accounts", ids: [owner.id] }, "all", 0, 50)).items.find(r => r.seen && r.id !== last);
  assert(read, "要一封已读邮件");
  await button(read.id).click();
  await until(async () => await button(read.id).getAttribute("aria-pressed") === "true", "打开这封已读邮件");
  const plain = p.locator("article").getByRole("button", { name: "纯文本", exact: true });
  await until(() => plain.isEnabled(), "正文显示出来");
  await plain.focus();
  await p.keyboard.press("u");
  await until(async () => await seenOf(read.id) === false, "阅读窗格里按 u 标为未读");
  await p.waitForTimeout(800);
  assert(await seenOf(read.id) === false, "标回未读以后不应又被自动标成已读");
  await p.keyboard.press("u");
  await until(async () => await seenOf(read.id) === true, "再按 u 标回已读");

  at("勾选以后焦点停在列表容器上");
  // macOS 上点复选框不给它焦点，焦点停在列表容器上：U 作用于勾选的那几封，不落到正在读的那封上
  await p.getByRole("button", { name: "清除选择" }).click();
  await rowOf(u1.id).locator("input[type=checkbox]").check();
  await rowOf(u2.id).locator("input[type=checkbox]").check();
  await p.locator("[data-mail-list]").focus();
  assert(await p.evaluate(() => document.activeElement?.hasAttribute("data-mail-list")), "焦点应在列表容器上");
  await p.keyboard.press("u");
  await until(async () => await seenOf(u1.id) === true && await seenOf(u2.id) === true, "按 u 应把勾选的两封标为已读");
  assert(await seenOf(read.id) === true, "正在读的那封不应被改");
  await p.keyboard.press("u");
  await until(async () => await seenOf(u1.id) === false && await seenOf(u2.id) === false, "再按 u 把勾选的两封标回未读");
  await p.getByRole("button", { name: "清除选择" }).click();

  at("Delete 与 Backspace");
  const total = async () => (await call("mailList", { kind: "accounts", ids: [owner.id] }, "all", 0, 1)).total;
  const startTotal = await total();
  const now = await pageIds();
  const victim = now[3], next = now[4];
  await button(victim).focus();
  await p.keyboard.press("Delete");
  await alert.waitFor();
  assert((await alert.getByRole("heading").innerText()) === "仅从本机删除这封邮件？", "确认框的标题");
  assert(await alert.getByRole("list", { name: "即将删除的邮件" }).locator("li").count() === 1, "只列出这一封");
  await until(async () => await p.evaluate(() => document.activeElement?.textContent === "取消"), "默认焦点在取消上", 3000);
  await p.keyboard.press("Delete");
  await p.waitForTimeout(200);
  assert(await p.getByRole("alertdialog").count() === 1, "确认框开着时再按 Delete 不再弹一个");
  await p.keyboard.press("Escape");
  await alert.waitFor({ state: "detached" });
  await focusIs(victim, "取消以后焦点回到这一行");
  assert(await total() === startTotal, "取消不删");
  await p.keyboard.press("Backspace");
  await alert.waitFor();
  await p.keyboard.press("Tab");
  await until(async () => await p.evaluate(() => (document.activeElement?.textContent ?? "").startsWith("确认仅本地删除")), "Tab 移到确认按钮", 3000);
  await p.keyboard.press("Enter");
  await rowOf(victim).waitFor({ state: "detached" });
  await focusIs(next, "删完以后焦点落到原位置的下一封");
  assert(await total() === startTotal - 1, "应删掉一封");
  await rowOf(now[6]).locator("input[type=checkbox]").check();
  await rowOf(now[7]).locator("input[type=checkbox]").check();
  await button(now[7]).focus();
  await p.keyboard.press("Delete");
  await alert.waitFor();
  assert((await alert.getByRole("heading").innerText()) === "仅从本机删除选中的 2 封邮件？", "勾了两封时作用于两封");
  assert(await alert.getByRole("list", { name: "即将删除的邮件" }).locator("li").count() === 2, "列出两封");
  await alert.getByRole("button", { name: "取消" }).click();
  await alert.waitFor({ state: "detached" });
  await p.getByRole("button", { name: "清除选择" }).click();
  // 删完以后那次列表刷新失败：焦点留在页面上，之后点进搜索框，列表再刷新好了也不把焦点抢回列表
  const later = await pageIds();
  await p.evaluate(async () => {
    const { api } = await import("/src/ipc/index.ts");
    const list = api.mailList;
    api.mailList = (...args) => { api.mailList = list; return Promise.reject(Error("模拟的列表刷新失败")); };
  });
  await button(later[2]).focus();
  await p.keyboard.press("Delete");
  await alert.waitFor();
  await alert.getByRole("button", { name: /^确认仅本地删除/ }).click();
  await p.getByText("模拟的列表刷新失败", { exact: false }).first().waitFor();
  const searchField = p.getByRole("searchbox", { name: "搜索邮件" });
  const refreshFrom = await jobId();
  await p.getByRole("button", { name: "收取邮件", exact: true }).click();
  await searchField.focus();
  await until(async () => { const s = await call("receiveStatus"); return s && s.id !== refreshFrom && !s.running; }, "收取结束");
  await button(later[3]).waitFor();
  await p.waitForTimeout(400);
  assert(await p.evaluate(() => document.activeElement?.getAttribute("aria-label")) === "搜索邮件", "列表刷新好以后焦点不应被抢回列表");

  at("删掉正在读的那封以后接着看");
  // 键盘删：点开一封，焦点移出列表，按 Delete 确认；下一封被打开，焦点也落在它上面
  const clearMarks = async () => { const clear = p.getByRole("button", { name: "清除选择" }); if (await clear.count()) await clear.click(); };
  const rows = await pageIds();
  await button(rows[5]).click();
  await opened(rows[5], "点开一封");
  await toBody();
  await p.keyboard.press("Delete");
  await alert.waitFor();
  assert((await alert.getByRole("heading").innerText()) === "仅从本机删除这封邮件？", "删的是正在读的这封");
  await alert.getByRole("button", { name: /^确认仅本地删除/ }).click();
  await rowOf(rows[5]).waitFor({ state: "detached" });
  await opened(rows[6], "键盘删掉正在读的那封以后打开下一封");
  await focusIs(rows[6], "焦点也落到下一封");
  // 右键删正在读的那封：同样接着打开下一封
  await clearMarks();
  await button(rows[8]).click();
  await opened(rows[8], "点开另一封");
  await button(rows[8]).click({ button: "right" });
  await p.getByRole("menu").waitFor();
  await p.getByRole("menuitem", { name: "仅本地删除右键这封邮件" }).click();
  await alert.waitFor();
  await alert.getByRole("button", { name: /^确认仅本地删除/ }).click();
  await rowOf(rows[8]).waitFor({ state: "detached" });
  await opened(rows[9], "右键删掉正在读的那封以后打开下一封");
  // 删的是本页最后一封：往上找
  await clearMarks();
  const tail = await pageIds();
  const [beforeLast, lastNow] = tail.slice(-2);
  await button(lastNow).click();
  await opened(lastNow, "点开本页最后一封");
  await toBody();
  await p.keyboard.press("Delete");
  await alert.waitFor();
  await alert.getByRole("button", { name: /^确认仅本地删除/ }).click();
  await rowOf(lastNow).waitFor({ state: "detached" });
  await opened(beforeLast, "删掉本页最后一封以后往上找");
  await clearMarks();

  at("正文里按键");
  // 点一下正文里的一段字，焦点进到正文框架里。正文框架不准脚本，位置从主页面算好以后用鼠标点
  const clickBody = async () => {
    const point = await until(() => p.evaluate(() => {
      const box = document.querySelector('iframe[title="邮件 HTML 正文"]');
      const line = [...(box?.contentDocument?.querySelectorAll("p") ?? [])].find(el => el.textContent.includes("这是一封浏览器预览使用的示例邮件"));
      if (!line) return null;
      const outer = box.getBoundingClientRect(), inner = line.getBoundingClientRect();
      return { x: outer.left + inner.left + 6, y: outer.top + inner.top + inner.height / 2 };
    }), "正文显示出来", 5000);
    await p.mouse.click(point.x, point.y);
    await until(() => p.evaluate(() => document.activeElement?.tagName === "IFRAME"), "焦点进到正文框架里", 3000);
  };
  const now2 = await pageIds();
  const weeklyAt = (await Promise.all(now2.map(subjectOf))).findIndex((text, n) => text.startsWith("项目进展周报") && n > 0 && n < now2.length - 1);
  assert(weeklyAt > 0, "本页要有一封不在首尾的「项目进展周报」");
  const weekly = now2[weeklyAt];
  const openWeekly = async () => {
    await button(weekly).click();
    await opened(weekly, "点开周报");
    await clickBody();
  };
  await openWeekly();
  await p.keyboard.press("j");
  await opened(now2[weeklyAt + 1], "正文里按 j 打开下一封");
  await openWeekly();
  await p.keyboard.press("k");
  await opened(now2[weeklyAt - 1], "正文里按 k 打开上一封");
  // U：先等点开的这封自动标成已读，再在正文里按 u 标回未读
  await openWeekly();
  await until(async () => await seenOf(weekly) === true, "点开以后标为已读");
  await p.keyboard.press("u");
  await until(async () => await seenOf(weekly) === false, "正文里按 u 标回未读");
  await p.waitForTimeout(600);
  assert(await seenOf(weekly) === false, "标回未读以后不应又被自动标成已读");
  // Delete：弹出删除确认，取消
  await clickBody();
  await p.keyboard.press("Delete");
  await alert.waitFor();
  assert((await alert.getByRole("heading").innerText()) === "仅从本机删除这封邮件？", "正文里按 Delete 删的是正在读的这封");
  await alert.getByRole("button", { name: "取消" }).click();
  await alert.waitFor({ state: "detached" });
  assert(await rowOf(weekly).count() === 1, "取消不删");
  // ⌘A / Ctrl+A 仍归正文：全选正文的字，不勾选列表
  const checkedBefore = await p.locator("li[data-mail-row] input:checked").count();
  await clickBody();
  await p.keyboard.press("ControlOrMeta+a");
  await p.waitForTimeout(200);
  assert(await p.locator("li[data-mail-row] input:checked").count() === checkedBefore, "正文里全选不应勾选列表");
  const selectedText = await p.evaluate(() => document.querySelector('iframe[title="邮件 HTML 正文"]').contentDocument.getSelection().toString());
  assert(selectedText.includes("这是一封浏览器预览使用的示例邮件"), "正文里的字应被选中：" + selectedText.slice(0, 40));
  // 合成的按键不算：往正文框架里发一个 j，什么也不发生
  await p.evaluate(() => document.querySelector('iframe[title="邮件 HTML 正文"]').contentDocument.body.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true, cancelable: true })));
  await p.waitForTimeout(400);
  assert(await button(weekly).getAttribute("aria-pressed") === "true", "合成的按键不应打开别的邮件");
  assert(await p.evaluate(() => document.activeElement?.tagName) === "IFRAME", "合成的按键不应挪走焦点");

  at("点开一封再按 J 以后按键作用于正在读的这封");
  // 点开 A 会顺带勾上它；按 J 打开 B 以后焦点离开列表（落到页面上、进到正文框架里），U 和 Delete 都作用于 B，不落到 A 上
  const now3 = await pageIds();
  const subjects3 = await Promise.all(now3.map(subjectOf));
  // B 要有 HTML 正文（模拟数据里「下次会议安排」只有纯文本），A、B 后面还要再有一封
  const aAt = subjects3.findIndex((text, n) => n > 0 && n < now3.length - 2 && !subjects3[n + 1].startsWith("下次会议安排"));
  assert(aAt > 0, "本页要有合适的 A、B");
  const [mailA, mailB] = [now3[aAt], now3[aAt + 1]];
  await button(mailA).click();
  await opened(mailA, "点开 A");
  await until(async () => await seenOf(mailA) === true, "A 点开以后标为已读");
  assert(await rowOf(mailA).locator("input[type=checkbox]").isChecked(), "点开会顺带勾上 A");
  await p.keyboard.press("j");
  await opened(mailB, "按 j 打开 B");
  assert(!(await rowOf(mailA).locator("input[type=checkbox]").isChecked()), "换一封读以后 A 的顺带勾选清掉");
  await until(async () => await seenOf(mailB) === true, "B 停留 1 秒以后标为已读");
  // 焦点落到页面上：U 和 Delete 作用于 B
  await p.locator("article h2").click();
  await toBody();
  await p.keyboard.press("u");
  await until(async () => await seenOf(mailB) === false, "焦点在页面上按 u 作用于 B");
  assert(await seenOf(mailA) === true, "焦点在页面上按 u 不应改到 A");
  await p.keyboard.press("Delete");
  await alert.waitFor();
  assert((await alert.getByRole("heading").innerText()) === "仅从本机删除这封邮件？", "Delete 删的是正在读的这一封");
  const listed = await alert.getByRole("list", { name: "即将删除的邮件" }).innerText();
  assert(listed.includes(subjects3[aAt + 1]) && !listed.includes(subjects3[aAt]), "确认框里列的应是 B：" + listed);
  await alert.getByRole("button", { name: "取消" }).click();
  await alert.waitFor({ state: "detached" });
  // 焦点进到正文框架里：U 同样作用于 B
  await clickBody();
  await p.keyboard.press("u");
  await until(async () => await seenOf(mailB) === true, "正文框架里按 u 作用于 B");
  assert(await seenOf(mailA) === true, "正文框架里按 u 不应改到 A");
  // 主动勾的照旧：勾上 A 以后按 J 换一封读，A 的勾选留着
  await rowOf(mailA).locator("input[type=checkbox]").check();
  await button(mailB).focus();
  await p.keyboard.press("j");
  await opened(now3[aAt + 2], "按 j 打开 B 的下一封");
  assert(await rowOf(mailA).locator("input[type=checkbox]").isChecked(), "主动勾的 A 不应被清掉");
  await clearMarks();

  at("侧栏按钮上按 Delete");
  // 侧栏里 Delete 删的是账号，焦点在侧栏的其他按钮上时不删邮件
  const totalBefore = await total();
  await p.locator("aside").getByRole("button", { name: /^全部收件箱/ }).focus();
  await p.keyboard.press("Delete");
  await p.waitForTimeout(300);
  assert(await p.getByRole("alertdialog").count() === 0, "焦点在侧栏按钮上按 Delete 不应弹出删除确认");
  assert(await total() === totalBefore, "不应删邮件");

  at("输入框里不触发");
  const jobBefore = await jobId();
  const searchBox = p.getByRole("searchbox", { name: "搜索邮件" });
  assert(await searchBox.getAttribute("aria-keyshortcuts") === "/", "搜索框应写明快捷键");
  await searchBox.click();
  await p.keyboard.type("jk/?ucr");
  assert(await searchBox.inputValue() === "jk/?ucr", "字应原样进搜索框：" + await searchBox.inputValue());
  assert(await p.locator("[role=dialog],[role=alertdialog]").count() === 0, "不应弹出窗口");
  assert(await p.evaluate(() => document.activeElement?.getAttribute("aria-label")) === "搜索邮件", "焦点不该移走");
  await p.waitForTimeout(400);
  assert(await jobId() === jobBefore, "不应开始收取");
  await p.keyboard.press("Escape");
  await until(async () => await searchBox.inputValue() === "", "清空搜索框");
  const accountSearch = p.getByRole("textbox", { name: "搜索邮箱、别名、备注、分组或服务器" });
  await accountSearch.click();
  await p.keyboard.type("j?");
  assert(await accountSearch.inputValue() === "j?", "侧栏搜索框里的字");
  assert(await p.locator("[data-shortcut-help]").count() === 0, "侧栏搜索框里按 ? 不打开说明");
  assert(await p.evaluate(() => document.activeElement?.getAttribute("aria-label")) === "搜索邮箱、别名、备注、分组或服务器", "焦点留在侧栏搜索框");
  await p.keyboard.press("Escape");
  await toBody();
  await p.evaluate(() => document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "j", isComposing: true, bubbles: true, cancelable: true })));
  await p.waitForTimeout(200);
  assert(await p.evaluate(() => document.activeElement === document.body), "组字时按 j 焦点不动");

  at("有窗口或菜单开着时不触发");
  const target = (await pageIds())[0];
  const seenBefore = await seenOf(target);
  await rowOf(target).click({ button: "right" });
  await p.getByRole("menu").waitFor();
  await p.keyboard.press("u");
  await p.waitForTimeout(400);
  assert(await seenOf(target) === seenBefore, "菜单开着时按 u 不改已读");
  await p.keyboard.press("Escape");
  await p.getByRole("menu").waitFor({ state: "detached" });
  await p.getByRole("button", { name: "收发设置", exact: true }).click();
  const settings = p.getByRole("dialog");
  await settings.waitFor();
  await p.keyboard.press("Shift+Slash");
  await p.waitForTimeout(300);
  assert(await p.locator("[data-shortcut-help]").count() === 0, "收发设置开着时按 ? 不打开说明");
  await p.keyboard.press("Escape");
  await settings.waitFor({ state: "detached" });

  at("斜杠与快捷键说明");
  await toBody();
  await p.keyboard.press("/");
  await until(async () => await p.evaluate(() => document.activeElement?.getAttribute("aria-label")) === "搜索邮件", "按 / 聚焦邮件搜索框", 3000);
  assert(await searchBox.inputValue() === "", "/ 不应打进搜索框");
  const back = (await pageIds())[2];
  await button(back).focus();
  await p.keyboard.press("Shift+Slash");
  const help = p.locator("[role=dialog][data-shortcut-help]");
  await help.waitFor();
  for (const id of ["mailNext", "mailDelete", "palette", "accountRemove", "paletteRun"]) assert(await help.locator('[data-shortcut="' + id + '"]').count() === 1, "说明里缺少 " + id);
  const mac = await p.evaluate(() => /Mac OS X|Macintosh/.test(navigator.userAgent));
  assert(await help.locator('[data-shortcut="palette"]').getAttribute("aria-keyshortcuts") === (mac ? "Meta+K" : "Control+K"), "命令面板的读屏写法");
  assert((await help.locator('[data-shortcut="mailDelete"]').innerText()).includes("仅从本机删除"), "Delete 的说明");
  const helpText = await help.innerText();
  assert(helpText.includes("在输入框里打字时只有 " + (mac ? "⌘K 和 ⌘F" : "Ctrl+K 和 Ctrl+F") + " 起作用"), "应说明输入框里只有哪两个快捷键起作用");
  assert(helpText.includes("带不带修饰键都不起作用"), "应说明开着窗口时带修饰键的也不起作用");
  assert(helpText.includes("焦点在以「HTML 排版」显示的正文里时照样起作用"), "应说明 HTML 正文里照样起作用");
  assert((await help.locator('[data-shortcut="mailNext"]').innerText()).includes("到页尾翻到下一页"), "J 的说明写明直接打开、到页尾翻页");
  await p.keyboard.press("Escape");
  await help.waitFor({ state: "detached" });
  await focusIs(back, "关掉说明以后焦点回到原处");

  at("R 的两条提示");
  // 正在收取时再按 R：说一声，不再开一轮。收全部邮箱，时间长一点
  await p.locator("aside").getByRole("button", { name: /^全部收件箱/ }).click();
  await toBody();
  const busyFrom = await jobId();
  await p.keyboard.press("r");
  await until(async () => { const s = await call("receiveStatus"); return s && s.id !== busyFrom && s.running; }, "开始收取");
  await p.keyboard.press("r");
  await toast("正在收取，等这一轮结束");
  await until(async () => (await call("receiveStatus"))?.running === false, "这一轮收取结束");
  // 空分组里按 R：说当前范围里没有邮箱
  await p.keyboard.press("ControlOrMeta+k");
  const palette = p.locator("[data-command-palette]");
  await palette.waitFor();
  await palette.getByRole("combobox").fill("待清理");
  await until(async () => await palette.locator('[data-jump-group="4"]').count() > 0, "面板里找到空分组");
  await p.keyboard.press("Enter");
  await palette.waitFor({ state: "detached" });
  await p.getByText("这个分组没有账号", { exact: true }).waitFor();
  await toBody();
  const emptyFrom = await jobId();
  await p.keyboard.press("r");
  await toast("当前范围里没有邮箱");
  await p.waitForTimeout(300);
  assert(await jobId() === emptyFrom, "空分组里按 R 不应开始收取");

  return { ok: true, ...results };
  } catch (error) {
    throw Error("【" + stage + "】" + (error && error.message ? error.message : error));
  } finally {
    await p.reload().catch(() => {});
  }
}
