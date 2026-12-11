// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号。
// 覆盖：账号、多选、分组右键开关自动收取；到点自动收一轮并在列表上方标出；
// 收发设置里的间隔、通知、托盘几项的校验与保存；总开关关掉后不再收；
// 点新邮件通知后回到全部邮件并打开那封邮件（模拟数据用 ?autoOpen=1 代替点通知）。
// 系统通知和托盘本身只有真实程序里才有，这里验不到。
// 启动 pnpm dev 后，在项目根目录运行（脚本会自己带上参数刷新页面，从空的模拟数据开始）：
//   npx --package @playwright/cli playwright-cli -s=auto-receive open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=auto-receive run-code --filename=tests/browser/auto-receive.playwright.js
//   npx --package @playwright/cli playwright-cli -s=auto-receive close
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
  const badge = id => row(id).locator("[data-auto-receive]");
  const menuItem = name => p.getByRole("menuitem", { name });
  const strip = p.locator("[data-job]");
  const autoOf = async ids => { const all = await call("accountList"); return ids.map(id => all.find(a => a.id === id).autoReceive); };
  // 反复查到条件成立为止。这里的 waitForFunction 不等异步的判断函数出结果，所以自己轮询
  const until = async (check, what, timeout = 15000) => {
    for (const end = Date.now() + timeout; ;) {
      const value = await check();
      if (value) return value;
      assert(Date.now() < end, "等待超时：" + what);
      await p.waitForTimeout(150);
    }
  };
  // 等下一轮自动收取结束，返回这一轮的任务
  const nextRound = (old, total) => until(async () => {
    const job = await call("receiveStatus");
    return job && job.auto && job.id !== old && !job.running && (!total || job.total === total) ? job : null;
  }, "下一轮自动收取");
  const openSettings = async () => {
    await p.getByRole("button", { name: "收发设置" }).click();
    await p.getByRole("dialog").waitFor();
    await p.waitForFunction(() => !document.querySelector("fieldset[disabled]"));
  };
  const toggle = name => p.getByRole("switch", { name, exact: true });
  const isOn = async name => await toggle(name).getAttribute("aria-checked") === "true";
  const save = async () => {
    await p.getByRole("dialog").getByRole("button", { name: "保存" }).click();
    await p.getByRole("dialog").waitFor({ state: "hidden" });
  };
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  // ---------- 第一部分：开关、定时收取、设置 ----------
  at("缺省都不自动收取");
  await p.goto(origin + "/?autoEvery=3");
  await guard();
  await p.locator("[role=option][data-account-id]").first().waitFor();
  const accounts = await call("accountList");
  assert(accounts.every(a => !a.autoReceive), "新加的邮箱缺省不该自动收取");
  // 用侧栏里看得见、状态正常的两个邮箱
  const visible = await p.locator("[role=option][data-account-id]").evaluateAll(rows => rows.map(r => Number(r.dataset.accountId)));
  const [a, b] = accounts.filter(x => x.state === "ok" && visible.includes(x.id));
  assert(a && b, "侧栏第一屏要有两个状态正常的邮箱");
  assert(await p.locator("[data-auto-receive]").count() === 0, "还没开的时候侧栏不该有自动收取的标记");
  await p.waitForTimeout(4000);
  assert(await call("receiveStatus") === null, "没有邮箱开着自动收取时不该起任务");

  at("右键给一个邮箱开启");
  await row(a.id).click({ button: "right" });
  await menuItem("开启自动收取").click();
  await p.getByText("已为 1 个邮箱开启自动收取").waitFor();
  await badge(a.id).waitFor();
  assert((await autoOf([a.id, b.id])).join() === "true,false", "只该打开点的那一个");

  at("到点自动收一轮");
  const first = await nextRound(null);
  assert(first.auto && first.mode === "sync" && first.total === 1 && first.failed === 0, "自动收取应是增量、只收开着的那个邮箱");
  assert(typeof first.finishedAt === "number", "结束以后要有结束时间");
  await p.locator('[data-job="auto"]').waitFor();
  // 结束事件可能比接口结果晚一点到界面：等列表上方从「正在自动收取」换成结束的样子再读
  const label = await until(async () => { const text = await strip.innerText(); return text.includes("结束") && text; }, "列表上方换成自动收取结束");
  assert(label.includes("自动收取结束") && label.includes("增量") && /\d{2}:\d{2} 结束/.test(label), "列表上方应标出自动收取和结束时间，实际：" + label);
  const inbox = (await call("mailList", { kind: "all" }, "all", 0, 50)).items;
  assert(inbox[0].accountId === a.id && inbox[0].subject === "你的登录验证码" && !inbox[0].seen && /^\d{6}$/.test(inbox[0].code), "最新的一封应是刚自动收到的验证码邮件");
  await p.locator('li[data-mail-row="' + inbox[0].id + '"]').waitFor();
  assert(await p.locator('button[data-mail-id][aria-pressed="true"]').count() === 0, "没点通知时不该自己打开邮件");
  results.firstRound = { total: first.total, messages: first.messages };

  at("设置里的校验");
  await openSettings();
  assert(await isOn("自动收取") && await isOn("新邮件通知") && await isOn("通知里显示验证码") && !(await isOn("关闭窗口后留在托盘")), "缺省值不对");
  assert((await p.locator("[data-auto-count]").innerText()) === "现在有 1 个邮箱开着。", "应写出有几个邮箱开着");
  const every = p.getByLabel("间隔（分钟）");
  assert(await every.inputValue() === "5", "间隔缺省 5 分钟");
  for (const bad of ["0", "1441", "2.5"]) {
    await every.fill(bad);
    // 数字框自己就拦着不让提交；对话框留在原地
    assert(await every.evaluate(el => !el.validity.valid), "间隔 " + bad + " 应通不过校验");
    await p.getByRole("dialog").getByRole("button", { name: "保存" }).click();
    await p.waitForTimeout(300);
    assert(await p.getByRole("dialog").isVisible(), "间隔 " + bad + " 不该存得进去");
  }
  assert((await call("receiveSettings")).autoIntervalMinutes === 5, "没通过校验的不该存进去");

  at("保存设置");
  const history = p.getByLabel("只收最近的邮件");
  assert(await history.inputValue() === "365", "只收最近一年是缺省");
  await history.selectOption("90");
  await every.fill("10");
  await toggle("新邮件通知").click();
  assert(await toggle("通知里显示验证码").count() === 0, "关了通知以后不用再问显不显示验证码");
  await toggle("关闭窗口后留在托盘").click();
  await save();
  const saved = await call("receiveSettings");
  assert(saved.autoReceive && saved.autoIntervalMinutes === 10 && !saved.notifyNewMail && saved.notifyShowCode && saved.keepInTray, "设置没有按改的存下来：" + JSON.stringify(saved));
  assert(saved.concurrency === 40 && saved.proxyUrl === null && saved.markReadOnOpen, "别的设置不该被带着改掉");
  assert(saved.historyDays === 90, "只收最近三个月没存上：" + saved.historyDays);
  await openSettings();
  assert(await every.inputValue() === "10" && !(await isOn("新邮件通知")) && await isOn("关闭窗口后留在托盘"), "再打开时应是保存后的值");
  assert(await history.inputValue() === "90", "再打开时应是三个月");

  at("总开关关掉后不再收");
  await toggle("自动收取").click();
  assert(await every.count() === 0, "关掉以后不用再填间隔");
  await save();
  // 正在跑的一轮让它跑完，再看之后有没有新的一轮
  const quiet = (await until(async () => { const job = await call("receiveStatus"); return job && !job.running ? job : null; }, "正在跑的一轮结束")).id;
  await p.waitForTimeout(5000);
  assert((await call("receiveStatus")).id === quiet, "总开关关着时不该再自动收取");

  at("总开关关着时开启邮箱会说明");
  await row(b.id).click({ button: "right" });
  await menuItem("开启自动收取").click();
  await p.getByText("自动收取的总开关现在是关着的", { exact: false }).waitFor();
  await badge(b.id).waitFor();

  at("重新打开总开关");
  await openSettings();
  await toggle("自动收取").click();
  await p.getByLabel("间隔（分钟）").waitFor();
  assert((await p.locator("[data-auto-count]").innerText()) === "现在有 2 个邮箱开着。", "两个邮箱开着");
  await save();
  const again = await nextRound(quiet);
  assert(again.total === 2, "两个邮箱都开着时一轮收两个");

  at("多选一起关闭");
  await row(a.id).click();
  await row(b.id).click({ modifiers: ["ControlOrMeta"] });
  await row(b.id).click({ button: "right" });
  await p.getByText("已选择 2 个", { exact: false }).first().waitFor().catch(() => {});
  await menuItem("关闭自动收取").click();
  await p.getByText("已为 2 个邮箱关闭自动收取").waitFor();
  assert((await autoOf([a.id, b.id])).join() === "false,false", "多选的两个都该关掉");
  await until(async () => await p.locator("[data-auto-receive]").count() === 0, "标记应消失");

  at("多选里有没开的就是开启");
  await call("accountSetAutoReceive", [a.id], true);
  await badge(a.id).waitFor();
  await row(b.id).click({ button: "right" });
  await menuItem("开启自动收取").click();
  await p.getByText("已为 2 个邮箱开启自动收取").waitFor();
  assert((await autoOf([a.id, b.id])).join() === "true,true", "一个开着一个没开时，点了应是都打开");
  await call("accountSetAutoReceive", [a.id, b.id], false);

  at("分组右键整组开关");
  const groupId = accounts.find(x => x.groupId !== null)?.groupId;
  assert(groupId != null, "模拟数据里要有分组");
  const members = accounts.filter(x => x.groupId === groupId).map(x => x.id);
  const groupName = (await call("groupList")).find(g => g.id === groupId).name;
  const header = p.locator("div[data-group-header]").filter({ hasText: groupName }).first();
  await header.click({ button: "right" });
  await menuItem("本组全部开启自动收取").click();
  await p.getByText("已为 " + members.length + " 个邮箱开启自动收取").waitFor();
  assert((await autoOf(members)).every(Boolean), "整组都该打开");
  await header.click({ button: "right" });
  await menuItem("本组全部关闭自动收取").click();
  await p.getByText("已为 " + members.length + " 个邮箱关闭自动收取").waitFor();
  assert((await autoOf(members)).every(on => !on), "整组都该关掉");
  results.group = members.length;

  // ---------- 第二部分：点通知打开邮件 ----------
  at("点通知打开那封邮件");
  await p.goto(origin + "/?autoEvery=3&autoOpen=1");
  await guard();
  await p.locator("[role=option][data-account-id]").first().waitFor();
  // 先把界面放到别处：只看另一个邮箱、搜索框里有字
  await row(b.id).click();
  const box = p.getByLabel("搜索邮件");
  await box.fill("不会有结果的词");
  await p.waitForTimeout(600);
  await call("accountSetAutoReceive", [a.id], true);
  const round = await nextRound(null);
  assert(round.total === 1, "这一轮只收一个邮箱");
  const opened = p.locator('button[data-mail-id][aria-pressed="true"]');
  await opened.waitFor();
  const newest = (await call("mailList", { kind: "all" }, "all", 0, 50)).items[0];
  assert(Number(await opened.getAttribute("data-mail-id")) === newest.id && newest.accountId === a.id, "打开的应是刚收到的那封");
  await p.getByRole("heading", { name: "全部收件箱" }).waitFor();
  assert(await box.inputValue() === "", "搜索框应被清空");
  assert(await p.locator('[role=option][aria-selected="true"]').count() === 0, "不该还停在之前选的邮箱上");
  await p.getByText(newest.code, { exact: false }).first().waitFor();
  // 打开就算读过：等已读同步完
  await until(async () => (await call("mailList", { kind: "all" }, "all", 0, 50)).items.find(r => r.id === newest.id)?.seen === true, "打开的邮件标为已读");
  results.opened = newest.subject;

  at("好几封新邮件的通知只回到列表");
  await call("accountSetAutoReceive", [b.id], true);
  // 等到两个邮箱一起收的那一轮
  await nextRound(round.id, 2);
  await p.waitForFunction(() => !document.querySelector('button[data-mail-id][aria-pressed="true"]'));
  await p.getByRole("heading", { name: "全部收件箱" }).waitFor();
  await call("accountSetAutoReceive", [a.id, b.id], false);

  return { ok: true, ...results };
  } catch (error) {
    throw Error("【" + stage + "】" + (error && error.message ? error.message : error));
  }
}
