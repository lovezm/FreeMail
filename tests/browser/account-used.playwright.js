// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号。
// 覆盖邮箱的「已用」标记和「取下一个未用邮箱」：按 N 在按键当下复制地址（剪贴板桩记下当时的事件类型）、标为已用、选中并切到中栏；
// 写库放慢时连按两次取到两个不同的号；撤销后变回未用，还停在这个邮箱上时选中恢复成取号前的分组，点去别处的不动；
// 选中分组里的一个邮箱后连按 N 一直在这个分组里取，取完提示都已用过（最近一次取号提示里的撤销还在），
// 点「在全部邮箱里取」取到分组外的号（点击当下复制）；从全部里跨分组连取两个、撤销后一个，再按 N 取回的还是它；
// 「未用」开关不在状态页签里、不写快捷键、开着时页签只数未用的，刚取的号留在列表里并选中，点别的邮箱以后它才消失，没有已用的邮箱时开关隐藏；
// 右键菜单批量标为已用保留第一次的时刻、全部已用时变成取消已用；命令面板的取号（按回车当下复制）、标为已用、取消已用；
// 最近一次收取失败的跳过，取不到时提示里有各类的个数；只剩待检测的时候提示里有待检测的个数，「检测这些邮箱」能开始检测；
// 写库失败时报错（写明是哪个邮箱）、不留标记，再按 N 取到的还是它；连取时先取的那个写库失败，后取那个的提示和撤销还在；
// 剪贴板写不进时提示换成没复制上，带复制和撤销；
// 按 N 取到的号刚被本地 API 的脚本领走：提示剪贴板里的地址不要用、没有撤销、库里仍是已用不撤回，点「取下一个」在点击当下复制下一个；
// 连按两次、先取的那个被领走时，撞号提示点一次「取下一个」就收起，只多取一个；
// 焦点在搜索框里按 N 是打字，开着快捷键说明时、按住重复时不触发；悬停提示里有已用的时刻；侧栏拖到最窄时页签和开关的字不挤。
// 地址参数（脚本会自己带上刷新页面）：?count=42&fail=0
// 启动 pnpm dev 后，在项目根目录运行：
//   npx --package @playwright/cli playwright-cli -s=account-used open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=account-used run-code --filename=tests/browser/account-used.playwright.js
//   npx --package @playwright/cli playwright-cli -s=account-used close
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
    return { scope: s.scope, group: s.groupMailbox ? s.groupMailbox.id : undefined, selected: [...s.selectedIds], help: s.shortcutHelpOpen };
  }, [method ?? null, args]);
  const accountControl = (method, arg) => p.evaluate(async ([method, arg]) => {
    const { mockAccountControl } = await import("/src/ipc/mockControl.ts");
    mockAccountControl[method](arg);
  }, [method, arg]);
  const receiveControl = (method, arg) => p.evaluate(async ([method, arg]) => {
    const { mockReceiveControl } = await import("/src/ipc/mockReceive.ts");
    mockReceiveControl[method](arg);
  }, [method, arg ?? null]);
  // 反复查到条件成立为止。这里的 waitForFunction 不等异步的判断函数出结果，所以自己轮询
  const until = async (check, what, timeout = 15000) => {
    for (const end = Date.now() + timeout; ;) {
      const value = await check();
      if (value) return value;
      assert(Date.now() < end, "等待超时：" + what);
      await p.waitForTimeout(100);
    }
  };
  const accounts = () => call("accountList");
  const accountOf = async id => (await accounts()).find(a => a.id === id);
  const row = id => p.locator('[role=option][data-account-id="' + id + '"]');
  const copied = () => p.evaluate(() => window.__copied.slice());
  const copiedCount = async () => (await copied()).length;
  /** 等剪贴板里多出一条，返回它 */
  const nextCopy = async (before, what) => {
    await until(async () => await copiedCount() > before, what);
    return (await copied())[before];
  };
  const toBody = () => p.evaluate(() => { if (document.activeElement instanceof HTMLElement) document.activeElement.blur(); });
  const toast = () => p.locator("[data-sonner-toast]:not([data-removed=true])");
  const toastWith = async (text, what) => {
    let all = [];
    try {
      return await until(async () => {
        all = await toast().evaluateAll(els => els.map(el => el.textContent.replace(/\s+/g, " ")));
        return all.find(item => item.includes(text)) ?? null;
      }, what, 8000);
    } catch (error) {
      throw Error(error.message + "；当前的提示：" + (all.join(" | ") || "没有"));
    }
  };
  const toastButton = name => toast().getByRole("button", { name, exact: true }).first();
  const stamp = at => p.evaluate(at => new Intl.DateTimeFormat("zh-CN", { dateStyle: "medium", timeStyle: "short" }).format(new Date(at)), at);
  const unmarkAll = async () => { const all = await accounts(); await call("accountSetUsed", all.map(a => a.id), false); };
  // 栏宽和分组折叠记在本机：先写成默认（不折叠任何分组）再带地址参数刷新
  const groups = await (async () => {
    await p.goto(origin + "/?count=42&fail=0");
    await p.evaluate(() => localStorage.setItem("freemail.layout", JSON.stringify({ state: { sidebarWidth: 312, listWidth: 352, collapsedGroups: [] }, version: 1 })));
    await p.reload();
    await guard();
    return call("groupList");
  })();
  // 侧栏的顺序：分组按分组列表的顺序，未分组排最后，组内保持原顺序（脚本自己算，不引用界面的代码）
  const ordered = list => [...groups.map(g => list.filter(a => a.groupId === g.id)).flat(), ...list.filter(a => !groups.some(g => g.id === a.groupId))];
  const receiveFailed = a => a.lastReceiveError !== null && (a.lastProbeAt === null || (a.lastReceiveAt ?? 0) > a.lastProbeAt);
  const takeable = a => a.usedAt === null && !a.probing && a.state === "ok" && !receiveFailed(a);
  /** 现在按 N 应该取到哪一个：range 为 undefined 是全部，否则是分组编号（null 是未分组） */
  const expected = async range => {
    const list = ordered(await accounts());
    const pool = range === undefined ? list : list.filter(a => (groups.some(g => g.id === a.groupId) ? a.groupId : null) === range);
    return pool.find(takeable) ?? null;
  };
  const pressN = async () => { await toBody(); await p.keyboard.press("n"); };
  /** 直接改了库以后，等界面上的账号也刷新了（看这一个邮箱的行内已用标记），再回到全部收件箱 */
  const settle = async (id, used) => {
    await ui("revealAccounts", [id]);
    await until(async () => await row(id).locator("[data-used]").count() === (used ? 1 : 0), "界面跟着刷新");
    await ui("showAllInboxes");
  };
  const setWidth = width => ui("setSidebarWidth", width);
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("准备：清掉已用标记，剪贴板换成桩");
  await p.locator("[role=option][data-account-id]").first().waitFor();
  await accountControl("reset");
  await receiveControl("reset");
  await setWidth(312);
  await p.evaluate(() => {
    window.__copied = [];
    window.__rejectClip = false;
    // 记下写剪贴板时正在处理的事件：证明复制发生在按键或点击的当下
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (text) => {
      window.__copied.push({ text, during: window.event?.type ?? null });
      if (window.__rejectClip) { window.__rejectClip = false; throw Error("模拟剪贴板写不进"); }
    } } });
  });
  // 示例数据里有几个一直在检测中的邮箱，算不能取
  assert((await accounts()).some(a => a.usedAt !== null), "示例数据里本来就有已用的邮箱");
  await unmarkAll();
  await until(async () => await p.locator("[data-used]").count() === 0, "列表里不再有已用标记");
  await until(async () => await p.locator("[data-unused-filter]").count() === 0, "没有已用的邮箱时「未用」开关隐藏");
  await ui("showAllInboxes");

  at("按 N：复制、标为已用、选中并切到中栏");
  let want = await expected(undefined);
  assert(want, "示例数据里要有能取的邮箱");
  let before = await copiedCount();
  await pressN();
  let copy = await nextCopy(before, "按 N 复制地址");
  assert(copy.text === want.email, "复制的应是侧栏顺序里第一个能取的：" + copy.text + " / " + want.email);
  assert(copy.during === "keydown", "复制发生在按键当下：" + copy.during);
  await until(async () => (await accountOf(want.id)).usedAt !== null, "写进库里");
  await row(want.id).locator("[data-used]").waitFor();
  let state = await ui();
  assert(state.selected.join() === String(want.id) && state.scope === want.id, "取到的邮箱被选中，中栏切过去：" + JSON.stringify(state));
  assert((await toastWith("已取 " + want.email, "取号提示")).includes("地址已复制，并标为已用"), "提示里写明已复制并标为已用");
  results.first = want.email;

  at("连按两次：写库放慢时取到两个不同的号");
  await accountControl("slowUsed", 800);
  before = await copiedCount();
  await toBody();
  await p.keyboard.press("n");
  await p.keyboard.press("n");
  await until(async () => await copiedCount() >= before + 2, "连按两次都复制了");
  const pair = (await copied()).slice(before, before + 2).map(c => c.text);
  assert(pair[0] !== pair[1], "连按取到的应是两个不同的号：" + pair.join("、"));
  const byEmail = async email => (await accounts()).find(a => a.email === email);
  await until(async () => (await byEmail(pair[0])).usedAt !== null && (await byEmail(pair[1])).usedAt !== null, "两个都标为已用", 8000);
  await accountControl("slowUsed", null);

  at("撤销：变回未用，选中恢复成取号前的分组");
  const groupB = groups[1];
  await ui("showGroupMailbox", groupB.id);
  want = await expected(groupB.id);
  assert(want, "第二个分组里要有能取的邮箱");
  before = await copiedCount();
  await pressN();
  copy = await nextCopy(before, "在分组里取号");
  assert(copy.text === want.email, "选了分组时在这个分组里取：" + copy.text);
  await until(async () => (await accountOf(want.id)).usedAt !== null, "标为已用");
  await toastWith("已取 " + want.email, "取号提示");
  await toastButton("撤销").click();
  await until(async () => (await accountOf(want.id)).usedAt === null, "撤销后变回未用");
  state = await until(async () => { const s = await ui(); return s.group === groupB.id && s.selected.length === 0 ? s : null; }, "选中恢复成取号前的分组");
  await toastWith("恢复为未用", "撤销的提示");
  assert((await toastWith("恢复为未用", "撤销的提示")).includes("剪贴板里仍是这个地址"), "撤销提示说明剪贴板里的内容");
  await until(async () => await row(want.id).locator("[data-used]").count() === 0, "行内的已用标记去掉");

  at("撤销：取号以后点了别的邮箱，选中不动");
  before = await copiedCount();
  await pressN();
  copy = await nextCopy(before, "再取一次");
  assert(copy.text === want.email, "撤销过的号又能取到");
  await until(async () => (await accountOf(want.id)).usedAt !== null, "标为已用");
  const other = (await accounts()).find(a => a.groupId === want.groupId && a.id !== want.id);
  await ui("revealAccounts", [other.id]);
  await until(async () => (await ui()).selected.join() === String(other.id), "点了别的邮箱");
  await toastButton("撤销").click();
  await until(async () => (await accountOf(want.id)).usedAt === null, "撤销后变回未用");
  await p.waitForTimeout(200);
  state = await ui();
  assert(state.selected.join() === String(other.id) && state.group === undefined, "已经点去别处的不动选中：" + JSON.stringify(state));

  at("在分组里连取：一直在这个分组里取，取完提示都已用过，再到全部里取");
  const groupC = groups[2];
  const membersC = ordered(await accounts()).filter(a => a.groupId === groupC.id);
  // 不能直接用的先标为已用，这样取完时提示的是「都已用过」
  const notReadyC = membersC.filter(a => !takeable(a) && a.usedAt === null).map(a => a.id);
  if (notReadyC.length) await call("accountSetUsed", notReadyC, true);
  const readyC = membersC.filter(takeable);
  assert(readyC.length >= 2, "第三个分组里要有至少两个能取的邮箱");
  await ui("revealAccounts", [readyC[0].id]);
  await until(async () => (await ui()).selected.join() === String(readyC[0].id), "选中分组里的一个邮箱");
  for (const box of readyC) {
    before = await copiedCount();
    await pressN();
    copy = await nextCopy(before, "在分组里连取");
    assert(copy.text === box.email, "应按顺序在分组里取：" + copy.text + " / " + box.email);
    await until(async () => (await accountOf(box.id)).usedAt !== null, "标为已用：" + box.email);
  }
  before = await copiedCount();
  await pressN();
  const done = await toastWith("都已用过", "分组取完的提示").catch(async (error) => {
    const now = (await accounts()).filter(a => a.groupId === groupC.id).map(a => [a.id, a.usedAt ? "U" : "-", a.state, a.probing ? "P" : "", a.lastReceiveError ? "F" : ""].join(":"));
    const html = await toast().evaluateAll(els => els.map(el => el.outerHTML.slice(0, 600)));
    throw Error(error.message + "；库里：" + now.join(" ") + "；" + html.join(" | "));
  });
  assert(done.includes(groupC.name + "」里全部 " + membersC.length + " 个邮箱都已用过"), "提示点明分组和个数：" + done);
  assert(await copiedCount() === before, "取不到时不复制");
  const lastC = readyC[readyC.length - 1];
  assert(await toast().filter({ hasText: "已取 " + lastC.email }).getByRole("button", { name: "撤销", exact: true }).count() === 1,
    "取不到的说明另起一条，最近一次取号提示里的撤销还在");
  want = await expected(undefined);
  assert(want && want.groupId !== groupC.id, "全部邮箱里还取得到");
  await toastButton("在全部邮箱里取").click();
  copy = await nextCopy(before, "在全部邮箱里取");
  assert(copy.text === want.email && copy.during === "click", "点按钮当下复制全部里第一个能取的：" + JSON.stringify(copy));
  await until(async () => (await accountOf(want.id)).usedAt !== null, "标为已用");

  at("「未用」开关：不在页签里，只数未用的，刚取的号留在列表里");
  const toggle = p.locator("[data-unused-filter]");
  await toggle.waitFor();
  assert(await toggle.evaluate(el => !el.closest("[role=tablist]")), "开关不在状态页签里");
  assert(await toggle.getAttribute("aria-pressed") === "false", "开关默认关着");
  // 按 N 是取号，不会切换这个开关，不能写成它的快捷键
  assert(await toggle.getAttribute("aria-keyshortcuts") === null, "开关上不写快捷键");
  // 选中的已用邮箱照样显示，先回到全部收件箱
  await ui("showAllInboxes");
  await toggle.click();
  await until(async () => await toggle.getAttribute("aria-pressed") === "true", "开关打开");
  const unusedCount = (await accounts()).filter(a => a.usedAt === null).length;
  const allTab = p.locator("[role=tablist] [role=tab]").first();
  await until(async () => (await allTab.innerText()).replace(/\s/g, "") === "全部" + unusedCount, "「全部」只数未用的");
  await until(async () => await p.locator("[role=option][data-account-id] [data-used]").count() === 0, "列表里只剩未用的");
  await ui("showAllInboxes");
  want = await expected(undefined);
  before = await copiedCount();
  await pressN();
  copy = await nextCopy(before, "开着未用时取号");
  assert(copy.text === want.email, "开着未用时照样按顺序取");
  await until(async () => (await accountOf(want.id)).usedAt !== null, "标为已用");
  await row(want.id).locator("[data-used]").waitFor();
  state = await ui();
  assert(state.scope === want.id && state.selected.join() === String(want.id), "刚取的号留在列表里并被选中，中栏不跳回全部");
  // 换成紧挨着的另一个未用邮箱：两行都在视口里，刚取的那行要是还在列表里就一定渲染着
  assert(await row(want.id).count() === 1, "刚取的号在列表里");
  const neighbours = ordered(await accounts()).filter(a => a.groupId === want.groupId && a.usedAt === null && a.id !== want.id);
  const another = neighbours[0];
  assert(another, "同一分组里要有另一个未用邮箱");
  await ui("revealAccounts", [another.id]);
  await until(async () => await row(want.id).count() === 0, "点了别的邮箱以后刚取的号不再显示");
  await toggle.click();
  await until(async () => await toggle.getAttribute("aria-pressed") === "false", "开关关掉");
  await unmarkAll();
  await until(async () => await toggle.count() === 0, "全部取消已用后开关隐藏");

  at("从全部里跨分组连取两个，撤销后一个：选中和范围一起退回，再按 N 取回的还是它");
  const bucket = a => (groups.some(g => g.id === a.groupId) ? a.groupId : null);
  const ready = ordered(await accounts()).filter(takeable);
  // A 是某个分组里最后一个能取的，B 是它后面第一个能取的、在下一个分组里
  const cut = ready.findIndex((a, i) => i + 1 < ready.length && bucket(ready[i + 1]) !== bucket(a));
  assert(cut >= 0, "要有跨分组的两个能取的邮箱");
  const [boxA, boxB] = [ready[cut], ready[cut + 1]];
  if (cut > 0) {
    await call("accountSetUsed", ready.slice(0, cut).map(a => a.id), true);
    await settle(ready[cut - 1].id, true);
  }
  for (const box of [boxA, boxB]) {
    before = await copiedCount();
    await pressN();
    copy = await nextCopy(before, "从全部里连取");
    assert(copy.text === box.email, "从全部里取了以后接着在全部里取，跨到下一个分组：" + copy.text + " / " + box.email);
    await until(async () => (await accountOf(box.id)).usedAt !== null, "标为已用：" + box.email);
  }
  await toastWith("已取 " + boxB.email, "后一个的取号提示");
  await toastButton("撤销").click();
  await until(async () => (await accountOf(boxB.id)).usedAt === null, "撤销后一个");
  await until(async () => (await ui()).selected.join() === String(boxA.id), "选中退回前一个");
  before = await copiedCount();
  await pressN();
  copy = await nextCopy(before, "撤销以后再按 N").catch(async (error) => {
    throw Error(error.message + "；当前的提示：" + (await toast().evaluateAll(els => els.map(el => el.textContent)).then(t => t.join(" | "))));
  });
  assert(copy.text === boxB.email, "范围退回全部，取回撤销的那个：" + copy.text);
  await until(async () => (await accountOf(boxB.id)).usedAt !== null, "又标为已用");
  await unmarkAll();
  await settle(boxB.id, false);

  at("右键菜单：批量标为已用保留第一次的时刻，全部已用时变成取消已用");
  const three = ordered(await accounts()).filter(a => a.groupId === groups[0].id).slice(0, 3);
  await call("accountSetUsed", [three[0].id], true);
  const firstAt = (await accountOf(three[0].id)).usedAt;
  await ui("revealAccounts", three.map(a => a.id));
  await until(async () => (await ui()).selected.length === 3 && await row(three[2].id).count() === 1, "选中三个");
  await p.waitForTimeout(200);
  await row(three[1].id).click({ button: "right" });
  const menuItem = p.locator("[role=menu] [data-used-menu]");
  await menuItem.waitFor();
  assert(await menuItem.getAttribute("data-used-menu") === "mark" && (await menuItem.innerText()).includes("标为已用"), "有一个没标时是标为已用");
  await menuItem.click();
  await until(async () => { const list = await accounts(); return three.every(a => list.find(b => b.id === a.id).usedAt !== null); }, "三个都标为已用");
  assert((await accountOf(three[0].id)).usedAt === firstAt, "已经标过的保留第一次的时刻");
  await toastWith("已把 3 个邮箱标为已用", "标为已用的提示");
  await until(async () => { for (const a of three) if (await row(a.id).locator("[data-used]").count() !== 1) return false; return true; }, "三行都有已用标记");
  await row(three[1].id).click({ button: "right" });
  await menuItem.waitFor();
  assert(await menuItem.getAttribute("data-used-menu") === "unmark" && (await menuItem.innerText()).includes("取消已用"), "全部已用时是取消已用");
  await menuItem.click();
  await until(async () => { const list = await accounts(); return three.every(a => list.find(b => b.id === a.id).usedAt === null); }, "三个都取消已用");
  await until(async () => { for (const a of three) if (await row(a.id).locator("[data-used]").count() !== 0) return false; return true; }, "三行的已用标记都去掉");

  at("右键标为已用当下就算已用：写库还没完时按 N 也不会取到它们");
  await ui("showAllInboxes");
  const head = ordered(await accounts()).filter(takeable).slice(0, 2);
  const after = ordered(await accounts()).filter(a => takeable(a) && !head.some(h => h.id === a.id))[0];
  assert(head.length === 2 && after, "要有至少三个能取的邮箱");
  await ui("revealAccounts", head.map(a => a.id));
  await until(async () => (await ui()).selected.length === 2 && await row(head[1].id).count() === 1, "选中排在最前的两个能取的");
  await p.waitForTimeout(200);
  await accountControl("slowUsed", 800);
  await row(head[0].id).click({ button: "right" });
  await menuItem.waitFor();
  await menuItem.click();
  await p.locator("[role=menu]").waitFor({ state: "detached" });
  assert(await accountOf(head[0].id).then(a => a.usedAt === null), "写库还没完成");
  before = await copiedCount();
  await pressN();
  copy = await nextCopy(before, "标为已用还在写库时按 N");
  assert(copy.text === after.email, "跳过刚右键标为已用的两个：" + copy.text + " / " + after.email);
  await until(async () => { const list = await accounts(); return [...head, after].every(a => list.find(b => b.id === a.id).usedAt !== null); }, "三个都写进库里", 8000);
  await accountControl("slowUsed", null);
  await unmarkAll();
  await settle(after.id, false);

  at("命令面板：取号、标为已用、取消已用");
  const palette = p.locator("[data-command-palette]");
  const input = palette.getByRole("combobox", { name: "搜索命令、邮箱、别名或分组" });
  const runCommand = async (text, id) => {
    await toBody();
    await p.keyboard.press("ControlOrMeta+k");
    await palette.waitFor();
    await input.fill(text);
    await until(async () => await palette.locator("[role=option]").first().getAttribute("data-command") === id, "第一项是 " + id);
    await p.keyboard.press("Enter");
    await palette.waitFor({ state: "detached" });
  };
  await ui("showAllInboxes");
  want = await expected(undefined);
  before = await copiedCount();
  await runCommand("取号", "takeNextUnused");
  copy = await nextCopy(before, "命令面板取号");
  assert(copy.text === want.email && copy.during === "keydown", "按回车当下复制：" + JSON.stringify(copy));
  await until(async () => (await accountOf(want.id)).usedAt !== null, "命令面板取号也标为已用");
  const target = (await accounts()).find(a => a.usedAt === null && a.groupId === want.groupId && a.id !== want.id);
  await ui("revealAccounts", [target.id]);
  await until(async () => (await ui()).selected.join() === String(target.id), "选中一个未用的");
  await runCommand("把所选邮箱标为已用", "markUsed");
  await until(async () => (await accountOf(target.id)).usedAt !== null, "命令面板标为已用");
  await runCommand("取消所选邮箱的已用标记", "unmarkUsed");
  await until(async () => (await accountOf(target.id)).usedAt === null, "命令面板取消已用");

  at("跳过最近一次收取失败的");
  await unmarkAll();
  await ui("showAllInboxes");
  const failing = await expected(undefined);
  await receiveControl("failWith", { [failing.id]: { code: "network", message: "模拟连接超时" } });
  // 只看这一个邮箱，点「收取邮件」收一次，界面上的账号跟着刷新
  await ui("revealAccounts", [failing.id]);
  await until(async () => (await ui()).selected.join() === String(failing.id), "选中要收取的邮箱");
  const old = (await call("receiveStatus"))?.id ?? null;
  await p.getByRole("button", { name: "收取邮件", exact: true }).click();
  await until(async () => { const job = await call("receiveStatus"); return job && job.id !== old && !job.running; }, "收取结束");
  await until(async () => (await accountOf(failing.id)).lastReceiveError !== null, "收取失败记到账号上");
  await receiveControl("reset");
  await row(failing.id).locator("[data-receive-failed]").waitFor();
  want = await expected(undefined);
  assert(want.id !== failing.id, "收取失败的不再算能取");
  before = await copiedCount();
  await ui("showAllInboxes");
  await pressN();
  copy = await nextCopy(before, "跳过收取失败的取号");
  assert(copy.text === want.email, "跳过最近一次收取失败的：" + copy.text);
  await until(async () => (await accountOf(want.id)).usedAt !== null, "标为已用");
  const rest = (await accounts()).filter(takeable).map(a => a.id);
  assert(rest.length > 0, "还有别的能取的邮箱");
  await call("accountSetUsed", rest, true);
  await settle(rest[rest.length - 1], true);
  before = await copiedCount();
  await pressN();
  let text = await toastWith("没有能直接用的未用邮箱", "取不到时的说明");
  assert(text.includes("最近一次收取失败 1 个"), "说明里有收取失败的个数：" + text);
  assert(await copiedCount() === before, "取不到时不复制");

  at("只剩待检测和收取失败的：提示待检测的个数，点按钮开始检测");
  const list = await accounts();
  const problems = list.filter(a => a.usedAt === null && !a.probing && a.state !== "ok" && a.state !== "new").map(a => a.id);
  if (problems.length) {
    await call("accountSetUsed", problems, true);
    await settle(problems[problems.length - 1], true);
  }
  const pending = (await accounts()).filter(a => a.usedAt === null && a.state === "new" && !a.probing);
  assert(pending.length > 0, "示例数据里要有待检测的邮箱");
  await pressN();
  text = await toastWith("待检测 " + pending.length + " 个", "说明里有待检测的个数");
  assert(text.includes("最近一次收取失败 1 个"), "收取失败的也列上：" + text);
  const retry = [...pending.map(a => a.id), failing.id];
  const clicked = Date.now();
  await toastButton("检测这些邮箱（" + retry.length + " 个）").click();
  const probed = a => a.probing || (a.lastProbeAt ?? 0) >= clicked;
  await until(async () => (await accounts()).some(a => retry.includes(a.id) && probed(a)), "检测开始");
  await until(async () => (await accounts()).filter(a => retry.includes(a.id)).every(a => !a.probing && (a.lastProbeAt ?? 0) >= clicked), "检测结束", 30000);
  await call("accountSetUsed", (await accounts()).map(a => a.id), true);
  await settle(failing.id, true);
  await pressN();
  await toastWith((await accounts()).length + " 个邮箱都已用过", "全部已用的提示");

  at("写库失败：报错、不留标记，再按 N 取到的还是它");
  await unmarkAll();
  await settle(failing.id, false);
  want = await expected(undefined);
  await accountControl("failUsed", 1);
  before = await copiedCount();
  await pressN();
  copy = await nextCopy(before, "写库失败时也先复制了");
  assert(copy.text === want.email, "取到的号");
  text = await toastWith("没能把 " + want.email + " 标为已用", "写库失败的提示写明是哪个邮箱");
  assert(text.includes("模拟写库失败"), "提示里有原因：" + text);
  await until(async () => await row(want.id).locator("[data-used]").count() === 0, "行内没有已用标记");
  assert((await accountOf(want.id)).usedAt === null, "库里也没标");
  before = await copiedCount();
  await pressN();
  copy = await nextCopy(before, "再按一次");
  assert(copy.text === want.email, "再按 N 取到的还是它");
  await until(async () => (await accountOf(want.id)).usedAt !== null, "这次标上了");

  at("连取时先取的那个写库失败：报错写明是它，后取那个的提示和撤销还在");
  await ui("showAllInboxes");
  await accountControl("slowUsed", 800);
  await accountControl("failUsed", 1);
  before = await copiedCount();
  await toBody();
  await p.keyboard.press("n");
  await p.keyboard.press("n");
  await until(async () => await copiedCount() >= before + 2, "连按两次都复制了");
  const [firstTaken, secondTaken] = (await copied()).slice(before, before + 2).map(c => c.text);
  await toastWith("没能把 " + firstTaken + " 标为已用", "先取的那个写库失败");
  await until(async () => (await byEmail(secondTaken)).usedAt !== null, "后取的那个标上了", 8000);
  assert(await toast().filter({ hasText: "已取 " + secondTaken }).getByRole("button", { name: "撤销", exact: true }).count() === 1,
    "后取那个的提示和撤销没被冲掉");
  assert((await byEmail(firstTaken)).usedAt === null, "写库失败的那个没标上");
  await accountControl("slowUsed", null);

  at("剪贴板写不进：提示没复制上，带复制和撤销");
  await ui("showAllInboxes");
  want = await expected(undefined);
  await p.evaluate(() => { window.__rejectClip = true; });
  before = await copiedCount();
  await pressN();
  await nextCopy(before, "试过写剪贴板");
  text = await toastWith("地址没复制上", "复制失败的提示");
  assert(text.includes(want.email), "提示里有取到的地址：" + text);
  await until(async () => (await accountOf(want.id)).usedAt !== null, "复制失败也照样标为已用");
  before = await copiedCount();
  await toastButton("复制").click();
  copy = await nextCopy(before, "点复制再写一次");
  assert(copy.text === want.email && copy.during === "click", "点复制当下再写一次");
  await toastWith("地址已复制，并标为已用", "再复制成功以后提示换回来");
  await toastButton("撤销").click();
  await until(async () => (await accountOf(want.id)).usedAt === null, "再复制以后照样能撤销");
  await toastWith("恢复为未用", "撤销的提示");
  // 没再复制、直接点副按钮撤销
  await p.evaluate(() => { window.__rejectClip = true; });
  before = await copiedCount();
  await pressN();
  await nextCopy(before, "又试过写剪贴板");
  await toastWith("地址没复制上", "复制失败的提示");
  await until(async () => (await accountOf(want.id)).usedAt !== null, "标为已用");
  await toastButton("撤销").click();
  await until(async () => (await accountOf(want.id)).usedAt === null, "复制失败的提示里也能撤销");
  await toastWith("恢复为未用", "副按钮撤销以后也有提示");

  at("被脚本领走：提示剪贴板里的不要用，不撤回，点「取下一个」重新取");
  await ui("showAllInboxes");
  want = await expected(undefined);
  await accountControl("stealTake", 1);
  before = await copiedCount();
  await pressN();
  copy = await nextCopy(before, "按 N 当下复制了");
  assert(copy.text === want.email && copy.during === "keydown", "复制的是挑到的号：" + JSON.stringify(copy));
  text = await toastWith("刚被脚本领走了", "撞号的提示");
  assert(text.includes(want.email) && text.includes("剪贴板里的这个地址不要用"), "提示写明是哪个、剪贴板里的不要用：" + text);
  const lost = toast().filter({ hasText: "刚被脚本领走了" }).first();
  assert(await lost.getByRole("button", { name: "撤销", exact: true }).count() === 0, "没有撤销");
  assert(await lost.getByRole("button", { name: "取下一个", exact: true }).count() === 1, "给「取下一个」");
  await p.waitForTimeout(400);
  assert((await accountOf(want.id)).usedAt !== null, "库里仍是已用，没有被撤回成未用");
  const nextUp = await expected(undefined);
  assert(nextUp && nextUp.id !== want.id, "下一个能取的是别的号");
  before = await copiedCount();
  await lost.getByRole("button", { name: "取下一个", exact: true }).click();
  copy = await nextCopy(before, "点「取下一个」当下复制");
  assert(copy.text === nextUp.email && copy.during === "click", "点击当下复制下一个地址：" + JSON.stringify(copy));
  await until(async () => (await accountOf(nextUp.id)).usedAt !== null, "下一个也标上了");
  await toastWith("已取 " + nextUp.email, "提示换成已取下一个");
  assert((await accountOf(want.id)).usedAt !== null, "被领走的那个仍是已用");
  results.stolen = want.email;

  at("连按两次、先取的被脚本领走：点一次「取下一个」撞号提示就收起，只多取一个");
  // 先取的那次写库回来时主编号已归后一次，撞号提示落在先取那次自己的编号上，下一次取号的提示换不掉它
  await ui("showAllInboxes");
  await accountControl("slowUsed", 600);
  await accountControl("stealTake", 1);
  before = await copiedCount();
  await toBody();
  await p.keyboard.press("n");
  await p.waitForTimeout(80);
  await p.keyboard.press("n");
  await until(async () => await copiedCount() >= before + 2, "连按两次都复制了");
  const [stolenFirst, keptSecond] = (await copied()).slice(before, before + 2).map(c => c.text);
  await toastWith("刚被脚本领走了", "先取的那个撞号");
  await until(async () => (await byEmail(keptSecond)).usedAt !== null, "后取的那个标上了", 8000);
  await accountControl("slowUsed", null);
  const lostOwn = toast().filter({ hasText: "刚被脚本领走了" }).first();
  assert((await lostOwn.innerText()).includes(stolenFirst), "撞号提示写的是先取的那个：" + await lostOwn.innerText());
  const usedNow = async () => (await accounts()).filter(a => a.usedAt !== null).length;
  const usedTwo = await usedNow();
  before = await copiedCount();
  await lostOwn.getByRole("button", { name: "取下一个", exact: true }).click();
  copy = await nextCopy(before, "点「取下一个」当下复制");
  assert(copy.during === "click", "点击当下复制：" + JSON.stringify(copy));
  await until(async () => await toast().filter({ hasText: "刚被脚本领走了" }).count() === 0, "点过以后撞号提示收起，不能再点");
  await until(async () => await usedNow() === usedTwo + 1, "多标了一个");
  await p.waitForTimeout(400);
  assert(await usedNow() === usedTwo + 1 && await copiedCount() === before + 1, "只多取了一个");

  at("不该触发的情况：搜索框里、开着快捷键说明、按住重复");
  before = await copiedCount();
  const searchBox = p.getByRole("textbox", { name: "搜索邮箱、别名、备注、分组或服务器" });
  await searchBox.click();
  await p.keyboard.press("n");
  assert(await searchBox.inputValue() === "n", "搜索框里按 N 是打字");
  await searchBox.fill("");
  await ui("openShortcutHelp");
  await p.locator("[role=dialog]").first().waitFor();
  await p.keyboard.press("n");
  await p.keyboard.press("Escape");
  await until(async () => !(await ui()).help, "说明窗口关掉");
  await toBody();
  await p.evaluate(() => document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "n", code: "KeyN", repeat: true, bubbles: true, cancelable: true })));
  await p.waitForTimeout(400);
  assert(await copiedCount() === before, "这三种情况都不取号");

  at("悬停提示里有已用的时刻");
  want = await expected(undefined);
  await call("accountSetUsed", [want.id], true);
  const usedAt = (await accountOf(want.id)).usedAt;
  await ui("revealAccounts", [want.id]);
  await row(want.id).locator("[data-used]").waitFor();
  await row(want.id).hover();
  const tip = p.locator("[data-account-tooltip]");
  await tip.waitFor();
  const tipText = await tip.innerText();
  assert(tipText.includes("已用 · " + await stamp(usedAt)), "提示里有已用的时刻：" + tipText);
  const size = p.viewportSize() ?? { width: 1280, height: 800 };
  await p.mouse.move(size.width - 8, size.height - 8, { steps: 4 });

  at("侧栏最窄时页签和开关的字不挤");
  await setWidth(240);
  await p.waitForTimeout(300);
  await p.locator("[data-unused-filter]").waitFor();
  const squeezed = await p.evaluate(() => [...document.querySelectorAll("[role=tablist] [role=tab], [role=tablist] [role=tab] span, [data-unused-filter], [data-unused-filter] span")]
    .filter(el => el.getClientRects().length && el.scrollWidth > el.clientWidth).map(el => el.textContent));
  assert(squeezed.length === 0, "侧栏 240 宽时这些字被挤成了省略号：" + squeezed.join("、"));
  await setWidth(312);

  await unmarkAll();
  await accountControl("reset");
  results.ok = true;
  return results;
  } catch (error) {
    throw Error("[" + stage + "] " + error.message);
  }
}
