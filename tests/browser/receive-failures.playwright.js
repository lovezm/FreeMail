// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号，复制只写进脚本换上的假剪贴板。
// 覆盖收取失败名单：按类别分组（顺序和个数与接口一致）；复制名单每行正好两列、原因里的制表符和换行被换掉，
// 分组复制只含这一组；「在侧栏选中」清掉搜索、把筛选放回全部、展开折叠的分组、选中现存的失败邮箱并滚到第一个，
// 分组的「选中」只选这一组；删掉一个失败的邮箱后名单里去掉它、失败数和重收的个数都减一、复制的名单里也没有它；
// 只重收这些（范围、文件夹、方式），重收中原来的名单并进「上次手动收取」、收过的才去掉，两条上的重收按钮都不能点并写出原因；
// 自动收取替换下来的上次手动收取和自动收取的进度条并存（上下顺序、只有一个进度条），展开着的名单不收起、焦点不丢；
// 关掉以后之后几轮都不再出现；自动收取那一轮有失败时同样能操作；在自动收取那一条上只重收一个，上次手动收取里别的邮箱仍留着，
// 再收别的邮箱时这次重收的失败并进名单；把名单里的邮箱都重收过以后名单清掉；列表栏最窄时按钮不越界。
// 地址参数（脚本会自己带上刷新页面）：?count=42&fail=0&receiveMs=600&autoEvery=2
// 启动 pnpm dev 后，在项目根目录运行：
//   npx --package @playwright/cli playwright-cli -s=receive-failures open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=receive-failures run-code --filename=tests/browser/receive-failures.playwright.js
//   npx --package @playwright/cli playwright-cli -s=receive-failures close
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
    return { selected: [...s.selectedIds].sort((a, b) => a - b), collapsed: [...s.collapsedGroups], reveal: s.revealIds, listWidth: s.listWidth };
  }, [method ?? null, args]);
  // 反复查到条件成立为止。这里的 waitForFunction 不等异步的判断函数出结果，所以自己轮询
  const until = async (check, what, timeout = 20000) => {
    for (const end = Date.now() + timeout; ;) {
      const value = await check();
      if (value) return value;
      assert(Date.now() < end, "等待超时：" + what);
      await p.waitForTimeout(120);
    }
  };
  const status = () => call("receiveStatus");
  const finished = (from, extra = () => true) => until(async () => {
    const job = await status();
    return job && job.id !== from && !job.running && extra(job) ? job : null;
  }, "收取结束");
  // 和界面同一条规则：错误类别归到哪一组
  const KINDS = ["auth", "network", "settings", "server", "other"];
  const kindOf = code => ({ auth: "auth", network: "network", invalid: "settings", protocol: "server" })[code] ?? "other";
  const NAMES = { auth: "账号授权失效", network: "网络、代理或服务器暂不可用", settings: "设置不全", server: "服务器或协议", other: "其他" };
  const expectedGroups = errors => KINDS.map(kind => [kind, errors.filter(e => kindOf(e.code) === kind)]).filter(([, items]) => items.length);
  const sorted = ids => [...new Set(ids)].sort((a, b) => a - b);
  const panel = id => p.locator('[data-failures="' + id + '"]');
  const openPanel = async id => {
    const toggle = panel(id).locator("[data-failures-toggle]");
    if (await toggle.getAttribute("aria-expanded") !== "true") await toggle.click();
    await panel(id).locator("[data-failures-retry]").waitFor();
  };
  const copied = () => p.evaluate(() => window.__copied.at(-1));
  const row = id => p.locator('[role=option][data-account-id="' + id + '"]');
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("准备：给几个正常的邮箱指定失败");
  await p.goto(origin + "/?count=42&fail=0&receiveMs=600&autoEvery=2");
  await guard();
  await p.locator("[role=option][data-account-id]").first().waitFor();
  await p.evaluate(() => {
    window.__copied = [];
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (text) => { window.__copied.push(text); } } });
  });
  const accounts = await call("accountList");
  const groups = await call("groupList");
  // 两个授权失效的邮箱放在两个不同的分组里，其余的隔几个挑一个
  const ok = accounts.filter(a => a.state === "ok");
  const real = [...new Set(ok.map(a => a.groupId))].filter(g => g !== null && groups.some(x => x.id === g));
  assert(real.length >= 2, "模拟数据里要有两个分组放着正常的邮箱");
  const auth1 = ok.find(a => a.groupId === real[0]);
  const auth2 = ok.find(a => a.groupId === real[1]);
  const rest = ok.filter(a => a !== auth1 && a !== auth2);
  const [net1, net2, invalid, protocol] = [rest[0], rest[3], rest[6], rest[9]];
  assert(protocol, "正常的邮箱不够");
  await p.evaluate(async (map) => { const { mockReceiveControl } = await import("/src/ipc/mockReceive.ts"); mockReceiveControl.reset(); mockReceiveControl.failWith(map); }, {
    [auth1.id]: { code: "auth", message: "授权已失效，请重新登录" },
    [auth2.id]: { code: "auth", message: "密码不正确" },
    [net1.id]: { code: "network", message: "连接超时\t请检查代理" },
    [net2.id]: { code: "network", message: "代理拒绝连接\n请换一个代理" },
    [invalid.id]: { code: "invalid", message: "分到的代理池里没有代理" },
    [protocol.id]: { code: "protocol", message: "服务器返回了意外的内容" },
  });
  const forced = [auth1, auth2, net1, net2, invalid, protocol].map(a => a.id);

  at("收取后失败名单按类别分组");
  await p.getByRole("button", { name: "收取邮件", exact: true }).click();
  const first = await finished(null);
  assert(first.total === 42 && first.failed === first.errors.length, "收了全部邮箱");
  for (const id of forced) assert(first.errors.some(e => e.accountId === id), "指定失败的邮箱在名单里：" + id);
  assert(first.errors.find(e => e.accountId === invalid.id).code === "invalid", "失败带着类别");
  await openPanel(first.id);
  const shown = await panel(first.id).locator("[data-failure-group]").evaluateAll(sections => sections.map(s => [s.dataset.failureGroup, s.querySelectorAll("[data-failure-account]").length]));
  const expected = expectedGroups(first.errors).map(([kind, items]) => [kind, items.length]);
  assert(JSON.stringify(shown) === JSON.stringify(expected), "分组顺序和个数与接口一致：" + JSON.stringify(shown) + " / " + JSON.stringify(expected));
  assert(shown.map(([k]) => k).join() === KINDS.filter(k => expected.some(([e]) => e === k)).join(), "按固定顺序");
  for (const kind of ["auth", "network", "settings", "server"]) {
    const section = panel(first.id).locator('[data-failure-group="' + kind + '"]');
    assert((await section.innerText()).startsWith(NAMES[kind]), "组名：" + kind);
    assert(await section.locator("p").count() === 1, "这一组写了怎么处理：" + kind);
  }
  const retry = panel(first.id).locator("[data-failures-retry]");
  const present = () => call("accountList").then(list => new Set(list.map(a => a.id)));
  assert(await retry.innerText() === "只重收这些（" + sorted(first.errors.map(e => e.accountId)).length + "）", "重收按钮写着个数：" + await retry.innerText());
  results.groups = shown;

  at("列表栏最窄时按钮不越界");
  const column = p.locator('section[data-shortcut-area="list"]');
  assert((await ui()).listWidth === Math.round((await column.boundingBox()).width), "读到的是界面用的那一份状态");
  // 把列表栏的拖动条往左拖到底（最窄 280）
  const handle = (await column.getByRole("separator").boundingBox());
  await p.mouse.move(handle.x + handle.width / 2, handle.y + handle.height / 2);
  await p.mouse.down();
  await p.mouse.move(handle.x - 200, handle.y + handle.height / 2, { steps: 5 });
  await p.mouse.up();
  await until(async () => Math.round((await column.boundingBox()).width) === 280, "列表栏变到最窄");
  const overflow = await panel(first.id).evaluate(el => {
    const column = el.closest("section").getBoundingClientRect();
    const bad = [...el.querySelectorAll("button")].filter(b => { const r = b.getBoundingClientRect(); return r.width > 0 && (r.left < column.left - 0.5 || r.right > column.right + 0.5); });
    return { bad: bad.map(b => b.textContent), wide: el.scrollWidth > el.clientWidth + 1 };
  });
  assert(!overflow.bad.length && !overflow.wide, "按钮越界：" + JSON.stringify(overflow));
  // 双击拖动条回到默认宽度
  await column.getByRole("separator").dblclick();
  await until(async () => Math.round((await column.boundingBox()).width) === 352, "列表栏回到默认宽度");

  at("复制名单和分组复制");
  await panel(first.id).locator("[data-failures-copy]").click();
  await p.locator("[data-sonner-toast]").filter({ hasText: "已复制 " + first.errors.length + " 个邮箱的失败原因" }).waitFor();
  const all = (await copied()).split("\n");
  assert(all.length === first.errors.length, "一个邮箱一行");
  assert(all.every(line => line.split("\t").length === 2), "每行正好两列：" + JSON.stringify(all));
  assert(all.includes(net1.email + "\t连接超时 请检查代理") && all.includes(net2.email + "\t代理拒绝连接 请换一个代理"), "原因里的制表符和换行换成空格");
  await panel(first.id).getByRole("button", { name: "复制「网络、代理或服务器暂不可用」这一组的名单" }).click();
  const network = expectedGroups(first.errors).find(([k]) => k === "network")[1];
  await until(async () => (await copied()).split("\n").length === network.length, "只复制这一组");
  assert(sorted((await copied()).split("\n").map(line => accounts.find(a => a.email === line.split("\t")[0]).id)).join() === sorted(network.map(e => e.accountId)).join(), "分组复制只含这一组");

  at("在侧栏选中：清掉搜索和筛选、展开分组");
  const groupOf = a => a.groupId === null || !groups.some(g => g.id === a.groupId) ? null : groups.find(g => g.id === a.groupId);
  const folded = [groupOf(auth1), groupOf(auth2)].filter(Boolean);
  assert(folded.length === 2, "两个授权失效的邮箱都在分组里");
  for (const group of folded) await ui("setGroupCollapsed", "g" + group.id, true);
  for (const group of folded) await p.locator("button[data-group-header]").filter({ hasText: group.name }).first().waitFor().catch(() => {});
  await p.getByRole("tablist", { name: "按状态筛选" }).getByRole("tab", { name: /^异常/ }).click();
  const searchBox = p.getByLabel("搜索邮箱、别名、备注、分组或服务器");
  await searchBox.fill("不会有这个邮箱");
  await p.getByText("没有符合条件的账号", { exact: true }).waitFor();
  await panel(first.id).locator("[data-failures-reveal]").click();
  const wanted = sorted(first.errors.map(e => e.accountId));
  await until(async () => { const s = await ui(); return s.reveal === null && s.selected.join() === wanted.join(); }, "选中失败的邮箱");
  assert(await searchBox.inputValue() === "", "搜索框清空");
  assert(await p.getByRole("tablist", { name: "按状态筛选" }).getByRole("tab", { name: /^全部/ }).getAttribute("aria-selected") === "true", "筛选回到全部");
  const state = await ui();
  for (const group of folded) assert(!state.collapsed.includes("g" + group.id), "展开「" + group.name + "」");
  const inView = await p.locator('[role=option][aria-selected="true"]').evaluateAll(rows => {
    const box = rows[0]?.closest("[role=listbox]")?.getBoundingClientRect();
    return box ? rows.filter(r => { const b = r.getBoundingClientRect(); return b.top >= box.top - 1 && b.bottom <= box.bottom + 1; }).length : 0;
  });
  assert(inView > 0, "滚到选中的邮箱");
  results.revealed = wanted.length;

  at("分组的选中只选这一组");
  await panel(first.id).getByRole("button", { name: "在侧栏选中「账号授权失效」这一组" }).click();
  const authIds = sorted(first.errors.filter(e => e.code === "auth").map(e => e.accountId));
  await until(async () => { const s = await ui(); return s.reveal === null && s.selected.join() === authIds.join(); }, "只选中授权失效的一组");

  at("删掉一个失败的邮箱：名单里去掉");
  await call("accountRemove", [net2.id]);
  await until(async () => await retry.innerText() === "只重收这些（" + (wanted.length - 1) + "）", "重收的个数减一");
  await until(async () => await panel(first.id).locator('[data-failure-account="' + net2.id + '"]').count() === 0, "名单里去掉删掉的邮箱");
  const afterRemove = await status();
  assert(afterRemove.id === first.id && afterRemove.failed === first.failed - 1 && afterRemove.errors.length === first.failed - 1
    && !afterRemove.errors.some(e => e.accountId === net2.id), "接口里去掉，失败数减一");
  assert((await panel(first.id).locator("[data-failures-toggle]").innerText()).startsWith((first.failed - 1) + " 个账号失败"), "失败数跟着变");
  await panel(first.id).locator("[data-failures-copy]").click();
  await until(async () => (await copied()).split("\n").length === first.errors.length - 1, "复制的名单少一行");
  assert(!(await copied()).includes(net2.email), "复制的名单里没有删掉的邮箱");
  await panel(first.id).locator("[data-failures-reveal]").click();
  const alive = wanted.filter(id => id !== net2.id);
  await until(async () => { const s = await ui(); return s.reveal === null && s.selected.join() === alive.join(); }, "已删的不选");

  at("只重收这些");
  await p.evaluate(async () => {
    const { api } = await import("/src/ipc/index.ts");
    window.__starts = [];
    if (!api.__recording) {
      const start = api.receiveStart;
      api.receiveStart = (...args) => { window.__starts.push(JSON.parse(JSON.stringify(args))); return start(...args); };
      api.__recording = true;
    }
  });
  // 并发调成 1，好看重收进行中的样子：名单里的邮箱一个一个收
  await call("receiveSettingsSave", { ...(await call("receiveSettings")), concurrency: 1 });
  const order = [...new Set(first.errors.map(e => e.accountId))].filter(id => id !== net2.id);
  await retry.click();
  await until(async () => (await p.evaluate(() => window.__starts.length)) === 1, "发起重收");
  const startedWith = await p.evaluate(() => window.__starts[0]);
  assert(JSON.stringify(startedWith) === JSON.stringify([{ kind: "accounts", ids: order }, "incoming", "sync"]), "重收范围、文件夹、方式：" + JSON.stringify(startedWith));
  const retryJob = await until(async () => { const job = await status(); return job.id !== first.id && job.running && job.failed > 0 && job; }, "重收进行中出现失败");
  assert(retryJob.total === order.length, "重收的是名单里还在的邮箱");
  // 原来的名单并进上次手动收取，收过一个去掉一个：还在名单里的都是还没收到的
  const pending = retryJob.lastManual;
  assert(pending?.id === first.id && pending.failed === pending.errors.length && pending.errors.length > 0
    && pending.errors.length + retryJob.done === order.length
    && pending.errors.every(e => order.includes(e.accountId) && !retryJob.errors.some(r => r.accountId === e.accountId)), "重收中名单只去掉收过的：" + JSON.stringify(pending));
  await openPanel(retryJob.id);
  for (const id of [retryJob.id, first.id]) {
    const busyRetry = panel(id).locator("[data-failures-retry]");
    const reason = panel(id).locator("[data-failures-retry-reason]");
    assert(await busyRetry.isDisabled(), "收取中重收按钮不能点：" + id);
    assert(await reason.isVisible() && await reason.innerText() === "正在收取，等这一次结束再重收", "不能重收的原因直接写出来：" + id);
    assert(await busyRetry.getAttribute("aria-describedby") === await reason.getAttribute("id"), "按钮关联到原因：" + id);
  }
  const retried = await finished(first.id);
  assert(retried.id === retryJob.id && sorted(retried.errors.map(e => e.accountId)).join() === sorted(order).join(), "问题没解决的重收后照样失败");
  assert(retried.lastManual === null, "名单里的邮箱都重收过，上次手动收取清掉");
  await until(async () => await p.locator("[data-manual-failures]").count() === 0, "界面上不再有上次手动收取");
  assert(await panel(retried.id).locator("[data-failures-retry-reason]").count() === 0, "收完以后不再写不能重收的原因");
  await call("receiveSettingsSave", { ...(await call("receiveSettings")), concurrency: 40 });

  at("上次手动收取和自动收取并存");
  // 展开着名单、焦点在「复制名单」上，自动收取开始后都不变
  const toggleOf = id => panel(id).locator("[data-failures-toggle]");
  assert(await toggleOf(retried.id).getAttribute("aria-expanded") === "true", "名单展开着");
  await panel(retried.id).locator("[data-failures-copy]").focus();
  const healthy = ok.filter(a => !forced.includes(a.id)).slice(0, 2).map(a => a.id);
  await call("accountSetAutoReceive", healthy, true);
  const round1 = await finished(retried.id, job => job.auto);
  assert(round1.lastManual?.id === retried.id && round1.failed === 0, "接口里留着上次手动收取：" + JSON.stringify(round1.lastManual?.id));
  const manualStrip = p.locator('[data-manual-failures="' + retried.id + '"]');
  await manualStrip.waitFor();
  await p.locator('[data-job="auto"]').waitFor();
  assert(await p.locator("[data-job]").count() === 1, "只有一个进度条");
  assert(await manualStrip.getAttribute("role") === null && (await manualStrip.innerText()).startsWith("上次手动收取"), "上次手动收取不当成进度条");
  assert(await p.evaluate(() => !!(document.querySelector("[data-manual-failures]").compareDocumentPosition(document.querySelector('[data-job="auto"]')) & Node.DOCUMENT_POSITION_FOLLOWING)), "上次手动收取在自动收取上面");
  assert(await manualStrip.locator("[data-failures-toggle]").getAttribute("aria-expanded") === "true", "搬进上次手动收取以后名单仍展开着");
  assert(await p.evaluate(id => !!document.activeElement?.matches('[data-manual-failures="' + id + '"] [data-failures-copy]'), retried.id), "焦点仍在「复制名单」上");
  assert(await manualStrip.locator("[data-failures-retry], [data-failures-reveal], [data-failures-copy]").count() === 3, "上次手动收取的名单同样能操作");

  at("关掉上次手动收取");
  await manualStrip.locator("[data-job-dismiss]").click();
  await manualStrip.waitFor({ state: "detached" });
  const round2 = await finished(round1.id, job => job.auto);
  assert(round2.lastManual?.id === retried.id, "接口里还留着");
  await p.waitForTimeout(500);
  assert(await p.locator("[data-manual-failures]").count() === 0, "关掉以后之后几轮都不再出现");

  at("自动收取那一轮有失败");
  await call("accountSetAutoReceive", [auth1.id], true);
  const failing = await finished(round2.id, job => job.auto && job.failed > 0);
  // 不再起新的一轮，好看清这一轮
  await call("receiveSettingsSave", { ...(await call("receiveSettings")), autoReceive: false });
  // 关掉之前可能已经起了新的一轮：它同样带着这个邮箱
  const finalAuto = await until(async () => { const job = await status(); return !job.running && job; }, "自动收取停下");
  assert(finalAuto.auto && finalAuto.failed > 0 && (finalAuto.id === failing.id || finalAuto.errors.some(e => e.accountId === auth1.id)), "停在有失败的一轮");
  await openPanel(finalAuto.id);
  assert(await panel(finalAuto.id).locator("[data-failures-retry], [data-failures-reveal], [data-failures-copy]").count() === 3, "自动收取的条上也有三个按钮");
  assert(await panel(finalAuto.id).locator('[data-failure-account="' + auth1.id + '"]').count() === 1, "名单里是这个邮箱");
  await call("accountSetAutoReceive", [...healthy, auth1.id], false);

  at("在自动收取那一条上只重收一个，上次手动收取里别的仍留着");
  assert((await status()).lastManual?.id === retried.id, "开始前还留着");
  await panel(finalAuto.id).locator("[data-failures-retry]").click();
  const single = await finished(finalAuto.id);
  assert(!single.auto && single.total === 1 && single.errors.map(e => e.accountId).join() === String(auth1.id), "只重收了这一个，照样失败");
  const others = sorted(order.filter(id => id !== auth1.id));
  assert(single.lastManual?.id === retried.id && sorted(single.lastManual.errors.map(e => e.accountId)).join() === others.join()
    && single.lastManual.failed === others.length, "重收过的去掉，没重收的仍留着：" + JSON.stringify(single.lastManual?.errors.map(e => e.accountId)));
  // 这份名单前面关掉过，界面上照样不出现
  assert(await p.locator("[data-manual-failures]").count() === 0, "关掉的名单不再出现");

  at("再收别的邮箱：这次重收的失败并进名单");
  await row(healthy[0]).click();
  await p.getByRole("button", { name: "收取邮件", exact: true }).click();
  const other = await finished(single.id);
  assert(other.failed === 0 && other.lastManual?.id === single.id, "名单换成这次重收的编号：" + JSON.stringify(other.lastManual?.id));
  assert(sorted(other.lastManual.errors.map(e => e.accountId)).join() === sorted(order).join() && other.lastManual.failed === order.length, "并进来以后一个不少");
  const merged = p.locator('[data-manual-failures="' + single.id + '"]');
  await merged.waitFor();
  await merged.locator("[data-failures-toggle]").click();
  assert(await merged.locator("[data-failure-account]").count() === order.length, "界面上列出合并后的名单");

  at("名单里的邮箱都重收过以后名单清掉");
  // 问题解决了：指定的失败都去掉（按状态推出的失败照旧）
  await p.evaluate(async () => { const { mockReceiveControl } = await import("/src/ipc/mockReceive.ts"); mockReceiveControl.reset(); });
  await merged.locator("[data-failures-retry]").click();
  const cleared = await finished(other.id);
  assert(cleared.total === order.length && cleared.lastManual === null, "都收过了，名单清掉");
  assert(cleared.errors.every(e => !forced.includes(e.accountId)), "指定失败的邮箱这次都收好了");
  await until(async () => await p.locator("[data-manual-failures]").count() === 0, "界面上也没有了");

  await p.evaluate(async () => { const { mockReceiveControl } = await import("/src/ipc/mockReceive.ts"); mockReceiveControl.reset(); });
  return { ok: true, ...results };
  } catch (error) {
    throw Error("【" + stage + "】" + (error && error.message ? error.message : error));
  }
}
