// 使用独立浏览器预览会话和虚构数据，不访问真实微软、账号库或通用剪贴板。
// pnpm dev
// npx --package @playwright/cli playwright-cli -s=token-qa open 'http://localhost:1420/?count=42&fail=0'
// npx --package @playwright/cli playwright-cli -s=token-qa run-code --filename=tests/browser/token-status.playwright.js
// npx --package @playwright/cli playwright-cli -s=token-qa close
async p => {
  const check = (v, why) => { if (!v) throw Error(why); };
  const url = new URL(p.url());
  check(["127.0.0.1", "localhost"].includes(url.hostname) && url.searchParams.get("fail") === "0" && url.searchParams.get("count") === "42", "仅运行于指定的模拟会话");
  await p.getByText("预览模式：", { exact: false }).waitFor();
  const { ms, imap } = await p.evaluate(async () => {
    if ("__TAURI_INTERNALS__" in window) throw Error("禁止连接真实邮箱");
    const { api, isTauri } = await import("/src/ipc/index.ts");
    if (isTauri) throw Error("禁止连接真实邮箱");
    const accounts = await api.accountList();
    // 示例数据里一部分微软邮箱带本机刷新记录：挑一个还没有记录的
    const ms = accounts.find(a => a.provider === "microsoft" && a.state === "ok" && !a.probing && a.tokenRefreshedAt === null);
    const imap = accounts.find(a => a.provider === "imap" && a.state === "ok" && !a.probing);
    if (!ms || !imap) throw Error("示例数据缺少所需账号");
    const history = api.accountTokenStatus.bind(api), change = api.accountTokenRefresh.bind(api), read = api.accountSecrets.bind(api);
    const list = api.accountList.bind(api);
    const original = (await read(ms.id)).refreshToken;
    if (!original) throw Error("该测试的虚构账号须有可验证的凭据");
    const st = window.__tokenUiQa = {
      reads: [], refreshes: [], secrets: [], errors: "", hold: false, release: null, known: null,
      copiedLatest: false, copyDone: false, failLocal: false, expire: false, failSecrets: false, oddDates: false, staleList: false, refreshAgo: null,
    };
    // 侧栏的账号清单里把这个邮箱的刷新时刻改成 70 天前：验证以后只有界面主动重读清单，悬停提示才会变回今天
    api.accountList = async () => {
      const all = await list();
      return st.staleList ? all.map(a => a.id === ms.id ? { ...a, tokenRefreshedAt: Date.now() - 70 * 86_400_000 } : a) : all;
    };
    api.accountTokenStatus = async id => {
      st.reads.push(id);
      if (st.failLocal) { st.failLocal = false; throw Error("模拟本地读取失败"); }
      const s = await history(id);
      if (st.oddDates) return { lastRefreshedAt: Date.now() - 61 * 86_400_000, lastRotatedAt: null, accessExpiresAt: 9e17 };
      if (st.refreshAgo !== null) return { ...s, lastRefreshedAt: Date.now() - st.refreshAgo };
      return st.expire ? { ...s, accessExpiresAt: Date.now() - 1000 } : s;
    };
    api.accountTokenRefresh = async id => {
      st.refreshes.push(id);
      if (st.hold) { st.hold = false; await new Promise(r => { st.release = r; }); st.release = null; }
      if (st.errors) throw { code: st.errors, message: "不展示的服务器原始异常" };
      const result = await change(id);
      st.known = result;
      return result;
    };
    api.accountSecrets = async id => {
      st.secrets.push(id);
      if (st.failSecrets) { st.failSecrets = false; throw Error("模拟读回失败"); }
      return read(id);
    };
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: {
      writeText: async s => { st.copiedLatest = s !== original && s === (await read(ms.id)).refreshToken; st.copyDone = true; },
    } });
    const info = a => ({ id: a.id, email: a.email });
    return { ms: info(ms), imap: info(imap) };
  });
  const dialog = p.getByRole("dialog", { name: "编辑邮箱账号" });
  const panel = dialog.getByRole("region", { name: "微软授权状态" });
  const btn = name => dialog.getByRole("button", { name, exact: true });
  const field = name => dialog.getByLabel(name, { exact: true });
  const action = () => btn("立即验证并刷新");
  const open = async a => {
    await p.getByPlaceholder("搜索邮箱、备注或服务器").fill(a.email);
    await p.locator('[role="option"][data-account-id="' + a.id + '"]').dblclick();
    await field("密码").waitFor();
  };
  const close = async () => { await btn("取消").click(); await dialog.waitFor({ state: "hidden" }); };
  const tooltip = async a => {
    await p.locator('[role="option"][data-account-id="' + a.id + '"]').hover();
    const tip = p.locator("[data-account-tooltip]");
    await tip.waitFor();
    const text = await tip.innerText();
    const stale = await tip.locator("[data-token-stale]").count();
    const size = p.viewportSize() ?? { width: 1280, height: 800 };
    await p.mouse.move(size.width - 8, size.height - 8, { steps: 4 });
    await tip.waitFor({ state: "hidden" });
    return { text, stale };
  };
  const counted = () => p.evaluate(() => {
    const s = window.__tokenUiQa; return { read: s.reads.length, refresh: s.refreshes.length, secrets: s.secrets.length };
  });
  try {
    await open(imap);
    check(!await panel.count() && !(await counted()).read, "非微软账号不应读取微软授权状态");
    await close(); await open(ms);
    await panel.getByText("尚无本机记录").waitFor(); await panel.getByText("微软未提供准确日期").waitFor();
    check(!(await panel.locator("time").count()) && (await counted()).read === 1 && !(await counted()).refresh, "导入日期不可用于推测期限；打开面板不得联网");
    // 通过普通模拟收信入口兑换短期令牌，第二次收信复用缓存；不是靠点击手动验证伪造时间。
    await close();
    for (let i = 0; i < 2; i++) {
      const done = await p.evaluate(async id => {
        const { api } = await import("/src/ipc/index.ts");
        const job = await api.receiveStart({ kind: "accounts", ids: [id] }, "incoming");
        for (let n = 0; n < 50; n++) {
          const result = await api.receiveStatus();
          if (result?.id === job.id && !result.running) return result.failed === 0 && result.messages > 0;
          await new Promise(resolve => setTimeout(resolve, 75));
        }
        return false;
      }, ms.id);
      check(done, "普通模拟收信任务须完成并成功");
      await open(ms); await panel.locator("time").first().waitFor();
      const stamp = await panel.locator("time").first().getAttribute("datetime");
      if (!i) {
        await p.evaluate(s => { window.__tokenUiQa.receivedStamp = s; }, stamp);
        await panel.getByText("尚无轮换记录").waitFor(); await close();
      } else {
        check(stamp === await p.evaluate(() => window.__tokenUiQa.receivedStamp), "第二次收信复用缓存，成功刷新时间应保持不变");
      }
    }
    check(!(await counted()).refresh, "普通收信不调用主动验证命令");
    // 侧栏清单里先让它显示成 70 天前，再关掉这个开关：之后清单不会自己重读，验证完能变回今天全靠授权面板通知重读
    await close();
    await p.evaluate(async id => {
      window.__tokenUiQa.staleList = true;
      const { api } = await import("/src/ipc/index.ts");
      const a = (await api.accountList()).find(x => x.id === id);
      await api.accountSetNote([id], a.note);
    }, ms.id);
    let tip;
    for (const end = Date.now() + 8000; ; await p.waitForTimeout(150)) {
      tip = await tooltip(ms);
      if (tip.text.includes("令牌上次刷新：70 天前") || Date.now() > end) break;
    }
    check(tip.text.includes("令牌上次刷新：70 天前") && tip.stale === 1 && tip.text.includes("已满 60 天，可以右键「刷新令牌」验证"), "悬停提示应写明令牌 70 天前刷新并提醒：" + tip.text);
    await p.evaluate(() => { window.__tokenUiQa.staleList = false; });
    await open(ms);
    const note = await field("备注").inputValue();
    await field("备注").fill(note + "测试修改");
    check(await action().isDisabled(), "有未保存草稿时不应验证旧凭据");
    await field("备注").fill(note);
    await p.evaluate(() => { window.__tokenUiQa.hold = true; });
    await action().click(); await p.waitForFunction(() => !!window.__tokenUiQa.release);
    check(!await field("刷新令牌").isEnabled() && await btn("正在验证…").isDisabled(), "验证中不能重复提交或修改令牌");
    await btn("正在验证…").evaluate(b => b.click());
    check((await counted()).refresh === 1, "重复点击不应触发多次联网验证");
    await p.evaluate(() => window.__tokenUiQa.release());
    await action().waitFor();
    await panel.getByText("验证成功：微软已接受本次刷新请求。").waitFor();
    const rendered = await panel.locator("time").evaluateAll(xs => xs.map(x => Date.parse(x.dateTime)));
    const known = await p.evaluate(() => window.__tokenUiQa.known);
    check(JSON.stringify(rendered) === JSON.stringify([known.lastRefreshedAt, known.lastRotatedAt, known.accessExpiresAt]), "显示的三个时间必须来自实际响应");
    await btn("复制刷新令牌").click();
    await p.waitForFunction(() => window.__tokenUiQa.copyDone);
    check(await p.evaluate(() => window.__tokenUiQa.copiedLatest), "逐项复制必须采用本次轮换后读回的令牌");
    check(await btn("保存").isDisabled(), "轮换后的令牌不应变成待提交的人工编辑");
    await close();
    tip = await tooltip(ms);
    check(tip.text.includes("令牌上次刷新：24 小时内") && tip.stale === 0, "验证以后侧栏重读账号清单，悬停提示变成 24 小时内：" + tip.text);
    await open(ms); await panel.locator("time").first().waitFor();
    check((await counted()).refresh === 1, "重新打开只读本机记录，不发刷新请求");
    for (const [code, message] of [["network", "这不表示刷新令牌已过期"], ["auth", "请重新登录这个邮箱"]]) {
      await p.evaluate(code => { window.__tokenUiQa.errors = code; }, code);
      await action().click(); await panel.getByText(message, { exact: false }).waitFor(); await action().waitFor();
      check(!((await panel.innerText()).includes("不展示的服务器原始异常")), "不应回显原始异常");
      check(await panel.locator("time").first().getAttribute("datetime") === new Date(known.lastRefreshedAt).toISOString(), "验证失败不能覆盖上次成功记录");
    }
    await close();
    await p.evaluate(() => { const s=window.__tokenUiQa; s.errors=""; s.failLocal=true; s.expire=true; });
    await open(ms); await btn("重读记录").click();
    await panel.getByText("（已到期）", { exact: false }).waitFor();
    check((await counted()).refresh === 3, "重读本机历史不应发网络请求");
    // 门槛是 60 天：59 天多一点时不提醒（门槛写成 30 天或别的更小的数都会在这里失败），61 天时提醒
    await close(); await p.evaluate(() => { window.__tokenUiQa.refreshAgo = 59 * 86_400_000 + 3_600_000; });
    await open(ms); await panel.locator("time").first().waitFor();
    const shownAt = Date.parse(await panel.locator("time").first().getAttribute("datetime"));
    check(Math.floor((Date.now() - shownAt) / 86_400_000) === 59, "面板读到的是 59 天前的记录：" + new Date(shownAt).toISOString());
    check(!(await panel.innerText()).includes("未记录成功刷新"), "未满 60 天时编辑窗不提醒：" + await panel.innerText());
    await close(); await p.evaluate(() => { const s = window.__tokenUiQa; s.refreshAgo = null; s.oddDates = true; });
    await open(ms); await panel.getByText("日期超出可显示范围").waitFor();
    await panel.getByText("本机已有 61 天未记录成功刷新", { exact: false }).waitFor();
    await p.evaluate(() => { const s = window.__tokenUiQa; s.oddDates = false; s.failSecrets = true; });
    await action().click(); await dialog.getByText(/未能读回最新凭据/).waitFor();
    check(await field("刷新令牌").inputValue() === "" && await btn("复制刷新令牌").isDisabled(), "刷新后本机重读失败时不应展示或复制旧令牌");
    check(!await panel.getByText("请先保存刷新令牌或重新登录。").count(), "本机读取失败不能误提示用户授权已丢失");
    await close(); await open(ms);
    await p.evaluate(() => { window.__tokenUiQa.hold = true; });
    await action().click(); await p.waitForFunction(() => !!window.__tokenUiQa.release);
    await close(); await open(imap);
    const before = await counted();
    await p.evaluate(() => window.__tokenUiQa.release());
    await p.waitForFunction(() => !window.__tokenUiQa.release);
    await p.waitForTimeout(550);
    check((await counted()).secrets === before.secrets && !await panel.count(), "关闭窗口后迟到的验证不可读取其他账户或污染当前账号编辑器");
    await close();
    // 模拟数据和后端一致：重新登录、新登录以后的那次检测会兑换一次，侧栏不该把它们算成「没有本机刷新记录」
    const login = await p.evaluate(async () => {
      const { api } = await import("/src/ipc/index.ts");
      const target = (await api.accountList()).find(a => a.provider === "microsoft" && a.state === "ok" && !a.probing && a.tokenRefreshedAt === null);
      const wait = async pick => {
        for (const end = Date.now() + 8000; Date.now() < end; await new Promise(r => setTimeout(r, 150))) {
          const a = (await api.accountList()).find(pick);
          if (a && a.tokenRefreshedAt !== null) return a;
        }
        return null;
      };
      await api.msLoginStart({ loginHint: target.email });
      const again = await wait(a => a.id === target.id);
      await api.msLoginStart({ loginHint: "token-qa-new@outlook.example.com" });
      const added = await wait(a => a.email === "token-qa-new@outlook.example.com");
      return [again, added].map(a => a && { state: a.state, age: Date.now() - a.tokenRefreshedAt });
    });
    check(login.every(a => a && a.state === "ok" && a.age >= 0 && a.age < 60_000), "重新登录和新登录以后都有刚记下的刷新时刻：" + JSON.stringify(login));
    return "通过：旧记录未知、打开只查本机、单账号主动验证、验证后侧栏悬停提示跟着更新、编辑窗按 60 天提醒（59 天不提醒、61 天提醒）、登录后记下刷新时刻、轮换回读/逐项复制、正常收信复用、已过期的短期令牌、失败分类、关闭竞争。";
  } finally { await p.reload(); }
}
