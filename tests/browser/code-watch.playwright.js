// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号。
// 覆盖：收取下拉菜单里的等验证码（1、3、5 分钟，默认 3 分钟，选过的记住）；等待条的倒计时和取消（用键盘取消时焦点交给「更多收取方式」）；
// 等到以后打开那封邮件、提示里点「复制」、复制过的标签变淡；全局收取进行中照样能按 Shift+R 开始；
// 开始前刚到的验证码直接算等到（同时有更晚到的验证链接时先取验证码）；按 Shift+C 复制过的那封不算；macOS 那样后台复制好的直接提示已复制；
// 连接失败的邮箱停下并给出原因和「重新等待」；超时提示本机时钟可能不准、点「重新等待」再来一次，超时的标题按等的是什么写，
// 只等验证码的那次超时以后「重新等待」还是只等验证码；
// 等待中途切了收件地址筛选，等到以后清掉筛选、打开那封；
// 全部收件箱（超过 10 个邮箱）不能开始；不经过界面开始的等待也会出现等待条；命令面板里的等验证码和取消等验证码。
// 验证链接：只等到链接也算等到，提示里给「复制链接」和「接着等验证码」（之后只等验证码，随后到的链接不算；点过的那封还是未读时下次也不算）；
// macOS 那样后台复制好链接时主按钮是「用浏览器打开」；点过行尾「验证链接」标签的那封下次开始前不算等到；
// 等到链接以后按 Shift+C 没找到验证码：提示里不留「接着等验证码」，也不沿用 20 秒的停留；
// Shift+L 复制当前范围最新的验证链接（侧栏里也能按，连按不提醒之前复制过，没有时提示并给「收取」，较早的提醒核对并给「收取」，
// 写不进剪贴板时只说复制失败）；不经过界面开始的等待，等待条按等的是什么写；命令面板里的复制最新验证链接。
// 系统通知、真实收取和 macOS 上的后台复制只有真实程序里才有，这里由 mockWatchControl 模拟；真实程序里的点验由维护者完成。
// 启动 pnpm dev 后，在项目根目录运行（脚本会自己带上参数刷新页面，从空的模拟数据开始）：
//   npx --package @playwright/cli playwright-cli -s=code-watch open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=code-watch run-code --filename=tests/browser/code-watch.playwright.js
//   npx --package @playwright/cli playwright-cli -s=code-watch close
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
  const control = (method, ...args) => p.evaluate(async ([method, args]) => {
    const { mockWatchControl } = await import("/src/ipc/mockWatch.ts");
    return mockWatchControl[method](...args);
  }, [method, args]);
  // 反复查到条件成立为止。这里的 waitForFunction 不等异步的判断函数出结果，所以自己轮询
  const until = async (check, what, timeout = 15000) => {
    for (const end = Date.now() + timeout; ;) {
      const value = await check();
      if (value) return value;
      assert(Date.now() < end, "等待超时：" + what);
      await p.waitForTimeout(100);
    }
  };
  const toBody = () => p.evaluate(() => { if (document.activeElement instanceof HTMLElement) document.activeElement.blur(); });
  const toastOf = text => p.locator("[data-sonner-toast]").filter({ hasText: text }).first();
  const strip = p.locator("[data-code-watch]");
  const copied = () => p.evaluate(() => window.__copied.slice());
  const status = () => call("mailWatchStatus");
  const openMenu = async () => {
    await p.getByRole("button", { name: "更多收取方式", exact: true }).click();
    await p.getByRole("menu").waitFor();
  };
  const closeMenu = async () => {
    await p.keyboard.press("Escape");
    await p.getByRole("menu").waitFor({ state: "detached" });
  };
  const cancelStrip = async () => {
    await strip.locator("[data-watch-cancel]").click();
    await strip.waitFor({ state: "detached" });
    await until(async () => await status() === null, "取消以后后端也不在等了", 3000);
  };
  const palette = p.locator("[data-command-palette]");
  const openPalette = async (text) => {
    await toBody();
    await p.keyboard.press("ControlOrMeta+k");
    await palette.waitFor();
    await palette.getByRole("combobox").fill(text);
  };
  /** 标题正好是这句的提示（标题里含有别的提示标题时不混） */
  const titled = text => p.locator("[data-sonner-toast]").filter({ has: p.locator("[data-title]", { hasText: new RegExp("^" + text + "$") }) }).first();
  const codeOf = async (locator) => (/验证码 (\d{6})/.exec(await locator.innerText()) ?? [])[1];
  /** 带来源说明的验证码或验证链接提示（等到的、一键复制的），按标题找 */
  const verifyToast = text => p.locator("[data-sonner-toast]").filter({ has: p.locator("[data-code-toast]") }).filter({ hasText: text }).first();
  /** 这个邮箱最新一封只带验证链接的邮件（等验证码的模拟送来的） */
  const newestLink = async (id) => (await call("mailList", { kind: "accounts", ids: [id] }, "all", 0, 10)).items.find(r => r.link?.includes("t=watch") && !r.code);
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("选一个邮箱并收一次");
  await p.goto(origin + "/?fail=0");
  await guard();
  // 上一次运行记住的时长不算数
  await p.evaluate(() => localStorage.removeItem("freemail.watch.seconds-v1"));
  await p.goto(origin + "/?fail=0");
  await guard();
  // 剪贴板换成记录，不碰系统剪贴板
  await p.evaluate(() => {
    window.__copied = [];
    window.__rejectClip = false;
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (text) => {
      if (window.__rejectClip) { window.__rejectClip = false; throw Error("模拟剪贴板写不进"); }
      window.__copied.push(text);
    } } });
  });
  // 用浏览器打开链接换成记录，不真的打开新窗口
  await p.evaluate(() => {
    window.__opened = [];
    window.open = (url) => { window.__opened.push(String(url)); return null; };
  });
  // 记下收到的等验证码事件，出错时一并写出
  await p.evaluate(async () => {
    window.__watchEvents = [];
    const { api } = await import("/src/ipc/index.ts");
    await api.on("mail://watch", (event) => window.__watchEvents.push(event.state + ":" + event.id + (event.ids ? ":" + event.ids.join("+") : "")));
  });
  await p.locator("[data-account-id]").first().waitFor();
  const accounts = await call("accountList");
  const visible = await p.locator("[data-account-id]").evaluateAll(els => els.map(el => Number(el.dataset.accountId)));
  const owner = accounts.find(a => visible.includes(a.id) && a.state !== "error" && a.state !== "auth_required");
  const broken = accounts.find(a => a.state === "error" || a.state === "auth_required");
  assert(owner && broken, "模拟数据里要有一个能收的邮箱和一个连接失败的邮箱");
  await p.locator('[data-account-id="' + owner.id + '"]').click();
  await p.getByRole("button", { name: "收取邮件", exact: true }).click();
  await until(async () => (await call("receiveStatus"))?.running === false, "收取结束");
  await p.locator("button[data-mail-id]").first().waitFor();

  at("菜单里选 1 分钟，等到以后打开并复制");
  await openMenu();
  const items = p.locator("[data-watch-seconds]");
  assert((await items.allInnerTexts()).map(text => text.split(/\s/)[0]).join() === "1,3,5", "菜单里有 1、3、5 分钟：" + (await items.allInnerTexts()).join("|"));
  assert(await p.locator('[data-watch-seconds="180"]').getAttribute("aria-keyshortcuts") === "Shift+R", "默认 3 分钟，写明 Shift+R");
  assert(await p.locator('[data-watch-seconds="60"]').getAttribute("aria-keyshortcuts") === null, "别的时长不写快捷键");
  assert((await p.locator("[data-watch-note]").innerText()).includes("每 5 秒收一次"), "菜单里说明怎么等");
  await control("arriveAfter", 2);
  await p.locator('[data-watch-seconds="60"]').click();
  await strip.waitFor();
  const stripText = await strip.innerText();
  assert(stripText.includes("正在等验证码") && stripText.includes(owner.email), "等待条写明在等哪个邮箱：" + stripText);
  const left = await strip.locator("[data-watch-left]").innerText();
  assert(/^剩 [01]:\d\d$/.test(left) && left <= "剩 1:00", "倒计时不超过 1 分钟：" + left);
  assert(await strip.getByRole("status").count() === 1, "状态文字给读屏");
  assert(await strip.locator("[data-watch-left]").getAttribute("aria-hidden") === "true", "倒计时不进读屏");
  assert(await p.evaluate(() => localStorage.getItem("freemail.watch.seconds-v1")) === "60", "记住选过的时长");
  const found = toastOf("等到验证码");
  await found.waitFor();
  await strip.waitFor({ state: "detached" });
  const code = await codeOf(found);
  assert(code, "提示里写着验证码：" + await found.innerText());
  assert((await found.innerText()).includes("来自 " + owner.email + " · 刚刚收到"), "写来自哪个邮箱、刚刚收到：" + await found.innerText());
  const arrived = (await call("mailList", { kind: "accounts", ids: [owner.id] }, "all", 0, 5)).items.find(r => r.code === code);
  assert(arrived, "等到的邮件在列表里");
  await until(async () => await p.locator('button[data-mail-id="' + arrived.id + '"]').getAttribute("aria-pressed") === "true", "打开等到的那封");
  assert((await copied()).length === 0, "浏览器里不在后台复制");
  await found.getByRole("button", { name: "复制", exact: true }).click();
  await until(async () => (await copied()).at(-1) === code, "点复制以后写剪贴板");
  await until(async () => await p.locator('li[data-mail-row="' + arrived.id + '"] button[data-mail-code]').getAttribute("data-copied") === "true", "复制过的标签变淡");
  assert(await status() === null, "等到以后不再等");
  results.found = code;

  at("全局收取进行中按 Shift+R");
  await control("arriveAfter", 0);
  const settings = await call("receiveSettings");
  await call("receiveSettingsSave", { ...settings, concurrency: 1 });
  await openPalette("收取全部邮箱");
  await until(async () => await palette.locator('[data-command="receiveAll"]').count() > 0, "面板里找到收取全部邮箱");
  await p.keyboard.press("Enter");
  await palette.waitFor({ state: "detached" });
  await until(async () => (await call("receiveStatus"))?.running === true, "开始全局收取");
  await openMenu();
  assert(await p.getByRole("menuitem", { name: /全量重新收取/ }).getAttribute("aria-disabled") === "true", "收取进行中全量重新收取不能点");
  assert(await p.locator('[data-watch-seconds="60"]').getAttribute("aria-disabled") === null, "等验证码照样能点");
  await closeMenu();
  await toBody();
  await p.keyboard.press("Shift+R");
  await strip.waitFor();
  assert((await call("receiveStatus"))?.running === true, "这时全局收取还没结束");
  assert((await status())?.seconds === 60, "Shift+R 用记住的时长");
  await cancelStrip();
  await call("receiveSettingsSave", settings);
  await until(async () => (await call("receiveStatus"))?.running === false, "全局收取结束", 60000);

  at("开始前刚到的验证码直接算等到");
  const earlyId = await control("deliverNow", owner.id);
  assert(earlyId, "收下一封刚到的验证码");
  // 比它晚到的一封只带验证链接：两封都在时先取验证码，和后端一样
  const earlyLinkId = await control("deliverNow", owner.id, 10, "link");
  await until(async () => { const items = (await call("mailList", { kind: "accounts", ids: [owner.id] }, "all", 0, 10)).items; return items.some(r => r.id === earlyId) && items.some(r => r.id === earlyLinkId); }, "列表里有了");
  await toBody();
  await p.keyboard.press("Shift+R");
  const early = toastOf("开始等待前刚到的");
  await early.waitFor();
  const earlyCode = await codeOf(early);
  assert(earlyCode && (await early.innerText()).includes("30 秒前"), "先取 30 秒前的验证码，不取 10 秒前的链接；提示里写收到多久了：" + await early.innerText());
  await early.getByRole("button", { name: "复制", exact: true }).click();
  await until(async () => (await copied()).at(-1) === earlyCode, "复制开始前到的验证码");
  // 那封链接邮件标成已读，后面的步骤不受它影响
  await call("mailSetSeen", [earlyLinkId], true);

  at("Shift+C 复制过的那封不算");
  // 邮件时间是现在：比前面几封都新，Shift+C 复制的就是它
  const skipId = await control("deliverNow", owner.id, 0);
  await until(async () => await p.locator('button[data-mail-id="' + skipId + '"]').count() > 0, "新邮件出现在列表里");
  await toBody();
  await p.keyboard.press("Shift+C");
  const skipCode = (await call("mailList", { kind: "accounts", ids: [owner.id] }, "all", 0, 3)).items.find(r => r.id === skipId).code;
  await until(async () => (await copied()).at(-1) === skipCode, "Shift+C 复制了它");
  await p.keyboard.press("Shift+R");
  await strip.waitFor();
  await p.waitForTimeout(1500);
  assert(await strip.count() === 1 && (await status()) !== null, "复制过的不算等到，接着等");
  assert(await toastOf("等到验证码").count() === 0 && await toastOf("开始等待前刚到的").count() === 0, "没有等到的提示");
  // 用键盘取消：等待条收起以后焦点交给旁边的「更多收取方式」，不掉到页面最外层
  await strip.locator("[data-watch-cancel]").focus();
  await p.keyboard.press("Enter");
  await strip.waitFor({ state: "detached" });
  await until(async () => await status() === null, "键盘取消以后后端也不在等了", 3000);
  const focused = await p.evaluate(() => document.activeElement?.getAttribute("aria-label") ?? document.activeElement?.tagName);
  assert(focused === "更多收取方式", "焦点交给更多收取方式：" + focused);

  at("后台复制好的直接提示已复制");
  await control("backgroundCopy", true);
  await control("arriveAfter", 1);
  const before = (await copied()).length;
  await toBody();
  await p.keyboard.press("Shift+R");
  // 先等剪贴板，再按写进去的验证码找提示：上一步 Shift+C 的提示可能还在（鼠标停在提示上时提示条库暂停计时），不能拿到就读
  await until(async () => (await copied()).length === before + 1, "不用点就写好了剪贴板");
  const doneCode = (await copied()).at(-1);
  const done = verifyToast("已复制验证码 " + doneCode);
  await done.waitFor();
  assert(await done.getByRole("button", { name: "复制", exact: true }).count() === 0, "已经复制好了不再给复制按钮");
  await control("backgroundCopy", false);

  at("只等到验证链接也算等到");
  // 先都标为已读：开始前刚到的不算，等的是随后到的那封
  await call("mailMarkAllRead", { kind: "accounts", ids: [owner.id] }, "all");
  await control("arriveLink", true);
  await control("arriveAfter", 2);
  await toBody();
  await p.keyboard.press("Shift+R");
  await strip.waitFor();
  assert((await strip.innerText()).includes("正在等验证码或验证链接"), "等待条写明也等验证链接：" + await strip.innerText());
  assert((await status())?.want === "any", "后端状态：验证码或验证链接都等");
  const foundLink = toastOf("等到验证链接");
  await foundLink.waitFor();
  await strip.waitFor({ state: "detached" });
  const linkText = await foundLink.innerText();
  assert(linkText.includes("来自 " + owner.email + " · 刚刚收到"), "写来自哪个邮箱、刚刚收到：" + linkText);
  assert(await foundLink.getByRole("button", { name: "复制链接", exact: true }).count() === 1, "给「复制链接」：" + linkText);
  assert(await foundLink.getByRole("button", { name: "接着等验证码", exact: true }).count() === 1, "给「接着等验证码」：" + linkText);
  const linkMail = await newestLink(owner.id);
  assert(linkMail, "等到的只带链接的邮件在列表里");
  await until(async () => await p.locator('button[data-mail-id="' + linkMail.id + '"]').getAttribute("aria-pressed") === "true", "打开等到的那封");
  await foundLink.getByRole("button", { name: "复制链接", exact: true }).click();
  await until(async () => (await copied()).at(-1) === linkMail.link, "点「复制链接」以后剪贴板里是那封的链接");
  await foundLink.waitFor({ state: "detached" });
  results.link = linkMail.link;

  at("接着等验证码");
  await control("arriveAfter", 2);
  await toBody();
  await p.keyboard.press("Shift+R");
  const secondLink = toastOf("等到验证链接");
  await secondLink.waitFor();
  const secondMail = await newestLink(owner.id);
  assert(secondMail, "等到的第二封只带链接的邮件在列表里");
  // 接着等的那一次：第 1 秒又到一封只带链接的，不算
  await control("arriveAfter", 1);
  await secondLink.getByRole("button", { name: "接着等验证码", exact: true }).click();
  await strip.waitFor();
  const codeOnly = await strip.innerText();
  assert(codeOnly.includes("正在等验证码") && !codeOnly.includes("验证链接"), "等待条只写等验证码：" + codeOnly);
  assert((await status())?.want === "code", "后端状态：只等验证码");
  assert((await status())?.ids.join() === String(owner.id), "照上一次的邮箱接着等");
  await p.waitForTimeout(3000);
  assert(await strip.count() === 1 && (await status()) !== null, "随后到的只带链接的邮件不算，还在等");
  assert(await toastOf("等到验证链接").count() === 0, "没有再提示等到验证链接");
  const lateCodeId = await control("deliverNow", owner.id, 0);
  const lateCode = (await call("mailList", { kind: "accounts", ids: [owner.id] }, "all", 0, 5)).items.find(r => r.id === lateCodeId).code;
  const foundCode = toastOf("等到验证码 " + lateCode);
  await foundCode.waitFor();
  await strip.waitFor({ state: "detached" });
  await foundCode.getByRole("button", { name: "复制", exact: true }).click();
  await until(async () => (await copied()).at(-1) === lateCode, "复制等到的验证码");
  // 点「接着等验证码」的那封记进跳过名单：关了打开时标为已读、它还是未读时，再等验证码或验证链接也不算等到
  await control("arriveAfter", 0);
  await call("mailMarkAllRead", { kind: "accounts", ids: [owner.id] }, "all");
  await call("mailSetSeen", [secondMail.id], false);
  await toBody();
  await p.keyboard.press("Shift+R");
  await strip.waitFor();
  assert((await status())?.want === "any", "这次验证码或验证链接都等");
  await p.waitForTimeout(1500);
  assert(await strip.count() === 1 && (await status()) !== null, "点过「接着等验证码」的那封不算等到，接着等");
  assert(await toastOf("等到验证链接").count() === 0 && await toastOf("开始等待前刚到的").count() === 0, "没有等到的提示");
  await cancelStrip();

  at("macOS 那样后台复制好链接");
  await call("mailMarkAllRead", { kind: "accounts", ids: [owner.id] }, "all");
  await control("backgroundCopy", true);
  await control("arriveAfter", 1);
  const beforeLink = (await copied()).length;
  await toBody();
  await p.keyboard.press("Shift+R");
  const copiedLink = verifyToast("已复制验证链接");
  await copiedLink.waitFor();
  const bgMail = await newestLink(owner.id);
  await until(async () => (await copied()).length === beforeLink + 1 && (await copied()).at(-1) === bgMail.link, "不用点就写好了剪贴板");
  assert(await copiedLink.getByRole("button", { name: "用浏览器打开", exact: true }).count() === 1, "主按钮是用浏览器打开：" + await copiedLink.innerText());
  assert(await copiedLink.getByRole("button", { name: "接着等验证码", exact: true }).count() === 1, "副按钮是接着等验证码");
  assert(await copiedLink.getByRole("button", { name: "复制链接", exact: true }).count() === 0, "已经复制好了不再给复制链接");
  await copiedLink.getByRole("button", { name: "用浏览器打开", exact: true }).click();
  await until(async () => (await p.evaluate(() => window.__opened.at(-1))) === bgMail.link, "用浏览器打开的是那个链接");
  await control("backgroundCopy", false);
  await control("arriveLink", false);

  at("点过验证链接标签的那封下次不算");
  await control("arriveAfter", 0);
  await call("mailMarkAllRead", { kind: "accounts", ids: [owner.id] }, "all");
  const taggedId = await control("deliverNow", owner.id, 30, "link");
  const tag = p.locator('li[data-mail-row="' + taggedId + '"] button[data-mail-link]');
  await until(async () => await tag.count() > 0, "列表那一行有验证链接标签");
  const tagged = (await call("mailList", { kind: "accounts", ids: [owner.id] }, "all", 0, 50)).items.find(r => r.id === taggedId);
  await tag.click();
  await until(async () => (await copied()).at(-1) === tagged.link, "点标签复制了链接");
  // 确保它还是未读：不靠"读过了"跳过，只靠点过标签
  await call("mailSetSeen", [taggedId], false);
  await toBody();
  await p.keyboard.press("Shift+R");
  await strip.waitFor();
  await p.waitForTimeout(1500);
  assert(await strip.count() === 1 && (await status()) !== null, "点过标签的那封不算等到，接着等");
  assert(await toastOf("等到验证链接").count() === 0 && await toastOf("开始等待前刚到的").count() === 0, "没有等到的提示");
  await cancelStrip();

  at("Shift+L 复制最新验证链接");
  const freshId = await control("deliverNow", owner.id, 0, "link");
  await until(async () => await p.locator('li[data-mail-row="' + freshId + '"] button[data-mail-link]').count() > 0, "新邮件出现在列表里");
  const freshLink = (await call("mailList", { kind: "accounts", ids: [owner.id] }, "all", 0, 5)).items.find(r => r.id === freshId).link;
  // 焦点在侧栏里也能按
  await p.locator('[data-account-id="' + owner.id + '"]').click();
  const area = await p.evaluate(() => document.activeElement?.closest("[data-shortcut-area]")?.getAttribute("data-shortcut-area"));
  assert(area === "sidebar", "焦点在侧栏：" + area);
  const beforeL = (await copied()).length;
  await p.keyboard.press("Shift+L");
  await until(async () => (await copied()).length === beforeL + 1 && (await copied()).at(-1) === freshLink, "Shift+L 复制了最新的验证链接");
  const latestLink = verifyToast("已复制验证链接");
  await latestLink.waitFor();
  assert((await latestLink.innerText()).includes("来自 " + owner.email + " · 刚刚收到"), "提示里写来自哪个邮箱：" + await latestLink.innerText());
  await p.keyboard.press("Shift+L");
  await until(async () => (await copied()).length === beforeL + 2 && (await copied()).at(-1) === freshLink, "再按一次照样复制");
  await p.waitForTimeout(300);
  assert(!(await verifyToast("已复制验证链接").innerText()).includes("之前复制过"), "连按两次也不提醒之前复制过");

  at("等到链接以后按 Shift+C 没找到验证码");
  await call("mailMarkAllRead", { kind: "accounts", ids: [owner.id] }, "all");
  await control("arriveLink", true);
  await control("arriveAfter", 1);
  await toBody();
  await p.keyboard.press("Shift+R");
  const linkLeft = titled("等到验证链接");
  await linkLeft.waitFor();
  assert(await linkLeft.getByRole("button", { name: "接着等验证码", exact: true }).count() === 1, "等到链接时有「接着等验证码」");
  await control("arriveLink", false);
  await control("arriveAfter", 0);
  // 换到连接失败的邮箱：它没有邮件，Shift+C 找不到验证码。这时等到链接的提示还在，没找到的提示和它共用一个位置
  await openPalette(broken.email);
  await until(async () => await palette.locator('[data-jump-account="' + broken.id + '"]').count() > 0, "面板里找到连接失败的邮箱");
  await p.keyboard.press("Enter");
  await palette.waitFor({ state: "detached" });
  await until(async () => (await p.locator("main h1, h1").first().innerText()).includes(broken.email), "中栏切到连接失败的邮箱", 5000);
  assert(await linkLeft.isVisible(), "按 Shift+C 之前等到链接的提示还在");
  await toBody();
  await p.keyboard.press("Shift+C");
  const noCode = titled("没有找到验证码");
  await noCode.waitFor();
  assert(await noCode.getByRole("button", { name: "收取", exact: true }).count() === 1, "没找到时给「收取」：" + await noCode.innerText());
  assert(await noCode.getByRole("button", { name: "接着等验证码", exact: true }).count() === 0, "没找到验证码的提示里不留「接着等验证码」：" + await noCode.innerText());
  // 停留时间回到默认的几秒，不沿用等到链接时的 20 秒。鼠标停在提示上时提示条库暂停计时，先移到侧栏
  await p.locator('[data-account-id="' + owner.id + '"]').hover();
  await noCode.waitFor({ state: "detached", timeout: 10000 });

  at("连接失败的邮箱");
  await toBody();
  await p.keyboard.press("Shift+R");
  const failed = toastOf("等验证码停下了");
  await failed.waitFor({ timeout: 8000 });
  const failedText = await failed.innerText();
  assert(failedText.includes("这个邮箱收不了") && failedText.includes(broken.email) && failedText.includes("示例账号连接失败"), "只等一个邮箱时说这个邮箱，写明是哪个邮箱和原因：" + failedText);
  assert(await failed.getByRole("button", { name: "重新等待", exact: true }).count() === 1, "给重新等待按钮");
  await until(async () => await strip.count() === 0, "等待条收起");
  // 这个邮箱没有邮件：Shift+L 提示没有找到，给「收取」
  await toBody();
  await p.keyboard.press("Shift+L");
  const noLink = toastOf("没有找到验证链接");
  await noLink.waitFor();
  assert(await noLink.getByRole("button", { name: "收取", exact: true }).count() === 1, "没有找到时给「收取」：" + await noLink.innerText());
  // 15 分钟前的验证链接：照样复制，提醒核对，给「收取」
  const staleId = await control("deliverNow", broken.id, 15 * 60, "link");
  await until(async () => await p.locator('li[data-mail-row="' + staleId + '"] button[data-mail-link]').count() > 0, "较早的链接邮件出现在列表里");
  const staleLink = (await call("mailList", { kind: "accounts", ids: [broken.id] }, "all", 0, 5)).items.find(r => r.id === staleId).link;
  await toBody();
  await p.keyboard.press("Shift+L");
  await until(async () => (await copied()).at(-1) === staleLink, "Shift+L 复制了较早的验证链接");
  const staleToast = verifyToast("这是较早的验证链接，请核对");
  await staleToast.waitFor();
  assert((await staleToast.innerText()).includes("15 分钟前"), "写收到多久了：" + await staleToast.innerText());
  assert(await staleToast.getByRole("button", { name: "收取", exact: true }).count() === 1, "较早时给「收取」：" + await staleToast.innerText());
  // 写不进剪贴板：标题只说复制失败，Shift+L 没打开邮件，不让人去邮件链接列表里找
  await p.evaluate(() => { window.__rejectClip = true; });
  await toBody();
  await p.keyboard.press("Shift+L");
  const clipFailed = toastOf("模拟剪贴板写不进");
  await clipFailed.waitFor();
  const clipTitle = await clipFailed.locator("[data-title]").innerText();
  assert(clipTitle === "复制失败", "Shift+L 写不进剪贴板时的标题：" + clipTitle);

  at("超时提示时钟并能重新等待");
  await p.locator('[data-account-id="' + owner.id + '"]').click();
  // 先都标为已读：开始前刚到的不算
  await call("mailMarkAllRead", { kind: "accounts", ids: [owner.id] }, "all");
  await control("fast", true);
  await control("arriveAfter", 0);
  await control("skippedNext", 2);
  await openMenu();
  await p.locator('[data-watch-seconds="60"]').click();
  await strip.waitFor();
  // 从菜单开始的等验证码或验证链接都算：标题也提链接
  const timeout = titled("没等到新的验证码或验证链接");
  await timeout.waitFor({ timeout: 15000 });
  assert((await timeout.innerText()).includes("2 封验证码或验证链接邮件") && (await timeout.innerText()).includes("时钟可能不准"), "时间太早的邮件提示本机时钟：" + await timeout.innerText());
  await strip.waitFor({ state: "detached" });
  await timeout.getByRole("button", { name: "重新等待", exact: true }).click();
  await strip.waitFor();
  assert((await status())?.ids.join() === String(owner.id), "照上一次的邮箱再等");
  assert((await status())?.want === "any", "照上一次的等待目标再等");
  await cancelStrip();

  at("只等验证码的那次超时以后重新等待");
  // 先等到一封只带链接的，点「接着等验证码」；接着等的那一次什么也不到，直到超时
  await control("arriveLink", true);
  await control("arriveAfter", 1);
  await toBody();
  await p.keyboard.press("Shift+R");
  const linkThenCode = titled("等到验证链接");
  await linkThenCode.waitFor();
  await control("arriveLink", false);
  await control("arriveAfter", 0);
  await linkThenCode.getByRole("button", { name: "接着等验证码", exact: true }).click();
  await strip.waitFor();
  assert((await status())?.want === "code", "接着等的只等验证码");
  const codeTimeout = titled("没等到新的验证码");
  await codeTimeout.waitFor({ timeout: 15000 });
  assert(!(await codeTimeout.innerText()).includes("验证链接"), "只等验证码时超时提示不提链接：" + await codeTimeout.innerText());
  await strip.waitFor({ state: "detached" });
  await codeTimeout.getByRole("button", { name: "重新等待", exact: true }).click();
  await strip.waitFor();
  assert((await status())?.want === "code", "重新等待还是只等验证码");
  const retried = await strip.innerText();
  assert(retried.includes("正在等验证码") && !retried.includes("验证链接"), "等待条只写等验证码：" + retried);
  await cancelStrip();
  await control("fast", false);

  at("等待中途切了收件地址筛选");
  // 给这个邮箱登记一个别名，列表上方才有收件地址筛选
  const ALIAS = "watch-" + owner.id + "@forward.example.net";
  const book = p.getByRole("dialog", { name: "别名簿" });
  const form = book.locator("[data-alias-form]");
  await p.getByRole("button", { name: "更多", exact: true }).click();
  await p.getByRole("menuitem", { name: "别名簿" }).click();
  await form.getByLabel("别名地址").fill(ALIAS);
  await form.getByLabel("收信邮箱").selectOption(String(owner.id));
  await form.getByRole("button", { name: "登记", exact: true }).click();
  await book.locator('li[data-alias="' + ALIAS + '"]').waitFor();
  await p.keyboard.press("Escape");
  await book.waitFor({ state: "detached" });
  const recipientFilter = p.getByRole("combobox", { name: "收件地址", exact: true });
  await recipientFilter.waitFor();
  // 先都标为已读：开始前刚到的不算，等的是随后到的那封（寄给邮箱本身）
  await call("mailMarkAllRead", { kind: "accounts", ids: [owner.id] }, "all");
  await control("arriveAfter", 3);
  await toBody();
  await p.keyboard.press("Shift+R");
  await strip.waitFor();
  assert((await status())?.recipient === null, "开始时没限定收件地址");
  await recipientFilter.selectOption(ALIAS);
  const filtered = toastOf("等到验证码");
  await filtered.waitFor();
  const filteredCode = await codeOf(filtered);
  const filteredMail = (await call("mailList", { kind: "accounts", ids: [owner.id] }, "all", 0, 5)).items.find(r => r.code === filteredCode);
  assert(filteredMail, "等到的邮件在列表里");
  await until(async () => await recipientFilter.inputValue() === "", "收件地址筛选回到全部");
  const filteredRow = p.locator('button[data-mail-id="' + filteredMail.id + '"]');
  await until(async () => await filteredRow.count() > 0 && await filteredRow.getAttribute("aria-pressed") === "true", "打开等到的那封");
  await p.waitForTimeout(500);
  assert(await filteredRow.count() === 1 && await filteredRow.getAttribute("aria-pressed") === "true", "没有被列表取消选中");
  assert((await p.locator("article h2").first().innerText()) === filteredMail.subject, "阅读窗格里是这封");
  await control("arriveAfter", 0);

  at("全部收件箱的邮箱太多");
  await p.locator("aside").getByRole("button", { name: /^全部收件箱/ }).click();
  await openMenu();
  const note = await p.locator("[data-watch-note]").innerText();
  assert(note.includes("一次最多等 10 个"), "菜单里写明原因：" + note);
  for (const seconds of [60, 180, 300]) assert(await p.locator('[data-watch-seconds="' + seconds + '"]').getAttribute("aria-disabled") === "true", seconds + " 秒那一项不能点");
  await closeMenu();
  await toBody();
  await p.keyboard.press("Shift+R");
  await toastOf("一次最多等 10 个，请先选中要等的邮箱").waitFor();
  assert(await status() === null, "没有开始");

  at("不经过界面开始的等待也有等待条");
  // 不经过界面时没有带上复制过的邮件：先把这个邮箱的邮件都标为已读，开始前刚到的就不算了
  await call("mailMarkAllRead", { kind: "accounts", ids: [owner.id] }, "all");
  await call("mailWatchStart", [owner.id], 60, null, []);
  await strip.waitFor({ timeout: 2500 });
  assert((await strip.innerText()).includes(owner.email), "等待条写明在等哪个邮箱");
  assert((await strip.innerText()).includes("正在等验证码或验证链接"), "不给等待目标时写验证码或验证链接：" + await strip.innerText());
  // 只等验证码的那次：等待条只写验证码
  await call("mailWatchCancel", (await status()).id);
  await strip.waitFor({ state: "detached" });
  await call("mailWatchStart", [owner.id], 60, null, [], "code");
  await strip.waitFor({ timeout: 2500 });
  const outside = await strip.innerText();
  assert(outside.includes("正在等验证码") && !outside.includes("验证链接") && outside.includes(owner.email), "只等验证码时等待条只写验证码：" + outside);

  at("命令面板");
  await openPalette("等验证码");
  await until(async () => await palette.locator('[data-command="watchCode"]').count() > 0, "面板里有等验证码");
  const watchItem = palette.locator('[data-command="watchCode"]');
  assert(await watchItem.getAttribute("aria-keyshortcuts") === "Shift+R", "写明快捷键");
  assert(await watchItem.getAttribute("aria-disabled") === "true" && (await watchItem.innerText()).includes("正在等验证码"), "正在等时不能再开始：" + await watchItem.innerText());
  await palette.locator('[data-command="watchCancel"]').click();
  await palette.waitFor({ state: "detached" });
  await strip.waitFor({ state: "detached" });
  await until(async () => await status() === null, "从面板取消");
  await openPalette("等验证码");
  await until(async () => await palette.locator('[data-command="watchCode"]').count() > 0, "面板里有等验证码");
  assert(await palette.locator('[data-command="watchCancel"]').count() === 0, "不在等时不列取消");
  await p.keyboard.press("Escape");
  await palette.waitFor({ state: "detached" });
  await openPalette("最新验证链接");
  const linkItem = palette.locator('[data-command="copyLatestLink"]');
  await until(async () => await linkItem.count() > 0, "面板里有复制最新验证链接");
  assert(await linkItem.getAttribute("aria-keyshortcuts") === "Shift+L", "写明快捷键 Shift+L");
  assert((await linkItem.innerText()).includes("复制最新验证链接"), "标题：" + await linkItem.innerText());
  await p.keyboard.press("Escape");
  await palette.waitFor({ state: "detached" });

  return { ok: true, ...results };
  } catch (error) {
    // 顺带写出当时的提示，出错时好查
    const toasts = await p.locator("[data-sonner-toast]").allInnerTexts().catch(() => []);
    const events = await p.evaluate(() => (window.__watchEvents ?? []).filter((e) => !e.startsWith("running")).slice(-8)).catch(() => []);
    const title = await p.locator("main h1, h1").first().innerText().catch(() => "");
    throw Error("【" + stage + "】" + (error && error.message ? error.message : error) + "\n当时的提示：" + JSON.stringify(toasts)
      + "\n最近的结束事件：" + JSON.stringify(events) + "\n中栏标题：" + title);
  } finally {
    await control("reset").catch(() => {});
    await p.evaluate(() => localStorage.removeItem("freemail.watch.seconds-v1")).catch(() => {});
    await p.reload().catch(() => {});
  }
}
