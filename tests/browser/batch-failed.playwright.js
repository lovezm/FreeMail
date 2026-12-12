// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号，剪贴板换成桩，不碰系统剪贴板。
// 覆盖批量操作结束以后找出失败的邮箱：
// 刷新令牌对话框结束时重读账号清单（侧栏「留意」的角标跟着减一），「复制失败名单」每行地址、制表符、固定文案的原因，
// 「在侧栏选中失败的（N）」关掉对话框、选中正好那几个、焦点落在账号列表上；
// 通道检测结束的提示里「选中失败的 N 个」：提示留得比默认的 4 秒久，点之前失败的邮箱被删光了只说一声、不去定位；
// 批量导入时盯着导入页不弹提示，导入页上的「在侧栏选中失败的 N 个」：已在侧栏删掉的不算，点了以后焦点在账号列表上。
// 地址参数（脚本会自己带上刷新页面）：?count=42&fail=0
// 启动 pnpm dev 后，在项目根目录运行：
//   npx --package @playwright/cli playwright-cli -s=batch-failed open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=batch-failed run-code --filename=tests/browser/batch-failed.playwright.js
//   npx --package @playwright/cli playwright-cli -s=batch-failed close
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
    return { scope: s.scope, selected: [...s.selectedIds], reveal: s.revealIds, addOpen: s.addDialog.open };
  }, [method ?? null, args]);
  const accountControl = (method, arg) => p.evaluate(async ([method, arg]) => {
    const { mockAccountControl } = await import("/src/ipc/mockControl.ts");
    mockAccountControl[method](arg);
  }, [method, arg]);
  const until = async (check, what, timeout = 15000) => {
    for (const end = Date.now() + timeout; ;) {
      const value = await check();
      if (value) return value;
      assert(Date.now() < end, "等待超时：" + what);
      await p.waitForTimeout(100);
    }
  };
  await p.goto(origin + "/?count=42&fail=0");
  await p.evaluate(() => localStorage.setItem("freemail.layout", JSON.stringify({ state: { sidebarWidth: 312, listWidth: 352, collapsedGroups: [] }, version: 1 })));
  await p.reload();
  await guard();

  const DAY = 86_400_000;
  const accounts = () => call("accountList");
  const row = id => p.locator('[role=option][data-account-id="' + id + '"]');
  const sameSet = (a, b) => a.length === b.length && [...a].sort((x, y) => x - y).join() === [...b].sort((x, y) => x - y).join();
  const badge = async () => {
    const b = p.locator("[data-attention-trigger] [data-attention-count]");
    return await b.count() ? Number((await b.textContent()).trim()) : 0;
  };
  const toast = () => p.locator("[data-sonner-toast]:not([data-removed=true])");
  const menuItem = name => p.getByRole("menuitem", { name, exact: true });
  const copied = () => p.evaluate(() => window.__copied.slice());
  /** 选中这几个邮箱、等侧栏定位完，再在其中一行上点右键 */
  const selectAndMenu = async (ids, on) => {
    await ui("revealAccounts", ids);
    await until(async () => (await ui()).reveal === null, "侧栏定位完");
    await row(on).click({ button: "right" });
  };

  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("准备：剪贴板换成桩，找出示例邮箱");
  await p.locator("[role=option][data-account-id]").first().waitFor();
  await accountControl("reset");
  await p.evaluate(() => {
    window.__copied = [];
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (text) => {
      window.__copied.push({ text, during: window.event?.type ?? null });
    } } });
  });
  const all = await accounts();
  const stale = all.find(a => a.provider === "microsoft" && a.state === "ok" && !a.probing && a.tokenRefreshedAt !== null
    && Date.now() - a.tokenRefreshedAt >= 60 * DAY);
  // 42 账号的固定种子中，第 23 号是没有刷新令牌的微软账号；模拟里刷新它必定报需要重新授权
  const missing = all.find(a => a.id === 23 && a.provider === "microsoft");
  const reauth = all.find(a => a.provider === "microsoft" && a.state === "auth_required" && !a.probing);
  const customs = all.filter(a => a.provider === "imap" && a.state === "ok" && !a.probing);
  assert(stale && missing && reauth && customs.length >= 2, "示例数据不符");
  const [A, B] = customs;

  at("刷新令牌：结束后侧栏计数跟着变");
  const badgeBefore = await badge();
  assert(badgeBefore > 0, "示例数据里有需要留意的邮箱");
  await selectAndMenu([stale.id, missing.id, reauth.id], stale.id);
  await p.getByRole("menuitem", { name: /^刷新所选账号令牌/ }).click();
  const dialog = p.getByRole("dialog", { name: "刷新微软令牌" });
  await dialog.waitFor();
  assert(await dialog.locator("[data-refresh-copy-failed]").count() === 0, "开始前没有复制失败名单");
  await dialog.getByRole("button", { name: "开始刷新", exact: true }).click();
  await dialog.getByText("已结束 · 成功 1 个，失败 2 个", { exact: false }).waitFor({ timeout: 15000 });
  // 刷新成功的那个不再算久未刷新：对话框结束时重读了账号清单
  await until(async () => await badge() === badgeBefore - 1, "「留意」角标减一：" + badgeBefore);
  results.badge = [badgeBefore, await badge()];

  at("复制失败名单：每行地址、制表符、原因，原因是固定文案");
  await dialog.locator("[data-refresh-copy-failed]").click();
  await dialog.locator("[data-refresh-copy-note]").filter({ hasText: "已复制 2 个失败的邮箱：每行地址和原因" }).waitFor();
  const clip = (await copied()).at(-1);
  assert(clip.during === "click", "在点击当下写剪贴板：" + clip.during);
  const lines = clip.text.split("\n");
  const fixed = "微软未接受当前授权。请重新登录这个邮箱，或核对已保存的客户端 ID 和刷新令牌。";
  assert(lines.length === 2 && sameSet(lines.map(line => line.split("\t")[0] === missing.email ? missing.id : line.split("\t")[0] === reauth.email ? reauth.id : -1), [missing.id, reauth.id]),
    "剪贴板里正好是两个失败的邮箱：" + lines.map(line => line.split("\t")[0]).join("、"));
  assert(lines.every(line => line.split("\t").length === 2 && line.split("\t")[1] === fixed), "原因是固定文案，不带服务端原文：" + clip.text);
  assert(!clip.text.includes("示例授权需要重新登录"), "不带模拟接口的原始报错");

  at("在侧栏选中失败的：对话框关掉，选中那两个，焦点在账号列表上");
  await ui("showAllInboxes");
  await dialog.locator("[data-refresh-reveal-failed]").filter({ hasText: "在侧栏选中失败的（2）" }).click();
  await dialog.waitFor({ state: "hidden" });
  await until(async () => sameSet((await ui()).selected, [missing.id, reauth.id]), "选中的正好是失败的两个");
  await until(() => p.evaluate(() => document.activeElement?.getAttribute("role") === "listbox"
    && !!document.activeElement.closest("[data-shortcut-area=sidebar]")), "焦点落在侧栏的账号列表上");

  at("通道检测结束的提示：选中失败的");
  await accountControl("failProbe", [A.email]);
  await selectAndMenu([A.id, B.id], A.id);
  await menuItem("重新检测通道").click();
  const done = toast().filter({ hasText: "通道检测完成" });
  await done.waitFor({ timeout: 15000 });
  assert((await done.innerText()).includes("1 个成功，1 个失败"), "提示里写明成败：" + await done.innerText());
  await ui("showAllInboxes");
  await done.getByRole("button", { name: "选中失败的 1 个", exact: true }).click();
  await until(async () => sameSet((await ui()).selected, [A.id]), "选中的只剩 A");
  // 全部成功时没有这个按钮
  await accountControl("reset");
  await selectAndMenu([B.id], B.id);
  await menuItem("重新检测通道").click();
  await until(async () => await toast().filter({ hasText: "通道检测完成" }).filter({ hasText: "1 个成功，0 个失败" }).count() === 1, "全部成功的提示");
  assert(await toast().filter({ hasText: "1 个成功，0 个失败" }).getByRole("button", { name: /选中失败的/ }).count() === 0, "全部成功时没有选中失败的按钮");

  at("通道检测结束的提示：留得久；点之前失败的邮箱被删光了，不去定位");
  await accountControl("failProbe", [B.email]);
  await selectAndMenu([B.id], B.id);
  await menuItem("重新检测通道").click();
  const gone = toast().filter({ hasText: "通道检测完成" }).filter({ hasText: "0 个成功，1 个失败" });
  await gone.waitFor({ timeout: 15000 });
  const shownAt = Date.now();
  // 鼠标停在提示上会暂停计时，先挪开
  await p.mouse.move(8, 8);
  await call("accountRemove", [B.id]);
  await until(async () => await row(B.id).count() === 0 && (await ui()).selected.length === 0, "B 删掉了，侧栏跟着更新");
  await p.waitForTimeout(Math.max(0, 5000 - (Date.now() - shownAt)));
  assert(await gone.count() === 1, "带按钮的提示过了 5 秒还在");
  await gone.getByRole("button", { name: "选中失败的 1 个", exact: true }).click();
  await toast().filter({ hasText: "检测失败的邮箱都已删除，没有可以选中的" }).waitFor();
  const after = await ui();
  assert(after.reveal === null && after.selected.length === 0, "失败的邮箱都删了：不定位、不选中：" + JSON.stringify(after));

  at("批量导入：盯着导入页时不弹提示，导入页上选中失败的");
  // 等前面的提示都消失：提示条整个收起时会把焦点还给点它之前的位置（侧栏的账号列表），下面看焦点落在哪就不准了
  await p.mouse.move(8, 8);
  await until(async () => await toast().count() === 0, "前面的提示都消失了");
  await accountControl("failProbe", ["attn-fail@example.com", "attn-gone@example.com"]);
  const toastsBefore = await toast().filter({ hasText: "通道检测完成" }).count();
  await p.locator("[data-add-account-entry]").click();
  const add = p.getByRole("dialog", { name: "添加账号" });
  await add.waitFor();
  await add.getByRole("tab", { name: "批量导入" }).click();
  await add.getByLabel("要导入的账号文本").fill("attn-ok@example.com----fixture-a\nattn-fail@example.com----fixture-b\nattn-gone@example.com----fixture-c");
  await add.locator("[data-import-run]").filter({ hasText: "导入 3 个" }).click();
  const title = add.locator("[data-import-result-title]");
  await until(async () => (await title.count()) > 0 && (await title.innerText()).includes("检测完成"), "检测完成", 20000);
  await p.waitForTimeout(500);
  assert(await toast().filter({ hasText: "通道检测完成" }).count() === toastsBefore, "盯着导入页时不弹检测完成的提示");
  const list = await accounts();
  const failed = list.find(a => a.email === "attn-fail@example.com");
  const removed = list.find(a => a.email === "attn-gone@example.com");
  const ok = list.find(a => a.email === "attn-ok@example.com");
  assert(failed && removed && ok && failed.state !== "ok" && removed.state !== "ok" && ok.state === "ok", "两个检测失败、一个成功");
  await add.locator("[data-import-select-failed]").filter({ hasText: "在侧栏选中失败的 2 个" }).waitFor();
  // 导入页开着的时候，失败的一个在别处被删掉了：按钮上的数跟着减，选中时也不带它
  await call("accountRemove", [removed.id]);
  await ui("showAllInboxes");
  await add.locator("[data-import-select-failed]").filter({ hasText: "在侧栏选中失败的 1 个" }).click();
  await add.waitFor({ state: "hidden" });
  await until(async () => sameSet((await ui()).selected, [failed.id]), "选中的只有还在的那个导入失败的");
  await until(() => p.evaluate(() => document.activeElement?.getAttribute("role") === "listbox"
    && !!document.activeElement.closest("[data-shortcut-area=sidebar]")), "焦点落在侧栏的账号列表上，不回到「添加账号」按钮");
  results.imported = [ok.email, failed.email];

  at("收尾");
  await call("accountRemove", [ok.id, failed.id]);
  await accountControl("reset");
  results.ok = true;
  return results;
  } catch (error) {
    throw Error("[" + stage + "] " + error.message);
  } finally {
    await p.reload();
  }
}
