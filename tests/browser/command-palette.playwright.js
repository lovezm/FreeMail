// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号。
// 覆盖：⌘K（其他平台 Ctrl+K）开关命令面板、另一个修饰键不打开、在输入框里也能打开、关闭后焦点回到原处；
// 面板还在加载时按的字母不当成邮件快捷键、再按 ⌘K 把它关掉，空闲时提前加载好以后紧接着打的字能进输入框；
// 命令旁边按平台显示的快捷键；搜命令并执行（代理池、本地 API、转发规则、新建分组、收发设置、邮局服务器管理、
// 添加微软邮箱、批量导入），打完字马上回车也按框里的字执行（上一次结果为空时也是），
// 打开的窗口关掉后焦点回到打开面板前的位置，那时焦点不在任何地方的回到界面上对应的按钮；
// 方向键、首尾循环、Home、End、换了查询回到第一项、点选项执行；
// 切换筛选并在面板里看到开关状态，当前文件夹标「当前」；聚焦邮件搜索框；收取全部邮箱；「全部标为已读」在已发送里不可用、
// 在面板里要再确认（确认按钮的说明指向问题和范围）、Esc 回到列表；输入法组字时不查也不执行；
// 选中邮箱和看已发送时单独列出的「收取当前范围」（标题、收取的范围和文件夹）；三千个邮箱里按地址、两个词、域名跳转，
// 跳到折叠的分组和被侧栏搜索挡住的邮箱，跳到分组、空分组、未分组，没有匹配时的说明；
// 侧栏「更多」菜单的七项、从菜单打开快捷键说明，侧栏拖到最窄时顶部按钮不越界。
// 在真实桌面程序里的点验、Windows 和 Linux 上的按键显示由维护者完成。
// 启动 pnpm dev 后，在项目根目录运行（脚本会自己带上参数刷新页面）：
//   npx --package @playwright/cli playwright-cli -s=command-palette open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=command-palette run-code --filename=tests/browser/command-palette.playwright.js
//   npx --package @playwright/cli playwright-cli -s=command-palette close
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
  // 栏宽和分组折叠记在本机：直接写进去再刷新页面
  const layout = async (sidebarWidth, collapsedGroups) => {
    await p.evaluate(([w, c]) => localStorage.setItem("freemail.layout", JSON.stringify({ state: { sidebarWidth: w, listWidth: 352, collapsedGroups: c }, version: 1 })), [sidebarWidth, collapsedGroups]);
    await p.reload();
    await guard();
  };
  const open = async (url) => {
    await p.goto(origin + url);
    await guard();
    await p.locator("[role=option][data-account-id]").first().waitFor();
  };
  const palette = p.locator("[data-command-palette]");
  const input = palette.getByRole("combobox", { name: "搜索命令、邮箱、别名或分组" });
  const options = palette.locator("[role=option]");
  const command = id => palette.locator('[data-command="' + id + '"]');
  const active = () => p.evaluate(() => {
    const el = document.activeElement;
    return { tag: el?.tagName, role: el?.getAttribute("role"), label: el?.getAttribute("aria-label"), more: !!el?.hasAttribute("data-more-entry"),
      list: !!el?.hasAttribute("data-mail-list"), id: el?.id || null };
  });
  const openPalette = async () => {
    await p.keyboard.press("ControlOrMeta+k");
    await palette.waitFor();
    await until(async () => (await active()).role === "combobox", "焦点进入面板的输入框", 3000);
  };
  const search = async (text, firstSelector) => {
    await input.fill(text);
    if (firstSelector) await until(async () => await options.first().evaluate((el, s) => el.matches(s), firstSelector).catch(() => false), "第一项是 " + firstSelector);
  };
  const runFirst = async (text, firstSelector) => {
    await openPalette();
    await search(text, firstSelector);
    await p.keyboard.press("Enter");
    await palette.waitFor({ state: "detached" });
  };
  const title = () => p.locator("section h1").innerText();
  const toBody = () => p.evaluate(() => { if (document.activeElement instanceof HTMLElement) document.activeElement.blur(); });
  const focusMatches = selector => p.evaluate((s) => !!document.activeElement?.matches(s), selector);
  // 打开窗口、按 Esc 关掉，等它从页面上消失
  const closeWith = async (dialog) => {
    await dialog.waitFor();
    await p.keyboard.press("Escape");
    await dialog.waitFor({ state: "detached" });
  };
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("快捷键开关");
  await open("/?fail=0");
  const mac = await p.evaluate(() => /Mac OS X|Macintosh/.test(navigator.userAgent));
  results.platform = mac ? "macOS" : "其他平台";
  const settings = p.getByRole("button", { name: "收发设置", exact: true });
  await settings.focus();
  await openPalette();
  assert(await input.getAttribute("aria-expanded") === "true", "输入框应标明结果列表展开着");
  await p.keyboard.press("ControlOrMeta+k");
  await palette.waitFor({ state: "detached" });
  await until(async () => (await active()).label === "收发设置", "再按一次关闭后焦点回到原处", 3000);
  await openPalette();
  await p.keyboard.press("Escape");
  await palette.waitFor({ state: "detached" });
  await until(async () => (await active()).label === "收发设置", "Esc 关闭后焦点回到原处", 3000);
  // 另一个修饰键不打开：macOS 上 Ctrl+K 在输入框里是删到行尾，Windows 上 Win+K 是系统的
  await p.keyboard.press(mac ? "Control+k" : "Meta+k");
  await p.waitForTimeout(300);
  assert(await palette.count() === 0, "另一个修饰键不该打开面板");
  const accountSearch = p.getByRole("textbox", { name: "搜索邮箱、别名、备注、分组或服务器" });
  assert(await accountSearch.getAttribute("aria-keyshortcuts") === (mac ? "Meta+F" : "Control+F"), "侧栏搜索框应写明快捷键");
  await accountSearch.click();
  await openPalette();
  await p.keyboard.press("Escape");
  await palette.waitFor({ state: "detached" });
  await until(async () => (await active()).label === "搜索邮箱、别名、备注、分组或服务器", "从侧栏搜索框打开，关掉后焦点回到搜索框", 3000);

  at("面板加载期间的按键");
  // 让面板的分块晚一点到，模拟第一次打开、还在加载的那段时间（实际约三百毫秒）
  const chunk = "**/src/features/commands/PaletteDialog.tsx*";
  let release = () => {};
  const gate = new Promise((resolve) => { release = resolve; });
  await p.route(chunk, async (route) => { await gate; await route.continue(); });
  await open("/?fail=0");
  const jobBefore = (await call("receiveStatus"))?.id ?? null;
  await toBody();
  await p.keyboard.press("ControlOrMeta+k");
  await p.keyboard.press("r");
  await p.keyboard.press("Shift+Slash");
  await p.waitForTimeout(400);
  assert(((await call("receiveStatus"))?.id ?? null) === jobBefore, "面板还在加载时按 r 不应开始收取");
  assert(await p.locator("[data-shortcut-help]").count() === 0, "面板还在加载时按 ? 不应打开快捷键说明");
  // 还没出来时再按一次是要关掉它：分块到了以后也不再弹出来
  await p.keyboard.press("ControlOrMeta+k");
  release();
  await p.waitForTimeout(600);
  assert(await palette.count() === 0, "加载期间再按 ⌘K 应关掉面板");
  await p.unroute(chunk);
  await openPalette();
  await p.keyboard.press("Escape");
  await palette.waitFor({ state: "detached" });
  // 空闲时提前加载：分块加载好以后，按下 ⌘K 紧接着打的字都进输入框
  await open("/?fail=0");
  await until(() => p.evaluate(() => {
    const names = performance.getEntriesByType("resource").map((entry) => entry.name);
    return ["PaletteDialog.tsx", "useCommands.ts", "commandSearch.ts"].every((file) => names.some((name) => name.includes("/src/features/commands/" + file)));
  }), "空闲时提前加载命令面板", 10000);
  await p.waitForTimeout(300);
  await toBody();
  await p.keyboard.press("ControlOrMeta+k");
  await p.keyboard.type("proxy");
  await palette.waitFor();
  assert(await input.inputValue() === "proxy", "提前加载好以后紧接着打的字应进输入框：" + JSON.stringify(await input.inputValue()));
  await p.keyboard.press("Escape");
  await palette.waitFor({ state: "detached" });

  at("命令旁的快捷键");
  await accountSearch.click();
  await openPalette();
  assert((await command("showShortcuts").locator("[data-keys]").textContent()) === "?", "键盘快捷键旁应显示 ?");
  assert((await command("focusMailSearch").locator("[data-keys]").textContent()) === "/", "搜索邮件旁应显示 /");
  assert((await command("focusAccountSearch").locator("[data-keys]").textContent()) === (mac ? "⌘F" : "CtrlF"), "搜索侧栏邮箱旁的按键");
  assert(await command("focusAccountSearch").getAttribute("aria-keyshortcuts") === (mac ? "Meta+F" : "Control+F"), "读屏的快捷键写法");
  assert(await command("receiveAll").getAttribute("aria-keyshortcuts") === "R", "范围是全部时 R 标在收取全部邮箱上");
  assert(await command("receiveCurrent").count() === 0, "范围是全部时不单独列出收取当前范围");
  const sections = await palette.locator("[data-command-section]").evaluateAll(els => els.map(el => el.dataset.commandSection));
  assert(sections.join() === "mail,view,manage", "没输入时命令按邮件、查看、管理分开：" + sections);
  await p.keyboard.press("Escape");
  await palette.waitFor({ state: "detached" });

  at("搜索命令并执行");
  // 打开面板前焦点在「搜索邮件」框里：从面板打开的窗口关掉以后，焦点回到这里，不是固定的某个按钮
  const mailSearch = p.getByRole("searchbox", { name: "搜索邮件" });
  const backToSearch = what => until(async () => (await active()).label === "搜索邮件", what + "关掉后焦点应回到打开面板前的位置", 3000);
  await mailSearch.focus();
  await runFirst("代理", '[data-command="openProxyPool"]');
  const pool = p.locator("[data-proxy-pool]");
  await closeWith(pool);
  await backToSearch("代理池");
  await runFirst("本地 Api", '[data-command="openLocalApi"]');
  const localApi = p.getByRole("dialog", { name: "本地 API 服务" });
  await closeWith(localApi);
  await backToSearch("本地 API 窗口");
  // 打完字马上回车：按框里现在的字执行，不执行上一次结果里的第一项
  await openPalette();
  await input.fill("转发规则");
  await p.keyboard.press("Enter");
  const forward = p.locator("[role=dialog][data-forward-dialog]");
  await closeWith(forward);
  await backToSearch("转发规则窗口");
  // 上一次的结果是空的，紧接着改成查得到的字就回车：同样按框里的字执行，回车不能被吞掉
  await openPalette();
  await search("代理池x");
  await palette.locator("[data-command-empty]").waitFor();
  await input.evaluate((el) => {
    const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
    setValue.call(el, "代理池");
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
  });
  await palette.waitFor({ state: "detached" });
  await closeWith(pool);
  await backToSearch("代理池");
  for (const [text, id, name] of [["新建分组", "createGroup", "新建分组"], ["收发设置", "openReceiveSettings", "收发设置"], ["邮局服务器", "openServers", "邮局服务器管理"],
    ["添加微软", "addMicrosoft", "添加账号"], ["批量导入", "importAccounts", "添加账号"], ["备份", "openBackup", "备份与恢复"], ["换电脑", "openBackup", "备份与恢复"]]) {
    await runFirst(text, '[data-command="' + id + '"]');
    await closeWith(p.getByRole("dialog", { name }));
    await backToSearch(name);
  }
  // 打开面板前焦点不在任何地方（页面本身）：关掉以后回到界面上对应的按钮，不落回页面本身
  for (const [text, id, name, entry] of [["新建分组", "createGroup", "新建分组", "[data-group-create-entry]"], ["添加邮箱", "addAccount", "添加账号", "[data-add-account-entry]"],
    ["收发设置", "openReceiveSettings", "收发设置", 'button[aria-label="收发设置"]'], ["本地 Api", "openLocalApi", "本地 API 服务", "[data-more-entry]"]]) {
    await toBody();
    await runFirst(text, '[data-command="' + id + '"]');
    await closeWith(p.getByRole("dialog", { name }));
    await until(() => focusMatches(entry), name + "关掉后焦点应回到界面上的入口按钮", 3000);
  }

  at("面板里的键盘移动");
  const current = () => palette.evaluate((root) => {
    const all = [...root.querySelectorAll("[role=option]")];
    const id = root.querySelector("[role=combobox]").getAttribute("aria-activedescendant");
    const el = id ? document.getElementById(id) : null;
    const selected = all.filter((option) => option.getAttribute("aria-selected") === "true");
    return { at: all.indexOf(el), total: all.length, same: selected.length === 1 && selected[0] === el };
  });
  const expectAt = async (at, what) => {
    const now = await current();
    assert(now.same, what + "：aria-activedescendant 和 aria-selected 应指向同一项");
    assert(now.at === (at < 0 ? now.total + at : at), what + "：应选中第 " + at + " 项，实际 " + now.at + " / " + now.total);
  };
  await openPalette();
  await expectAt(0, "打开时");
  await p.keyboard.press("ArrowDown");
  await expectAt(1, "按 ↓");
  await p.keyboard.press("ArrowUp");
  await expectAt(0, "按 ↑");
  await p.keyboard.press("ArrowUp");
  await expectAt(-1, "第一项再按 ↑ 转到最后一项");
  await p.keyboard.press("ArrowDown");
  await expectAt(0, "最后一项再按 ↓ 回到第一项");
  await p.keyboard.press("End");
  await expectAt(-1, "End");
  await p.keyboard.press("Home");
  await expectAt(0, "Home");
  await p.keyboard.press("End");
  await search("文件夹", '[data-command="folderAll"]');
  await until(async () => (await current()).at === 0, "换了查询回到第一项", 3000);
  await expectAt(0, "换了查询");
  // 点选项执行：焦点一直留在输入框里，执行后面板关掉
  await search("收发", '[data-command="openReceiveSettings"]');
  await command("openReceiveSettings").click();
  await palette.waitFor({ state: "detached" });
  await closeWith(p.getByRole("dialog", { name: "收发设置" }));

  at("切换筛选");
  // 文件夹是几选一：当前这个标「当前」，不写「已开启」
  await openPalette();
  await search("切到", '[data-command="folderAll"]');
  assert(await command("folderAll").getAttribute("data-command-state") === "current", "全部邮件应标为当前");
  const folderText = await command("folderAll").innerText();
  assert(folderText.includes("当前") && !folderText.includes("已开启"), "当前文件夹的文字：" + JSON.stringify(folderText));
  assert(await command("folderInbox").getAttribute("data-command-state") === null, "别的文件夹不标");
  await p.keyboard.press("Escape");
  await palette.waitFor({ state: "detached" });
  const unreadChip = p.getByRole("group", { name: "快速筛选" }).getByRole("button", { name: "未读", exact: true });
  assert(await unreadChip.getAttribute("aria-pressed") === "false", "一开始没开未读筛选");
  await openPalette();
  await search("只看未读", '[data-command="filterUnread"]');
  assert(await command("filterUnread").getAttribute("data-command-state") === "off", "面板里应显示没开");
  await p.keyboard.press("Enter");
  await palette.waitFor({ state: "detached" });
  await until(async () => await unreadChip.getAttribute("aria-pressed") === "true", "执行后未读筛选开着");
  await openPalette();
  await search("只看未读", '[data-command="filterUnread"]');
  assert(await command("filterUnread").getAttribute("data-command-state") === "on", "面板里应显示开着");
  await p.keyboard.press("Enter");
  await palette.waitFor({ state: "detached" });
  await until(async () => await unreadChip.getAttribute("aria-pressed") === "false", "再执行一次就关掉");

  at("聚焦搜索框");
  await runFirst("搜索邮件", '[data-command="focusMailSearch"]');
  await until(async () => (await active()).label === "搜索邮件", "焦点应在邮件搜索框里", 3000);

  at("收取全部与需要确认的命令");
  const before = (await call("receiveStatus"))?.id ?? null;
  await runFirst("收取全部邮箱", '[data-command="receiveAll"]');
  const job = await until(async () => {
    const current = await call("receiveStatus");
    return current && current.id !== before && !current.running ? current : null;
  }, "收取全部邮箱结束", 30000);
  assert(job.total === (await call("accountList")).length, "应收取全部邮箱：" + job.total);
  await p.getByText("收信结束", { exact: true }).waitFor();
  const unreadQuery = { text: "", addresses: [], unread: true, since: null, verification: false };
  const unreadBefore = (await call("mailList", { kind: "all" }, "all", 0, 1, null, unreadQuery)).total;
  assert(unreadBefore > 0, "收取后应有未读邮件");
  const folders = p.getByRole("group", { name: "邮件文件夹" });
  await folders.getByRole("button", { name: "已发送", exact: true }).click();
  await openPalette();
  await search("全部标为已读", '[data-command="readAll"]');
  assert(await command("readAll").getAttribute("aria-disabled") === "true", "已发送里不能全部标为已读");
  assert((await command("readAll").innerText()).includes("已发送里的邮件不用标为已读"), "应写明不能用的原因");
  await p.keyboard.press("Enter");
  await p.waitForTimeout(200);
  assert(await palette.locator("[data-command-confirm]").count() === 0 && await palette.isVisible(), "不可用的命令回车无效");
  await p.keyboard.press("Escape");
  await palette.waitFor({ state: "detached" });
  await folders.getByRole("button", { name: "全部邮件", exact: true }).click();
  await openPalette();
  await search("全部标为已读", '[data-command="readAll"]');
  await p.keyboard.press("Enter");
  const confirm = palette.locator("[data-command-confirm]");
  await confirm.waitFor();
  assert((await confirm.innerText()).includes("范围：全部收件箱 · 全部邮件"), "确认视图应写明范围");
  await until(async () => (await active()).tag === "BUTTON" && await p.evaluate(() => document.activeElement.textContent === "标为已读"), "默认焦点在确认按钮上", 3000);
  // 切到确认视图时对话框没有重新打开，读屏只读拿到焦点的按钮：按钮的说明要指向问题和范围
  const described = await p.evaluate(() => (document.activeElement.getAttribute("aria-describedby") ?? "").split(" ").map((id) => document.getElementById(id)?.textContent ?? null));
  assert(described.length === 2 && described[0] === "把这里的未读邮件全部标为已读，并写回服务器？" && described[1] === "范围：全部收件箱 · 全部邮件",
    "确认按钮的说明：" + JSON.stringify(described));
  await p.keyboard.press("Escape");
  await confirm.waitFor({ state: "detached" });
  assert(await palette.isVisible(), "确认视图里按 Esc 只回到列表");
  await until(async () => (await active()).role === "combobox", "回到列表后焦点在输入框", 3000);
  assert(await input.inputValue() === "全部标为已读", "回到列表时输入的字还在");
  await p.keyboard.press("Enter");
  await confirm.waitFor();
  await confirm.getByRole("button", { name: "标为已读" }).click();
  await palette.waitFor({ state: "detached" });
  await p.locator("[data-sonner-toast]").filter({ hasText: "已将 " + unreadBefore + " 封标为已读" }).first().waitFor();
  assert((await call("mailList", { kind: "all" }, "all", 0, 1, null, unreadQuery)).total === 0, "全部标为已读后不应还有未读");

  at("组字时不查不执行");
  await openPalette();
  const firstBefore = await options.first().getAttribute("data-command");
  await input.evaluate((el) => {
    const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
    el.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true, data: "" }));
    setValue.call(el, "daili");
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await p.waitForTimeout(300);
  assert(await input.inputValue() === "daili", "拼音应留在框里");
  assert(await palette.locator("[data-command-empty]").count() === 0 && await options.first().getAttribute("data-command") === firstBefore, "组字时不拿拼音去搜");
  await input.evaluate((el) => el.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true, isComposing: true })));
  await p.waitForTimeout(300);
  assert(await palette.isVisible() && await p.locator("[role=dialog]").count() === 1, "组字时的回车不执行命令");
  await input.evaluate((el) => {
    const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
    setValue.call(el, "代理");
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: "代理" }));
  });
  await until(async () => await options.first().getAttribute("data-command") === "openProxyPool", "上屏以后才按「代理」搜");
  await p.keyboard.press("Escape");
  await palette.waitFor({ state: "detached" });

  at("收取当前范围");
  // 记下界面发起的收取：范围和文件夹
  await p.evaluate(async () => {
    const { api } = await import("/src/ipc/index.ts");
    window.__starts = [];
    if (!api.__recording) {
      const start = api.receiveStart;
      api.receiveStart = (...args) => { window.__starts.push(JSON.parse(JSON.stringify(args))); return start(...args); };
      api.__recording = true;
    }
  });
  const finished = async (from) => until(async () => {
    const now = await call("receiveStatus");
    return now && now.id !== from && !now.running ? now : null;
  }, "收取结束", 30000);
  const someone = (await call("accountList")).find((a) => a.state !== "error" && a.state !== "auth_required");
  await p.locator('[role=option][data-account-id="' + someone.id + '"]').click();
  await until(async () => (await title()).includes(someone.email), "选中这个邮箱");
  await openPalette();
  await search("收取当前范围", '[data-command="receiveCurrent"]');
  assert((await command("receiveCurrent").innerText()).startsWith("收取所选账号邮件"), "选中邮箱时标题跟着范围：" + await command("receiveCurrent").innerText());
  assert(await command("receiveCurrent").getAttribute("aria-keyshortcuts") === "R", "R 标在收取当前范围上");
  let from = (await call("receiveStatus"))?.id ?? null;
  await p.keyboard.press("Enter");
  await palette.waitFor({ state: "detached" });
  await finished(from);
  let startedWith = await p.evaluate(() => window.__starts.at(-1));
  assert(JSON.stringify(startedWith) === JSON.stringify([{ kind: "accounts", ids: [someone.id] }, "incoming", "sync"]), "收的是这个邮箱的收件：" + JSON.stringify(startedWith));
  await folders.getByRole("button", { name: "已发送", exact: true }).click();
  await openPalette();
  await search("收取当前范围", '[data-command="receiveCurrent"]');
  assert((await command("receiveCurrent").innerText()).startsWith("获取已发送"), "看已发送时的标题：" + await command("receiveCurrent").innerText());
  from = (await call("receiveStatus"))?.id ?? null;
  await p.keyboard.press("Enter");
  await palette.waitFor({ state: "detached" });
  await finished(from);
  startedWith = await p.evaluate(() => window.__starts.at(-1));
  assert(JSON.stringify(startedWith) === JSON.stringify([{ kind: "accounts", ids: [someone.id] }, "sent", "sync"]), "看已发送时收的是已发送：" + JSON.stringify(startedWith));
  await folders.getByRole("button", { name: "全部邮件", exact: true }).click();

  at("几千个邮箱里跳转");
  await open("/?count=3000&fail=0");
  const all = await call("accountList");
  assert(all.length === 3000, "应有三千个邮箱：" + all.length);
  const target = all.slice(2850).find(a => a.groupId !== null);
  assert(target, "要一个在分组里的邮箱");
  await layout(312, ["g" + target.groupId]);
  await p.locator("[role=option][data-account-id]").first().waitFor();
  assert(await p.locator('[role=option][data-account-id="' + target.id + '"]').count() === 0, "它所在的分组应折叠着");
  await accountSearch.fill("zzz");
  await p.getByText("没有符合条件的账号", { exact: true }).waitFor();
  await openPalette();
  const started = Date.now();
  await search(target.email.toUpperCase(), '[data-jump-account="' + target.id + '"]');
  results.jumpMs = Date.now() - started;
  assert(results.jumpMs < 1500, "三千个邮箱里找一个地址用了 " + results.jumpMs + " 毫秒");
  const firstSection = await palette.locator("[data-command-section]").first().getAttribute("data-command-section");
  assert(firstSection === "accounts", "输入里有 @ 时邮箱排在最前：" + firstSection);
  await p.keyboard.press("Enter");
  await palette.waitFor({ state: "detached" });
  const row = p.locator('[role=option][data-account-id="' + target.id + '"]');
  await until(async () => await row.count() && await row.getAttribute("aria-selected") === "true", "侧栏选中这个邮箱");
  await until(() => row.evaluate((el) => {
    const box = el.getBoundingClientRect(), list = el.closest("[role=listbox]").getBoundingClientRect();
    return box.top >= list.top && box.bottom <= list.bottom;
  }), "侧栏滚到这个邮箱", 5000);
  assert(await accountSearch.inputValue() === "", "挡住它的侧栏搜索应清掉");
  await until(async () => (await title()).includes(target.email), "邮件列表的标题应是这个邮箱");
  await until(async () => (await active()).list, "跳过去以后焦点在邮件列表上", 3000);
  const [local, domain] = target.email.split("@");
  await openPalette();
  await search(local + " " + domain.split(".")[0]);
  await palette.locator('[data-jump-account="' + target.id + '"]').waitFor();
  await search(domain);
  await until(async () => await palette.locator("[data-jump-account]").count() === 8, "常见域名只列 8 个邮箱");
  const more = await palette.locator("[data-command-more]").innerText();
  assert(/^另有 \d+ 个邮箱也符合/.test(more), "应说明还有多少个邮箱符合：" + more);
  results.more = more;
  await search("海外", '[data-jump-group="3"]');
  await p.keyboard.press("Enter");
  await palette.waitFor({ state: "detached" });
  await until(async () => (await title()) === "海外仓", "跳到分组");
  await until(async () => (await active()).list, "跳到分组后焦点在邮件列表上", 3000);
  await runFirst("待清理", '[data-jump-group="4"]');
  await until(async () => (await title()) === "待清理", "跳到空分组");
  await p.getByText("这个分组没有账号", { exact: true }).waitFor();
  await runFirst("未分组", '[data-jump-group="none"]');
  await until(async () => (await title()) === "未分组", "跳到未分组");
  await openPalette();
  await search("nobody-at-all@example.invalid");
  await until(async () => (await palette.locator("[data-command-empty]").innerText().catch(() => "")) === "没有匹配的命令、邮箱、别名或分组", "没有匹配时的说明");
  await p.keyboard.press("Escape");
  await palette.waitFor({ state: "detached" });

  at("更多菜单与侧栏宽度");
  await open("/?fail=0");
  const moreButton = p.getByRole("button", { name: "更多", exact: true });
  await moreButton.click();
  const items = await p.getByRole("menuitem").evaluateAll(els => els.map(el => el.getAttribute("aria-label") || el.textContent.replace(/[⌘?]|Ctrl|K$/g, "").trim()));
  for (const name of ["按清单选中账号", "邮局服务器管理", "别名簿", "本地 API 服务", "转发规则", "代理池", "备份与恢复", "命令面板", "键盘快捷键"]) assert(items.some(item => item.startsWith(name)), "更多菜单里缺少 " + name + "：" + items.join("、"));
  assert(await p.locator("[data-more-item]").count() === 9, "更多菜单应有九项");
  await p.getByRole("menuitem", { name: /^键盘快捷键/ }).click();
  const help = p.locator("[role=dialog][data-shortcut-help]");
  await help.waitFor();
  await p.keyboard.press("Escape");
  await help.waitFor({ state: "detached" });
  await until(async () => (await active()).more, "说明窗口关掉后焦点回到「更多」", 3000);
  for (const width of [240, 312]) {
    await layout(width, []);
    await p.locator("[role=option][data-account-id]").first().waitFor();
    const fit = await p.evaluate(() => {
      const aside = document.querySelector("aside").getBoundingClientRect();
      return [...document.querySelectorAll("aside header button")].map(b => ({ name: b.getAttribute("aria-label"), right: b.getBoundingClientRect().right, edge: aside.right }));
    });
    assert(fit.length === 3, "顶部应只有新建分组、更多、添加账号三个按钮：" + fit.map(b => b.name).join("、"));
    for (const b of fit) assert(b.right <= b.edge, "侧栏宽 " + width + " 时「" + b.name + "」越过了右边界");
    const addText = await p.locator("aside header").getByRole("button", { name: "添加账号" }).innerText();
    assert(addText === (width === 312 ? "添加账号" : ""), "侧栏宽 " + width + " 时「添加账号」的文字：" + JSON.stringify(addText));
  }

  return { ok: true, ...results };
  } catch (error) {
    throw Error("【" + stage + "】" + (error && error.message ? error.message : error));
  } finally {
    await p.evaluate(() => localStorage.setItem("freemail.layout", JSON.stringify({ state: { sidebarWidth: 312, listWidth: 352, collapsedGroups: [] }, version: 1 }))).catch(() => {});
    await p.goto(origin + "/").catch(() => {});
  }
}
