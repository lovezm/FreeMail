// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号。
// 覆盖：打开即标为已读、增量收取不冲掉本机的已读、右键单封与批量标记、
// 关闭"打开邮件时标为已读"后不再自动标记、全量重新收取、写回失败时的提示。
// 启动 pnpm dev 后，在项目根目录运行（脚本会自己刷新页面，从空的模拟数据开始）：
//   npx --package @playwright/cli playwright-cli -s=mail-seen open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=mail-seen run-code --filename=tests/browser/mail-seen.playwright.js
//   npx --package @playwright/cli playwright-cli -s=mail-seen close
async (p) => {
  const assert = (ok, message) => { if (!ok) throw Error(message); };
  const guard = async () => {
    assert(["localhost", "127.0.0.1"].includes(new URL(p.url()).hostname), "仅限本地开发预览");
    await p.getByText("预览模式：", { exact: false }).waitFor();
    assert(await p.evaluate(() => !("__TAURI_INTERNALS__" in window)), "禁止在真实桌面邮箱运行");
  };
  const origin = new URL(p.url()).origin;
  const fetchButton = p.getByRole("button", { name: "收取邮件", exact: true });
  const strip = p.getByRole("status").filter({ hasText: /收信结束|正在收信/ });
  const item = id => p.locator('li[data-mail-row="' + id + '"]');
  const open = id => p.locator('button[data-mail-id="' + id + '"]').click();
  const shownAs = (id, label) => item(id).locator('[aria-label="' + label + '"]').waitFor();
  const bold = id => item(id).locator("span.font-semibold").count();
  // 上一个菜单还在收起时就右键，新菜单会被刚交还的焦点关掉；人点不了这么快，脚本要等一下
  const right = async id => { await p.getByRole("menu").waitFor({ state: "hidden" }); await p.locator('button[data-mail-id="' + id + '"]').click({ button: "right" }); await p.getByRole("menu").waitFor(); };
  const seenGroup = p.getByRole("group", { name: /^已读状态/ });
  // 点开邮件会顺带勾选它；批量测试前把勾选逐个去掉
  const clearSelection = async () => {
    const ids = await p.locator("li[data-mail-row]:has(input:checked)").evaluateAll(rs => rs.map(r => r.dataset.mailRow));
    for (const id of ids) await item(id).getByRole("checkbox").uncheck();
    assert(await p.locator("li[data-mail-row]:has(input:checked)").count() === 0, "勾选没有清干净");
  };
  const list = () => p.evaluate(async () => {
    const { api } = await import("/src/ipc/index.ts");
    return (await api.mailList({ kind: "all" }, "all", 0, 50)).items;
  });
  const seenOf = async id => (await list()).find(row => row.id === id)?.seen;
  const unreadOf = accountId => p.evaluate(async id => {
    const { api } = await import("/src/ipc/index.ts");
    return (await api.accountList()).find(a => a.id === id).unread;
  }, accountId);
  // 侧栏里这个账号那一行显示的未读数（合计会显示成"999+"，没法比较，所以看单个账号）
  const badge = accountId => p.locator('[data-account-id="' + accountId + '"] span.font-mono.tabular-nums');
  // 等一次新的收信任务结束，返回这次任务
  const receive = async (start) => {
    const before = await p.evaluate(async () => (await (await import("/src/ipc/index.ts")).api.receiveStatus())?.id ?? null);
    await start();
    await p.waitForFunction(async old => {
      const { api } = await import("/src/ipc/index.ts"); const job = await api.receiveStatus();
      return !!job && job.id !== old && !job.running;
    }, before);
    await p.getByText("收信结束", { exact: true }).waitFor();
    return p.evaluate(async () => (await import("/src/ipc/index.ts")).api.receiveStatus());
  };
  const setAutoMark = async on => {
    await p.getByRole("button", { name: "收发设置" }).click();
    const toggle = p.getByRole("switch", { name: "打开邮件时标为已读" });
    await toggle.waitFor();
    await p.waitForFunction(() => !document.querySelector("fieldset[disabled]"));
    if ((await toggle.getAttribute("aria-checked") === "true") !== on) await toggle.click();
    assert((await toggle.getAttribute("aria-checked") === "true") === on, "开关没有切换");
    await p.getByRole("dialog").getByRole("button", { name: "保存" }).click();
    await p.getByRole("dialog").waitFor({ state: "hidden" });
  };
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  // ---------- 第一部分：写回服务器成功 ----------
  at("首次收取");
  await p.goto(origin + "/");
  await guard();
  // 第一次收取：按钮默认是增量，本地没有缓存时下载全部
  const first = await receive(() => fetchButton.click());
  assert(first.mode === "sync" && first.messages > 0, "收取按钮应默认增量并下载到邮件");
  assert((await strip.innerText()).includes("增量"), "进度条没有标明这次是增量");
  const page = await list();
  const unread = page.filter(row => !row.seen);
  const read = page.filter(row => row.seen);
  assert(unread.length >= 6 && read.length >= 2, "请使用模拟账号的「全部收件箱 / 全部邮件」第一页");
  // 第一封要选侧栏里看得见所属账号的，这样能核对那一行的未读数；先等侧栏按收取结果刷新
  await p.locator("[data-account-id] span.font-mono.tabular-nums").first().waitFor();
  const inSidebar = await p.evaluate(ids => ids.filter(id => document.querySelector('[data-account-id="' + id + '"] span.font-mono.tabular-nums')), [...new Set(unread.map(row => row.accountId))]);
  unread.sort((x, y) => inSidebar.includes(y.accountId) - inSidebar.includes(x.accountId));
  const [a, b, c, d] = unread;
  assert(inSidebar.includes(a.accountId), "侧栏里找不到未读邮件所属的账号");

  at("打开未读邮件");
  // 打开一封未读邮件：圆点和粗体消失，账号未读数与侧栏合计各减一
  const ownerBefore = await unreadOf(a.accountId);
  assert(await badge(a.accountId).innerText() === String(ownerBefore), "侧栏的未读数和后端不一致");
  assert(await bold(a.id) === 1, "未读邮件的主题应加粗");
  await open(a.id);
  await shownAs(a.id, "已读");
  assert(await bold(a.id) === 0, "已读后主题不应加粗");
  await p.waitForFunction(async ([id, was]) => {
    const { api } = await import("/src/ipc/index.ts");
    return (await api.accountList()).find(x => x.id === id).unread === was - 1;
  }, [a.accountId, ownerBefore]);
  await badge(a.accountId).filter({ hasText: new RegExp("^" + (ownerBefore - 1) + "$") }).waitFor();
  assert(await seenOf(a.id) === true, "模拟后端没有记录已读");
  at("打开已读邮件");
  // 打开已读邮件不发任何标记请求
  const calls = await p.evaluate(async () => {
    const { api } = await import("/src/ipc/index.ts");
    const state = window.__mailSeenQa = { original: api.mailSetSeen, calls: [] };
    api.mailSetSeen = async (ids, seen) => { state.calls.push({ ids: [...ids], seen }); return state.original(ids, seen); };
    return state.calls;
  });
  assert(calls.length === 0, "计数器初始化失败");
  const sent = () => p.evaluate(() => window.__mailSeenQa.calls);
  try {
    await open(read[0].id);
    await p.getByRole("heading", { name: read[0].subject }).first().waitFor().catch(() => {});
    await p.waitForTimeout(400);
    assert((await sent()).length === 0, "打开已读邮件不应发标记请求");

    at("再次增量收取");
    // 再收取一次（增量）：没有新邮件，本机的已读不被冲掉
    const again = await receive(() => fetchButton.click());
    assert(again.mode === "sync" && again.messages === 0, "没有新邮件时增量收取不应再下载");
    assert(await seenOf(a.id) === true, "增量收取冲掉了本机的已读");
    await shownAs(a.id, "已读");

    at("右键标回未读");
    // 右键把正在阅读的这封标回未读：不会被"打开即已读"再次覆盖
    await right(a.id);
    await seenGroup.getByRole("menuitem", { name: "把这封邮件标为未读" }).click();
    await shownAs(a.id, "未读");
    await p.waitForTimeout(500);
    assert(await seenOf(a.id) === false, "手动标为未读后又被自动标回已读");
    assert(await unreadOf(a.accountId) === ownerBefore, "标回未读后未读数没有恢复");
    await badge(a.accountId).filter({ hasText: new RegExp("^" + ownerBefore + "$") }).waitFor();
    let got = await sent();
    assert(got.length === 1 && got[0].seen === false && got[0].ids.join() === String(a.id), "单封标记的目标不对");

    at("右键单封标为已读");
    // 右键一封没打开过的未读邮件：只改这一封，不打开它
    await right(b.id);
    await seenGroup.getByRole("menuitem", { name: "把这封邮件标为已读" }).click();
    await shownAs(b.id, "已读");
    got = await sent();
    assert(got.length === 2 && got[1].seen === true && got[1].ids.join() === String(b.id), "右键标记了别的邮件");

    at("批量标记");
    // 批量：勾选两封未读加一封已读，菜单里的数量只算状态会变的
    await clearSelection();
    for (const row of [c, d, read[1]]) await item(row.id).getByRole("checkbox").check();
    await right(read[0].id);
    const toRead = seenGroup.getByRole("menuitem", { name: /把选中的 \d+ 封标为已读/ });
    const toUnread = seenGroup.getByRole("menuitem", { name: /把选中的 \d+ 封标为未读/ });
    assert((await toRead.innerText()).includes("2 封"), "批量标为已读的数量应为 2，实际：" + await toRead.innerText());
    assert((await toUnread.innerText()).includes("1 封"), "批量标为未读的数量应为 1，实际：" + await toUnread.innerText());
    await toRead.click();
    await shownAs(c.id, "已读"); await shownAs(d.id, "已读");
    got = await sent();
    assert(got.length === 3 && got[2].seen === true && got[2].ids.slice().sort().join() === [c.id, d.id].sort().join(), "批量标记的目标不对");
    assert(await seenOf(read[0].id) === true && await seenOf(read[1].id) === true, "批量标记波及了别的邮件");
    // 全部已读后，批量"标为已读"不可点
    await right(read[0].id);
    assert(await toRead.getAttribute("aria-disabled") === "true", "没有可变的邮件时应禁用");
    await p.keyboard.press("Escape");
    await p.getByRole("menu").waitFor({ state: "hidden" });
    await clearSelection();

    at("关闭自动标记");
    // 关掉"打开邮件时标为已读"：打开未读邮件不再标记
    await setAutoMark(false);
    const e = (await list()).find(row => !row.seen && row.id !== a.id);
    const before = (await sent()).length;
    await open(e.id);
    await p.waitForTimeout(600);
    assert((await sent()).length === before && await seenOf(e.id) === false, "关闭设置后仍然自动标为已读");
    await shownAs(e.id, "未读");
    await setAutoMark(true);

    at("全量重新收取");
    // 全量重新收取收在小菜单里，同样不冲掉本机的已读
    const full = await receive(async () => {
      await p.getByRole("button", { name: "更多收取方式" }).click();
      await p.getByRole("menuitem", { name: /全量重新收取/ }).click();
    });
    assert(full.mode === "full" && full.messages > 0, "全量重新收取应重新下载全部邮件");
    assert((await strip.innerText()).includes("全量"), "进度条没有标明这次是全量");
    assert(await seenOf(b.id) === true && await seenOf(c.id) === true, "全量收取冲掉了本机的已读");
    results.success = { opened: a.id, single: b.id, batch: [c.id, d.id], untouchedWhenOff: e.id, requests: (await sent()).length };
  } finally {
    await p.evaluate(async () => {
      const { api } = await import("/src/ipc/index.ts");
      if (window.__mailSeenQa) api.mailSetSeen = window.__mailSeenQa.original;
      delete window.__mailSeenQa;
    });
  }

  at("写回失败的提示");
  // ---------- 第二部分：写回服务器失败 ----------
  await p.goto(origin + "/?seenFail=1");
  await guard();
  await receive(() => fetchButton.click());
  const target = (await list()).find(row => !row.seen);
  await open(target.id);
  // 本机照常变为已读，同时提示服务器那边还没同步
  await shownAs(target.id, "已读");
  const notice = p.getByText(/已在本机修改，1 封的状态还没同步到服务器/);
  await notice.waitFor();
  await p.getByText("示例：邮箱服务器暂时连不上").waitFor();
  assert(await seenOf(target.id) === true, "写回失败时本机也应保持已读");
  results.failure = { opened: target.id, notice: await notice.innerText() };
  await p.goto(origin + "/");
  return results;

  } catch (error) { throw Error("【" + stage + "】" + error.message); }
}
