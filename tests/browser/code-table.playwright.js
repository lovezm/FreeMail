// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号。
// 覆盖「取码表」：三处入口（侧栏右键菜单的选中邮箱、分组、空白处，中栏工具条上的按钮只在范围里不止一个邮箱时出现，命令面板）；
// 每个邮箱一行、各自最新的一封，按时间从新到旧，开着时自己重查（后到的不用关了重开）；时间窗口和种类的下拉框切换；
// 复制验证码（按敏感内容写剪贴板）以后表里和邮件列表里的标签都变淡，复制验证链接、复制邮箱地址，寄给加号地址时「寄给」写出那个地址，
// 标为已用；还没收到的邮箱折叠起来，「复制这些地址」不用展开就能复制，三千个邮箱时展开也只列出一批、点「再列出」再列一批；
// 「收取这些邮箱」收完马上刷新（把每 4 秒的重查拉长到十分钟，确认是收取结束触发的刷新）；时钟提示；关掉以后焦点回到打开它的按钮；
// 模拟层的查询规则和后端一致（每个邮箱一行、只认收件箱和垃圾箱、时间窗口、种类、编号上限、起点下限、报错不回显）；
// 多于 5000 个邮箱时不查，说明上限；对话框的分块还在加载时按 r、? 不落到邮件列表上；收到了的行换了顺序以后约半秒内点不中表格（指针下换成了别的邮箱），
// 过了这段时间照常点；从侧栏右键菜单连续开关两次，焦点都回到账号列表；回到前台马上重查；一次都没读出来过又一直出错时不再自动重查、留「重试」，
// 读出来过以后出错照旧重查。顺带检查右键菜单：按着键没拖动过就松开不执行菜单项（菜单往上挪、盖住指针时会落在某一项上；
// 先悬停移动过、关掉再打开也一样；macOS 的 Control 加左键松开也一样），按住键拖到某一项再松开、左键点、键盘照旧执行。
// 地址参数（脚本会自己带上刷新页面）：?fail=0；最后两段是 ?count=3000&fail=0 和 ?count=5001&fail=0
// 启动 pnpm dev 后，在项目根目录运行：
//   npx --package @playwright/cli playwright-cli -s=code-table open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=code-table run-code --filename=tests/browser/code-table.playwright.js
//   npx --package @playwright/cli playwright-cli -s=code-table close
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
  /** 调一次接口，返回报错（没报错时为 null） */
  const failure = (name, ...args) => p.evaluate(async ([name, args]) => {
    const { api } = await import("/src/ipc/index.ts");
    try { await api[name](...args); return null; } catch (e) { return { code: e.code, message: e.message }; }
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
  /** 马上收下一封邮件（默认验证码），邮件时间是若干秒前；recipient 是收件地址，默认邮箱本身。返回整行 */
  const deliver = (accountId, secondsAgo, kind = "code", recipient = null) => p.evaluate(([id, ago, kind, recipient]) =>
    globalThis.__freemailWatchDeliver(id, { receivedAt: Date.now() - ago * 1000, kind, recipient }), [accountId, secondsAgo, kind, recipient]);
  const copied = () => p.evaluate(() => window.__copied.slice());
  const stubClipboard = () => p.evaluate(() => {
    window.__copied = [];
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (text) => { window.__copied.push(text); } } });
  });
  const table = p.locator("[role=dialog][data-code-table]");
  const summary = table.locator("[data-code-summary]");
  const tableRow = id => table.locator('tr[data-code-row="' + id + '"]');
  /** 表里收到了的邮箱，从上到下 */
  const foundIds = () => table.locator("tr[data-code-row]").evaluateAll(els => els.map(el => Number(el.dataset.codeRow)));
  const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
  /** 等表里收到了的邮箱正好是这几个、按这个顺序；超时时写出最后看到的 */
  const waitRows = async (want, what) => {
    let last = [];
    try {
      await until(async () => same(last = await foundIds(), want), what);
    } catch (error) {
      throw Error(error.message + "：应为 " + want.join(",") + "，最后看到的是 " + last.join(","));
    }
  };
  const menu = p.locator("[role=menu]");
  const closeTable = async () => {
    await table.getByRole("button", { name: "关闭", exact: true }).click();
    await table.waitFor({ state: "detached" });
  };
  const open = async (query) => {
    await p.goto(origin + "/" + query);
    await guard();
    await stubClipboard();
    await p.locator("[data-account-id]").first().waitFor();
  };
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("对话框的分块还在加载时按的键不落到邮件列表上");
  // 让取码表的分块晚一点到，模拟第一次打开、还在加载的那段时间
  const chunk = "**/src/features/mail/CodeTableDialog.tsx*";
  let releaseChunk = () => {};
  const gate = new Promise((resolve) => { releaseChunk = resolve; });
  await p.route(chunk, async (route) => { await gate; await route.continue(); });
  await open("?fail=0");
  const listbox = p.locator("[data-shortcut-area=sidebar] [role=listbox]");
  const jobBefore = (await call("receiveStatus"))?.id ?? null;
  const firstBox = await listbox.boundingBox();
  await p.mouse.click(firstBox.x + 3, firstBox.y + firstBox.height / 2, { button: "right" });
  await menu.locator("[data-code-table-menu]").click();
  await menu.waitFor({ state: "detached" });
  await p.evaluate(() => { if (document.activeElement instanceof HTMLElement) document.activeElement.blur(); });
  await p.keyboard.press("r");
  await p.keyboard.press("Shift+Slash");
  releaseChunk();
  await table.waitFor();
  await p.unroute(chunk);
  assert(((await call("receiveStatus"))?.id ?? null) === jobBefore, "加载时按 r 不应开始收取");
  assert(await p.locator("[data-shortcut-help]").count() === 0, "加载时按 ? 不应打开快捷键说明");
  await closeTable();

  at("选中四个邮箱，从侧栏右键菜单打开");
  await open("?fail=0");
  const accounts = await call("accountList");
  const visible = await p.locator("[data-account-id]").evaluateAll(els => els.map(el => Number(el.dataset.accountId)));
  // 同一个分组里四个能收的邮箱：后面收取时都收得成
  const usable = accounts.filter(a => visible.includes(a.id) && a.state !== "error" && a.state !== "auth_required" && a.usedAt === null);
  const groupId = usable.map(a => a.groupId).find(g => usable.filter(a => a.groupId === g).length >= 4);
  const [A, B, C, D] = usable.filter(a => a.groupId === groupId).slice(0, 4);
  assert(D, "模拟数据里要有同一组里四个能收的、未用的邮箱");
  const row = a => p.locator('[data-account-id="' + a.id + '"]');
  await row(A).click();
  for (const a of [B, C, D]) await row(a).click({ modifiers: ["ControlOrMeta"] });
  await row(A).click({ button: "right" });
  await menu.locator("[data-code-table-menu]").click();
  await table.waitFor();
  assert((await table.locator("[data-code-scope]").innerText()).includes("所选 4 个邮箱"), "标题写明范围：" + await table.locator("[data-code-scope]").innerText());
  await until(async () => (await summary.innerText()) === "4 个邮箱里 0 个收到了", "还没有邮件时四个都没收到");
  assert(await table.locator("[data-code-none]").count() === 1, "没有收到的时候说明一句");
  assert(await table.locator("[data-code-window]").inputValue() === "15" && await table.locator("[data-code-want]").inputValue() === "any", "默认最近 15 分钟、验证码或链接");
  assert((await table.locator("[data-code-clock-hint]").innerText()).includes("时钟不准"), "有时钟提示");

  at("开着时后到的邮件自己出现，按时间从新到旧，每个邮箱一行");
  await deliver(A.id, 120);
  const aNew = await deliver(A.id, 30);
  const bLink = await deliver(B.id, 200, "link");
  const cOld = await deliver(C.id, 600);
  await waitRows([A.id, B.id, C.id], "每 4 秒重查一次，不用关了重开");
  assert(await tableRow(A.id).getAttribute("data-mail-id") === String(aNew.id), "A 取最新的那封");
  assert((await tableRow(A.id).locator("[data-mail-code]").innerText()) === aNew.code, "A 的验证码");
  assert(await tableRow(B.id).locator("[data-mail-link]").count() === 1 && await tableRow(B.id).locator("[data-mail-code]").count() === 0, "B 只有链接");
  assert((await tableRow(A.id).locator("[data-code-age]").innerText()).endsWith("秒前"), "收到多久了：" + await tableRow(A.id).locator("[data-code-age]").innerText());
  assert((await tableRow(C.id).locator("[data-code-age]").innerText()) === "10 分钟前", "C 收到 10 分钟了");
  assert((await summary.innerText()) === "4 个邮箱里 3 个收到了", "摘要：" + await summary.innerText());

  at("还没收到的折叠着，不展开也能复制地址");
  const toggle = table.locator("[data-code-waiting-toggle]");
  assert((await toggle.innerText()).includes("还没收到的 1 个邮箱"), "折叠条写明个数：" + await toggle.innerText());
  assert(await toggle.getAttribute("aria-expanded") === "false" && await table.locator("[data-code-waiting-list]").count() === 0, "默认折叠，不画名单");
  await table.locator("[data-code-copy-waiting]").click();
  await until(async () => (await copied()).at(-1) === D.email, "复制的是还没收到的那个地址");
  await toggle.click();
  assert(await toggle.getAttribute("aria-expanded") === "true", "展开");
  assert(same(await table.locator("[data-code-waiting-row]").evaluateAll(els => els.map(el => Number(el.dataset.codeWaitingRow))), [D.id]), "展开后列出 D");

  at("时间窗口和种类");
  const windowSelect = table.locator("[data-code-window]");
  const wantSelect = table.locator("[data-code-want]");
  await windowSelect.selectOption("5");
  await waitRows([A.id, B.id], "最近 5 分钟：10 分钟前的 C 不算");
  await wantSelect.selectOption("code");
  await waitRows([A.id], "只看验证码：只带链接的 B 不算");
  await wantSelect.selectOption("link");
  await waitRows([B.id], "只看验证链接");
  await windowSelect.selectOption("1440");
  await wantSelect.selectOption("any");
  await waitRows([A.id, B.id, C.id], "最近 24 小时、验证码或链接");
  await windowSelect.selectOption("15");
  await waitRows([A.id, B.id, C.id], "回到最近 15 分钟");

  at("复制验证码、链接、地址，复制过的变淡，寄给加号地址，标为已用");
  const codeChip = tableRow(A.id).locator("button[data-mail-code]");
  assert(await codeChip.getAttribute("data-copied") === null, "还没复制时不淡");
  await codeChip.click();
  await until(async () => (await copied()).at(-1) === aNew.code, "复制了 A 的验证码");
  await until(async () => await codeChip.getAttribute("data-copied") === "true", "复制过的验证码变淡");
  await tableRow(B.id).locator("button[data-mail-link]").click();
  await until(async () => (await copied()).at(-1) === bLink.link, "复制了 B 的验证链接");
  await tableRow(C.id).locator("[data-copy-address]").click();
  await until(async () => (await copied()).at(-1) === C.email, "复制了 C 的地址");
  // D 收到一封寄给它自己加号地址的：「寄给」写出那个地址，其余的是直接寄给邮箱的。
  // 收到前指针停在最上面 A 的验证码上；D 插到最上面以后，指针下就成了 D 的验证码：刚换了行时点下去不能复制成 D 的
  const [local, domain] = D.email.split("@");
  const plus = local + "+shop@" + domain;
  const chipBox = await codeChip.boundingBox();
  const cx = chipBox.x + chipBox.width / 2, cy = chipBox.y + chipBox.height / 2;
  await p.mouse.move(cx, cy);
  const copiedBefore = (await copied()).length;
  const dMail = await deliver(D.id, 10, "code", plus);
  for (const end = Date.now() + 15000; !same(await foundIds(), [D.id, A.id, B.id, C.id]); await p.waitForTimeout(20)) {
    assert(Date.now() < end, "等待超时：D 收到以后排在最前");
  }
  await p.mouse.click(cx, cy);
  assert(await table.locator("tbody[data-settling]").count() === 1, "点的时候还在换行以后的那半秒里");
  await until(async () => await table.locator("tbody[data-settling]").count() === 0, "半秒以后表格又接点击", 3000);
  assert(!(await copied()).slice(copiedBefore).includes(dMail.code), "刚换了行时点下去不复制成别的邮箱的验证码");
  await p.mouse.click(cx, cy);
  await until(async () => (await copied()).at(-1) === dMail.code, "过了这段时间照常点到指针下那一行");
  assert((await tableRow(D.id).locator("[data-code-via]").innerText()) === plus, "寄给加号地址");
  assert(await tableRow(A.id).locator("[data-code-direct]").count() === 1, "直接寄给邮箱的写一个横线");
  assert(await table.locator("[data-code-waiting]").count() === 0 && await table.locator("[data-code-all-found]").count() === 1, "都收到了就没有折叠条");
  await tableRow(C.id).locator("[data-code-mark-used]").click();
  await until(async () => await tableRow(C.id).locator("[data-code-used]").count() === 1, "C 标为已用");
  assert((await call("accountList")).find(a => a.id === C.id).usedAt !== null, "C 真的标上了");
  await closeTable();
  // 邮件列表里同一封的标签也是淡的
  const listChip = p.locator('li[data-mail-row="' + aNew.id + '"] button[data-mail-code]');
  await listChip.waitFor();
  assert(await listChip.getAttribute("data-copied") === "true", "邮件列表里同一封也变淡");

  at("从侧栏右键菜单连续开关两次，焦点都回到账号列表");
  const listFocused = () => p.evaluate(() => { const el = document.activeElement; return el?.getAttribute("role") === "listbox" && !!el.closest("[data-shortcut-area=sidebar]"); });
  for (const round of [1, 2]) {
    await row(A).click({ button: "right" });
    await menu.locator("[data-code-table-menu]").click();
    await table.waitFor();
    if (round === 1) await closeTable();
    else { await p.keyboard.press("Escape"); await table.waitFor({ state: "detached" }); }
    await until(listFocused, `第 ${round} 次关掉以后焦点回到账号列表`, 3000);
  }

  at("中栏工具条和命令面板");
  const toolbarButton = p.locator("[data-code-table-button]");
  await toolbarButton.click();
  await table.waitFor();
  assert((await table.locator("[data-code-scope]").innerText()).includes("所选 4 个邮箱"), "工具条打开的是中栏的范围");
  await waitRows([D.id, A.id, B.id, C.id], "重新打开时照样列出");
  await p.keyboard.press("Escape");
  await table.waitFor({ state: "detached" });
  await until(() => p.evaluate(() => document.activeElement?.hasAttribute("data-code-table-button")), "关掉以后焦点回到工具条上的按钮", 3000);
  await p.evaluate(() => { if (document.activeElement instanceof HTMLElement) document.activeElement.blur(); });
  await p.keyboard.press("ControlOrMeta+k");
  const palette = p.locator("[data-command-palette]");
  await palette.waitFor();
  await palette.getByRole("combobox").fill("取码表");
  await until(async () => (await palette.locator("[role=option]").first().getAttribute("data-command")) === "codeTable", "搜「取码表」排第一");
  await p.keyboard.press("Enter");
  await table.waitFor();
  assert((await table.locator("[data-code-scope]").innerText()).includes("所选 4 个邮箱"), "命令面板打开的是当前范围");
  await closeTable();
  // 只选一个邮箱时工具条上没有这个按钮；命令面板里照样能开
  await row(A).click();
  await until(async () => await toolbarButton.count() === 0, "只有一个邮箱时工具条上不显示");

  at("右键菜单：按着键没拖动过就松开不执行菜单项，拖过去、左键点、键盘照旧");
  const group = (await call("groupList")).find(g => g.id === groupId);
  const groupHeader = p.locator("button[data-group-header]", { hasText: group.name });
  /** 在「查看本组邮件」上按顺序派发指针事件（[类型, 横向偏移, 附加字段]），返回中栏看的分组 */
  const gesture = (steps) => p.evaluate(async (steps) => {
    const url = performance.getEntriesByType("resource").map(e => e.name).find(n => /\/src\/stores\/ui\.ts(\?|$)/.test(n)) ?? "/src/stores/ui.ts";
    const { useUi } = await import(url);
    const item = [...document.querySelectorAll("[role=menu] [role=menuitem]")].find(el => el.textContent === "查看本组邮件");
    const r = item.getBoundingClientRect();
    for (const [type, dx, extra] of steps) {
      item.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, pointerId: 1, pointerType: "mouse", clientX: r.left + 20 + dx, clientY: r.top + r.height / 2, ...extra }));
    }
    return useUi.getState().groupMailbox?.id ?? null;
  }, steps);
  const viewedGroup = () => p.evaluate(async () => {
    const url = performance.getEntriesByType("resource").map(e => e.name).find(n => /\/src\/stores\/ui\.ts(\?|$)/.test(n)) ?? "/src/stores/ui.ts";
    return (await import(url)).useUi.getState().groupMailbox?.id ?? null;
  });
  const showAll = () => p.evaluate(async () => {
    const url = performance.getEntriesByType("resource").map(e => e.name).find(n => /\/src\/stores\/ui\.ts(\?|$)/.test(n)) ?? "/src/stores/ui.ts";
    const { useUi } = await import(url);
    useUi.getState().showAllInboxes();
  });
  // 用派发的 contextmenu 打开菜单：中间不夹带真实的松开，下面派发的那一次松开就是「打开菜单的那次按键松开」
  const openGroupMenu = async () => {
    await groupHeader.evaluate((el) => {
      const r = el.getBoundingClientRect();
      el.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2, clientX: r.left + 40, clientY: r.top + r.height / 2 }));
    });
    await menu.waitFor();
  };
  await showAll();
  // 菜单打开以后先悬停移动（没按键），按 Esc 关掉，再原地右键打开：没拖动就松开右键，不执行
  await openGroupMenu();
  assert(await gesture([["pointermove", 0, { buttons: 0 }], ["pointermove", 10, { buttons: 0 }], ["pointermove", 20, { buttons: 0 }]]) === null, "悬停不执行");
  await p.keyboard.press("Escape");
  await menu.waitFor({ state: "detached" });
  await openGroupMenu();
  assert(await gesture([["pointerup", 0, { button: 2 }]]) === null && await menu.count() === 1, "先悬停过、关掉再打开，没拖动就松开右键不执行，菜单还开着");
  // macOS 上 Control 加左键打开菜单，松开的是左键：没拖动就松开也不执行
  assert(await gesture([["pointerup", 0, { button: 0 }]]) === null && await menu.count() === 1, "Control 加左键原地松开不执行");
  // 按住右键拖到这一项再松开：照旧执行
  assert(await gesture([["pointermove", 0, { buttons: 2 }], ["pointermove", 12, { buttons: 2 }], ["pointerup", 12, { button: 2 }]]) === groupId, "按住右键拖到某一项再松开照旧执行");
  await menu.waitFor({ state: "detached" });
  // 拖动执行过一次以后，再原地右键打开、没拖动就松开：不执行（每次松开判断完记录清零）
  await showAll();
  await openGroupMenu();
  assert(await gesture([["pointerup", 0, { button: 2 }]]) === null && await menu.count() === 1, "拖动执行过一次以后，下一次没拖动的松开不执行");
  // 键盘照旧：下箭头到第一项、回车
  await p.keyboard.press("ArrowDown");
  await p.keyboard.press("Enter");
  await menu.waitFor({ state: "detached" });
  await until(async () => (await viewedGroup()) === groupId, "键盘选中「查看本组邮件」照旧执行", 3000);
  // 左键点照旧：下面从这个菜单左键点「取码表」打开表格

  at("收取这些邮箱，收完马上刷新");
  // 把表格每 4 秒的重查拉长到十分钟：之后表格里出现的新行只能来自收取结束时的那次刷新
  await p.evaluate(async () => {
    const { CODE_TABLE_POLL_MS } = await import("/src/features/mail/codeTable.ts");
    const original = window.setInterval;
    window.__restoreInterval = () => { window.setInterval = original; };
    window.__stretched = 0;
    window.setInterval = (fn, ms, ...rest) => {
      if (ms !== CODE_TABLE_POLL_MS) return original(fn, ms, ...rest);
      window.__stretched++;
      return original(fn, 600_000, ...rest);
    };
  });
  // 从分组头上的右键菜单左键点「取码表」打开：范围是整个分组
  await groupHeader.click({ button: "right" });
  await menu.locator("[data-code-table-menu]").click();
  await table.waitFor();
  assert((await table.locator("[data-code-scope]").innerText()).includes(group.name), "标题是组名");
  const members = accounts.filter(a => a.groupId === groupId);
  // 窗口放到 24 小时：示例邮件是几小时前的，收下来以后同组的其他邮箱也会出现
  await windowSelect.selectOption("1440");
  await until(async () => (await summary.innerText()) === `${members.length} 个邮箱里 4 个收到了`, "收取前只有刚才那四个：" + members.length);
  assert(await p.evaluate(() => window.__stretched) > 0, "表格的重查确实用了被拉长的定时器");
  const receiveButton = table.locator("[data-code-receive]");
  assert(await receiveButton.isEnabled(), "没在收取时能点");
  await receiveButton.click();
  await until(async () => (await receiveButton.innerText()).includes("正在收取") && await receiveButton.isDisabled(), "收取中不能再点");
  const job = await until(async () => { const s = await call("receiveStatus"); return s && !s.running && s; }, "收取结束", 30000);
  assert(job.total === members.length, "收的是这一组的全部邮箱：" + job.total);
  const okMembers = members.filter(a => !job.errors.some(e => e.accountId === a.id));
  await until(async () => (await foundIds()).length === okMembers.length, "收完马上刷新，不等下一轮重查", 3000);
  assert(await receiveButton.isEnabled(), "收完又能点了");
  results.afterReceive = { members: members.length, found: okMembers.length };
  // 回到前台马上重查：窗口在后台时到了一封，切回来就出现在最上面（重查仍被拉长着，只能是回到前台触发的）
  const last = (await foundIds()).at(-1);
  await p.evaluate(() => {
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => window.__visibility ?? "visible" });
    window.__visibility = "hidden";
    document.dispatchEvent(new Event("visibilitychange", { bubbles: true }));
  });
  await deliver(last, 1, "code");
  await p.evaluate(() => { window.__visibility = "visible"; document.dispatchEvent(new Event("visibilitychange", { bubbles: true })); });
  await until(async () => (await foundIds())[0] === last, "回到前台马上重查", 3000);
  await p.evaluate(() => { delete document.visibilityState; delete window.__visibility; });
  await closeTable();
  await p.evaluate(() => window.__restoreInterval());

  at("空白处的右键菜单：全部邮箱");
  const box = await listbox.boundingBox();
  await p.mouse.click(box.x + 3, box.y + box.height / 2, { button: "right" });
  await menu.waitFor();
  await menu.locator("[data-code-table-menu]").click();
  await table.waitFor();
  assert((await table.locator("[data-code-scope]").innerText()).includes("全部邮箱"), "标题是全部邮箱");
  await until(async () => (await summary.innerText()).startsWith(accounts.length + " 个邮箱里"), "全部邮箱都算上");
  await closeTable();

  at("模拟层的查询规则和后端一致");
  // 只认收件箱和垃圾箱这一条由 Node 测试（和核心库共用的样例）覆盖：模拟数据里的已发送不带验证码
  await deliver(B.id, 20, "code");
  const newer = await deliver(B.id, 5, "code");
  // 每个邮箱一行，取最新的；重复的编号只算一次，不存在的编号不算错；种类和窗口照后端
  let got = await call("mailLatestVerifications", [B.id, B.id, 987654], Date.now() - 15 * 60_000, "code");
  assert(same(got.map(r => r.id), [newer.id]), "每个邮箱一行、取最新的：" + got.map(r => r.id));
  got = await call("mailLatestVerifications", [A.id, B.id], Date.now() - 60_000, "link");
  assert(same(got.map(r => r.id), []), "一分钟以内没有链接邮件");
  got = await call("mailLatestVerifications", [A.id, B.id], Date.now() - 15 * 60_000, "any");
  assert(same(got.map(r => r.accountId), [B.id, A.id]), "按时间从新到旧：" + got.map(r => r.accountId));
  const many = Array.from({ length: 5001 }, (_, i) => 1_000_001 + i);
  let error = await failure("mailLatestVerifications", many, Date.now() - 60_000, "any");
  assert(error?.code === "invalid" && error.message.includes("5000") && !error.message.includes("1000001"), "编号上限：" + JSON.stringify(error));
  const early = Date.now() - 7 * 24 * 3600_000 - 60_000;
  error = await failure("mailLatestVerifications", [A.id], early, "any");
  assert(error?.code === "invalid" && error.message.includes("7 天") && !error.message.includes(String(early)), "起点下限：" + JSON.stringify(error));
  error = await failure("mailLatestVerifications", [A.id], Date.now() - 60_000, "Code");
  assert(error?.code === "invalid" && !error.message.includes("Code"), "种类：" + JSON.stringify(error));

  at("一次都没读出来过又一直出错时不再自动重查，读出来过以后出错照旧");
  await p.evaluate(async () => {
    const { api } = await import("/src/ipc/index.ts");
    window.__calls = 0;
    window.__broken = true;
    window.__original = api.mailLatestVerifications;
    api.mailLatestVerifications = async (...args) => {
      window.__calls++;
      if (window.__broken) throw { code: "db", message: "模拟：数据库忙" };
      return window.__original(...args);
    };
  });
  const pollMs = await p.evaluate(async () => (await import("/src/features/mail/codeTable.ts")).CODE_TABLE_POLL_MS);
  const errorLine = table.locator("[data-code-error]");
  const blank = await listbox.boundingBox();
  await p.mouse.click(blank.x + 3, blank.y + blank.height / 2, { button: "right" });
  await menu.locator("[data-code-table-menu]").click();
  await table.waitFor();
  await errorLine.waitFor();
  assert((await summary.innerText()) === "没能读出取码表" && (await errorLine.innerText()).includes("模拟：数据库忙"), "说明没读出来和原因");
  const callsAfterError = await p.evaluate(() => window.__calls);
  // 要证明没再查，只能等过一轮重查的时间
  await p.waitForTimeout(pollMs + 1500);
  assert(await p.evaluate(() => window.__calls) === callsAfterError, "没读出来过时不再每 4 秒重查一次");
  assert(await errorLine.count() === 1, "报错一直留着，不一闪一闪");
  await p.evaluate(() => { window.__broken = false; });
  await errorLine.getByRole("button", { name: "重试", exact: true }).click();
  await until(async () => (await summary.innerText()).startsWith(accounts.length + " 个邮箱里") && await errorLine.count() === 0, "点「重试」读出来了");
  // 读出来过以后再出错：表格留着，照旧重查，恢复以后报错消失
  await p.evaluate(() => { window.__broken = true; });
  const callsBroken = await p.evaluate(() => window.__calls);
  await errorLine.waitFor({ timeout: pollMs * 2 + 2000 });
  await until(async () => await p.evaluate(() => window.__calls) >= callsBroken + 2, "读出来过以后出错照旧重查", pollMs * 3 + 2000);
  assert((await summary.innerText()).startsWith(accounts.length + " 个邮箱里"), "出错时表格的数据留着");
  await p.evaluate(() => { window.__broken = false; });
  await errorLine.waitFor({ state: "detached", timeout: pollMs * 2 + 2000 });
  await closeTable();
  await p.evaluate(async () => { (await import("/src/ipc/index.ts")).api.mailLatestVerifications = window.__original; });

  at("三千个邮箱：还没收到的分批列出");
  await open("?count=3000&fail=0");
  const all = await call("accountList");
  assert(all.length === 3000, "应有三千个邮箱");
  const bigBox = await listbox.boundingBox();
  await p.mouse.click(bigBox.x + 3, bigBox.y + bigBox.height / 2, { button: "right" });
  await menu.waitFor();
  const opened = Date.now();
  await menu.locator("[data-code-table-menu]").click();
  await table.waitFor();
  await until(async () => (await summary.innerText()) === "3000 个邮箱里 0 个收到了", "三千个都没收到");
  results.openMs = Date.now() - opened;
  assert(await table.locator("[data-code-waiting-row]").count() === 0, "折叠时一行都不画");
  await table.locator("[data-code-copy-waiting]").click();
  await until(async () => (await copied()).at(-1)?.split("\n").length === 3000, "不展开也复制了三千个地址");
  assert((await copied()).at(-1) === all.map(a => a.email).join("\n"), "一行一个，按邮箱清单的顺序");
  await table.locator("[data-code-waiting-toggle]").click();
  await until(async () => await table.locator("[data-code-waiting-row]").count() === 200, "展开后先列出 200 个");
  assert((await table.locator("[data-code-hidden]").innerText()).includes("2800"), "说明还有多少没列出");
  await table.locator("[data-code-more]").click();
  await until(async () => await table.locator("[data-code-waiting-row]").count() === 400, "再列出 200 个");
  await closeTable();

  at("多于 5000 个邮箱时不查");
  await open("?count=5001&fail=0");
  await p.evaluate(async () => {
    const { api } = await import("/src/ipc/index.ts");
    window.__latestCalls = 0;
    const original = api.mailLatestVerifications;
    api.mailLatestVerifications = (...args) => { window.__latestCalls++; return original(...args); };
  });
  const hugeBox = await listbox.boundingBox();
  await p.mouse.click(hugeBox.x + 3, hugeBox.y + hugeBox.height / 2, { button: "right" });
  await menu.waitFor();
  await menu.locator("[data-code-table-menu]").click();
  await table.waitFor();
  await until(async () => (await table.locator("[data-code-block]").count()) === 1, "说明上限");
  assert((await table.locator("[data-code-block]").innerText()).includes("5001") && (await summary.innerText()).includes("5000"), "写明个数和上限");
  assert(await p.evaluate(() => window.__latestCalls) === 0, "不去查");
  assert(await table.locator("tr[data-code-row], [data-code-waiting]").count() === 0, "不画表格");
  await closeTable();

  } catch (error) {
    throw Error("阶段「" + stage + "」失败：" + error.message);
  }
  return results;
}
