// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，不向任何机器人或地址发请求，也不需要测试账号。
// 覆盖：侧栏「更多」菜单里的入口和空白说明；新建时的校验（名称、地址、协议、Telegram 的 chat_id）；企业微信规则只转发
// 指定邮箱里带验证码的邮件、测试消息、遮住密钥、编辑时地址留空不改；编辑页焦点进名称框，点窗口外面、
// 搜索框里回车都不关不存，Esc 回到列表且焦点回到那一行；用还没保存的地址测试，结果不记到规则上、红点不亮；
// 自动收取第一轮不转发、之后同一封只发一次；500 不重发、503 重试一次，摘要不带密钥、入口红点；
// 规则走代理（代理不通时不改走直连），坏代理的测试结果不留在规则上；被规则指定的代理删不掉；停用规则后不再转发；
// 删除要再确认、删后焦点落到下一行；按分组的规则在删掉一个分组以后照样能保存；满 50 条时新建按钮变灰并说明；
// Esc 关窗口后焦点回到入口。
// 真正发到 Telegram、企业微信、飞书由核心库的测试和维护者点验覆盖，这里验的是界面和模拟数据。
// 启动 pnpm dev 后，在项目根目录运行（脚本会自己带上参数刷新页面）：
//   npx --package @playwright/cli playwright-cli -s=forward open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=forward run-code --filename=tests/browser/forward.playwright.js
//   npx --package @playwright/cli playwright-cli -s=forward close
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
  const sent = () => p.evaluate(async () => (await import("/src/ipc/mockForward.ts")).mockForwardLog.map((entry) => ({ ...entry })));
  // 反复查到条件成立为止。这里的 waitForFunction 不等异步的判断函数出结果，所以自己轮询
  const until = async (check, what, timeout = 15000) => {
    for (const end = Date.now() + timeout; ;) {
      const value = await check();
      if (value) return value;
      assert(Date.now() < end, "等待超时：" + what);
      await p.waitForTimeout(150);
    }
  };
  const nextRound = (old) => until(async () => {
    const job = await call("receiveStatus");
    return job && job.auto && job.id !== old && !job.running ? job : null;
  }, "下一轮自动收取");
  // 入口在侧栏顶部的「更多」菜单里；失败的红点在「更多」按钮上
  const entry = p.locator("button[data-forward-entry]");
  const openEntry = async () => {
    await entry.click();
    await p.getByRole("menuitem", { name: "转发规则" }).click();
  };
  const dialog = p.locator("[role=dialog][data-forward-dialog]");
  const editor = dialog.locator("form[data-forward-editor]");
  const ruleRow = id => dialog.locator('[data-forward-rule="' + id + '"]');
  const errorText = () => dialog.locator("[data-forward-error]").innerText();
  const save = async () => { await dialog.getByRole("button", { name: "保存", exact: true }).click(); };
  const saved = async () => { await save(); await editor.waitFor({ state: "hidden" }); };
  const runTest = async (expect) => {
    await dialog.getByRole("button", { name: "发送测试消息" }).click();
    const result = dialog.locator("[data-forward-test]");
    await result.waitFor();
    const state = await result.getAttribute("data-forward-test");
    const text = await result.innerText();
    assert(state === expect, "测试消息应是 " + expect + "，实际 " + state + "：" + text);
    return text;
  };
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("侧栏入口打开窗口，显示空白说明");
  await p.goto(origin + "/?autoEvery=3&fail=0&proxies=1");
  await guard();
  await p.locator("[role=option][data-account-id]").first().waitFor();
  assert(await entry.getAttribute("aria-label") === "更多" && await entry.getAttribute("data-forward-entry") === "ok", "入口应在侧栏的「更多」上，没有红点");
  await openEntry();
  await dialog.waitFor();
  const empty = dialog.locator("[data-forward-empty]");
  await empty.waitFor();
  assert((await empty.innerText()).includes("会经过机器人所在的服务商"), "空白说明里要提醒内容会经过机器人服务商");

  at("新建时的校验");
  await dialog.getByRole("button", { name: "新建规则" }).click();
  await editor.waitFor();
  await save();
  await until(async () => (await errorText()).includes("请填写规则名称"), "名称空报错");
  await dialog.getByLabel("规则名称").fill("验证码到企业微信");
  await save();
  await until(async () => (await errorText()).includes("请填写目标地址"), "地址空报错");
  const target = dialog.getByLabel("目标地址");
  await target.fill("ftp://hooks.example.com/in");
  await save();
  await until(async () => (await errorText()).includes("http:// 或 https://"), "非网页地址报错");
  assert(await dialog.getByLabel("消息格式").inputValue() === "telegram", "缺省格式是 Telegram");
  await target.fill("https://api.telegram.org/bot123456:example-token/sendMessage");
  await save();
  await until(async () => (await errorText()).includes("chat_id"), "Telegram 缺 chat_id 报错");
  assert(!(await errorText()).includes("example-token"), "报错不该回显地址");
  assert((await call("forwardRuleList")).length === 0, "没通过校验的一条都不该存");

  at("企业微信规则：指定两个邮箱，只要验证码");
  const accounts = await call("accountList");
  const visible = await p.locator("[role=option][data-account-id]").evaluateAll(rows => rows.map(r => Number(r.dataset.accountId)));
  const [a, b, c] = accounts.filter(x => x.state === "ok" && visible.includes(x.id));
  assert(a && b && c, "侧栏第一屏要有三个状态正常的邮箱");
  await dialog.getByLabel("消息格式").selectOption("wecom");
  await target.fill("https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=example-key-0001");
  await dialog.getByRole("radio", { name: "指定邮箱" }).check();
  await dialog.getByRole("checkbox", { name: a.email, exact: true }).check();
  await dialog.getByRole("checkbox", { name: b.email, exact: true }).check();
  assert((await dialog.locator("[data-forward-picked]").innerText()) === "已选 2 个", "应写出选了几个");
  await dialog.getByRole("switch", { name: "只转发含验证码或验证链接的" }).click();
  const before = (await sent()).length;
  await runTest("ok");
  const tested = (await sent()).slice(before);
  assert(tested.length === 1 && tested[0].test && tested[0].ruleId === null && tested[0].via === null && tested[0].ok, "测试消息应直连发一次：" + JSON.stringify(tested));
  await saved();
  const row1 = dialog.locator("[data-forward-rule]").first();
  await row1.waitFor();
  const [rule1] = await call("forwardRuleList");
  assert(rule1.format === "wecom" && rule1.scope.kind === "accounts" && rule1.scope.ids.length === 2 && rule1.conditions.verificationOnly, "规则没按填的存：" + JSON.stringify(rule1));
  assert((await row1.locator("[data-forward-target]").innerText()) === "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=exam****", "列表应显示遮过的地址");
  assert((await row1.innerText()).includes("2 个邮箱") && (await row1.innerText()).includes("企业微信机器人") && (await row1.innerText()).includes("直连"), "列表行应写出范围、格式和出口");
  assert(!(await p.evaluate(() => document.body.innerText)).includes("example-key-0001"), "界面上不该出现密钥");
  assert(!JSON.stringify(await call("forwardRuleList")).includes("example-key-0001"), "给界面的规则里不该有密钥");
  results.masked = rule1.targetMasked;

  at("重新编辑：地址框留空，不填也能测试和保存");
  await dialog.getByRole("button", { name: "编辑 验证码到企业微信" }).click();
  await editor.waitFor();
  assert(await target.inputValue() === "", "编辑时地址框应是空的");
  assert((await target.getAttribute("placeholder")).includes("key=exam****"), "占位应是遮过的写法");
  assert(await dialog.getByRole("checkbox", { name: a.email, exact: true }).isChecked(), "已选的邮箱应还勾着");
  assert((await dialog.locator("[data-forward-keep]").innerText()).includes("留空表示不改"), "地址框下面要说明留空不改");
  await runTest("ok");
  await saved();
  const kept = (await call("forwardRuleList"))[0];
  assert(kept.targetMasked === rule1.targetMasked && kept.last && kept.last.test && kept.last.ok, "地址应不变，测试结果记在规则上：" + JSON.stringify(kept));
  await until(async () => (await row1.locator("[data-forward-last]").innerText()).includes("测试消息：成功"), "列表显示测试结果");

  at("编辑页：焦点进名称框，点窗口外面、搜索框回车都不关不存，Esc 回到列表");
  await dialog.getByRole("button", { name: "编辑 验证码到企业微信" }).click();
  await editor.waitFor();
  const nameBox = dialog.getByLabel("规则名称");
  assert(await nameBox.evaluate((el) => el === document.activeElement), "进入编辑页后焦点应在规则名称框");
  await nameBox.fill("改了一半");
  await p.mouse.click(5, 400);
  await p.waitForTimeout(300);
  assert(await editor.isVisible() && await nameBox.inputValue() === "改了一半", "点窗口外面不该关掉编辑页");
  const search = dialog.getByLabel("搜索邮箱");
  await search.fill(a.email.slice(0, 3));
  await search.press("Enter");
  await p.waitForTimeout(400);
  assert(await editor.isVisible(), "搜索框里回车不该保存并退出");
  assert((await call("forwardRuleList"))[0].name === "验证码到企业微信", "回车不该把改了一半的保存掉");
  await p.keyboard.press("Escape");
  await editor.waitFor({ state: "hidden" });
  assert(await dialog.isVisible(), "编辑页按 Esc 回到列表，不关窗口");
  assert(await row1.locator("[data-forward-edit]").evaluate((el) => el === document.activeElement), "回到列表后焦点应在刚才那行的编辑按钮");
  assert((await call("forwardRuleList"))[0].name === "验证码到企业微信", "Esc 不保存");

  at("用还没保存的地址测试：结果只给编辑页看，取消后列表和红点不变");
  await dialog.getByRole("button", { name: "编辑 验证码到企业微信" }).click();
  await editor.waitFor();
  await target.fill("https://qyapi.fail.example.com/cgi-bin/webhook/send?key=example-key-0002");
  const unsaved = await runTest("failed");
  assert(unsaved.includes("HTTP 500") && !unsaved.includes("example-key-0002"), "测试结果应写明失败且不带密钥：" + unsaved);
  await dialog.getByRole("button", { name: "取消" }).click();
  await editor.waitFor({ state: "hidden" });
  await p.waitForTimeout(300);
  const untouched = (await call("forwardRuleList"))[0];
  assert(untouched.targetMasked === rule1.targetMasked && untouched.last && untouched.last.ok, "没保存的地址测出来的失败不该记到规则上：" + JSON.stringify(untouched));
  assert(await row1.getAttribute("data-forward-result") === "ok" && await entry.getAttribute("data-forward-entry") === "ok", "列表行和入口红点不该因为没保存的测试变成失败");

  at("自动收取：第一轮不转发，之后只转发那两个邮箱的验证码邮件");
  const mark = (await sent()).length;
  await call("accountSetAutoReceive", [a.id, b.id, c.id], true);
  const first = await nextRound(null);
  assert(first.total === 3, "三个邮箱一起收");
  await p.waitForTimeout(1500);
  assert((await sent()).slice(mark).every(x => x.test), "第一次收下来的是积压，不该转发");
  const second = await nextRound(first.id);
  const third = await nextRound(second.id);
  const delivered = await until(async () => {
    const entries = (await sent()).slice(mark).filter(x => !x.test && x.ruleId === rule1.id);
    return entries.length >= 1 ? entries : null;
  }, "后两轮转发了验证码邮件");
  await p.waitForTimeout(1500);
  const after = (await sent()).slice(mark).filter(x => !x.test && x.ruleId === rule1.id);
  const mails = new Map((await call("mailList", { kind: "all" }, "all", 0, 500)).items.map(r => [r.id, r]));
  for (const x of after) {
    const mail = mails.get(x.mailId);
    assert(mail && [a.id, b.id].includes(mail.accountId) && mail.code, "只该转发那两个邮箱里带验证码的邮件：" + JSON.stringify(mail));
    assert(x.ok && x.via === null, "这条规则直连且应成功");
  }
  assert(new Set(after.map(x => x.mailId)).size === after.length, "同一封邮件只发一次");
  await until(async () => /\d{2}-\d{2} \d{2}:\d{2} 成功/.test(await row1.locator("[data-forward-last]").innerText()), "列表行显示成功和时间");
  results.forwarded = after.length;
  results.rounds = [first.id, second.id, third.id].length;
  assert(delivered.length >= 1, "后两轮至少转发一封");

  at("第二条规则：通用 JSON 的失败地址");
  await dialog.getByRole("button", { name: "新建规则" }).click();
  await editor.waitFor();
  await dialog.getByLabel("规则名称").fill("失败的钩子");
  await dialog.getByLabel("消息格式").selectOption("json");
  await target.fill("https://fail.example.com/hook?token=example-secret");
  await dialog.getByLabel("主题包含").fill("你的登录验证码");
  // 对方明说暂时不可用（503）：重试一次
  await target.fill("https://busy.example.com/hook?token=example-secret");
  const busyTest = await runTest("failed");
  assert(busyTest.includes("HTTP 503") && busyTest.includes("已重试一次") && !busyTest.includes("example-secret"), "503 应重试一次且不带密钥：" + busyTest);
  assert((await sent()).at(-1).attempts === 2, "503 应发了两次");
  // 500 说不准对方处理了没有：不重发
  await target.fill("https://fail.example.com/hook?token=example-secret");
  const failedTest = await runTest("failed");
  assert(failedTest.includes("HTTP 500") && !failedTest.includes("已重试一次") && !failedTest.includes("example-secret"), "测试结果应写明 HTTP 500、没有重发且不带密钥：" + failedTest);
  const lastTry = (await sent()).at(-1);
  assert(lastTry.test && lastTry.attempts === 1 && !lastTry.ok, "500 不该重发");
  await saved();
  const rule2 = (await call("forwardRuleList")).find(r => r.name === "失败的钩子");
  // 编辑页里再测一次：有编号时结果记到规则上
  await dialog.getByRole("button", { name: "编辑 失败的钩子" }).click();
  await editor.waitFor();
  await runTest("failed");
  await dialog.getByRole("button", { name: "取消" }).click();
  await editor.waitFor({ state: "hidden" });
  const row2 = ruleRow(rule2.id);
  await until(async () => (await row2.getAttribute("data-forward-result")) === "failed", "列表行显示失败");
  const summary = await row2.locator("[data-forward-last]").innerText();
  assert(summary.includes("HTTP 500") && summary.includes("****") && !summary.includes("example-secret"), "失败摘要应去掉密钥：" + summary);
  await p.locator('button[data-forward-entry="error"]').waitFor();
  results.failure = summary;

  at("第二条规则走代理：代理不通时不改走直连");
  await dialog.getByRole("button", { name: "编辑 失败的钩子" }).click();
  await editor.waitFor();
  const route = dialog.getByLabel("网络出口");
  await route.selectOption({ label: "http://bad.proxy.example:8080" });
  const proxyMark = (await sent()).length;
  const proxyFailed = await runTest("failed");
  assert(proxyFailed.includes("经代理发送失败"), "应说明连不上代理：" + proxyFailed);
  // 后台自动收取还在跑，这期间按已保存的设置（直连）转发的不算，只看这次测试
  const viaBad = (await sent()).slice(proxyMark).filter(x => x.test);
  assert(viaBad.length === 1 && viaBad[0].via === 3 && !viaBad[0].ok, "应经 3 号代理、发送失败：" + JSON.stringify(viaBad));
  const notKept = (await call("forwardRuleList")).find(r => r.id === rule2.id).last;
  assert(!JSON.stringify(notKept).includes("经代理"), "换了代理还没保存时测出来的失败不该记到规则上：" + JSON.stringify(notKept));
  await route.selectOption({ label: "socks5://10.20.0.1:1080  示例一号" });
  await target.fill("https://hooks.example.com/ok");
  await runTest("ok");
  assert((await sent()).filter(x => x.test).at(-1).via === 1, "应经 1 号代理发出");
  await saved();
  // 保存前已经按旧设置（直连）发出去、还在路上的那一条会照常结束，等它落地再开始数
  await p.waitForTimeout(1200);
  const movedMark = (await sent()).length;
  const moved = (await call("forwardRuleList")).find(r => r.id === rule2.id);
  assert(moved.proxyId === 1 && moved.targetHost === "hooks.example.com", "规则应改走 1 号代理、换了地址");
  assert(!(moved.last && moved.last.test && !moved.last.ok), "保存成别的设置以后，规则上不该留着测试失败的记录：" + JSON.stringify(moved.last));
  await until(async () => (await ruleRow(rule2.id).innerText()).includes("经代理 socks5://10.20.0.1:1080"), "列表写出走哪个代理");

  at("被转发规则指定的代理删不掉");
  await dialog.getByRole("button", { name: "编辑 失败的钩子" }).click();
  await editor.waitFor();
  await dialog.getByRole("button", { name: "管理代理池" }).click();
  const pool = p.locator("[role=dialog][data-proxy-pool]");
  await pool.waitFor();
  await pool.locator('[data-proxy-row="1"] input[type=checkbox]').check();
  await pool.getByRole("button", { name: "删除所选（1）" }).click();
  await pool.getByRole("button", { name: "删除", exact: true }).click();
  await until(async () => (await pool.getByRole("alert").last().innerText()).includes("1 条转发规则"), "删除被拦下的提示");
  assert((await call("proxyList")).some(x => x.id === 1), "被规则指定的代理不该被删");
  await pool.getByRole("button", { name: "关闭" }).last().click();
  await pool.waitFor({ state: "hidden" });
  await editor.waitFor();
  await dialog.getByRole("button", { name: "取消" }).click();
  await editor.waitFor({ state: "hidden" });

  at("关掉第一条规则以后不再转发");
  const toggle = dialog.getByRole("switch", { name: "验证码到企业微信", exact: true });
  await toggle.click();
  await until(async () => (await call("forwardRuleList")).find(r => r.id === rule1.id).enabled === false, "规则已停用");
  await until(async () => (await toggle.getAttribute("aria-checked")) === "false", "开关关上");
  // 停用前已经发出去、还在路上的那一条会照常结束（真实程序里也是这样），等它落地再开始数
  await p.waitForTimeout(1200);
  const quiet = (await sent()).length;
  const round4 = await nextRound((await call("receiveStatus")).id);
  await nextRound(round4.id);
  await p.waitForTimeout(1500);
  assert(!(await sent()).slice(quiet).some(x => x.ruleId === rule1.id && !x.test), "停用后不该再转发");
  const viaProxy = (await sent()).slice(movedMark).filter(x => x.ruleId === rule2.id);
  assert(viaProxy.length > 0 && viaProxy.every(x => x.via === 1), "改走代理以后这条规则的转发都该经 1 号代理：" + JSON.stringify(viaProxy));
  results.viaProxy = viaProxy.length;

  at("删除要再点一次确认，取消时不动");
  await dialog.getByRole("button", { name: "删除 失败的钩子" }).click();
  await ruleRow(rule2.id).getByText("确定删除这条规则？").waitFor();
  await ruleRow(rule2.id).getByRole("button", { name: "取消" }).click();
  assert((await call("forwardRuleList")).length === 2, "取消后不该删");
  await dialog.getByRole("button", { name: "删除 失败的钩子" }).click();
  await ruleRow(rule2.id).getByRole("button", { name: "删除", exact: true }).click();
  await ruleRow(rule2.id).waitFor({ state: "detached" });
  assert((await call("forwardRuleList")).map(r => r.id).join() === String(rule1.id), "只剩第一条");
  await until(async () => await row1.locator("[data-forward-edit]").evaluate((el) => el === document.activeElement), "删掉最后一行后焦点落到上一行的编辑按钮");

  at("按分组的规则：在窗口外删掉其中一个分组以后，照样能编辑保存");
  const g1 = await call("groupCreate", "转发验收甲");
  const g2 = await call("groupCreate", "转发验收乙");
  await dialog.getByRole("button", { name: "新建规则" }).click();
  await editor.waitFor();
  await dialog.getByLabel("规则名称").fill("按分组");
  await dialog.getByLabel("消息格式").selectOption("json");
  await target.fill("https://hooks.example.com/groups");
  await dialog.getByRole("radio", { name: "指定分组" }).check();
  await dialog.getByRole("checkbox", { name: "转发验收甲" }).check();
  await dialog.getByRole("checkbox", { name: "转发验收乙" }).check();
  await saved();
  const byGroup = (await call("forwardRuleList")).find(r => r.name === "按分组");
  assert(byGroup.scope.kind === "groups" && byGroup.scope.ids.length === 2, "两个分组都应存下：" + JSON.stringify(byGroup.scope));
  assert(await dialog.getByRole("button", { name: "新建规则" }).evaluate((el) => el === document.activeElement), "新建保存以后焦点回到新建按钮");
  await p.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  await call("groupRemove", g1.id);
  await openEntry();
  await dialog.waitFor();
  await dialog.getByRole("button", { name: "编辑 按分组" }).click();
  await editor.waitFor();
  await saved();
  const regrouped = (await call("forwardRuleList")).find(r => r.id === byGroup.id);
  assert(regrouped.scope.kind === "groups" && regrouped.scope.ids.join() === String(g2.id), "删掉的分组不再提交，剩下的照样存：" + JSON.stringify(regrouped.scope));
  await call("forwardRuleRemove", [byGroup.id]);
  await call("groupRemove", g2.id);

  at("规则满 50 条时新建按钮变灰并说明原因");
  const have = (await call("forwardRuleList")).length;
  const fillers = await p.evaluate(async (count) => {
    const { api } = await import("/src/ipc/index.ts");
    const blank = { sender: "", subject: "", recipient: "", verificationOnly: false };
    const made = await Promise.all(Array.from({ length: count }, (_, n) => api.forwardRuleSave(null,
      { name: "占位" + n, enabled: false, scope: { kind: "all" }, conditions: blank, format: "json", target: "https://hooks.example.com/filler", proxyId: null })));
    return made.map((rule) => rule.id);
  }, 50 - have);
  const newButton = dialog.getByRole("button", { name: "新建规则" });
  await until(async () => await newButton.isDisabled(), "满 50 条时新建按钮变灰");
  assert((await dialog.locator("[data-forward-limit]").innerText()).includes("最多 50 条"), "页脚应说明规则数到了上限");
  await call("forwardRuleRemove", fillers);
  await until(async () => !(await newButton.isDisabled()) && !(await dialog.locator("[data-forward-limit]").count()), "删掉以后又能新建");

  at("Esc 关闭窗口，焦点回到入口");
  await p.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  // 窗口先从页面上拿掉，焦点要再过一帧左右才放回入口：轮询，不在窗口消失的那一刻就断言
  await until(() => p.evaluate(() => document.activeElement?.hasAttribute("data-forward-entry")), "焦点应回到侧栏的「更多」按钮", 3000);
  await call("accountSetAutoReceive", [a.id, b.id, c.id], false);

  return { ok: true, ...results };
  } catch (error) {
    throw Error("【" + stage + "】" + (error && error.message ? error.message : error));
  }
}
