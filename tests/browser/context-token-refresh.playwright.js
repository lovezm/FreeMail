// 独立 Chromium + 本机 Vite 模拟数据；不连接微软，不读取或复制任何凭据。
// pnpm dev
// npx --package @playwright/cli playwright-cli -s=refresh-menu-qa open 'http://localhost:1420/?count=42&fail=0'
// npx --package @playwright/cli playwright-cli -s=refresh-menu-qa run-code --filename=tests/browser/context-token-refresh.playwright.js
// npx --package @playwright/cli playwright-cli -s=refresh-menu-qa close
async p => {
  const check = (condition, name) => { if (!condition) throw Error(name); };
  const url = new URL(p.url());
  check(["localhost", "127.0.0.1"].includes(url.hostname) && url.searchParams.get("fail") === "0" && url.searchParams.get("count") === "42", "仅在指定本机预览中运行");
  check(await p.evaluate(() => !("__TAURI_INTERNALS__" in window)), "不操作真实桌面邮箱");
  await p.getByText("预览模式：", { exact: false }).waitFor();
  const { ms, imap, note, mailIds } = await p.evaluate(async () => {
    const { api, isTauri } = await import("/src/ipc/index.ts");
    if (isTauri) throw Error("禁止使用真实账号");
    const accounts = await api.accountList();
    const ms = accounts.filter(a => a.provider === "microsoft" && a.state === "ok" && !a.probing).slice(0, 3);
    const imap = accounts.find(a => a.provider === "imap" && a.state === "ok" && !a.probing);
    if (ms.length !== 3 || !imap) throw Error("缺少模拟邮箱");
    const note = "菜单刷新回归";
    await api.accountSetNote([...ms, imap].map(a => a.id), note);
    const job = await api.receiveStart({ kind: "accounts", ids: [...ms, imap].map(a => a.id) }, "incoming");
    for (let i = 0; i < 50; i++) {
      const done = await api.receiveStatus();
      if (done?.id === job.id && !done.running) break;
      await new Promise(r => setTimeout(r, 75));
    }
    const page = await api.mailList({ kind: "all" }, "all", 0, 50);
    const ids = a => page.items.filter(r => r.accountId === a.id).map(r => r.id);
    const mailIds = { checked: [...ids(ms[0]).slice(0, 2), ids(imap)[0]], outside: ids(ms[1])[0] };
    if (mailIds.checked.length !== 3 || mailIds.checked.includes(undefined) || mailIds.outside === undefined) throw Error("模拟邮件不足");

    const st = window.__refreshMenuQa = { calls: [], forbidden: [], release: null, hold: false, errors: {} };
    for (const method of ["accountSecrets", "accountExport", "accountExportCopy", "accountExportSave", "receiveStart", "mailSend"]) {
      api[method] = async () => { st.forbidden.push(method); throw Error("菜单刷新不得触发此操作"); };
    }
    api.accountTokenRefresh = async id => {
      st.calls.push(id);
      if (!ms.some(a => a.id === id)) throw Error("意外刷新了范围外或非微软账号");
      if (st.hold) {
        st.hold = false;
        await new Promise(resolve => { st.release = resolve; }); st.release = null;
      }
      if (st.errors[id]) throw { code: st.errors[id], message: "不可展示的服务端原始异常" };
      return { lastRefreshedAt: Date.now(), lastRotatedAt: null, accessExpiresAt: Date.now() + 3_600_000 };
    };
    const item = ({ id, email }) => ({ id, email });
    return { ms: ms.map(item), imap: item(imap), note, mailIds };
  });
  const d = p.getByRole("dialog", { name: "刷新微软令牌" });
  const start = d.getByRole("button", { name: "开始刷新", exact: true });
  const close = async () => { await d.getByRole("button", { name: "关闭", exact: true }).click(); await d.waitFor({ state: "hidden" }); };
  const menu = name => p.getByRole("menuitem", { name });
  const row = a => p.locator(`[role=option][data-account-id="${a.id}"]`);
  const calls = () => p.evaluate(() => window.__refreshMenuQa.calls.slice());
  const equal = (actual, expected) => actual.length === expected.length && expected.every(id => actual.includes(id)) && new Set(actual).size === actual.length;
  const inspect = async accounts => {
    await d.waitFor();
    for (const a of [...ms, imap]) {
      const present = accounts.some(x => a.id === x.id);
      check(await d.getByText(a.email, { exact: true }).count() === Number(present), "确认列表必须等于本次操作范围");
    }
  };
  const accountBatch = async () => {
    const modifier = await p.evaluate(() => /Mac/i.test(navigator.platform)) ? "Meta" : "Control";
    await row(ms[0]).click();
    for (const a of [...ms.slice(1), imap]) await row(a).click({ modifiers: [modifier] });
    await row(imap).click({ button: "right" }); await menu(/^刷新所选账号令牌/).click(); await inspect([...ms, imap]);
  };
  const showMailMenu = () => p.locator(`button[data-mail-id="${mailIds.outside}"]`).click({ button: "right" });
  const singleMailAction = menu(/^刷新这封邮件所属邮箱的令牌/);
  const markedMailAction = menu(/^刷新选中邮件所属邮箱的令牌/);
  const checked = id => p.locator(`li[data-mail-row="${id}"] input[type=checkbox]`);
  try {
    await p.getByPlaceholder("搜索邮箱、备注或服务器").fill(note);
    await row(ms[0]).click({ button: "right" }); await menu(/^刷新令牌$/).click(); await inspect([ms[0]]);
    check((await calls()).length === 0, "右键打开不能自动执行");
    await close();
    check((await calls()).length === 0, "关闭未开始的弹窗不能发请求");

    await row(ms[0]).click({ button: "right" }); await menu(/^刷新令牌$/).click();
    await p.evaluate(() => { window.__refreshMenuQa.hold = true; });
    // 同一事件循环连续点击，验证同步防重入，而不只检查按钮渲染后的状态。
    await start.evaluate(b => { b.click(); b.click(); });
    await p.waitForFunction(() => window.__refreshMenuQa.release !== null);
    check(equal(await calls(), [ms[0].id]), "单邮箱只应请求一次");
    await p.evaluate(() => window.__refreshMenuQa.release());
    await close();

    await accountBatch();
    await p.evaluate(([network, auth]) => {
      const st = window.__refreshMenuQa; st.calls = []; st.errors = { [network]: "network", [auth]: "auth" };
    }, [ms[1].id, ms[2].id]);
    await start.click();
    await d.getByText(/成功 1 个，失败 2 个/).waitFor();
    const result = a => d.locator("li").filter({ has: p.getByText(a.email, { exact: true }) });
    await result(ms[0]).getByText("刷新成功").waitFor();
    await result(ms[0]).getByText("尚无轮换记录").waitFor();
    await result(ms[1]).getByText(/网络或代理/).waitFor();
    await result(ms[2]).getByText(/重新登录/).waitFor();
    await result(imap).getByText(/已跳过/).waitFor();
    check(!((await d.innerText()).includes("不可展示的服务端原始异常")), "不应回显服务器异常");
    await close();
    check(equal(await calls(), ms.map(a => a.id)), "批量必须跳过密码邮箱，部分失败不重试也不放弃剩余账号");
    for (const a of [...ms, imap]) check(await row(a).getAttribute("aria-selected") === "true", "批量刷新后选区应保持不变");

    await row(ms[0]).click({ button: "right" });
    await menu(/^刷新所选账号令牌/).click();
    await p.evaluate(() => { const st = window.__refreshMenuQa; st.hold = true; st.calls = []; st.errors = {}; });
    await start.click(); await p.waitForFunction(() => !!window.__refreshMenuQa.release);
    await d.getByRole("button", { name: "停止后续刷新" }).click();
    await p.evaluate(() => window.__refreshMenuQa.release());
    await d.getByText(/成功 1 个，失败 0 个，未执行 2 个/).waitFor();
    check((await calls()).length === 1, "停止后续刷新不能再提交剩余账号");
    await close();

    await p.getByRole("button", { name: /^全部收件箱/ }).click();
    await showMailMenu(); await markedMailAction.waitFor();
    check(await markedMailAction.getAttribute("aria-disabled") === "true", "无选中邮件时批量入口应禁用");
    await p.keyboard.press("Escape");
    for (const id of mailIds.checked) await checked(id).check();
    await p.evaluate(() => { const st = window.__refreshMenuQa; st.errors = {}; st.calls = []; });
    await showMailMenu(); await singleMailAction.click(); await inspect([ms[1]]);
    check((await calls()).length === 0, "仅打开右键单封预览不刷新");
    await start.click(); await close();
    check(equal(await calls(), [ms[1].id]), "右键单封应仅作用于该邮件所属账号");

    await showMailMenu(); await markedMailAction.click(); await inspect([ms[0], imap]);
    await start.click(); await close();
    check(equal(await calls(), [ms[1].id, ms[0].id]), "所选邮件须按所属邮箱去重，排除密码邮箱和右键范围外的邮箱");
    for (const id of mailIds.checked) check(await checked(id).isChecked(), "邮件刷新不应改变勾选");
    check(!await checked(mailIds.outside).isChecked(), "右键选区外的邮件不应混入选区");
    check(await p.evaluate(() => !window.__refreshMenuQa.forbidden.length), "刷新不应读取明文凭据、导出凭据或发起邮件收发");
    return "通过：单个及多选账号、确认和防重复、混选跳过、网络错误和重登、邮件按所属邮箱去重和右键目标隔离。仅使用模拟数据。";
  } finally { await p.reload(); }
}
