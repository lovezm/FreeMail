// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号。
// 覆盖界面局部出错不白屏（错误边界）：
// 全局错误（页面错误、未处理的 Promise 拒绝）只记在内存里、记录前打码、不弹提示条；
// 阅读窗格出错时只有这一栏换成出错提示（可拖动的顶部条带、能滚动的容器本身不设拖动区域、摘要、重试、复制错误详情、重新载入窗口、后台收取不受影响），
// 侧栏和列表照常能用（搜索账号、按 J 移动并打开下一封，换了信出错提示随之消失，点回坏的那封又出错），焦点不被抢走；复制出来的详情有错误、调用栈行列号、组件栈、版本、平台、
// 打过码的全局错误，没有邮箱地址、主题、正文、密钥和程序页面的地址，也不重复列这次自己的错；剪贴板写不进时给全选好的只读文本框；
// 重试以后邮件还是坏的，焦点落在新提示的「重试」上；换一封邮件自动恢复；换范围时提示不会卡住，回到原范围又出错；换文件夹清掉选中；
// 对话框开着时出错：浮出卡片、对话框消失、body 的 pointer-events 和兄弟节点的 aria-hidden 恢复、侧栏照常能点、
// 提示条区域和拖文件导入还在，点「关闭」后不再出错、命令面板能打开；对话框那一层出错不误伤别的层：转发规则编辑到一半时
// 代理池开着、对话框那一层出错，代理池跟着关掉，转发规则窗口和填的内容还在，点卡片的「关闭」以后也还在；添加账号窗口出错时
// 坏的导入结果跟着清掉，关掉以后再打开不再出错；侧栏出错：出错的那一刻侧栏里的窗口开关就清掉（按清单选中开着时出错，
// 拖文件导入马上恢复；按 J、⌘K 照常），顶部条带给红黄绿按钮留位置、拖动宽度的把手还在、点「重试」先关掉出错期间又打开的窗口再恢复；
// 邮件列表出错：只有列表换成出错提示，收发设置跟着关掉，侧栏照常，重试前先关掉出错期间又打开的收发设置；
// 最外层出错：只剩复制和重新载入，拖进来的文件被兜底拦下，重新载入后恢复。
// 地址参数：从根地址起跑，脚本自己带上 ?fail=0&crashMail=<编号> 刷新页面。
// 启动 pnpm dev 后，在项目根目录运行：
//   npx --package @playwright/cli playwright-cli -s=error-boundary open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=error-boundary run-code --filename=tests/browser/error-boundary.playwright.js
//   npx --package @playwright/cli playwright-cli -s=error-boundary close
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
  // 界面状态要改程序在用的那一份仓库：开发服务器热更新过的文件，程序是带 ?t= 时间戳导入的，
  // 直接 import("/src/stores/ui.ts") 可能拿到另一份实例。按程序里实际引用它的文件（比如 App.tsx）里写的导入地址取
  const ui = (action, arg) => p.evaluate(async ([action, arg]) => {
    const live = async (from, target) => {
      const source = await (await fetch(from)).text();
      const quoted = target.replace(/[.*+?^${}()|[\]\\/]/g, "\\$&");
      const url = new RegExp("[\"'](" + quoted + "(?:\\?[^\"']*)?)[\"']").exec(source)?.[1];
      if (!url) throw Error("找不到 " + target + " 在 " + from + " 里的导入地址");
      return import(url);
    };
    const { useUi } = await live("/src/App.tsx", "/src/stores/ui.ts");
    const { useReader } = await live("/src/features/mail/MessageListPane.tsx", "/src/features/mail/useMailbox.ts");
    const { useTasks } = await live("/src/features/add-account/closeAddAccount.ts", "/src/stores/tasks.ts");
    const open = { openNote: "openNoteDialog", openForward: "openForward", closeForward: "closeForward", openProxyPool: "openProxyPool",
      openSelectByList: "openSelectByList", openReceiveSettings: "openReceiveSettings" };
    if (open[action]) useUi.getState()[open[action]](...(arg === null ? [] : [arg]));
    // 对话框开着时把目标换成坏数据：备注窗口渲染时读 null 的 note 出错
    if (action === "breakNote") useUi.setState({ noteTargets: [null] });
    // 别名簿的搜索词给成数字：打开时 term.trim() 出错，出在侧栏那一层
    if (action === "breakAliasBook") useUi.getState().openAliasBook({ search: 42 });
    // 导入结果给成坏数据（jobId 为空、缺其余字段），再打开添加账号：常驻的批量导入页读它时出错，出在对话框那一层
    if (action === "breakImport") {
      useTasks.getState().setImportResult({ jobId: null });
      useUi.getState().openAddDialog("imap");
    }
    // 按收件地址筛选的清单给成 null：邮件列表渲染时读它的 length 出错，出在列表那一层。原来的条件留着，修好时放回去
    if (action === "breakSearch") {
      window.__savedSearch = useReader.getState().search;
      useReader.setState({ search: { ...window.__savedSearch, addresses: null } });
    }
    if (action === "fixSearch") useReader.setState({ search: window.__savedSearch });
    // 编辑账号的编号给成 Symbol：App 自己渲染 key={editId} 时出错，归最外层管
    if (action === "breakRoot") useUi.setState({ editingAccountId: Symbol("坏数据") });
    const s = useUi.getState();
    return {
      noteTargets: s.noteTargets, aliasBook: s.aliasBook, forwardOpen: s.forwardOpen, proxyPoolOpen: s.proxyPoolOpen,
      selectByListOpen: s.selectByListOpen, receiveSettingsOpen: s.receiveSettingsOpen, addOpen: s.addDialog.open,
      importResult: useTasks.getState().importResult,
    };
  }, [action ?? null, arg ?? null]);
  // 错误记录放在全局对象上，另一份模块实例读到的也是同一份
  const recent = () => p.evaluate(async () => (await import("/src/lib/errorLog.ts")).recentErrors());
  // 剪贴板换成记录，不碰系统剪贴板
  const recordClipboard = () => p.evaluate(() => {
    window.__copied = window.__copied ?? [];
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (text) => { window.__copied.push(text); } } });
  });
  const refuseClipboard = () => p.evaluate(() => {
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async () => { throw new DOMException("不允许写剪贴板", "NotAllowedError"); } } });
  });
  const copiedCount = () => p.evaluate(() => window.__copied.length);
  const lastCopied = () => p.evaluate(() => window.__copied[window.__copied.length - 1]);
  const focusedMail = () => p.evaluate(() => {
    const id = document.activeElement?.getAttribute("data-mail-id");
    return id === null || id === undefined ? null : Number(id);
  });
  const focusIs = (id, what) => until(async () => (await focusedMail()) === id, what + "：焦点应在邮件 " + id, 3000);
  const button = id => p.locator('button[data-mail-id="' + id + '"]');
  const pageIds = () => p.locator("button[data-mail-id]").evaluateAll(els => els.map(el => Number(el.dataset.mailId)));
  const toBody = () => p.evaluate(() => { if (document.activeElement instanceof HTMLElement) document.activeElement.blur(); });
  const heading = () => p.locator("article h2").innerText().catch(() => "");
  const crashCount = () => p.locator("[data-crash]").count();
  const labels = (scope) => scope.locator("button").evaluateAll(els => els.map(el => el.textContent.trim()));
  // 出错提示里能滚动、又设了拖动区域的元素个数：Windows、Linux 上点这种元素的滚动条会变成拖窗口
  const scrollDrag = (scope) => scope.locator("[data-tauri-drag-region]").evaluateAll(els => els.filter(el => ["auto", "scroll"].includes(getComputedStyle(el).overflowY)).length);
  const pointerEvents = () => p.evaluate(() => document.body.style.pointerEvents);
  // 开着几个对话框。用 CSS 选择器数：又开一个模态窗口时 Radix 给别的加 aria-hidden，按角色数会漏掉
  const dialogCount = () => p.locator('[role="dialog"]').count();
  // 带一个文件的拖放事件，派发到 body 上；返回 dispatchEvent 的结果（被阻止默认行为时为 false）
  const dragFile = (type) => p.evaluate((type) => {
    const data = new DataTransfer();
    data.items.add(new File(["someone@example.com"], "accounts.txt", { type: "text/plain" }));
    return document.body.dispatchEvent(new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: data }));
  }, type);
  const EMAIL_LIKE = /[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+\.[A-Za-z]/;
  // 虚构的 40 位令牌
  const TOKEN = "Zx9kQ2mV7pL4tR8wB1nC6dF3gH5jK0sA2eY7uI9o";
  const SECRETS = ["secret", "203.0.113.7", "someone@", "SECRET123", "token=", TOKEN];
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("准备");
  await p.goto(origin + "/?fail=0");
  await guard();
  await p.locator("[data-account-id]").first().waitFor();
  const visible = await p.locator("[data-account-id]").evaluateAll(els => els.map(el => Number(el.dataset.accountId)));
  const owner = (await call("accountList")).find(a => visible.includes(a.id) && a.state !== "error" && a.state !== "auth_required");
  assert(owner, "模拟数据里没有可用的账号");
  // 示例邮件的编号是「账号编号 * 1000 + 序号」，第二封（序号 1）给成坏数据
  const crashId = owner.id * 1000 + 1;
  results.crashId = crashId;
  await p.goto(origin + "/?fail=0&crashMail=" + crashId);
  await guard();
  await recordClipboard();
  const ownerScope = { kind: "accounts", ids: [owner.id] };

  at("收取");
  await p.locator('[data-account-id="' + owner.id + '"]').click();
  const before = (await call("receiveStatus"))?.id ?? null;
  await p.keyboard.press("r");
  await until(async () => { const s = await call("receiveStatus"); return s && s.id !== before && !s.running; }, "收取结束");
  const ids = await until(async () => { const list = await pageIds(); return list.length === 50 ? list : null; }, "第一页 50 封");
  assert(ids[1] === crashId, "坏数据的那封应是第二封：" + ids[1]);
  const items = (await call("mailList", ownerScope, "all", 0, 50)).items;
  const subjectOf = id => items.find(r => r.id === id).subject;

  at("全局错误只记录、打码、不弹提示");
  const loggedBefore = (await recent()).length;
  await p.evaluate((token) => {
    window.dispatchEvent(new ErrorEvent("error", { error: new Error("连不上代理服务器：socks5://user:secret@203.0.113.7:1080，收件人 someone@example.com，令牌 " + token) }));
    void Promise.reject(new Error("请求 https://example.com/verify?token=SECRET123#x 失败"));
  }, TOKEN);
  const logged = await until(async () => { const list = await recent(); return list.length >= Math.min(20, loggedBefore + 2) && list.some(e => e.source === "rejection") ? list : null; }, "记下两条全局错误");
  const loggedText = JSON.stringify(logged);
  for (const secret of SECRETS) assert(!loggedText.includes(secret), "错误记录里不应有 " + secret + "：" + loggedText);
  assert(logged.some(e => e.source === "error" && e.text.includes("socks5://***@*.*.*.*:1080") && e.text.includes("s***@e***.com")), "页面错误应打过码记下：" + loggedText);
  assert(logged.some(e => e.source === "rejection" && e.text.includes("https://example.com/verify 失败")), "未处理的拒绝应打过码记下：" + loggedText);
  await p.waitForTimeout(300);
  assert(await p.locator("[data-sonner-toast]").filter({ hasText: /代理服务器|example\.com\/verify/ }).count() === 0, "全局错误不应弹提示条");

  at("只有阅读窗格出错");
  await button(ids[0]).click();
  await until(async () => (await heading()) === subjectOf(ids[0]), "第一封的正文标题出现");
  await button(crashId).click();
  const reader = p.locator('main [data-crash="reader"]');
  await reader.waitFor();
  assert(await crashCount() === 1, "只应有阅读窗格一处出错提示");
  assert(await reader.getByRole("alert").innerText() === "这一块出错了", "出错提示的标题");
  const summary = await reader.locator("[data-crash-summary]").innerText();
  assert(summary.includes("matchAll"), "摘要应写明原因：" + summary);
  assert(await reader.locator("header[data-tauri-drag-region]").count() === 1, "出错提示顶部应留可拖动窗口的条带");
  assert(await scrollDrag(reader) === 0, "能滚动的容器本身不能设拖动区域（点滚动条会变成拖窗口）");
  assert(JSON.stringify(await labels(reader)) === JSON.stringify(["重试", "复制错误详情", "重新载入窗口"]), "按钮：" + JSON.stringify(await labels(reader)));
  assert(await reader.getByText("后台收取不受影响", { exact: false }).count() === 1, "应说明后台收取不受影响");
  assert(await p.locator("[data-account-id]").count() > 0, "侧栏应还在");
  assert((await pageIds()).length === 50, "列表应还在");
  await focusIs(crashId, "出错提示不抢焦点");

  at("侧栏和列表照常能用");
  // 搜这个邮箱自己的地址：它还列着，选中不变（搜成别的会把它筛掉、清掉选中，阅读窗格跟着回到空白页）
  const search = p.getByPlaceholder("搜索邮箱、备注或服务器");
  await search.fill(owner.email);
  await until(async () => await p.locator("[data-account-id]").count() === 1, "侧栏搜索只剩这个邮箱");
  assert(await reader.count() === 1, "搜索账号时出错提示应还在");
  await search.fill("");
  await until(async () => await p.locator("[data-account-id]").count() > 1, "清空搜索后别的邮箱回来");
  assert(await reader.count() === 1 && await crashCount() === 1, "出错提示应一直在");
  await toBody();
  await p.keyboard.press("j");
  await focusIs(ids[2], "按 j 从正在读的那封往下走");
  // J 直接打开下一封：换了信，出错提示随之消失；点回坏的那封，出错提示又出现
  await until(async () => (await heading()) === subjectOf(ids[2]), "按 j 打开下一封");
  assert(await crashCount() === 0, "换信以后出错提示应消失");
  await button(crashId).click();
  await reader.waitFor();
  assert(await crashCount() === 1, "点回坏的那封，出错提示又出现");

  at("复制错误详情");
  const copiedBefore = await copiedCount();
  await reader.getByRole("button", { name: "复制错误详情" }).click();
  await until(async () => await copiedCount() === copiedBefore + 1, "复制了一份");
  await until(async () => (await reader.getByRole("status").innerText()) === "已复制", "同一块里写「已复制」");
  const report = await lastCopied();
  results.reportLines = report.split("\n").length;
  const version = await call("appVersion");
  const platform = await p.evaluate(() => navigator.userAgent);
  for (const piece of ["matchAll", "PlainLetter", "MessageBody", "版本：" + version, "平台：" + platform, "出错的区域：reader",
    "s***@e***.com", "socks5://***@*.*.*.*:1080", "https://example.com/verify", "未处理的 Promise 拒绝", "页面错误"]) {
    assert(report.includes(piece), "详情里应有 " + piece + "：\n" + report);
  }
  assert(/MailLinks\.tsx:\d+:\d+/.test(report), "调用栈应保留文件和行列号：\n" + report);
  assert(!EMAIL_LIKE.test(report), "详情里不应有邮箱地址：" + EMAIL_LIKE.exec(report)?.[0]);
  for (const secret of [owner.email, subjectOf(crashId), "这是一封浏览器预览使用的示例邮件", origin, "界面渲染错误", ...SECRETS]) {
    assert(!report.includes(secret), "详情里不应有 " + secret + "：\n" + report);
  }

  at("复制失败时手动复制");
  await refuseClipboard();
  await reader.getByRole("button", { name: "复制错误详情" }).click();
  const manual = reader.locator("textarea[data-crash-manual]");
  await manual.waitFor();
  await reader.getByText("没能写入剪贴板", { exact: false }).waitFor();
  const box = await until(async () => {
    const state = await manual.evaluate(el => ({ readOnly: el.readOnly, matched: el.value.includes("matchAll"), focused: document.activeElement === el, all: el.selectionStart === 0 && el.selectionEnd === el.value.length && el.value.length > 0 }));
    return state.focused && state.all ? state : null;
  }, "手动复制框拿到焦点并全选", 3000);
  assert(box.readOnly && box.matched, "手动复制框应只读、内容是错误详情：" + JSON.stringify(box));
  await recordClipboard();

  at("重试");
  await reader.getByRole("button", { name: "重试" }).click();
  // 邮件还是坏的：复位以后马上又出错。旧提示被卸掉、焦点掉到 body，新提示接住焦点
  await until(() => p.evaluate(() => {
    const el = document.activeElement;
    return el?.textContent === "重试" && !!el.closest('main [data-crash="reader"]');
  }), "焦点落在新提示的「重试」上", 5000);
  assert(await crashCount() === 1, "重试以后仍只有一处出错提示");
  assert(await manual.count() === 0, "新提示不带上次的手动复制框");

  at("换信自动恢复");
  await toBody();
  await p.keyboard.press("j");
  await focusIs(ids[2], "按 j 从正在读的那封往下走");
  await p.keyboard.press("Enter");
  await until(async () => (await heading()) === subjectOf(ids[2]), "正文标题变成下一封");
  assert(await crashCount() === 0, "换信以后出错提示应消失");

  at("换范围不卡住");
  await button(crashId).click();
  await reader.waitFor();
  await p.getByRole("button", { name: /^全部收件箱/ }).click();
  await until(async () => await crashCount() === 0, "换到全部收件箱后出错提示消失");
  await p.getByText("未选择邮件", { exact: true }).waitFor();
  await p.locator('[data-account-id="' + owner.id + '"]').click();
  // 同一封仍选着：回到原范围又出错，说明复位规则和阅读窗格判断显示哪封的规则一致
  await reader.waitFor();
  await p.getByRole("group", { name: "邮件文件夹" }).getByRole("button", { name: "收件箱", exact: true }).click();
  await until(async () => await crashCount() === 0, "换文件夹后出错提示消失");
  await p.getByText("未选择邮件", { exact: true }).waitFor();

  at("对话框层");
  await ui("openNote", [{ id: owner.id, email: owner.email, note: null }]);
  await p.getByRole("dialog").waitFor();
  assert(await pointerEvents() === "none", "对话框开着时 body 不接收指针");
  await ui("breakNote");
  const card = p.locator('[data-crash="dialogs"]');
  await card.waitFor();
  await until(async () => await p.getByRole("dialog").count() === 0, "出错的对话框消失");
  await until(async () => await pointerEvents() === "", "body 的 pointer-events 恢复");
  assert(await p.locator('[data-aria-hidden="true"]').count() === 0, "兄弟节点的 aria-hidden 应恢复");
  assert(await card.getByRole("alert").innerText() === "这个窗口出错了", "卡片标题");
  assert(JSON.stringify(await labels(card)) === JSON.stringify(["关闭", "复制错误详情", "重新载入窗口"]), "卡片按钮：" + JSON.stringify(await labels(card)));
  assert(await p.locator('section[aria-label^="通知"]').count() === 1, "提示条区域应还在");
  await p.getByRole("button", { name: /^全部收件箱/ }).click();
  await p.getByRole("heading", { name: "全部收件箱" }).waitFor();
  await p.locator('[data-account-id="' + owner.id + '"]').click();
  assert(await card.count() === 1, "点侧栏不影响出错卡片");
  await dragFile("dragenter");
  await p.locator("[data-import-drop-overlay]").waitFor();
  await dragFile("dragleave");
  await p.locator("[data-import-drop-overlay]").waitFor({ state: "detached" });
  await card.getByRole("button", { name: "关闭" }).click();
  await card.waitFor({ state: "detached" });
  await p.waitForTimeout(300);
  assert(await crashCount() === 0, "关闭以后不应再出错");
  assert((await ui("state")).noteTargets === null, "出错的对话框应已关掉");
  assert(await pointerEvents() === "", "body 的 pointer-events 仍应为空");
  await p.keyboard.press("ControlOrMeta+k");
  const palette = p.locator("[data-command-palette]");
  await palette.waitFor();
  await p.keyboard.press("Escape");
  await palette.waitFor({ state: "detached" });

  at("对话框层不误伤别的层");
  // 转发规则在侧栏那一层；编辑到一半时打开代理池（对话框那一层），再让对话框那一层出错
  await ui("openForward");
  const forward = p.locator("[data-forward-dialog]");
  await forward.getByRole("button", { name: "新建规则" }).click();
  await p.locator('[data-forward-dialog="editor"]').waitFor();
  const hook = forward.getByLabel("目标地址");
  await hook.fill("https://example.com/hook-unsaved");
  await ui("openProxyPool");
  await until(async () => await p.locator("[data-proxy-pool]").count() === 1 && await dialogCount() === 2, "代理池窗口出现");
  await ui("breakNote");
  await card.waitFor();
  // 出错的那一刻就清掉这一层自己的开关；别的层的不动
  const crashed = await ui("state");
  assert(crashed.noteTargets === null && crashed.proxyPoolOpen === false, "对话框那一层的开关应在出错时清掉：" + JSON.stringify(crashed));
  assert(crashed.forwardOpen === true, "转发规则窗口的开关不应被清掉");
  await until(async () => await dialogCount() === 1, "只剩转发规则窗口");
  assert(await p.locator('[data-forward-dialog="editor"]').count() === 1, "转发规则编辑页应还在");
  assert(await hook.inputValue() === "https://example.com/hook-unsaved", "填的内容应还在");
  // 转发规则窗口是模态的，body 不接收指针，但卡片自己接收：点「关闭」打到的就是卡片上的按钮
  const closeButton = card.getByRole("button", { name: "关闭" });
  const hit = await closeButton.evaluate(el => { const r = el.getBoundingClientRect(); return document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2) === el; });
  assert(hit, "卡片上的「关闭」应点得到");
  await closeButton.click();
  await card.waitFor({ state: "detached" });
  await p.waitForTimeout(300);
  assert(await crashCount() === 0, "关闭以后不应再出错");
  assert((await ui("state")).forwardOpen === true, "点卡片的「关闭」不应关掉转发规则窗口");
  assert(await p.locator('[data-forward-dialog="editor"]').count() === 1, "转发规则编辑页应还在");
  assert(await hook.inputValue() === "https://example.com/hook-unsaved", "没保存的内容应还在");
  await ui("closeForward");
  await until(async () => await dialogCount() === 0 && await pointerEvents() === "", "转发规则窗口关掉");

  at("添加账号窗口出错");
  await ui("breakImport");
  await card.waitFor();
  assert((await card.locator("[data-crash-summary]").innerText()).includes("TypeError"), "卡片摘要写明原因");
  // 走的是添加账号窗口自己的收尾：坏的导入结果跟着清掉，再打开不会马上又出同一个错
  const afterImport = await ui("state");
  assert(afterImport.addOpen === false && afterImport.importResult === null, "出错时应走添加账号窗口的收尾：" + JSON.stringify(afterImport));
  await card.getByRole("button", { name: "关闭" }).click();
  await card.waitFor({ state: "detached" });
  await p.locator("[data-add-account-entry]").click();
  await p.getByRole("dialog", { name: "添加账号" }).waitFor();
  await p.waitForTimeout(300);
  assert(await crashCount() === 0, "再打开添加账号不应出错");
  await p.keyboard.press("Escape");
  await until(async () => await dialogCount() === 0 && await pointerEvents() === "", "添加账号窗口关掉");

  at("侧栏层");
  // 按清单选中开着时侧栏出错：它跟着侧栏卸掉，开关也要马上清掉，不然拖进窗口的文件一律被当成是给它的
  await ui("openSelectByList");
  await p.locator("[data-list-drop-zone]").waitFor();
  await ui("breakAliasBook");
  const side = p.locator('aside [data-crash="sidebar"]');
  await side.waitFor();
  assert(await crashCount() === 1, "只有侧栏出错");
  const sideState = await ui("state");
  assert(sideState.aliasBook === null && sideState.selectByListOpen === false, "侧栏的窗口开关应在出错时清掉：" + JSON.stringify(sideState));
  await until(async () => await dialogCount() === 0 && await pointerEvents() === "", "按清单选中窗口跟着消失");
  await dragFile("dragenter");
  await p.locator("[data-import-drop-overlay]").waitFor();
  await dragFile("dragleave");
  await p.locator("[data-import-drop-overlay]").waitFor({ state: "detached" });
  const strip = side.locator("header[data-tauri-drag-region]");
  assert(await strip.count() === 1, "侧栏出错提示顶部应留可拖动窗口的条带");
  const padding = await strip.evaluate(el => getComputedStyle(el).paddingLeft);
  const mac = /Mac OS X|Macintosh/.test(platform);
  assert(padding === (mac ? "78px" : "16px"), "侧栏条带的左边距（macOS 给红黄绿按钮留位置）：" + padding);
  assert(await p.getByRole("separator", { name: "调整账号栏宽度" }).count() === 1, "拖动宽度的把手应还在");
  const listed = await pageIds();
  const other = listed.find(id => id !== crashId);
  assert(other, "列表里要有一封好的邮件");
  const otherSubject = await button(other).locator("span.block").first().innerText();
  await button(other).click();
  await until(async () => (await heading()) === otherSubject, "侧栏出错时列表和阅读窗格照常");
  // 快捷键照常：按 J 往下走，⌘K 打开命令面板
  await toBody();
  await p.keyboard.press("j");
  await focusIs(listed[listed.indexOf(other) + 1], "侧栏出错时按 j 往下走");
  await p.keyboard.press("ControlOrMeta+k");
  await palette.waitFor();
  await p.keyboard.press("Escape");
  await palette.waitFor({ state: "detached" });
  // 出错期间又打开别名簿（比如从命令面板）：重试前先关掉，免得复位后马上又画出同一个出错的窗口
  await ui("breakAliasBook");
  await side.getByRole("button", { name: "重试" }).click();
  await p.locator('[data-account-id="' + owner.id + '"]').waitFor();
  await p.waitForTimeout(300);
  assert(await crashCount() === 0, "重试以后侧栏恢复");
  assert((await ui("state")).aliasBook === null, "出错的别名簿应已关掉");

  at("列表层");
  await ui("openReceiveSettings");
  await p.getByRole("dialog", { name: "收发设置" }).waitFor();
  const headingBefore = await heading();
  await ui("breakSearch");
  const list = p.locator('section[data-shortcut-area="list"] [data-crash="list"]');
  await list.waitFor();
  assert(await crashCount() === 1, "只有邮件列表出错");
  assert(await list.locator("header[data-tauri-drag-region]").count() === 1, "列表出错提示顶部应留可拖动窗口的条带");
  assert(await list.locator("header").innerText() === "邮件列表", "条带上写明是哪一栏");
  assert(JSON.stringify(await labels(list)) === JSON.stringify(["重试", "复制错误详情", "重新载入窗口"]), "按钮：" + JSON.stringify(await labels(list)));
  assert((await ui("state")).receiveSettingsOpen === false, "收发设置的开关应在出错时清掉");
  await until(async () => await dialogCount() === 0 && await pointerEvents() === "", "收发设置窗口跟着消失");
  assert(await p.getByRole("separator", { name: "调整邮件列表宽度" }).count() === 1, "拖动宽度的把手应还在");
  assert(await heading() === headingBefore, "阅读窗格照常显示正在读的邮件");
  await search.fill(owner.email);
  await until(async () => await p.locator("[data-account-id]").count() === 1, "列表出错时侧栏搜索照常");
  await search.fill("");
  await until(async () => await p.locator("[data-account-id]").count() > 1, "清空搜索后别的邮箱回来");
  // 出错期间又打开收发设置；数据修好以后重试：先关掉它再恢复
  await ui("openReceiveSettings");
  await ui("fixSearch");
  await list.getByRole("button", { name: "重试" }).click();
  await until(async () => (await pageIds()).length > 0, "重试以后列表恢复");
  await p.waitForTimeout(300);
  assert(await crashCount() === 0, "重试以后不应再出错");
  assert((await ui("state")).receiveSettingsOpen === false && await dialogCount() === 0, "重试前应先关掉收发设置");

  at("最外层");
  await ui("breakRoot");
  const root = p.locator('[data-crash="root"]');
  await root.waitFor();
  assert(await p.getByText("预览模式：", { exact: false }).count() === 0, "最外层出错时整个界面换成出错提示");
  assert(await root.getByRole("alert").innerText() === "界面出错了", "全窗口标题");
  assert(JSON.stringify(await labels(root)) === JSON.stringify(["复制错误详情", "重新载入窗口"]), "全窗口按钮：" + JSON.stringify(await labels(root)));
  assert(await root.locator("header[data-tauri-drag-region]").count() === 1, "全窗口出错提示顶部应留可拖动窗口的条带");
  assert(await scrollDrag(root) === 0, "全窗口出错提示里能滚动的容器本身不能设拖动区域");
  const rootBefore = await copiedCount();
  await root.getByRole("button", { name: "复制错误详情" }).click();
  await until(async () => await copiedCount() === rootBefore + 1, "最外层复制了一份");
  await until(async () => (await root.getByRole("status").innerText()) === "已复制", "最外层写「已复制」");
  const rootReport = await lastCopied();
  assert(rootReport.includes("出错的区域：root") && rootReport.includes("Symbol"), "最外层详情：\n" + rootReport);
  assert(!EMAIL_LIKE.test(rootReport), "最外层详情里不应有邮箱地址：" + EMAIL_LIKE.exec(rootReport)?.[0]);
  for (const secret of [owner.email, origin, ...SECRETS]) assert(!rootReport.includes(secret), "最外层详情里不应有 " + secret);
  // ImportFileDrop 跟着卸掉了，拖进来的文件由兜底拦下默认行为
  assert(await dragFile("dragover") === false, "dragover 应被拦下");
  assert(await dragFile("drop") === false, "drop 应被拦下");
  const loaded = p.waitForEvent("load");
  await root.getByRole("button", { name: "重新载入窗口" }).click();
  await loaded;
  await guard();
  assert(await crashCount() === 0, "重新载入以后恢复");

  return { ok: true, ...results };
  } catch (error) {
    throw Error("【" + stage + "】" + (error && error.message ? error.message : error));
  } finally {
    await p.reload().catch(() => {});
  }
}
