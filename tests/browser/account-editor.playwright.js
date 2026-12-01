// 在单独的浏览器模拟会话运行，绝不连接真实邮箱，也不访问真实剪贴板。失败时只报告断言名称。
// 启动 pnpm dev 后：
//   npx --package @playwright/cli playwright-cli -s=editor-qa open 'http://localhost:1420/?count=42&fail=0'
//   npx --package @playwright/cli playwright-cli -s=editor-qa run-code --filename=tests/browser/account-editor.playwright.js
//   npx --package @playwright/cli playwright-cli -s=editor-qa close
async (p) => {
  const assert = (ok, reason) => { if (!ok) throw new Error(reason); };
  const url = new URL(p.url());
  assert(["localhost", "127.0.0.1"].includes(url.hostname) && url.searchParams.get("fail") === "0", "仅允许确定性的本机模拟会话 (?count=42&fail=0)");
  assert(await p.evaluate(() => !("__TAURI_INTERNALS__" in window)), "不允许连接原生邮箱");
  await p.getByText("预览模式：", { exact: false }).waitFor();
  await p.locator("[role=option][data-account-id]").first().waitFor();
  const { ms, imap } = await p.evaluate(async () => {
    const { api, isTauri } = await import("/src/ipc/index.ts");
    if (isTauri) throw new Error("仅允许浏览器模拟数据");
    const accounts = await api.accountList();
    const ms = accounts.find(a => a.provider === "microsoft" && a.clientId === null);
    const imap = accounts.find(a => a.provider === "imap" && a.serverId !== null);
    if (!ms || !imap) throw new Error("需要包含两类邮箱和内置应用的示例数据");
    const update = api.accountUpdate.bind(api);
    const secrets = api.accountSecrets.bind(api);
    const edit = a => ({ groupId: a.groupId, serverId: a.serverId, loginName: a.loginName, note: a.note, clientId: a.clientId });
    // 明确将两个模拟邮箱设为已知测试状态（不触及或读取任何其他邮箱的凭据）。
    await update(ms.id, { ...edit(ms), note: null, password: "fixture-ms-original", refreshToken: "fixture-old-refresh-token" });
    await update(imap.id, { ...edit(imap), note: null, password: "fixture-imap-original" });
    const state = window.__accountEditorQa = {
      reads: [], writes: [], copiedExpected: false, holdNext: false, release: null, completed: 0, failNext: false, emptyNext: false,
      rotate: () => update(ms.id, { ...edit(ms), note: null, refreshToken: "fixture-rotated-while-open" }),
    };
    // 只记录是否接收到本测试的哨兵值，不读写操作系统剪贴板。
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: {
      writeText: async value => { state.copiedExpected = value === "fixture-ms-original"; },
    } });
    api.accountSecrets = async id => {
      state.reads.push(id);
      if (state.failNext) { state.failNext = false; throw new Error("模拟读取失败"); }
      const result = await secrets(id);
      if (state.holdNext) {
        state.holdNext = false;
        await new Promise(resolve => { state.release = resolve; });
      }
      state.completed++;
      if (state.emptyNext) { state.emptyNext = false; return { ...result, password: null, refreshToken: null }; }
      return result;
    };
    api.accountUpdate = async (id, value) => {
      // 不在测试状态中记录任何密码、令牌或客户端标识，只记录序列化后会出现哪些字段。
      state.writes.push({ id, changedSecrets: ["password", "refreshToken"].filter(k => value[k] !== undefined),
        builtin: value.clientId === null });
      return update(id, value);
    };
    return { ms: { id: ms.id, email: ms.email }, imap: { id: imap.id, email: imap.email } };
  });
  const dialog = p.getByRole("dialog", { name: "编辑邮箱账号" });
  const field = name => dialog.getByLabel(name, { exact: true });
  const button = name => dialog.getByRole("button", { name, exact: true });
  const reads = () => p.evaluate(() => window.__accountEditorQa.reads.slice());
  const writes = () => p.evaluate(() => window.__accountEditorQa.writes.slice());
  const row = async a => {
    await p.getByPlaceholder("搜索邮箱、备注或服务器").fill(a.email);
    const target = p.locator('[role=option][data-account-id="' + a.id + '"]');
    await target.waitFor();
    return target;
  };
  const open = async a => { await (await row(a)).dblclick(); await dialog.waitFor(); };
  const ready = async () => { await field("密码").waitFor(); };
  const close = async () => { await button("取消").click(); await dialog.waitFor({ state: "hidden" }); };
  const save = async () => { await button("保存").click(); await dialog.waitFor({ state: "hidden" }); };
  const same = async (name, expected) => {
    assert(await field(name).evaluate((el, value) => el.value === value, expected), name + "字段内容不符合预期");
  };
  try {
    await (await row(ms)).click();
    await p.waitForTimeout(400); // 跨过模拟取凭据延迟，避免单击误触晚到的请求。
    assert((await reads()).length === 0 && !await dialog.count(), "单击或列表预加载不应调用凭据接口");
    await open(ms); await ready();
    assert(JSON.stringify(await reads()) === JSON.stringify([ms.id]), "双击应只请求所点一个账号一次，包括开发严格模式");
    await same("邮箱账号", ms.email);
    assert(!await field("邮箱账号").isEditable(), "邮箱身份不应被误当作普通备注修改");
    await same("密码", "fixture-ms-original"); await same("刷新令牌", "fixture-old-refresh-token");
    const builtinId = await field("客户端 ID").inputValue();
    assert(/^[0-9a-f-]{36}$/i.test(builtinId), "应显式显示当前生效的内置客户端标识");
    const isMasked = name => field(name).evaluate(el =>
      el.type === "password" || getComputedStyle(el).webkitTextSecurity === "disc");
    assert(!await isMasked("密码") && !await isMasked("刷新令牌"), "打开后应直接展示明文");
    await button("复制密码").click();
    assert(await p.evaluate(() => window.__accountEditorQa.copiedExpected), "复制应仅写入目标字段");
    await button("隐藏凭据").click();
    assert(await isMasked("密码") && await isMasked("刷新令牌"), "主动隐藏凭据未生效");
    await button("显示凭据").click(); await same("密码", "fixture-ms-original");
    await field("密码").fill("fixture-cancelled-change");
    await close(); assert((await writes()).length === 0, "取消有修改的表单不应写入");
    await open(ms); await ready(); await same("密码", "fixture-ms-original");
    // 用户阅读已有凭据期间，模拟后端独立续期。只改备注不能把旧令牌写回。
    await p.evaluate(() => window.__accountEditorQa.rotate());
    await field("备注").fill("回归验收备注");
    await save();
    let calls = await writes();
    assert(calls.length === 1 && calls[0].id === ms.id && calls[0].builtin && !calls[0].changedSecrets.length,
      "只改备注不应改写内置标识、密码或轮换的令牌");
    await open(ms); await ready();
    await same("备注", "回归验收备注"); await same("刷新令牌", "fixture-rotated-while-open");
    const custom = "59017f3f-6d0c-45f4-8f17-b69b4b4e817d";
    await field("客户端 ID").fill(custom); await field("刷新令牌").fill("fixture-replacement-token");
    await save(); await open(ms); await ready();
    await same("客户端 ID", custom); await same("刷新令牌", "fixture-replacement-token"); await same("密码", "fixture-ms-original");
    calls = await writes();
    assert(calls.length === 2 && calls[1].id === ms.id && !calls[1].builtin && calls[1].changedSecrets.join() === "refreshToken",
      "更新客户端 ID 和令牌应只写入被改动的凭据");
    await close();
    await open(imap); await ready(); await same("邮箱账号", imap.email); await same("密码", "fixture-imap-original");
    assert(!await field("刷新令牌").count() && !await field("客户端 ID").count(), "密码账号不应提供无效的微软凭据字段");
    await field("登录名").fill("fixture-login"); await field("密码").fill("fixture-imap-new");
    await save(); await open(imap); await ready(); await same("登录名", "fixture-login"); await same("密码", "fixture-imap-new"); await close();
    calls = await writes();
    assert(calls.length === 3 && calls[2].id === imap.id && calls[2].changedSecrets.join() === "password", "IMAP 修改必须仅针对本账号");
    // 不把旧响应写入随后打开的另一个邮箱；不把错误变成空白、可保存的密码。
    await p.evaluate(() => { window.__accountEditorQa.holdNext = true; });
    await open(ms);
    await p.waitForFunction(() => typeof window.__accountEditorQa.release === "function");
    await p.keyboard.press("Escape"); await dialog.waitFor({ state: "hidden" });
    await open(imap); await ready();
    await p.evaluate(() => window.__accountEditorQa.release());
    await p.waitForFunction(() => window.__accountEditorQa.completed === window.__accountEditorQa.reads.length);
    await same("邮箱账号", imap.email); await same("密码", "fixture-imap-new"); await close();
    await p.evaluate(() => { window.__accountEditorQa.failNext = true; });
    await open(ms); await button("重试").waitFor();
    assert(!await field("密码").count() && (!await button("保存").count() || !await button("保存").isEnabled()), "加载失败不应允许盲目保存");
    await button("重试").click(); await ready(); await same("刷新令牌", "fixture-replacement-token");
    await close();
    const fromMenu = await row(ms);
    await fromMenu.click({ button: "right" });
    await p.getByRole("menuitem", { name: "编辑账号与凭据", exact: true }).click();
    await ready(); await same("邮箱账号", ms.email); await close();
    // 缺失字段不能被伪造；键盘入口与双击须打开同一个账号。
    await (await row(ms)).click();
    await p.evaluate(() => { window.__accountEditorQa.emptyNext = true; });
    await p.getByRole("listbox", { name: "账号列表" }).focus();
    await p.keyboard.press("F2");
    await ready(); await same("密码", ""); await same("刷新令牌", ""); await same("客户端 ID", custom); await close();
    const didPersist = await p.evaluate(() => [localStorage, sessionStorage].some(s =>
      Object.values(s).some(v => /fixture-(ms-original|imap-new|replacement-token|rotated-while-open)/.test(String(v)))));
    assert(!didPersist, "凭据不应持久化在网页存储");
    assert((await writes()).length === 3, "延迟读取、取消、重试不能引起额外写入");
    return "通过：单击、双击、明文/隐藏/复制、取消、修改后重开、令牌轮换、IMAP、延迟响应和读取失败重试。";
  } finally {
    // 即使断言失败，也回到全新的浏览器示例状态，删除拦截、内存状态与打开的凭据弹窗。
    await p.reload();
  }
}
