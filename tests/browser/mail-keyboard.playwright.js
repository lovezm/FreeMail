// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号。
// 覆盖：R 收取当前邮箱；J、K、方向键在邮件列表里移动，回车打开，焦点不在列表时从正在读的那封接着走，到页尾停住；
// U 标为已读或未读（勾了多封时一起变；焦点在阅读窗格里时作用于正在读的那封，标回未读后不会又被自动标成已读；
// 勾了别的邮件、焦点停在列表容器上时作用于勾选的那几封，这是 macOS 上点复选框以后的情形）；C 复制验证码、没有验证码时的提示；
// Delete 和 Backspace 仅本地删除（先确认、默认焦点在取消、确认框开着时再按不重复弹、取消后焦点回到这一行、删完焦点落到原位置的下一封、
// 勾了两封时列两封；删完以后列表没刷新出来、焦点去了搜索框，刷新好了也不抢回来）；焦点在侧栏的按钮上按 Delete 不删邮件；
// 在搜索框和侧栏搜索框里打字不触发、组字时不触发、右键菜单和窗口开着时不触发；/ 聚焦邮件搜索框；? 打开快捷键说明；
// R 在空分组里和正在收取时的提示。
// 焦点在 HTML 正文的框架里时快捷键不起作用，这里验不到；真实程序里的点验由维护者完成。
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
  await p.locator("main").click({ position: { x: 40, y: 200 } });
  await toBody();
  await p.keyboard.press("j");
  await focusIs(ids[0], "按 j 从第一封开始");
  await p.keyboard.press("j");
  await focusIs(ids[1], "再按 j");
  await p.keyboard.press("k");
  await focusIs(ids[0], "按 k");
  await p.keyboard.press("ArrowDown");
  await focusIs(ids[1], "邮件列表里按方向键");
  await p.keyboard.press("Enter");
  const subject = await button(ids[1]).locator("span.block").first().innerText();
  await until(async () => (await p.locator("article h2").innerText().catch(() => "")) === subject, "回车打开这封");
  assert(await button(ids[1]).getAttribute("aria-pressed") === "true", "打开的这一行应标出来");
  await p.locator("article h2").click();
  await toBody();
  await p.keyboard.press("j");
  await focusIs(ids[2], "焦点不在列表时从正在读的那封往下走");
  for (let n = 0; n < 55; n++) await p.keyboard.press("j");
  await focusIs(ids[ids.length - 1], "到页尾停住，不自动翻页");
  assert(await p.getByText("1 / 2", { exact: true }).count() === 1, "不应翻到下一页");

  at("U 与 C");
  const page = await call("mailList", { kind: "accounts", ids: [owner.id] }, "all", 0, 50);
  const seenOf = async id => (await call("mailList", { kind: "accounts", ids: [owner.id] }, "all", 0, 50)).items.find(r => r.id === id).seen;
  const unread = page.items.filter(r => !r.seen && r.id !== ids[1]);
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

  at("阅读窗格里按 U");
  // 打开一封本来就是已读的邮件，焦点放到阅读窗格的按钮上：U 作用于正在读的那封，标回未读以后不会又被自动标成已读
  const read = (await call("mailList", { kind: "accounts", ids: [owner.id] }, "all", 0, 50)).items.find(r => r.seen && r.id !== ids[1]);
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
  const accountSearch = p.getByRole("textbox", { name: "搜索邮箱、备注或服务器" });
  await accountSearch.click();
  await p.keyboard.type("j?");
  assert(await accountSearch.inputValue() === "j?", "侧栏搜索框里的字");
  assert(await p.locator("[data-shortcut-help]").count() === 0, "侧栏搜索框里按 ? 不打开说明");
  assert(await p.evaluate(() => document.activeElement?.getAttribute("aria-label")) === "搜索邮箱、备注或服务器", "焦点留在侧栏搜索框");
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
  assert(helpText.includes("焦点在以「HTML 排版」显示的正文里时同样不起作用"), "应说明 HTML 正文里不起作用");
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
