// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号。
// 覆盖侧栏搜索框右边的「留意」：悬停提示里的令牌上次刷新（满 60 天的标出来，没有记录的写明，自定义邮局不写）；
// 角标数字是三项的并集，菜单里三项各自的计数；收取时登录被拒、标为需要重新授权的邮箱也算收取失败；
// 勾「收取失败」只列出收取失败的、页签跟着只数它们（只是收取失败的仍算在「可用」里，被拒的在「异常」里）；
// 再勾「令牌」变成并集；和「异常」页签、「未用」开关叠加时是交集，为空时显示没有符合条件的账号、清除后恢复；
// 当前选中的照样显示（检测中、检测完都还在），点了别的邮箱才消失；侧栏最窄时按钮不出界、占位文字放得下、字不挤；
// 分组右键「选中组内列出的邮箱」「选中组内全部邮箱」：折叠着的分组展开，选中的正好是组里列出的（或全部）邮箱；
// 程序开着不动、账号清单也没刷新，时间往前走到某个邮箱满 60 天：角标、菜单计数和悬停提示一起变。
// 地址参数（脚本会自己带上刷新页面）：?count=42&fail=0&probeMs=1200（检测固定 1.2 秒，看得到检测中的样子）
// 启动 pnpm dev 后，在项目根目录运行：
//   npx --package @playwright/cli playwright-cli -s=attention open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=attention run-code --filename=tests/browser/account-attention.playwright.js
//   npx --package @playwright/cli playwright-cli -s=attention close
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
    return { scope: s.scope, selected: [...s.selectedIds], collapsed: [...s.collapsedGroups], reveal: s.revealIds };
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
  // 栏宽和分组折叠记在本机：先写成默认（不折叠任何分组）再带地址参数刷新
  const groups = await (async () => {
    await p.goto(origin + "/?count=42&fail=0&probeMs=1200");
    await p.evaluate(() => localStorage.setItem("freemail.layout", JSON.stringify({ state: { sidebarWidth: 312, listWidth: 352, collapsedGroups: [] }, version: 1 })));
    await p.reload();
    await guard();
    return call("groupList");
  })();

  const DAY = 86_400_000;
  const accounts = () => call("accountList");
  const accountOf = async id => (await accounts()).find(a => a.id === id);
  const row = id => p.locator('[role=option][data-account-id="' + id + '"]');
  const sameSet = (a, b) => a.length === b.length && [...a].sort((x, y) => x - y).join() === [...b].sort((x, y) => x - y).join();
  const listed = () => p.locator("[role=option][data-account-id]").evaluateAll(els => els.map(el => Number(el.dataset.accountId)));
  const tabs = () => p.locator("[role=tablist] [role=tab]").evaluateAll(els => Object.fromEntries(els.map(el => [el.querySelector(".truncate").textContent, Number(el.lastElementChild.textContent)])));
  const trigger = p.locator("[data-attention-trigger]");
  const badge = async () => { const b = trigger.locator("[data-attention-count]"); return await b.count() ? (await b.textContent()).trim() : null; };
  const item = kind => p.locator('[data-attention-item="' + kind + '"]');
  const menuOpen = async () => { await trigger.click(); await item("receiveFailed").waitFor(); };
  const menuClose = async () => { await p.keyboard.press("Escape"); await item("receiveFailed").waitFor({ state: "hidden" }); };
  /** 打开菜单连着切换几项，再关上 */
  const toggle = async (...kinds) => {
    await menuOpen();
    for (const kind of kinds) {
      const before = await item(kind).getAttribute("data-state");
      await item(kind).click();
      await until(async () => await item(kind).getAttribute("data-state") !== before, "勾选状态变了：" + kind);
    }
    await menuClose();
  };
  /** 菜单里点「不再筛选」，等菜单收起 */
  const clearAttention = async () => {
    await menuOpen();
    await p.locator("[data-attention-clear]").click();
    await item("receiveFailed").waitFor({ state: "hidden" });
    await until(async () => await trigger.getAttribute("data-active") === null, "点「不再筛选」以后不再筛选");
  };
  const toBody = () => p.evaluate(() => { if (document.activeElement instanceof HTMLElement) document.activeElement.blur(); });
  const moveAway = async () => {
    const size = p.viewportSize() ?? { width: 1280, height: 800 };
    await p.mouse.move(size.width - 8, size.height - 8, { steps: 4 });
  };

  // 下面几条判定脚本自己算，不引用界面的代码
  const ageDays = a => a.tokenRefreshedAt === null ? null : Math.max(0, Math.floor((Date.now() - a.tokenRefreshedAt) / DAY));
  const isStale = a => a.provider === "microsoft" && ageDays(a) !== null && ageDays(a) >= 60;
  /** 按指定时刻算的久未刷新（拨钟以后用） */
  const staleAt = (a, now) => a.provider === "microsoft" && a.tokenRefreshedAt !== null && Math.floor((now - a.tokenRefreshedAt) / DAY) >= 60;
  const isUnknown = a => a.provider === "microsoft" && a.tokenRefreshedAt === null && a.state !== "new" && !a.probing;
  // 最近一次收取失败、之后没检测过、不在检测中。状态灯已经因为这次收取变成需要重新授权的也算
  const receiveBad = a => !a.probing && a.lastReceiveError !== null && (a.lastProbeAt === null || (a.lastReceiveAt ?? 0) > a.lastProbeAt);
  const problem = a => !a.probing && (a.state === "auth_required" || a.state === "error");
  const expectCounts = list => ({
    receiveFailed: list.filter(receiveBad).length,
    tokenStale: list.filter(isStale).length,
    tokenUnknown: list.filter(isUnknown).length,
    any: list.filter(a => receiveBad(a) || isStale(a) || isUnknown(a)).length,
  });
  const idsOf = (list, pick) => list.filter(pick).map(a => a.id);
  /** 悬停一行，读出提示内容 */
  const tooltip = async a => {
    await ui("revealAccounts", [a.id]);
    await row(a.id).waitFor();
    await until(async () => (await ui()).reveal === null, "定位完成");
    await row(a.id).hover();
    const tip = p.locator("[data-account-tooltip]");
    await tip.waitFor();
    const result = {
      text: await tip.innerText(),
      note: await tip.locator("[data-token-note]").count(),
      stale: await tip.locator("[data-token-stale]").count(),
    };
    await moveAway();
    await tip.waitFor({ state: "hidden" });
    return result;
  };

  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("准备：找出各种示例邮箱");
  await p.locator("[role=option][data-account-id]").first().waitFor();
  await accountControl("reset");
  await receiveControl("reset");
  await ui("setSidebarWidth", 312);
  const all = await accounts();
  const msOk = a => a.provider === "microsoft" && a.state === "ok" && !a.probing;
  const stale = all.find(a => msOk(a) && isStale(a));
  const unknownMs = all.find(a => msOk(a) && isUnknown(a));
  const recent = all.find(a => msOk(a) && ageDays(a) !== null && ageDays(a) < 60);
  const customs = all.filter(a => a.provider === "imap" && a.state === "ok" && !a.probing && a.lastReceiveError === null);
  assert(stale && unknownMs && recent && customs.length >= 3, "示例数据不符：要有久未刷新、没有记录、近期刷新过的微软邮箱和三个可用的自定义邮箱");
  assert(all.every(a => a.lastReceiveError === null), "示例数据里一开始没有收取失败的邮箱");
  const [A, B, C] = customs;

  at("悬停提示：令牌上次刷新");
  let tip = await tooltip(stale);
  assert(tip.text.includes("令牌上次刷新：" + ageDays(stale) + " 天前") && tip.stale === 1, "久未刷新的写天数并标出来：" + tip.text);
  assert(tip.text.includes("已满 60 天，可以右键「刷新令牌」验证"), "久未刷新的提示可以右键验证：" + tip.text);
  assert(!/90|到期/.test(tip.text), "不提 90 天，也不说到期：" + tip.text);
  tip = await tooltip(recent);
  const recentDays = ageDays(recent);
  assert(tip.text.includes(recentDays === 0 ? "令牌上次刷新：24 小时内" : "令牌上次刷新：" + recentDays + " 天前") && tip.stale === 0, "近期刷新过的不标：" + tip.text);
  tip = await tooltip(unknownMs);
  assert(tip.text.includes("令牌：本机还没有刷新记录") && tip.stale === 0, "没有记录的写明：" + tip.text);
  tip = await tooltip(A);
  assert(tip.note === 0, "自定义邮局不写令牌");
  await ui("showAllInboxes");

  at("计数：角标是并集，菜单里三项各数各的");
  // A、B 连接超时；C 登录被拒，和后端一样标为需要重新授权，状态灯说明的原因和收取失败的一样，行里不加小三角
  await receiveControl("failWith", {
    [A.id]: { code: "network", message: "模拟连接超时" },
    [B.id]: { code: "network", message: "模拟连接超时" },
    [C.id]: { code: "auth", message: "模拟登录被拒", revoked: true },
  });
  // 选中 A、B、C，点「收取邮件」收一次，界面上的账号跟着刷新
  await ui("revealAccounts", [A.id, B.id, C.id]);
  await until(async () => sameSet((await ui()).selected, [A.id, B.id, C.id]), "选中 A、B、C");
  const old = (await call("receiveStatus"))?.id ?? null;
  await p.getByRole("button", { name: "收取邮件", exact: true }).click();
  await until(async () => { const job = await call("receiveStatus"); return job && job.id !== old && !job.running; }, "收取结束");
  await until(async () => {
    const list = await accounts();
    return [A, B, C].every(x => list.find(a => a.id === x.id).lastReceiveError !== null);
  }, "A、B、C 收取失败");
  await ui("showAllInboxes");
  const revoked = await accountOf(C.id);
  assert(revoked.state === "auth_required" && revoked.lastError === revoked.lastReceiveError, "C 标为需要重新授权，原因和收取失败的一样：" + JSON.stringify(revoked));
  assert(await row(C.id).locator("[data-receive-failed]").count() === 0, "状态灯已经说明了，C 的行里不加小三角");
  let want = expectCounts(await accounts());
  assert(want.receiveFailed === 3, "收取失败的正好是 A、B、C：" + JSON.stringify(want));
  await until(async () => await badge() === String(want.any), "角标数字等于并集 " + want.any);
  assert((await trigger.getAttribute("aria-label")).includes(want.any + " 个命中") && await trigger.getAttribute("data-active") === null, "按钮的说明写命中数，没勾时不算已筛选");
  await menuOpen();
  for (const [kind, label] of [["receiveFailed", "最近一次收取失败"], ["tokenStale", "微软令牌 60 天以上没刷新"], ["tokenUnknown", "微软令牌在本机没有刷新记录"]]) {
    const text = (await item(kind).innerText()).trim();
    assert(text === label + "（" + want[kind] + "）", "菜单项文字和计数：" + text);
  }
  const hint = await p.locator("[role=menu]").innerText();
  assert(hint.includes("不是到期日") && !hint.includes("不再筛选"), "菜单里说明只是本机记录；没勾时没有「不再筛选」");
  await menuClose();
  results.counts = want;

  at("勾「收取失败」：只列出 A、B、C，页签只数它们，A、B 仍算可用，C 在异常里");
  await toggle("receiveFailed");
  await until(async () => sameSet(await listed(), [A.id, B.id, C.id]), "列表只剩 A、B、C");
  let tab = await tabs();
  assert(tab["全部"] === 3 && tab["可用"] === 2 && tab["异常"] === 1, "页签只数筛选后的：" + JSON.stringify(tab));
  assert(await trigger.getAttribute("data-active") === "true" && (await trigger.getAttribute("aria-label")).includes("已筛选"), "按钮标出已筛选");

  at("再勾「令牌久未刷新」：并集");
  await toggle("tokenStale");
  let list = await accounts();
  let expected = idsOf(list, a => receiveBad(a) || isStale(a));
  await until(async () => sameSet(await listed(), expected), "列表是两项的并集");
  tab = await tabs();
  assert(tab["全部"] === expected.length, "全部页签数并集：" + JSON.stringify(tab));

  at("只留「令牌」再点「异常」：交集");
  await toggle("receiveFailed");
  await p.locator("[role=tablist] [role=tab]", { hasText: "异常" }).click();
  expected = idsOf(list, a => isStale(a) && problem(a));
  if (expected.length) {
    await until(async () => sameSet(await listed(), expected), "列表是令牌久未刷新和异常的交集");
    await p.locator("[role=tablist] [role=tab]", { hasText: "异常" }).click();
  } else {
    await p.getByText("没有符合条件的账号", { exact: true }).waitFor();
    await p.getByRole("button", { name: "清除搜索和筛选", exact: true }).click();
    await until(async () => await trigger.getAttribute("data-active") === null, "清除后不再筛选");
    await toggle("tokenStale");
  }
  results.staleProblem = expected.length;
  await until(async () => sameSet(await listed(), idsOf(list, isStale)), "回到只看令牌久未刷新");

  at("再开「未用」：也是交集");
  await p.locator("[data-unused-filter]").click();
  expected = idsOf(list, a => isStale(a) && a.usedAt === null);
  if (expected.length) await until(async () => sameSet(await listed(), expected), "列表是令牌久未刷新和未用的交集");
  else await p.getByText("没有符合条件的账号", { exact: true }).waitFor();
  await p.locator("[data-unused-filter]").click();
  await clearAttention();
  await until(async () => (await tabs())["全部"] === list.length, "列表恢复全部");

  at("当前选中的照样显示：检测中、检测完都还在，点了别的才消失");
  await toggle("receiveFailed");
  await until(async () => sameSet(await listed(), [A.id, B.id, C.id]), "列表只剩 A、B、C");
  await row(A.id).click();
  await row(A.id).click({ button: "right" });
  await p.getByRole("menuitem", { name: "重新检测通道", exact: true }).click();
  // 检测中：行里的状态灯在转圈，这时不算收取失败，只因为选中着才显示
  await until(async () => await row(A.id).locator(".animate-spin").count() === 1, "A 显示为检测中");
  let a = await accountOf(A.id);
  assert(a.probing && !receiveBad(a), "检测中不算收取失败");
  assert(sameSet(await listed(), [A.id, B.id, C.id]), "检测中 A 还在列表里");
  await until(async () => !(await accountOf(A.id)).probing, "A 检测完", 20000);
  await until(async () => await row(A.id).locator(".animate-spin").count() === 0, "A 的状态灯不再转圈");
  a = await accountOf(A.id);
  assert(!receiveBad(a), "检测通过以后不再算收取失败");
  await p.waitForTimeout(400);
  assert(await row(A.id).count() === 1, "检测完 A 还选中着，照样显示");
  await row(B.id).click();
  await until(async () => await row(A.id).count() === 0, "点了 B 以后 A 从列表里消失");
  await clearAttention();
  await toBody();
  // C 检测通过，回到可用：下面量最窄的侧栏时页签上的数字和平时一样
  await call("accountReprobe", [C.id]);
  await until(async () => { const c = await accountOf(C.id); return c.state === "ok" && !c.probing && !receiveBad(c); }, "C 检测完，回到可用", 20000);

  at("侧栏最窄：按钮不出界，占位文字放得下，字不挤");
  await ui("setSidebarWidth", 240);
  await p.waitForTimeout(300);
  const narrow = await p.evaluate(() => {
    const button = document.querySelector("[data-attention-trigger]");
    const sidebar = document.querySelector("[data-shortcut-area=sidebar]");
    const input = document.querySelector('input[aria-label="搜索邮箱、别名、备注、分组或服务器"]');
    const style = getComputedStyle(input);
    const ctx = document.createElement("canvas").getContext("2d");
    ctx.font = style.font;
    // 输入框的 clientWidth 在 Chrome 里已经去掉了内边距，这里按外框宽度自己减，各浏览器一样
    const room = input.getBoundingClientRect().width - parseFloat(style.borderLeftWidth) - parseFloat(style.borderRightWidth)
      - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
    const squeezed = [...document.querySelectorAll("[role=tablist] [role=tab], [role=tablist] [role=tab] span, [data-unused-filter], [data-unused-filter] span")]
      .filter(el => el.getClientRects().length && el.scrollWidth > el.clientWidth).map(el => el.textContent);
    // 角标本来就压在按钮右上角外面一点，不算挤；只看按钮没被压窄、角标也在侧栏以内
    const badge = button.querySelector("[data-attention-count]");
    const edge = sidebar.getBoundingClientRect().right;
    return {
      inside: button.getBoundingClientRect().right <= edge && (!badge || badge.getBoundingClientRect().right <= edge),
      size: Math.round(button.getBoundingClientRect().width),
      room, text: ctx.measureText(input.placeholder).width, squeezed,
    };
  });
  assert(narrow.inside && narrow.size === 30, "侧栏 240 宽时「留意」按钮和角标不出右边界、按钮不被压窄：" + narrow.size);
  assert(narrow.room >= narrow.text, "侧栏 240 宽时占位文字放得下：" + narrow.room + " / " + narrow.text);
  assert(narrow.squeezed.length === 0, "侧栏 240 宽时这些字被挤成了省略号：" + narrow.squeezed.join("、"));
  await ui("setSidebarWidth", 312);
  results.narrow = { room: Math.round(narrow.room), text: Math.round(narrow.text) };

  at("分组右键：筛选时选中组内列出的邮箱");
  await ui("showAllInboxes");
  list = await accounts();
  const search = p.getByLabel("搜索邮箱、别名、备注、分组或服务器");
  const matches = (acc, q) => [acc.email, acc.displayName, acc.note, acc.serverName, acc.imapHost].some(v => v?.toLowerCase().includes(q));
  // 挑一个搜索词和分组：组里对上的有两个以上，又不是组里全部
  let pick = null;
  for (const q of ["hotmail", "live", "outlook", "example.org", "example.net"]) {
    for (const g of groups) {
      const members = list.filter(acc => acc.groupId === g.id);
      const hit = members.filter(acc => matches(acc, q));
      if (hit.length >= 2 && hit.length < members.length) { pick = { q, g, hit: hit.map(acc => acc.id) }; break; }
    }
    if (pick) break;
  }
  assert(pick, "示例数据里要有能用来试的搜索词和分组");
  await search.fill(pick.q);
  const header = p.locator("button[data-group-header]", { hasText: pick.g.name });
  await until(async () => (await listed()).some(id => pick.hit.includes(id)), "搜索结果里有这个分组的邮箱");
  await header.click();
  await until(async () => (await header.getAttribute("aria-expanded")) === "false", "分组折叠");
  assert(!(await listed()).some(id => pick.hit.includes(id)), "折叠以后组里的邮箱不显示");
  await header.click({ button: "right" });
  const listedItem = p.getByRole("menuitem", { name: /^选中组内列出的邮箱/ });
  assert((await listedItem.innerText()).includes("（" + pick.hit.length + " 个）"), "菜单写明列出的个数：" + await listedItem.innerText());
  await listedItem.click();
  await until(async () => (await header.getAttribute("aria-expanded")) === "true", "分组展开");
  await until(async () => sameSet((await ui()).selected, pick.hit), "选中的正好是组里列出的邮箱");
  assert(await search.inputValue() === pick.q, "搜索词还在");
  results.listed = { query: pick.q, group: pick.g.name, count: pick.hit.length };

  at("分组右键：平时选中组内全部邮箱");
  await search.fill("");
  await ui("showAllInboxes");
  const target = groups.find(g => list.filter(acc => acc.groupId === g.id).length >= 2);
  const members = list.filter(acc => acc.groupId === target.id).map(acc => acc.id);
  const plainHeader = p.locator("button[data-group-header]", { hasText: target.name });
  await plainHeader.click();
  await until(async () => (await plainHeader.getAttribute("aria-expanded")) === "false", "分组折叠");
  await plainHeader.click({ button: "right" });
  const allItem = p.getByRole("menuitem", { name: "选中组内全部邮箱（" + members.length + " 个）", exact: true });
  await allItem.click();
  await until(async () => (await plainHeader.getAttribute("aria-expanded")) === "true", "分组展开");
  await until(async () => sameSet((await ui()).selected, members), "选中的正好是组里全部邮箱");
  assert(!(await ui()).collapsed.length, "展开写回平时的折叠偏好");
  // 空分组的「选中组内全部邮箱」不能点
  const empty = groups.find(g => !list.some(acc => acc.groupId === g.id));
  if (empty) {
    // 空分组排在后面，列表是虚拟滚动的，先滚到底它才渲染出来
    await p.locator("[data-shortcut-area=sidebar] [role=listbox]").evaluate(el => { el.scrollTop = el.scrollHeight; });
    await p.locator("button[data-group-header]", { hasText: empty.name }).click({ button: "right" });
    const disabled = p.getByRole("menuitem", { name: "选中组内全部邮箱（0 个）", exact: true });
    assert(await disabled.getAttribute("aria-disabled") === "true", "空分组的选中全部不能点");
    await p.keyboard.press("Escape");
  }
  results.all = { group: target.name, count: members.length };

  at("时间往前走：账号清单没刷新，角标、菜单计数和悬停提示一起变");
  await ui("showAllInboxes");
  list = await accounts();
  const soon = list.find(acc => acc.id === recent.id);
  // 拨到近期刷新过的那个邮箱正好满 60 天之后一分钟；示例数据的刷新时刻都是整天数加一小时，离别的邮箱的整天边界也有一分钟
  const shift = 60 * DAY - (Date.now() - soon.tokenRefreshedAt) + 60_000;
  const later = Date.now() + shift;
  const base = { tokenStale: list.filter(isStale).length, any: list.filter(acc => receiveBad(acc) || isStale(acc) || isUnknown(acc)).length };
  const moved = { tokenStale: list.filter(acc => staleAt(acc, later)).length, any: list.filter(acc => receiveBad(acc) || staleAt(acc, later) || isUnknown(acc)).length };
  assert(staleAt(soon, later) && moved.tokenStale > base.tokenStale, "拨钟以后要有邮箱新满 60 天：" + JSON.stringify([base, moved]));
  await until(async () => await badge() === String(base.any), "拨钟前的角标 " + base.any);
  await p.evaluate(shift => {
    window.__realNow ??= Date.now.bind(Date);
    Date.now = () => window.__realNow() + shift;
    window.dispatchEvent(new Event("focus"));
  }, shift);
  await until(async () => await badge() === String(moved.any), "拨钟以后角标变成 " + moved.any);
  await menuOpen();
  const staleText = (await item("tokenStale").innerText()).trim();
  assert(staleText === "微软令牌 60 天以上没刷新（" + moved.tokenStale + "）", "菜单里的计数跟着变：" + staleText);
  await menuClose();
  tip = await tooltip(soon);
  assert(tip.text.includes("令牌上次刷新：60 天前") && tip.stale === 1, "悬停提示和计数按同一个时刻算：" + tip.text);
  await p.evaluate(() => { Date.now = window.__realNow; window.dispatchEvent(new Event("focus")); });
  await until(async () => await badge() === String(base.any), "拨回来以后角标回到 " + base.any);
  await ui("showAllInboxes");
  results.clock = { before: base, after: moved };

  at("收尾");
  await receiveControl("reset");
  await accountControl("reset");
  await call("accountReprobe", [B.id]);
  await until(async () => !receiveBad(await accountOf(B.id)), "B 检测完，不再算收取失败", 20000);
  results.ok = true;
  return results;
  } catch (error) {
    throw Error("[" + stage + "] " + error.message);
  } finally {
    await p.reload();
  }
}
