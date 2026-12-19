// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号，清单里的密码只是虚构的示例值。
// 覆盖「按清单选中账号」：侧栏搜索框里一次粘贴几百行清单（大小写混写、带显示名、有重复、别名、加号地址、整域登记、
// 没导入的地址、四段式、用空格隔开的两个地址）时不写进搜索框，而是打开对照窗口；文本框里只有认出的地址，
// 摘要里的个数和脚本独立算出来的一致，经别名换算的和没找到的两份清单都能复制；确认后清掉挡住它们的搜索和筛选、
// 展开折叠的分组，选中的个数、中栏的多选标题、右键菜单的标题一致，能用右键菜单批量移到分组；
// 账号列表里 ⌘C（其他平台 Ctrl+C）按显示顺序复制所选的地址，焦点在搜索框里时不拦，阅读窗格里留着选中的文字时照样复制地址；
// 「更多」菜单（取消后焦点回到「更多」）、列表空白处的右键菜单、命令面板也能打开这个窗口，框空着和没认出地址时摘要说明原因；
// 窗口里粘贴只放进认出的地址，全选后粘贴替换整份清单（新清单是旧清单的一部分也一样），没有选区时插在光标处，能撤销；
// 往窗口里拖文件只读出地址、不出导入遮罩、不打开添加账号，.csv 每行只取第一个地址，拖不支持的文件只提示；
// 拖到窗口外的遮罩上既不出导入遮罩、也不打开添加账号；超过五千个地址不能确认；
// 全选三千个以后右键菜单和中栏多选面板出来的耗时；关窗以后界面状态和本机存储里都没有清单内容。
// 地址参数（脚本会自己带上刷新页面）：?count=3000&fail=0
// 启动 pnpm dev 后，在项目根目录运行：
//   npx --package @playwright/cli playwright-cli -s=select-list open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=select-list run-code --filename=tests/browser/account-select-list.playwright.js
//   npx --package @playwright/cli playwright-cli -s=select-list close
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
  // 界面状态从界面用的那一份仓库里读：开发服务器热更新过的模块，界面加载的地址带 ?t=，按它实际加载的地址取
  const ui = (method, ...args) => p.evaluate(async ([method, args]) => {
    const url = performance.getEntriesByType("resource").map(e => e.name).find(n => /\/src\/stores\/ui\.ts(\?|$)/.test(n)) ?? "/src/stores/ui.ts";
    const { useUi } = await import(url);
    if (method) useUi.getState()[method](...args);
    const s = useUi.getState();
    return { selected: [...s.selectedIds], collapsed: s.collapsedGroups, add: s.addDialog.open, open: s.selectByListOpen,
      dump: JSON.stringify(s, (key, value) => (value instanceof Set ? [...value] : typeof value === "function" ? undefined : value)) };
  }, [method ?? null, args]);
  // 反复查到条件成立为止。这里的 waitForFunction 不等异步的判断函数出结果，所以自己轮询
  const until = async (check, what, timeout = 15000) => {
    for (const end = Date.now() + timeout; ;) {
      const value = await check();
      if (value) return value;
      assert(Date.now() < end, "等待超时：" + what);
      await p.waitForTimeout(100);
    }
  };
  const copied = () => p.evaluate(() => window.__copied.slice());
  const copiedCount = async () => (await copied()).length;
  const nextCopy = async (before, what) => { await until(async () => await copiedCount() > before, what); return (await copied())[before]; };
  const row = id => p.locator('[role=option][data-account-id="' + id + '"]');
  const dialog = p.locator("[role=dialog][data-select-list-dialog]");
  const textarea = dialog.getByRole("textbox", { name: "邮箱清单" });
  const summary = dialog.locator("[data-select-list-summary]");
  const confirm = dialog.locator("[data-select-list-confirm]");
  // 对话框开着时外面的内容对读屏隐藏，按角色找不到，用属性找
  const searchBox = p.locator('input[aria-label="搜索邮箱、别名、备注、分组或服务器"]');
  const listbox = p.locator("[data-shortcut-area=sidebar] [role=listbox]");
  const toastText = () => p.locator("[data-sonner-toast]:not([data-removed=true])").evaluateAll(els => els.map(el => el.textContent).join(" | "));
  const active = () => p.evaluate(() => ({ more: !!document.activeElement?.hasAttribute("data-more-entry"), list: document.activeElement?.getAttribute("role") === "listbox" }));
  const closeDialog = async () => {
    await p.keyboard.press("Escape");
    await dialog.waitFor({ state: "detached" });
  };
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("准备：三千个邮箱、别名、折叠两个分组、筛选和搜索挡住大多数目标");
  await p.goto(origin + "/?count=3000&fail=0");
  await p.evaluate(() => localStorage.setItem("freemail.layout", JSON.stringify({ state: { sidebarWidth: 312, listWidth: 352, collapsedGroups: [] }, version: 1 })));
  await p.reload();
  await guard();
  await p.locator("[role=option][data-account-id]").first().waitFor();
  await p.evaluate(() => {
    window.__copied = [];
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (text) => { window.__copied.push(text); } } });
  });
  const accounts = await call("accountList");
  const groups = await call("groupList");
  assert(accounts.length === 3000 && groups.length >= 2, "模拟数据应有三千个邮箱和至少两个分组");
  // 别名的收信邮箱：挑四个不在直接清单里的
  const [aliasOwner, relayOwner, plusOwner, domainOwner] = accounts.slice(-4);
  await call("aliasSave", { address: "team-desk@forward.example.net", accountId: aliasOwner.id, kind: "other", note: null });
  await call("aliasSave", { address: "relay@forward.example.net", accountId: relayOwner.id, kind: "other", note: null });
  await call("aliasSave", { address: "*@catch.example", accountId: domainOwner.id, kind: "domain", note: null });
  // 直接调接口登记的别名界面不知道：发一次邮箱变化的通知（取消一个本来就未用的邮箱的已用标记），界面跟着重读别名簿
  await call("accountSetUsed", [domainOwner.id], false);
  const [plusLocal, plusDomain] = plusOwner.email.split("@");
  const viaAlias = [
    ["team-desk@forward.example.net", aliasOwner],
    ["relay+news@forward.example.net", relayOwner],
    [plusLocal + "+shop@" + plusDomain, plusOwner],
    ["anyone@catch.example", domainOwner],
  ];
  // 直接对上的：前 481 个邮箱，大小写混写、每隔几行带显示名，前十个再重复一遍
  const direct = accounts.slice(0, 481);
  const missing = ["missing-1@nowhere.example", "missing-2@nowhere.example", "missing-3@nowhere.example", "missing-4@nowhere.example", "missing-5@nowhere.example"];
  const mixed = email => email.replace(/^./, c => c.toUpperCase()).replace(/@(.)/, (m, c) => "@" + c.toUpperCase());
  const lines = [
    ...direct.slice(0, 470).map((a, i) => (i % 7 === 0 ? "名字" + i + " <" + mixed(a.email) + ">" : i % 3 === 0 ? mixed(a.email) : a.email)),
    ...direct.slice(0, 10).map(a => a.email.toUpperCase()),
    ...viaAlias.map(([address]) => address),
    ...missing,
    direct[470].email + "----Secret-Pass-1----refresh-token-value----client-id",
    direct[471].email + " Abc@123.example",
    ...direct.slice(472).map(a => a.email),
  ];
  assert(lines.length === 500, "清单应有五百行：" + lines.length);
  // 脚本自己算：对上的邮箱、经别名的、没找到的
  const want = {
    count: new Set([...direct.map(a => a.id), ...viaAlias.map(([, a]) => a.id)]).size,
    matched: direct.length + viaAlias.length,
    alias: viaAlias.length,
    missing: missing.length + 1,
  };
  const groupA = groups[0], groupB = groups[1];
  const inA = direct.filter(a => a.groupId === groupA.id).length, inB = direct.filter(a => a.groupId === groupB.id).length;
  assert(inA > 0 && inB > 0, "清单里要有落在两个分组里的邮箱");
  await ui("setGroupCollapsed", "g" + groupA.id, true);
  await ui("setGroupCollapsed", "g" + groupB.id, true);
  await p.locator("[role=tablist] [role=tab]", { hasText: "异常" }).click();
  await searchBox.fill("hotmail");
  await until(async () => (await ui()).collapsed.length === 2, "两个分组折叠起来");

  at("侧栏搜索框里粘贴五百行清单：打开对照窗口，搜索框不变");
  const prevented = await searchBox.evaluate((el, text) => {
    const data = new DataTransfer(); data.setData("text/plain", text);
    return !el.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }));
  }, lines.join("\n"));
  assert(prevented, "认出两个以上地址时拦下默认的粘贴");
  await dialog.waitFor();
  assert(await searchBox.inputValue() === "hotmail", "搜索框里的字不变");
  const boxText = await textarea.inputValue();
  assert(!boxText.includes("Secret") && !boxText.includes("refresh-token") && !boxText.includes("名字"), "文本框里只有认出的地址");
  assert(boxText.split("\n").length === want.matched + want.missing, "文本框里是去重后的地址：" + boxText.split("\n").length);
  const expectedSummary = "找到 " + want.count + " 个邮箱（由 " + want.matched + " 个地址对上，其中 " + want.alias + " 个经别名换算）；没找到 " + want.missing + " 个";
  await until(async () => (await summary.innerText()) === expectedSummary, "摘要的个数：" + expectedSummary).catch(async (error) => {
    throw Error(error.message + "；实际：" + await summary.innerText());
  });
  const missingList = dialog.locator("[data-select-list-missing]");
  assert((await missingList.innerText()).includes("abc@123.example"), "用空格隔开的第二个地址列在没找到里");
  let before = await copiedCount();
  await dialog.locator('[data-copy="alias"]').click();
  let clip = await nextCopy(before, "复制经别名换算的清单");
  assert(clip === viaAlias.map(([address, owner]) => address.toLowerCase() + "\t" + owner.email).join("\n"), "经别名换算的每行是地址和所属邮箱：" + clip);
  before = await copiedCount();
  await dialog.locator('[data-copy="missing"]').click();
  clip = await nextCopy(before, "复制没找到的清单");
  assert(clip === [...missing, "abc@123.example"].join("\n"), "没找到的每行一个地址：" + clip);
  assert(await confirm.innerText() === "选中这 " + want.count + " 个", "确认按钮写着个数");

  at("确认：清掉搜索和筛选、展开分组，选中的个数处处一致");
  await confirm.click();
  await dialog.waitFor({ state: "detached" });
  await until(async () => (await ui()).selected.length === want.count, "选中清单里的邮箱");
  await until(async () => await searchBox.inputValue() === "", "搜索框清空");
  await until(async () => await p.locator("[role=tablist] [role=tab][aria-selected=true]").innerText().then(t => t.startsWith("全部")), "状态筛选回到全部");
  await until(async () => (await ui()).collapsed.length === 0, "两个分组展开");
  await p.getByText("已选择 " + want.count + " 个账号", { exact: true }).first().waitFor();
  await until(async () => (await active()).list, "焦点交给侧栏的账号列表");
  // 列表滚到了显示顺序里第一个选中的：右键点视口里看得见的那一行
  const selectedRow = p.locator("[role=option][aria-selected=true]").first();
  await selectedRow.waitFor();
  await selectedRow.click({ button: "right" });
  const menu = p.locator("[role=menu]");
  await menu.waitFor();
  assert((await menu.innerText()).includes("已选择 " + want.count + " 个账号"), "右键菜单的标题是选中的个数");

  at("右键菜单批量移到分组");
  await p.keyboard.press("Escape");
  await menu.waitFor({ state: "detached" });
  const target = await call("groupCreate", "清单分组");
  await selectedRow.click({ button: "right" });
  await menu.waitFor();
  await menu.getByRole("menuitem", { name: "移到分组" }).click();
  await p.getByRole("menuitem", { name: "清单分组" }).click();
  const picked = new Set((await ui()).selected);
  await until(async () => (await call("accountList")).filter(a => picked.has(a.id)).every(a => a.groupId === target.id), "选中的都移到了新分组");

  at("⌘C 按显示顺序复制所选的地址，焦点在搜索框里时不拦");
  await until(async () => (await ui()).selected.length === want.count, "移完以后选中不变");
  const order = (await call("accountList")).filter(a => picked.has(a.id)).map(a => a.email);
  await listbox.focus();
  before = await copiedCount();
  await p.keyboard.press("ControlOrMeta+c");
  clip = await nextCopy(before, "账号列表里 ⌘C");
  assert(clip === order.join("\n"), "按显示顺序复制 " + want.count + " 行：" + clip.split("\n").length);
  await until(async () => (await toastText()).includes("已复制"), "复制的提示");
  await searchBox.focus();
  before = await copiedCount();
  await p.keyboard.press("ControlOrMeta+c");
  await p.waitForTimeout(300);
  assert(await copiedCount() === before, "焦点在搜索框里时 ⌘C 交给浏览器");

  at("阅读窗格里留着选中的文字时，点一下当前邮箱再按 ⌘C，复制的仍是地址");
  const shownIds = await p.locator("[role=option][data-account-id]").evaluateAll(els => els.map(el => Number(el.dataset.accountId)));
  const reader = (await call("accountList")).find(a => shownIds.includes(a.id) && a.state === "ok" && !a.probing && a.id !== direct[0].id);
  assert(reader, "视口里要有一个状态正常的邮箱");
  await row(reader.id).click();
  await until(async () => (await ui()).selected.join() === String(reader.id), "只选中这一个");
  const lastJob = (await call("receiveStatus"))?.id ?? null;
  await p.getByRole("button", { name: "收取邮件", exact: true }).click();
  await until(async () => { const job = await call("receiveStatus"); return job && job.id !== lastJob && !job.running; }, "收取结束");
  await p.locator("button[data-mail-id]").first().click();
  const heading = p.locator("article h2");
  await heading.waitFor();
  await heading.click({ clickCount: 3 });
  const pickedText = await p.evaluate(() => window.getSelection().toString().trim());
  assert(pickedText.length > 0, "阅读窗格里选中了文字");
  await row(reader.id).click();
  await until(async () => (await active()).list, "焦点在账号列表上");
  assert(await p.evaluate(() => window.getSelection().toString().trim()) === pickedText, "阅读窗格里的选区还留着");
  before = await copiedCount();
  await p.keyboard.press("ControlOrMeta+c");
  clip = await nextCopy(before, "列表外面留着选区时 ⌘C");
  assert(clip === reader.email, "复制的是所选的地址，不是阅读窗格里的文字：" + clip);
  await p.evaluate(() => window.getSelection().removeAllRanges());

  at("另外三个入口：更多菜单、列表空白处右键、命令面板");
  const moreButton = p.getByRole("button", { name: "更多", exact: true });
  await moreButton.click();
  await p.getByRole("menuitem", { name: "按清单选中账号…" }).click();
  await dialog.waitFor();
  assert(await textarea.inputValue() === "", "从菜单打开时文本框是空的");
  assert(await confirm.isDisabled(), "没有地址时不能确认");
  await until(async () => (await summary.innerText()) === "粘贴一份邮箱清单，或者把 .txt、.csv、.tsv 文件拖进来", "框空着时说明怎么填");
  await textarea.fill("随手写的几个字 not-an-address");
  await until(async () => (await summary.innerText()) === "没认出邮箱地址", "没认出地址时直说，不给一串 0");
  assert(await confirm.isDisabled(), "没认出地址时不能确认");
  await closeDialog();
  await until(async () => (await active()).more, "取消关窗后焦点回到「更多」", 3000);
  const box = await listbox.boundingBox();
  await p.mouse.click(box.x + 3, box.y + box.height / 2, { button: "right" });
  await menu.waitFor();
  const labels = await menu.getByRole("menuitem").evaluateAll(els => els.map(el => el.textContent.trim()));
  const all = labels.indexOf("全选");
  assert(all >= 0 && labels[all + 1] === "按清单选中账号…", "空白处的菜单里「按清单选中账号」紧挨着「全选」：" + labels.join("、"));
  await menu.getByRole("menuitem", { name: "按清单选中账号…" }).click();
  await dialog.waitFor();
  await closeDialog();
  // 右键菜单收起的动画结束、焦点回到列表以后再按 ⌘K
  await until(async () => await menu.count() === 0 && (await active()).list, "关窗后焦点回到账号列表", 3000);
  const palette = p.locator("[data-command-palette]");
  await p.keyboard.press("ControlOrMeta+k");
  await palette.waitFor();
  await palette.getByRole("combobox", { name: "搜索命令、邮箱、别名或分组" }).fill("按清单");
  await until(async () => await palette.locator("[role=option]").first().getAttribute("data-command") === "selectByList", "命令面板第一项是按清单选中账号");
  await p.keyboard.press("Enter");
  await dialog.waitFor();

  at("窗口里粘贴：只放进认出的地址，替换选区或插在光标处，能撤销");
  // select 为 "all" 时先全选，为数字时把光标放在那里
  const pasteInto = (text, select) => textarea.evaluate((el, [text, select]) => {
    el.focus();
    if (select === "all") el.select(); else el.setSelectionRange(select, select);
    const data = new DataTransfer(); data.setData("text/plain", text);
    return !el.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }));
  }, [text, select]);
  const listA = direct.slice(0, 3).map(a => a.email), listB = direct.slice(3, 5).map(a => a.email);
  const confirmSays = n => until(async () => await confirm.innerText() === "选中这 " + n + " 个", "确认按钮写着 " + n + " 个");
  await textarea.fill(listA.join("\n"));
  await confirmSays(3);
  assert(await pasteInto("名字 <" + listB[0] + ">----Secret-Paste\n" + listB[1], "all"), "认出地址时拦下默认的粘贴");
  await until(async () => await textarea.inputValue() === listB.join("\n"), "全选后粘贴，框里只剩新清单").catch(async (error) => {
    throw Error(error.message + "；实际：" + JSON.stringify(await textarea.inputValue()));
  });
  await confirmSays(2);
  await textarea.fill(listA.join("\n"));
  await confirmSays(3);
  await pasteInto(listA.slice(0, 2).join("\n"), "all");
  await until(async () => await textarea.inputValue() === listA.slice(0, 2).join("\n"), "全选后粘贴旧清单的一部分，框里只剩这一部分");
  await confirmSays(2);
  await textarea.evaluate(() => document.execCommand("undo"));
  await until(async () => await textarea.inputValue() === listA.join("\n"), "撤销能撤回这次粘贴");
  await confirmSays(3);
  await pasteInto(listB[0] + "----Secret-Paste", listA[0].length);
  await until(async () => await textarea.inputValue() === [listA[0], listB[0], listA[1], listA[2]].join("\n"), "没有选区时插在光标处");
  assert(!(await textarea.inputValue()).includes("Secret"), "粘贴的密码不进文本框");
  await confirmSays(4);
  await textarea.fill("");

  at("往窗口里拖文件：只读出地址，不出导入遮罩，不打开添加账号");
  const drag = (name, content) => textarea.evaluate((el, [name, content]) => {
    const data = new DataTransfer();
    data.items.add(new File([content], name, { type: name.endsWith(".png") ? "image/png" : "text/plain" }));
    const fire = type => el.dispatchEvent(new DragEvent(type, { dataTransfer: data, bubbles: true, cancelable: true }));
    fire("dragenter");
    const over = !fire("dragover");
    const overlay = !!document.querySelector("[data-import-drop-overlay]");
    const drop = !fire("drop");
    return { over, drop, overlay };
  }, [name, content]);
  const fileLines = [direct[0].email + "----Secret-File-Pass----token-value----client", "名字 <" + direct[1].email + ">", "", direct[2].email];
  const dropped = await drag("清单.txt", fileLines.join("\r\n"));
  assert(dropped.over && dropped.drop, "窗口自己拦下拖放的默认行为：" + JSON.stringify(dropped));
  assert(!dropped.overlay, "不出导入遮罩");
  await until(async () => await textarea.inputValue() === [direct[0], direct[1], direct[2]].map(a => a.email).join("\n"), "文本框里只有文件里的地址");
  assert(!(await textarea.inputValue()).includes("Secret"), "文件里的密码不进文本框");
  await p.waitForTimeout(200);
  assert(!(await ui()).add && await p.locator("[data-import-drop-overlay]").count() === 0, "没有打开添加账号");
  await until(async () => (await summary.innerText()).startsWith("找到 3 个邮箱"), "拖入的清单也实时对照");
  // .csv 按逗号分栏：每行只取第一个地址，后面几栏里的辅助邮箱即使是软件里的另一个邮箱也不算
  const csvLines = ["邮箱,密码,辅助邮箱", direct[5].email + ",Secret-Csv," + direct[6].email, "名字," + direct[7].email + ",pw," + direct[8].email];
  await drag("清单.csv", csvLines.join("\r\n"));
  await until(async () => await textarea.inputValue() === [direct[5], direct[7]].map(a => a.email).join("\n"), ".csv 每行只取第一个地址").catch(async (error) => {
    throw Error(error.message + "；实际：" + JSON.stringify(await textarea.inputValue()));
  });
  await until(async () => (await summary.innerText()).startsWith("找到 2 个邮箱"), ".csv 里的辅助邮箱不算进来");
  const listText = await textarea.inputValue();
  // 拖到窗口外面的遮罩上：不出导入遮罩、不打开添加账号（脚本造的拖放里设不了光标样式，不查 dropEffect）
  const onOverlay = await p.evaluate(async () => {
    const el = document.querySelector("[data-slot=dialog-overlay]");
    const data = new DataTransfer();
    data.items.add(new File(["box@example.test----Secret-Overlay"], "账号.txt", { type: "text/plain" }));
    const fire = type => el.dispatchEvent(new DragEvent(type, { dataTransfer: data, bubbles: true, cancelable: true }));
    fire("dragenter");
    const over = !fire("dragover");
    // 遮罩是界面状态，等它渲染出来再看
    await new Promise(resolve => requestAnimationFrame(() => setTimeout(resolve, 100)));
    const overlay = !!document.querySelector("[data-import-drop-overlay]");
    const drop = !fire("drop");
    return { over, overlay, drop };
  });
  assert(onOverlay.over && onOverlay.drop, "遮罩上的拖放也拦下默认行为：" + JSON.stringify(onOverlay));
  assert(!onOverlay.overlay, "遮罩上不出导入遮罩：" + JSON.stringify(onOverlay));
  await p.waitForTimeout(200);
  assert(!(await ui()).add && await p.locator("[data-import-drop-overlay]").count() === 0, "拖到遮罩上没有打开添加账号");
  assert(await dialog.count() === 1 && await textarea.inputValue() === listText, "窗口还开着，文本框不变");
  await drag("图.png", "not a list");
  await until(async () => (await toastText()).includes("只支持 .txt、.csv、.tsv 文件"), "拖不支持的文件只提示");
  assert(await textarea.inputValue() === listText, "拖了不支持的文件时文本框不变");

  at("超过五千个地址：提示上限，不能确认");
  await textarea.fill(Array.from({ length: 5001 }, (_, i) => "user" + i + "@limit.example").join("\n"));
  await until(async () => (await summary.innerText()).includes("一次最多对照 5000 个地址"), "超过上限的提示");
  assert(await confirm.isDisabled(), "超过上限时不能确认");
  assert(await textarea.getAttribute("aria-invalid") === "true", "文本框标为无效");
  await closeDialog();

  at("全选三千个以后右键菜单和中栏多选面板的耗时");
  await ui("showAllInboxes");
  await listbox.focus();
  let start = Date.now();
  await p.keyboard.press("ControlOrMeta+a");
  await until(async () => (await ui()).selected.length === 3000, "全选三千个");
  await p.getByText("已选择 3000 个账号", { exact: true }).first().waitFor();
  results.selectAllMs = Date.now() - start;
  await selectedRow.waitFor();
  start = Date.now();
  await selectedRow.click({ button: "right" });
  await menu.getByText("已选择 3000 个账号").waitFor();
  results.menuMs = Date.now() - start;
  assert(results.selectAllMs < 3000 && results.menuMs < 3000, "全选或右键太慢：" + JSON.stringify(results));
  await p.keyboard.press("Escape");
  await menu.waitFor({ state: "detached" });

  at("关窗以后界面状态和本机存储里都没有清单内容");
  const state = await ui();
  const stored = await p.evaluate(() => Object.keys(localStorage).map(k => k + "=" + localStorage.getItem(k)).join("\n"));
  for (const text of ["Secret", "missing-1@nowhere.example", "abc@123.example", "limit.example", direct[0].email]) {
    assert(!state.dump.includes(text), "界面状态里不应有 " + text);
    assert(!stored.includes(text), "本机存储里不应有 " + text);
  }
  assert(!state.open, "窗口已关");

  results.ok = true;
  results.selected = want.count;
  return results;
  } catch (error) {
    throw Error("[" + stage + "] " + error.message);
  }
}
