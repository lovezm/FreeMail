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
    await p.getByPlaceholder("搜索邮箱、备注或服务器").fill(note);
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
    return "通过：编辑窗和右键复制最新四段式、未保存时禁用、空密码、混合批量及跳过、文件取消、剪贴板错误、邮件按所属账号去重和选区边界、删除确认框的无障碍描述含后果和导出说明、先导出凭据（焦点回到按钮、取消后不删）；全程仅模拟数据。";
  } finally { await p.reload(); }
}
