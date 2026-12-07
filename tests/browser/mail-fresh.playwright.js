// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号。
// 覆盖：侧栏数字只算新邮件（第一次收下来的积压不算，之后新到的才算）；点开邮箱后清零；
// 右键邮箱「全部标为已读」只动这个邮箱；列表上方「全部标为已读」要再确认一次，取消不动，
// 确认后当前范围里没有未读；没有未读时提示。
// 启动 pnpm dev 后，在项目根目录运行（脚本会自己带上参数刷新页面，从空的模拟数据开始）：
//   npx --package @playwright/cli playwright-cli -s=mail-fresh open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=mail-fresh run-code --filename=tests/browser/mail-fresh.playwright.js
//   npx --package @playwright/cli playwright-cli -s=mail-fresh close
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
  const row = id => p.locator('[role=option][data-account-id="' + id + '"]');
  const fresh = id => row(id).locator("[data-fresh]");
  const allInboxes = p.getByRole("button", { name: /^全部收件箱/ });
  const menuItem = name => p.getByRole("menuitem", { name });
  const account = async id => (await call("accountList")).find(a => a.id === id);
  // 反复查到条件成立为止。这里的 waitForFunction 不等异步的判断函数出结果，所以自己轮询
  const until = async (check, what, timeout = 15000) => {
    for (const end = Date.now() + timeout; ;) {
      const value = await check();
      if (value) return value;
      assert(Date.now() < end, "等待超时：" + what);
      await p.waitForTimeout(150);
    }
  };
  const idle = () => until(async () => { const job = await call("receiveStatus"); return !job || !job.running; }, "收取结束");
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("第一次收下来的不算新邮件");
  await p.goto(origin + "/?autoEvery=2");
  await guard();
  const usable = (await call("accountList")).filter(a => a.state !== "auth_required" && a.state !== "error");
  assert(usable.length >= 3, "模拟数据里能收的邮箱不够");
  // 从界面上点「收取邮件」：界面才会在收完后刷新列表和侧栏
  await p.getByRole("button", { name: "收取邮件", exact: true }).click();
  await p.waitForTimeout(300);
  await idle();
  const first = await call("accountList");
  assert(first.some(a => a.unread > 0), "第一次收取应收下未读邮件");
  assert(first.every(a => a.fresh === 0), "第一次收下来的是积压，不算新邮件");
  // 等侧栏按收下来的邮件刷新过（列表里出现了邮件）再看：没刷新时本来就没有数字
  await p.locator("[data-mail-id]").first().waitFor();
  await p.waitForTimeout(800);
  assert(await p.locator("[data-fresh]").count() === 0, "侧栏不该有数字");

  at("之后新到的算新邮件");
  const [a, b, c] = usable;
  await call("accountSetAutoReceive", [a.id, b.id], true);
  await until(async () => (await account(a.id)).fresh > 0 && (await account(b.id)).fresh > 0, "自动收取来了新邮件");
  await call("accountSetAutoReceive", [a.id, b.id], false);
  await idle();
  const [fa, fb] = [(await account(a.id)).fresh, (await account(b.id)).fresh];
  await until(async () => await fresh(a.id).innerText() === String(fa) && await fresh(b.id).innerText() === String(fb), "侧栏显示新邮件数");
  assert(await fresh(c.id).count() === 0, "没来新邮件的邮箱不显示数字");
  assert(await allInboxes.locator("[data-fresh]").innerText() === String(fa + fb), "全部收件箱是各邮箱新邮件数之和");
  const unreadA = (await account(a.id)).unread;
  assert(unreadA > fa, "未读数照旧包括积压：" + unreadA);

  at("点开邮箱后清零");
  await row(a.id).click();
  await until(async () => (await account(a.id)).fresh === 0, "点开后清零");
  await until(async () => await fresh(a.id).count() === 0, "侧栏数字消失");
  assert((await account(a.id)).unread === unreadA, "点开不改未读");
  assert((await account(b.id)).fresh === fb, "别的邮箱不受影响");

  at("右键邮箱全部标为已读");
  const unreadC = (await account(c.id)).unread;
  await row(b.id).click({ button: "right" });
  await menuItem("全部标为已读").click();
  await p.getByText(/已将 \d+ 封标为已读/).first().waitFor();
  await until(async () => { const x = await account(b.id); return x.unread === 0 && x.fresh === 0; }, "这个邮箱没有未读");
  assert((await account(c.id)).unread === unreadC, "别的邮箱不该被标为已读");
  await row(b.id).click({ button: "right" });
  assert(await menuItem("全部标为已读").getAttribute("data-disabled") !== null, "没有未读时菜单项不可用");
  await p.keyboard.press("Escape");

  at("列表上方全部标为已读要再确认一次");
  await allInboxes.click();
  const total = async () => (await call("accountList")).reduce((sum, x) => sum + x.unread, 0);
  const before = await total();
  assert(before > 0, "还应有别的邮箱有未读");
  await p.locator("[data-read-all]").click();
  await p.getByText("把这里的未读邮件全部标为已读，并写回服务器？").waitFor();
  await p.getByRole("button", { name: "取消", exact: true }).click();
  await p.waitForTimeout(300);
  assert(await total() === before, "取消以后不该改");
  await p.locator("[data-read-all]").click();
  await p.locator("[data-read-all-confirm]").click();
  await p.getByText("已将 " + before + " 封标为已读").waitFor();
  await until(async () => await total() === 0, "全部没有未读");

  at("没有未读时提示");
  await p.locator("[data-read-all]").click();
  await p.locator("[data-read-all-confirm]").click();
  await p.getByText("没有未读邮件").waitFor();
  results.marked = before;
  results.fresh = [fa, fb];

  return { ok: true, ...results };
  } catch (error) {
    throw Error("【" + stage + "】" + (error && error.message ? error.message : error));
  }
}
