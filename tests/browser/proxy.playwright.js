// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，不连接任何代理，也不需要测试账号。
// 覆盖：代理池的批量添加（几种写法、重复、看不懂的行）、测试、备注、是否参与自动分配、删除；
// 邮箱、多选、分组右键设置代理；被指定的代理不能删；收发设置里的默认代理三选一。
// 代理是否真的生效（收信、探测各走各的代理）由核心库的测试覆盖，这里验的是界面。
// 启动 pnpm dev 后，在项目根目录运行（脚本会自己刷新页面，从没有代理的模拟数据开始）：
//   npx --package @playwright/cli playwright-cli -s=proxy open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=proxy run-code --filename=tests/browser/proxy.playwright.js
//   npx --package @playwright/cli playwright-cli -s=proxy close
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
  // 反复查到条件成立为止。这里的 waitForFunction 不等异步的判断函数出结果，所以自己轮询
  const until = async (check, what, timeout = 10000) => {
    for (const end = Date.now() + timeout; ;) {
      const value = await check();
      if (value) return value;
      assert(Date.now() < end, "等待超时：" + what);
      await p.waitForTimeout(120);
    }
  };
  const row = id => p.locator('[role=option][data-account-id="' + id + '"]');
  const menuItem = name => p.getByRole("menuitem", { name, exact: true });
  const settings = p.getByRole("dialog", { name: "收发设置" });
  const pool = p.locator("[role=dialog][data-proxy-pool]");
  const route = p.locator("[role=dialog][data-proxy-route]");
  const proxyRow = id => pool.locator('[data-proxy-row="' + id + '"]');
  const proxyRows = pool.locator("[data-proxy-row]");
  // 选项按值来找：「直连」两个字在别的选项说明里也有
  const choice = value => route.locator('input[type=radio][value="' + value + '"]');
  const defaultChoice = value => settings.locator('input[type=radio][value="' + value + '"]');
  const saveRoute = async () => {
    await route.getByRole("button", { name: "保存" }).click();
    await route.waitFor({ state: "hidden" });
  };
  const openSettings = async () => {
    await p.getByRole("button", { name: "收发设置" }).click();
    await p.getByRole("dialog", { name: "收发设置" }).waitFor();
    await p.waitForFunction(() => !document.querySelector("fieldset[disabled]"));
  };
  const closePool = async () => {
    await pool.getByRole("button", { name: "关闭" }).last().click();
    await pool.waitFor({ state: "hidden" });
  };
  const byAddress = async host => (await call("proxyList")).find(proxy => proxy.host === host);
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("一开始没有代理");
  await p.goto(origin + "/");
  await guard();
  await p.locator("[role=option][data-account-id]").first().waitFor();
  const accounts = await call("accountList");
  const groups = await call("groupList");
  assert(accounts.every(a => a.proxy.mode === "inherit") && groups.every(g => g.proxy.mode === "inherit"), "缺省都该是跟随上级");
  assert(await p.locator("[data-proxy-mode]").count() === 0, "没单独设置时侧栏不该有代理标记");
  const visible = await p.locator("[role=option][data-account-id]").evaluateAll(rows => rows.map(r => Number(r.dataset.accountId)));
  // 第一个分组里的两个邮箱，加一个别的分组里的
  const first = groups[0];
  const members = accounts.filter(x => x.groupId === first.id && visible.includes(x.id));
  const [a, b] = members;
  const outsider = accounts.find(x => x.groupId !== first.id && visible.includes(x.id));
  assert(a && b && outsider, "侧栏第一屏要有同组的两个邮箱和一个别组的邮箱");

  at("没有代理时指定代理存不了");
  await row(a.id).click({ button: "right" });
  await menuItem("设置代理").click();
  await route.waitFor();
  assert(await route.getAttribute("data-proxy-route") === "accounts", "应是给邮箱设置");
  assert((await route.innerText()).includes(a.email), "对话框里要写出是哪个邮箱");
  assert(await choice("inherit").isChecked(), "现在是跟随分组，应预选它");
  assert(await route.getByRole("button", { name: "保存" }).isDisabled(), "没改动时不能保存");
  await choice("pool").check();
  await route.getByText("代理池里还没有参与分配的代理", { exact: false }).waitFor();
  await choice("fixed").check();
  await route.getByText("清单里还没有代理", { exact: false }).waitFor();
  assert(await route.getByRole("button", { name: "保存" }).isDisabled(), "没有代理可选时不能保存");

  at("从设置代理的对话框进代理池");
  await route.getByRole("button", { name: "管理代理池" }).click();
  await pool.waitFor();
  await pool.locator("[data-proxy-empty]").waitFor();
  const box = pool.locator("textarea");
  const addButton = pool.getByRole("button", { name: "添加", exact: true });
  assert(await addButton.isDisabled(), "什么都没填时不能添加");

  at("批量添加几种写法");
  await box.fill([
    "# 供应商甲",
    "10.20.0.1:1080",
    "这一行不是代理",
    "10.20.0.2:1080:alice:pa:ss",
    "http://bob:word@bad.proxy.example:8080",
    "carol:word@10.20.0.3:3128",
    "socks5://10.20.0.1:1080",
    "10.20.0.4",
  ].join("\n"));
  await addButton.click();
  const report = pool.locator("[data-proxy-report]");
  await report.waitFor();
  const reported = await report.innerText();
  assert(reported.includes("添加了 4 个") && reported.includes("1 个已经有了") && reported.includes("2 行看不懂"), "添加结果不对：" + reported);
  assert(await box.inputValue() === "这一行不是代理\n10.20.0.4", "框里应只留下看不懂的两行，实际：" + JSON.stringify(await box.inputValue()));
  await until(async () => await proxyRows.count() === 4, "清单里出现四个代理");
  const listed = await call("proxyList");
  assert(listed.map(x => x.scheme + "|" + x.host + "|" + x.port + "|" + x.username).join() ===
    "socks5|10.20.0.1|1080|null,socks5|10.20.0.2|1080|alice,http|bad.proxy.example|8080|bob,socks5|10.20.0.3|3128|carol", "解析结果不对：" + JSON.stringify(listed));
  assert(listed.every(x => x.inPool && x.accounts === 0 && x.groups === 0), "新加的应参与自动分配且没人在用");
  assert(!(await pool.innerText()).includes("pa:ss") && !JSON.stringify(listed).includes("word"), "清单里不该出现密码");
  results.added = listed.length;

  at("没写协议的按选的协议算");
  await box.fill("10.20.0.9:8080");
  await pool.locator("select").selectOption("http");
  await addButton.click();
  await until(async () => await proxyRows.count() === 5, "第五个代理");
  const http = await byAddress("10.20.0.9");
  assert(http.scheme === "http", "选了 HTTP 时没写协议的应按 HTTP 算");
  assert((await report.innerText()).trim() === "添加了 1 个。", "只添加成功时不该提重复和看不懂");

  at("测试并选中连不上的");
  await pool.getByRole("button", { name: "全部测试" }).click();
  await until(async () => await pool.locator('[data-proxy-test="ok"]').count() === 4 && await pool.locator('[data-proxy-test="failed"]').count() === 1, "测试结果出齐");
  const bad = await byAddress("bad.proxy.example");
  assert(await proxyRow(bad.id).locator("[data-proxy-test]").getAttribute("data-proxy-test") === "failed", "主机名带 bad 的应连不上");
  assert((await proxyRow(listed[0].id).locator("[data-proxy-test]").innerText()).includes("可用"), "可用的要写出耗时");
  await pool.locator("[data-proxy-select-failed]").click();
  assert(await proxyRow(bad.id).getByRole("checkbox").isChecked() && await pool.locator("tbody input[type=checkbox]:checked").count() === 1, "应只选中连不上的那个");

  at("删除要再确认一次");
  await pool.getByRole("button", { name: "删除所选（1）" }).click();
  await pool.getByText("确定删除这 1 个代理？").waitFor();
  await pool.getByRole("button", { name: "取消" }).click();
  assert(await proxyRows.count() === 5, "取消以后不该删");
  await pool.getByRole("button", { name: "删除所选（1）" }).click();
  await pool.getByRole("button", { name: "删除", exact: true }).click();
  await p.getByText("已删除 1 个代理").waitFor();
  await until(async () => await proxyRows.count() === 4, "删掉一个以后剩四个");
  assert(!(await byAddress("bad.proxy.example")), "连不上的那个应已删除");

  at("备注和是否参与自动分配");
  const [one, two, three] = await call("proxyList");
  const note = proxyRow(one.id).getByRole("textbox");
  await note.fill("美国一号");
  await note.press("Enter");
  await until(async () => (await call("proxyList"))[0].note === "美国一号", "备注保存");
  await proxyRow(three.id).getByRole("switch").click();
  await until(async () => (await call("proxyList"))[2].inPool === false, "退出自动分配");
  // 改完备注不按回车直接点同一行的开关：两次保存按先后来，备注不能被旧值盖回去
  const twoNote = proxyRow(two.id).getByRole("textbox");
  await twoNote.fill("备用");
  await proxyRow(two.id).getByRole("switch").click();
  await until(async () => { const x = (await call("proxyList"))[1]; return x.note === "备用" && x.inPool === false; }, "备注和开关都存上");
  await proxyRow(two.id).getByRole("switch").click();
  await until(async () => { const x = (await call("proxyList"))[1]; return x.note === "备用" && x.inPool === true; }, "开关改回去备注还在");

  at("重新分配要再确认一次");
  await pool.getByRole("button", { name: "重新分配" }).click();
  await pool.getByText(/清掉所有邮箱从代理池分到的代理/).waitFor();
  await pool.getByRole("button", { name: "取消" }).click();
  await pool.getByRole("button", { name: "重新分配" }).click();
  await pool.locator("[data-proxy-reassign-confirm]").click();
  await p.getByText("已清掉原来的分配，各邮箱下次联网时重新分").waitFor();

  at("回到设置代理的对话框指定一个");
  await closePool();
  await route.waitFor();
  assert(await choice("fixed").isChecked(), "代理池关掉后原来的选择还在");
  const picker = route.getByRole("combobox");
  await until(async () => await picker.locator("option").count() === 5, "下拉里出现刚加的四个代理");
  assert((await picker.locator("option").nth(1).innerText()).includes("美国一号"), "下拉里要带上备注");
  assert(await route.getByRole("button", { name: "保存" }).isDisabled(), "没选是哪个代理时不能保存");
  await picker.selectOption(String(two.id));
  await saveRoute();
  await p.getByText("已设置 1 个邮箱的代理").waitFor();
  await row(a.id).locator('[data-proxy-mode="fixed"]').waitFor();
  const fixed = (await call("accountList")).find(x => x.id === a.id).proxy;
  assert(fixed.mode === "fixed" && fixed.proxyId === two.id, "邮箱应指定为第二个代理：" + JSON.stringify(fixed));
  assert((await call("proxyList"))[1].accounts === 1, "第二个代理应有一个邮箱在用");

  at("多选时设置不一样就不预选");
  await row(a.id).click();
  await row(outsider.id).click({ modifiers: ["ControlOrMeta"] });
  await row(outsider.id).click({ button: "right" });
  await menuItem("设置代理").click();
  await route.waitFor();
  assert((await route.innerText()).includes("这 2 个邮箱"), "应写出是两个邮箱");
  assert(await route.getByRole("radio", { checked: true }).count() === 0, "两个邮箱设置不一样时不该预选");
  assert(await route.getByRole("button", { name: "保存" }).isDisabled(), "没选时不能保存");
  await choice("direct").check();
  await saveRoute();
  await p.getByText("已设置 2 个邮箱的代理").waitFor();
  await row(outsider.id).locator('[data-proxy-mode="direct"]').waitFor();
  const both = (await call("accountList")).filter(x => [a.id, outsider.id].includes(x.id)).map(x => x.proxy.mode);
  assert(both.join() === "direct,direct", "两个邮箱都该是直连：" + both);
  assert((await call("proxyList"))[1].accounts === 0, "改成直连后不再占着那个代理");

  at("分组指定代理");
  await p.locator("button[data-group-header]").filter({ hasText: first.name }).click({ button: "right" });
  await menuItem("设置本组代理").click();
  await route.waitFor();
  assert(await route.getAttribute("data-proxy-route") === "group" && (await route.innerText()).includes("分组「" + first.name + "」"), "应是给这个分组设置");
  assert(await choice("inherit").isChecked(), "分组缺省跟随全局设置");
  await choice("fixed").check();
  await route.getByRole("combobox").selectOption(String(one.id));
  await saveRoute();
  await p.getByText("已设置分组「" + first.name + "」的代理").waitFor();
  await p.locator("button[data-group-header]").filter({ hasText: first.name }).locator('[data-proxy-mode="fixed"]').waitFor();
  const used = (await call("proxyList"))[0];
  const followers = (await call("accountList")).filter(x => x.groupId === first.id && x.proxy.mode === "inherit").length;
  assert(used.groups === 1 && used.accounts === followers && followers > 0, "第一个代理应算上组里跟随分组的邮箱：" + JSON.stringify(used) + " / " + followers);
  results.groupFollowers = followers;

  at("被指定的代理不能删");
  await openSettings();
  await settings.getByRole("button", { name: "管理代理池" }).click();
  await pool.waitFor();
  await until(async () => await proxyRows.count() === 4, "清单读出来");
  assert((await proxyRow(one.id).locator("[data-proxy-used]").innerText()) === followers + " 个邮箱 · 1 个分组", "在用一栏应写出邮箱和分组");
  await proxyRow(one.id).getByRole("checkbox").check();
  await pool.getByRole("button", { name: "删除所选（1）" }).click();
  await pool.getByRole("button", { name: "删除", exact: true }).click();
  await pool.getByText("个分组指定了要删的代理", { exact: false }).waitFor();
  assert(await proxyRows.count() === 4, "被指定的代理不该被删掉");
  await closePool();

  at("默认代理改成代理池");
  assert(await defaultChoice("direct").isChecked(), "默认代理缺省是直连");
  await defaultChoice("url").check();
  const url = settings.getByLabel("代理地址");
  await url.fill("https://10.0.0.1:443");
  await settings.getByRole("button", { name: "保存" }).click();
  await settings.getByText("请输入有效的 HTTP 或 SOCKS5 代理地址", { exact: false }).waitFor();
  await url.fill("socks5://127.0.0.1:1080");
  await defaultChoice("pool").check();
  assert(await url.count() === 0, "选了代理池时不用填固定代理");
  await settings.getByRole("button", { name: "保存" }).click();
  await settings.waitFor({ state: "hidden" });
  const saved = await call("receiveSettings");
  assert(saved.proxyPool === true && saved.proxyUrl === "socks5://127.0.0.1:1080", "应存成代理池，填过的固定代理留着：" + JSON.stringify(saved));
  assert(saved.concurrency === 40 && saved.markReadOnOpen && saved.autoReceive, "别的设置不该被带着改掉");
  await openSettings();
  assert(await defaultChoice("pool").isChecked(), "再打开时应是保存后的选择");
  await p.keyboard.press("Escape");
  await settings.waitFor({ state: "hidden" });

  at("代理池只分给参与自动分配的代理");
  const after = await call("proxyList");
  const everyone = await call("accountList");
  const pooled = everyone.filter(x => x.proxy.mode === "inherit" && x.groupId !== first.id).length;
  // 第一个代理还带着分组指定的那些邮箱；第三个退出了自动分配
  const shares = [after[0].accounts - followers, after[1].accounts, after[3].accounts];
  assert(after[2].accounts === 0, "退出自动分配的代理不该分到邮箱");
  assert(shares.reduce((x, y) => x + y, 0) === pooled, "跟随全局的邮箱都该分到代理：" + shares + " / " + pooled);
  assert(Math.max(...shares) - Math.min(...shares) <= 1, "应分得均匀：" + shares);
  results.pooled = { accounts: pooled, shares };

  return { ok: true, ...results };
  } catch (error) {
    throw Error("【" + stage + "】" + (error && error.message ? error.message : error));
  }
}
