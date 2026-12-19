// 本地模拟回归：使用新建的浏览器会话，绝不读取系统剪贴板或写文件。只输出断言名。
// pnpm dev
// npx --package @playwright/cli playwright-cli -s=export-qa open 'http://localhost:1420/?count=42&fail=0'
// npx --package @playwright/cli playwright-cli -s=export-qa run-code --filename=tests/browser/account-export.playwright.js
// npx --package @playwright/cli playwright-cli -s=export-qa close
async (p) => {
  const assert = (ok, label) => { if (!ok) throw Error(label); };
  const sameIds = (a, b) => Array.isArray(a) && a.length === b.length && b.every(id => a.includes(id));
  const url = new URL(p.url());
  assert(["localhost", "127.0.0.1"].includes(url.hostname) && url.searchParams.get("count") === "42" && url.searchParams.get("fail") === "0", "仅允许固定本机模拟会话 (?count=42&fail=0)");
  assert(await p.evaluate(() => !("__TAURI_INTERNALS__" in window)), "禁止在真实桌面邮箱运行");
  await p.getByText("预览模式：", { exact: false }).waitFor();
  const setup = await p.evaluate(async () => {
    const { api, isTauri } = await import("/src/ipc/index.ts");
    if (isTauri || typeof api.accountExportCopy !== "function") throw Error("模拟导出接口未就绪");
    const accounts = await api.accountList();
    const ms = accounts.find(a => a.provider === "microsoft" && a.clientId === null && a.state === "ok");
    const imap = accounts.find(a => a.provider === "imap" && a.state === "ok");
    // 42 账号的固定种子中，第 23 号是没有刷新令牌的微软账号；不扫描其他账号的凭据。
    const missing = accounts.find(a => a.id === 23 && a.provider === "microsoft");
    if (!ms || !imap || !missing || (await api.accountSecrets(missing.id)).refreshToken) throw Error("模拟种子不符");
    const outside = accounts.find(a => a.id !== ms.id && a.id !== imap.id && a.id !== missing.id && a.state === "ok");
    if (!outside) throw Error("缺少右键范围外示例账号");
    const { clientId } = await api.accountSecrets(ms.id);
    const note = "导出验收示例";
    const edit = a => ({ groupId: a.groupId, serverId: a.serverId, loginName: a.loginName, clientId: a.clientId, note });
    const current = "fixture-after-refresh";
    const password = "fixture-imap-only";
    const st = window.__accountExportQa = {
      calls: [], clips: [], removes: [], exposedText: false, rejectClip: false, cancelFile: false,
      rotate: () => api.accountUpdate(ms.id, { ...edit(ms), refreshToken: current }),
    };
    // 虚拟剪贴板在内存中比对格式；保留的只有账号编号，不保存或返回复制内容。
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async value => {
      if (st.rejectClip) { st.rejectClip = false; throw Error("fixture-private-clipboard-error"); }
      const ids = value.split("\n").map(line => {
        const fields = line.split("----");
        if (fields.length === 4 && fields[0] === ms.email && fields[1] === "" && fields[2] === clientId && fields[3] === current) return ms.id;
        if (fields.length === 2 && fields[0] === imap.email && fields[1] === password) return imap.id;
        return -1;
      });
      st.clips.push(ids);
    } } });
    // 只给三个模拟账号生成邮件，同发件人的不同收件账号用于检验去重。
    await api.receiveStart({ kind: "accounts", ids: [ms.id, imap.id, outside.id] }, "incoming");
    await Promise.all([
      api.accountUpdate(ms.id, { ...edit(ms), password: "", refreshToken: "fixture-before-refresh" }),
      api.accountUpdate(imap.id, { ...edit(imap), password }),
      api.accountSetNote([missing.id], note),
    ]);
    for (const [op, method] of [["copy", "accountExportCopy"], ["save", "accountExportSave"]]) {
      const original = api[method].bind(api);
      api[method] = async ids => {
        st.calls.push({ op, ids: Array.isArray(ids) ? [...ids] : null });
        if (!Array.isArray(ids) || !ids.length || new Set(ids).size !== ids.length) throw Error("无效导出范围");
        if (op === "save" && st.cancelFile) {
          st.cancelFile = false; return { saved: false, path: null, exported: 0, skipped: [] };
        }
        return original(ids);
      };
    }
    if (api.accountExport) api.accountExport = async () => { st.exposedText = true; throw Error("界面不应拉取整批明文"); };
    // 删除确认框里只导出、取消，不应真的删除：记下每次删除请求
    const remove = api.accountRemove.bind(api);
    api.accountRemove = async ids => { st.removes.push([...ids]); return remove(ids); };
    const info = a => ({ id: a.id, email: a.email });
    return { ms: info(ms), imap: info(imap), missing: info(missing), outside: info(outside), note };
  });
  const { ms, imap, missing, outside, note } = setup;
  const row = a => p.locator('[role=option][data-account-id="' + a.id + '"]');
  const editor = p.getByRole("dialog", { name: "编辑邮箱账号" });
  const dialog = p.getByRole("dialog", { name: "导出账号凭据" });
  const menuItem = name => p.getByRole("menuitem", { name, exact: true });
  const btn = (d, name) => d.getByRole("button", { name, exact: true });
  const close = async () => { await btn(dialog, "关闭").click(); await dialog.waitFor({ state: "hidden" }); };
  const report = () => p.evaluate(() => {
    const s = window.__accountExportQa; return { calls: s.calls, clips: s.clips, removes: s.removes, exposedText: s.exposedText };
  });
  const inspect = async targets => {
    await dialog.waitFor();
    const listed = await dialog.getByRole("list", { name: "本次导出的账号" }).locator("li").allTextContents();
    assert(listed.length === targets.length && targets.every(a => listed.some(item => item.includes(a.email))), "导出弹窗目标与预期不符");
  };
  const last = async (op, targets) => {
    const call = (await report()).calls.at(-1);
    assert(call?.op === op && sameIds(call.ids, targets.map(a => a.id)), "接口目标与确认清单不符");
  };
  try {
    await p.getByLabel("搜索邮箱、别名、备注、分组或服务器").fill(note);
    await row(ms).dblclick();
    await editor.getByLabel("刷新令牌", { exact: true }).waitFor();
    assert((await report()).calls.length === 0, "双击查看不应自动导出");
    const memo = editor.getByLabel("备注", { exact: true });
    const oneClick = btn(editor, "复制四段式");
    await memo.fill("未保存的模拟备注");
    assert(await oneClick.isDisabled() && (await report()).calls.length === 0, "有未保存的修改时禁止一键复制");
    await memo.fill(note);
    assert(await oneClick.isEnabled(), "恢复原值后应重新允许复制已保存的凭据");
    await p.evaluate(() => window.__accountExportQa.rotate());
    await btn(editor, "复制四段式").click();
    await p.getByText("已复制微软四段式凭据", { exact: true }).waitFor();
    await last("copy", [ms]);
    let state = await report();
    assert(state.clips.length === 1 && sameIds(state.clips[0], [ms.id]), "四段式未采用最新令牌、内置客户端标识或空密码位置");
    await btn(editor, "取消").click(); await editor.waitFor({ state: "hidden" });
    await row(imap).click({ button: "right" });
    assert(await menuItem("复制四段式").count() === 0, "普通邮局不应有四段式快捷操作");
    await p.keyboard.press("Escape");

    const batch = [ms, imap, missing];
    await row(ms).click();
    const multi = await p.evaluate(() => /Mac/i.test(navigator.platform)) ? "Meta" : "Control";
    for (const a of batch.slice(1)) await row(a).click({ modifiers: [multi] });
    await row(imap).click({ button: "right" });
    await menuItem("导出所选账号凭据").click(); await inspect(batch);
    assert((await report()).calls.length === 1, "确认前不应导出");
    await btn(dialog, "复制到剪贴板").click();
    await dialog.getByText(/已复制 2 个账号的凭据，跳过 1 个账号/).waitFor();
    assert((await dialog.getByRole("list", { name: "跳过的账号" }).innerText()).includes(missing.email), "跳过的邮箱未列出");
    await last("copy", batch);
    state = await report();
    assert(state.clips.length === 2 && sameIds(state.clips[1], [ms.id, imap.id]), "混合导出格式或跳过行为错误");
    await btn(dialog, "保存为文本文件").click();
    await dialog.getByText(/已模拟保存 2 个账号的凭据，跳过 1 个账号/).waitFor();
    await last("save", batch);
    await p.evaluate(() => { window.__accountExportQa.cancelFile = true; });
    await btn(dialog, "保存为文本文件").click(); await dialog.getByText("已取消保存，未写入文件。").waitFor();
    await p.evaluate(() => { window.__accountExportQa.rejectClip = true; });
    await btn(dialog, "复制到剪贴板").click(); await dialog.getByText(/复制未完成/).waitFor();
    assert(!(await dialog.innerText()).includes("fixture-private-clipboard-error"), "原始异常不应展示");
    await close();
    await row(missing).click(); await row(missing).click({ button: "right" }); await menuItem("导出所选账号凭据").click();
    await inspect([missing]); await btn(dialog, "复制到剪贴板").click();
    await dialog.getByText(/没有可导出的凭据，剪贴板未更改/).waitFor();
    assert((await report()).clips.length === 2, "全无凭据时不应改写剪贴板");
    await close();

    const previous = (await report()).calls.length;
    await row(ms).click(); await row(ms).click({ button: "right" }); await menuItem("复制四段式").click();
    await p.waitForFunction(() => window.__accountExportQa.clips.length === 3);
    state = await report(); await last("copy", [ms]);
    assert(!await dialog.count() && state.calls.length === previous + 1 && sameIds(state.clips[2], [ms.id]), "单个微软账号右键应直接复制四段式");

    await p.getByRole("button", { name: /^全部收件箱/ }).click();
    const toolbar = p.getByRole("button", { name: "导出所属邮箱凭据", exact: true });
    const menu = menuItem("导出选中邮件所属邮箱凭据");
    await p.locator("button[data-mail-id]").first().waitFor();
    const ids = await p.evaluate(async ({ ms, imap, outside }) => {
      const { api } = await import("/src/ipc/index.ts");
      const rows = (await api.mailList({ kind: "all" }, "all", 0, 50)).items;
      const owned = a => rows.filter(m => m.accountId === a.id).map(m => m.id);
      return { ms: owned(ms).slice(0, 2), imap: owned(imap)[0], outside: owned(outside)[0] };
    }, { ms, imap, outside });
    assert(ids.ms.length === 2 && ids.imap && ids.outside, "模拟邮件必须覆盖两个目标和一个范围外账号");
    const right = () => p.locator('button[data-mail-id="' + ids.outside + '"]').click({ button: "right" });
    const before = (await report()).calls.length;
    assert(!await toolbar.count() || await toolbar.isDisabled(), "零选择时工具栏不应启用导出");
    await right(); await menu.waitFor();
    assert(await menu.getAttribute("aria-disabled") === "true", "零选择右键不应导出右键行或所有邮箱");
    await p.keyboard.press("Escape");
    for (const id of [...ids.ms, ids.imap]) await p.locator('li[data-mail-row="' + id + '"] input[type=checkbox]').check();
    await right(); await menu.click();
    await inspect([ms, imap]); await close();
    assert((await report()).calls.length === before, "关闭邮件所属账号清单不应触发导出");
    await toolbar.click(); await inspect([ms, imap]);
    await btn(dialog, "复制到剪贴板").click(); await dialog.getByText("已复制 2 个账号的凭据。").waitFor();
    await last("copy", [ms, imap]); await close();
    state = await report();
    assert(state.clips.length === 4 && sameIds(state.clips[3], [ms.id, imap.id]) && !state.exposedText, "邮件重复、范围外或明文流入错误接口");

    // 删除确认框：分条写后果，「先导出凭据」把导出窗口叠在上面，导完关掉焦点回到这个按钮，取消以后什么都没删
    await row(ms).click();
    await row(missing).click({ modifiers: [multi] });
    await p.keyboard.press("Delete");
    const confirm = p.locator("[role=alertdialog]");
    await confirm.waitFor();
    assert(await confirm.locator("[data-remove-consequences] li").count() === 4, "删除后果应分四条写");
    // 读屏打开确认框时听得到全部说明：依次是一句话说明、要删的邮箱、分条的后果、导出说明，引用的编号都在页面上
    const described = await confirm.evaluate(el => (el.getAttribute("aria-describedby") ?? "").trim().split(/\s+/)
      .map(id => document.getElementById(id)?.textContent?.trim() ?? null));
    assert(described.length === 4 && described.every(Boolean)
      && described[0].includes("将从 FreeMail 中删除") && described[1].includes(ms.email) && described[1].includes(missing.email)
      && described[2].includes("本机找不回") && described[3].includes("备份与恢复"), "确认框的无障碍描述：" + JSON.stringify(described));
    assert(await p.evaluate(() => document.activeElement?.textContent?.trim()) === "取消", "确认框默认焦点应在「取消」上");
    await confirm.locator("[data-remove-export]").click();
    await inspect([ms, missing]);
    await btn(dialog, "复制到剪贴板").click();
    await dialog.getByText("已复制 1 个账号的凭据，跳过 1 个账号。", { exact: true }).waitFor();
    const skippedText = await dialog.getByRole("list", { name: "跳过的账号" }).innerText();
    assert(skippedText.includes(missing.email) && skippedText.includes("没有保存刷新令牌"), "跳过名单应写明没有刷新令牌的邮箱：" + skippedText);
    await last("copy", [ms, missing]);
    state = await report();
    assert(state.clips.length === 5 && sameIds(state.clips[4], [ms.id]), "从删除确认框导出的只有带凭据的那个");
    await btn(dialog, "关闭").click(); await dialog.waitFor({ state: "hidden" });
    // 确认框还在：它这时可能还被导出窗口标着 aria-hidden，按 CSS 选择器找
    await p.waitForFunction(() => document.activeElement?.textContent?.trim() === "先导出凭据"
      && !!document.querySelector("[role=alertdialog]")?.getClientRects().length);
    await confirm.getByRole("button", { name: "取消", exact: true }).click();
    await confirm.waitFor({ state: "hidden" });
    state = await report();
    assert(state.removes.length === 0 && await row(ms).count() === 1 && await row(missing).count() === 1, "只导出、取消时不应删除账号");

    // 数据目录里还有升级前、恢复前的副本时，后果清单最后多一条：只写存在的那种副本的份数、规则和前缀，带「显示数据目录」（只打开、不删），
    // 读屏描述里也有；没有副本时不出现；每次打开重新查，这次没查到时沿用上次的结果、不弹错误
    const copiesControl = (method, ...args) => p.evaluate(async ([method, args]) => {
      const { mockBackupControl } = await import("/src/ipc/mockBackup.ts");
      return mockBackupControl[method](...args);
    }, [method, args]);
    const until = async (check, what) => {
      for (const end = Date.now() + 10000; !(await check());) {
        assert(Date.now() < end, "等待超时：" + what);
        await p.waitForTimeout(100);
      }
    };
    // 确认框里查副本份数的那个查询：查完（不在查了）、失败过几次
    const copiesQuery = () => p.evaluate(async () => {
      const { queryClient } = await import("/src/lib/queryClient.ts");
      const state = queryClient.getQueryState(["localCopies"]);
      return { idle: state?.fetchStatus === "idle", errors: state?.errorUpdateCount ?? 0 };
    });
    const copiesLine = confirm.locator("[data-remove-copies]");
    const errorToast = p.locator("[data-sonner-toast]", { hasText: "读取数据目录失败" });
    const reopen = async () => {
      await row(ms).click();
      await p.keyboard.press("Delete");
      await confirm.waitFor();
    };
    const closeConfirm = async () => {
      await confirm.getByRole("button", { name: "取消", exact: true }).click();
      await confirm.waitFor({ state: "hidden" });
    };
    const describedTexts = () => confirm.evaluate(el => (el.getAttribute("aria-describedby") ?? "").trim().split(/\s+/).map(id => document.getElementById(id)?.textContent ?? ""));
    const lineFor = async (prefix, what) => {
      await until(async () => (await copiesLine.count()) === 1 && (await copiesLine.innerText()).startsWith(prefix), what);
      return copiesLine.innerText();
    };
    await copiesControl("localCopies", 2, 1);
    await reopen();
    let copiesText = await lineFor("数据目录里还有 2 份升级前、1 份恢复前留下的副本", "两种副本都有时两种都写");
    assert(["pre-upgrade-", "pre-restore-", "整份数据的拷贝", "那时已经在的账号", "退出 FreeMail", "freemail.db", "导出的备份文件"].every(part => copiesText.includes(part))
      && !copiesText.includes("删除前") && !copiesText.includes("两份"), "副本那一条写明份数和清理办法：" + copiesText);
    assert(await confirm.locator("[data-remove-consequences] li").count() === 5 && await confirm.locator("[data-remove-consequences] li").last().getAttribute("data-remove-copies") !== null, "副本那一条排在后果清单最后");
    assert((await describedTexts()).some(text => text.includes("2 份升级前、1 份恢复前")), "读屏描述里有副本那一条");
    // 「显示数据目录」只打开：预览里只弹提示，确认框还开着，什么都没删
    await copiesLine.getByRole("button", { name: "显示数据目录", exact: true }).click();
    await p.locator("[data-sonner-toast]", { hasText: "浏览器预览：不会真的打开数据目录" }).waitFor();
    assert(await confirm.isVisible() && (await report()).removes.length === 0, "点「显示数据目录」不关确认框、不删账号");
    await closeConfirm();
    // 这次查失败了：沿用上次的结果，不弹错误
    await copiesControl("failLocalCopies");
    const failedBefore = (await copiesQuery()).errors;
    await reopen();
    await until(async () => { const q = await copiesQuery(); return q.idle && q.errors > failedBefore; }, "打开时又查了一次，查失败了");
    assert((await copiesControl("copiesLog")).at(-1) === "fail", "这一次查失败");
    assert((await copiesLine.innerText()).startsWith("数据目录里还有 2 份升级前、1 份恢复前留下的副本") && await errorToast.count() === 0, "没查到时沿用上次的结果、不弹错误");
    await closeConfirm();
    await copiesControl("localCopies", 0, 1);
    await reopen();
    copiesText = await lineFor("数据目录里还有 1 份恢复前留下的副本（不会自动清理）", "只剩恢复前副本时只写它");
    assert(copiesText.includes("pre-restore-") && !copiesText.includes("pre-upgrade-") && !copiesText.includes("升级"), "只写恢复前副本的规则和前缀：" + copiesText);
    await closeConfirm();
    await copiesControl("localCopies", 3, 0);
    await reopen();
    copiesText = await lineFor("数据目录里还有 3 份升级前留下的副本（升级时会自动清掉较旧的）", "只有升级前副本时只写它");
    assert(copiesText.includes("pre-upgrade-") && !copiesText.includes("pre-restore-") && !copiesText.includes("恢复"), "只写升级前副本的规则和前缀：" + copiesText);
    await closeConfirm();
    await copiesControl("localCopies", 0, 0);
    await reopen();
    await until(async () => await copiesLine.count() === 0, "没有副本时不写这一条");
    assert(await confirm.locator("[data-remove-consequences] li").count() === 4, "没有副本时仍是四条");
    await closeConfirm();
    assert((await report()).removes.length === 0, "只是打开再取消，不删账号");

    // 应用挂上之前就有副本：第一次打开确认框时这一条已经在读屏描述引用的清单里，不用等
    await p.goto(url.origin + "/?count=42&fail=0&copies=2,1");
    await p.getByText("预览模式：", { exact: false }).waitFor();
    await until(async () => (await copiesControl("copiesLog")).length >= 1, "挂上时查过一次");
    await reopen();
    const first = await describedTexts();
    assert(first.some(text => text.includes("2 份升级前、1 份恢复前")), "第一次打开时不等待就在读屏描述里：" + JSON.stringify(first));
    await closeConfirm();
    // 一次都没查到：不写这一条、不弹错误；之后查到了照常写
    await p.goto(url.origin + "/?count=42&fail=0&copies=2,1&copiesFail=2");
    await p.getByText("预览模式：", { exact: false }).waitFor();
    await reopen();
    await until(async () => { const q = await copiesQuery(); return q.idle && q.errors >= 2; }, "挂上时和打开时各查了一次，都失败了");
    const log = await copiesControl("copiesLog");
    assert(log.length >= 2 && log.every(result => result === "fail"), "两次都失败：" + log.join("、"));
    assert(await copiesLine.count() === 0 && await errorToast.count() === 0, "一次都没查到时不写这一条、不弹错误");
    await closeConfirm();
    await reopen();
    await lineFor("数据目录里还有 2 份升级前、1 份恢复前留下的副本", "之后查到了照常写");
    await closeConfirm();
    return "通过：编辑窗和右键复制最新四段式、未保存时禁用、空密码、混合批量及跳过、文件取消、剪贴板错误、邮件按所属账号去重和选区边界、删除确认框的无障碍描述含后果和导出说明、先导出凭据（焦点回到按钮、取消后不删）、有副本时多一条副本提醒（只写存在的那种、显示数据目录只打开、每次打开重新查、没查到时沿用上次、一次都没查到不写也不报错、挂上前就有副本时第一次打开就在读屏描述里，没有时不出现）；全程仅模拟数据。";
  } finally { await p.reload(); }
}
