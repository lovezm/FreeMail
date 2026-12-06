// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号。
// 覆盖：邮件列表上方的搜索框（发件人、主题、收件地址、所属邮箱，多个词同时满足，停下来才查，Esc 和清空按钮）、
// 未读、今天、验证码三个快速筛选和它们的组合、清除筛选、
// 按收件地址批量筛选（对话框里粘贴清单、只取邮箱地址、再次打开时回填、取消筛选、数量上限）、
// 往搜索框里一次粘贴多个邮箱地址自动转成批量筛选、没有结果时的说明和「在所有邮箱里找」、筛选后翻页。
// 启动 pnpm dev 后，在项目根目录运行（脚本会自己刷新页面，从空的模拟数据开始）：
//   npx --package @playwright/cli playwright-cli -s=mail-search open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=mail-search run-code --filename=tests/browser/mail-search.playwright.js
//   npx --package @playwright/cli playwright-cli -s=mail-search close
async (p) => {
  const assert = (ok, message) => { if (!ok) throw Error(message); };
  const guard = async () => {
    assert(["localhost", "127.0.0.1"].includes(new URL(p.url()).hostname), "仅限本地开发预览");
    await p.getByText("预览模式：", { exact: false }).waitFor();
    assert(await p.evaluate(() => !("__TAURI_INTERNALS__" in window)), "禁止在真实桌面邮箱运行");
  };
  const origin = new URL(p.url()).origin;
  const box = p.getByRole("searchbox", { name: "搜索邮件" });
  const chip = name => p.getByRole("group", { name: "快速筛选" }).getByRole("button", { name });
  const addressChip = p.getByRole("group", { name: "快速筛选" }).getByRole("button", { name: /收件地址/ });
  const clearAll = p.getByRole("group", { name: "快速筛选" }).getByRole("button", { name: "清除筛选", exact: true });
  const rows = p.locator("li[data-mail-row]");
  const footer = p.locator("footer").filter({ hasText: /封邮件/ });
  const NONE = { text: "", addresses: [], unread: false, since: null, verification: false };
  // 用同一套模拟数据直接查，和界面上的结果对照
  const expect = (query, scope = { kind: "all" }, offset = 0) => p.evaluate(async ([scope, query, offset]) => {
    const { api } = await import("/src/ipc/index.ts");
    return api.mailList(scope, "all", offset, 50, null, query);
  }, [scope, { ...NONE, ...query }, offset]);
  // 等列表变成给定的结果：总数和这一页的编号都对上
  const shows = async (page, what) => {
    await p.waitForFunction(([total, ids]) => {
      const now = [...document.querySelectorAll("li[data-mail-row]")].map(li => Number(li.dataset.mailRow));
      const footer = [...document.querySelectorAll("footer")].find(el => /封邮件/.test(el.textContent))?.textContent ?? "";
      return now.join() === ids.join() && footer.includes("共 " + total + " 封邮件");
    }, [page.total, page.items.map(row => row.id)], { timeout: 5000 }).catch(() => { throw Error(what + "：列表没有变成预期的 " + page.total + " 封"); });
  };
  const paste = (text) => box.evaluate((el, text) => {
    const data = new DataTransfer(); data.setData("text/plain", text);
    return !el.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }));
  }, text);
  const quiet = async () => { await p.mouse.move(700, 500); await p.waitForFunction(() => !document.querySelector("[data-sonner-toast]")); };
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("收取全部邮箱");
  await p.goto(origin + "/");
  await guard();
  await p.locator("[data-account-id]").first().waitFor();
  const accounts = await p.evaluate(async () => {
    const { api } = await import("/src/ipc/index.ts");
    return (await api.accountList()).filter(a => a.state !== "error" && a.state !== "auth_required").map(a => ({ id: a.id, email: a.email }));
  });
  assert(accounts.length >= 3, "模拟数据里可用的账号不够");
  const [first, second, third] = accounts;
  const before = await p.evaluate(async () => (await (await import("/src/ipc/index.ts")).api.receiveStatus())?.id ?? null);
  await p.getByRole("button", { name: "收取邮件", exact: true }).click();
  await p.waitForFunction(async old => {
    const { api } = await import("/src/ipc/index.ts"); const job = await api.receiveStatus();
    return !!job && job.id !== old && !job.running;
  }, before);
  await p.getByText("收信结束", { exact: true }).waitFor();
  const everything = await expect({});
  await shows(everything, "收取之后");
  assert(everything.total >= accounts.length * 40, "每个可用的账号都应收到示例邮件");
  assert(!(await clearAll.count()), "没有条件时不应出现「清除筛选」");
  results.total = everything.total;

  at("搜索主题和发件人");
  await box.fill("验证码");
  const byWord = await expect({ text: "验证码" });
  await shows(byWord, "搜「验证码」");
  assert(byWord.total > 0 && byWord.total < everything.total && byWord.items.every(row => row.subject.includes("验证码")), "结果应都是主题里有这个词的");
  assert(new Set(byWord.items.map(row => row.accountId)).size > 1, "搜索应跨邮箱");
  // 英文字母不分大小写，发件人也在范围里
  await box.fill("NO-REPLY@Example");
  const bySender = await expect({ text: "no-reply@example" });
  await shows(bySender, "搜发件人");
  assert(bySender.total > 0 && bySender.items.every(row => row.sender.includes("no-reply@example")), "结果应都是这个发件人的");
  results.byWord = byWord.total; results.bySender = bySender.total;

  at("多个词要同时满足");
  const local = first.email.split("@")[0];
  await box.fill("验证码  " + local.toUpperCase());
  const both = await expect({ text: "验证码 " + local });
  await shows(both, "搜两个词");
  assert(both.total > 0 && both.items.every(row => row.subject.includes("验证码") && row.email === first.email), "两个词一个落在主题、一个落在邮箱上，都要满足");

  at("搜索收件地址");
  await box.fill("cc@example.invalid");
  const byCc = await expect({ text: "cc@example.invalid" });
  await shows(byCc, "搜抄送地址");
  assert(byCc.total > 0 && byCc.items.every(row => row.recipients.some(to => to.address === "cc@example.invalid")), "结果应都是寄给或抄送这个地址的");

  at("停下来才查，回车立刻查");
  let calls = await p.evaluate(async () => {
    const { api } = await import("/src/ipc/index.ts");
    window.__listCalls = []; const real = api.mailList;
    api.mailList = (...args) => { window.__listCalls.push(args[5]?.text ?? null); return real(...args); };
    return window.__listCalls.length;
  });
  await box.fill("");
  await shows(everything, "清空搜索框");
  await p.evaluate(() => { window.__listCalls.length = 0; });
  await box.pressSequentially("周报", { delay: 30 });
  await shows(await expect({ text: "周报" }), "逐字输入");
  calls = await p.evaluate(() => window.__listCalls.filter(text => text !== null));
  assert(calls.length >= 1 && calls.every(text => text === "周报"), "敲字过程中不应每个字查一次：" + JSON.stringify(calls));
  await box.fill("评审");
  await box.press("Enter");
  await shows(await expect({ text: "评审" }), "回车");

  at("Esc 和清空按钮");
  await box.press("Escape");
  await shows(everything, "按 Esc");
  assert(await box.inputValue() === "", "按 Esc 后搜索框应清空");
  await box.fill("周报");
  await shows(await expect({ text: "周报" }), "再搜一次");
  await p.getByRole("button", { name: "清空搜索框", exact: true }).click();
  await shows(everything, "点清空按钮");
  assert(await box.evaluate(el => el === document.activeElement), "点清空按钮后焦点应回到搜索框");

  at("快速筛选");
  await chip("未读").click();
  const unread = await expect({ unread: true });
  await shows(unread, "未读");
  assert(await chip("未读").getAttribute("aria-pressed") === "true", "选中的筛选应有按下的状态");
  assert(unread.items.every(row => !row.seen) && await rows.locator('[aria-label="已读"]').count() === 0, "未读筛选下不应出现已读的邮件");
  await chip("验证码").click();
  const unreadCodes = await expect({ unread: true, verification: true });
  await shows(unreadCodes, "未读加验证码");
  assert(unreadCodes.total > 0 && unreadCodes.items.every(row => !row.seen && (row.code || row.link)), "两个筛选要同时满足");
  assert(await rows.count() === await rows.filter({ has: p.locator("[data-mail-code], [data-mail-link]") }).count(), "验证码筛选下每一行都应有标签");
  await chip("未读").click();
  await chip("验证码").click();
  await shows(everything, "取消两个筛选");
  const midnight = await p.evaluate(() => new Date().setHours(0, 0, 0, 0));
  await chip("今天").click();
  const today = await expect({ since: midnight });
  await shows(today, "今天");
  assert(today.total < everything.total && today.items.every(row => row.receivedAt >= midnight), "今天筛选下只应有今天零点以后的邮件");
  results.unread = unread.total; results.today = today.total; results.unreadCodes = unreadCodes.total;

  at("清除筛选");
  await box.fill("验证码");
  await chip("未读").click();
  await shows(await expect({ text: "验证码", unread: true, since: midnight }), "三个条件一起");
  await clearAll.click();
  await shows(everything, "清除筛选");
  assert(await box.inputValue() === "", "清除筛选后搜索框应清空");
  assert(await p.getByRole("group", { name: "快速筛选" }).locator('button[aria-pressed="true"]').count() === 0, "清除筛选后不应有按下的筛选");
  assert(!(await clearAll.count()), "清除之后「清除筛选」应收起");

  at("按收件地址批量筛选");
  await addressChip.click();
  const dialog = p.getByRole("dialog", { name: "按收件地址批量筛选" });
  const area = dialog.getByRole("textbox", { name: "收件地址清单" });
  await area.waitFor();
  assert(await dialog.getByRole("button", { name: "筛选", exact: true }).isDisabled(), "还没有地址时不能筛选");
  assert(!(await dialog.getByRole("button", { name: "不按收件地址筛选" }).count()), "没有在筛选时不应出现取消筛选的按钮");
  // 导入格式、尖括号、逗号、重复和大小写混在一起；不是邮箱的东西丢掉
  await area.fill([first.email.toUpperCase() + "----示例密码----备注", "<" + second.email + ">, nobody@example.invalid；" + first.email, "不是邮箱 @@ a@b"].join("\n"));
  await dialog.getByText("认出 3 个邮箱地址", { exact: true }).waitFor();
  await dialog.getByRole("button", { name: "筛选", exact: true }).click();
  await dialog.waitFor({ state: "detached" });
  const wanted = [first.email.toLowerCase(), second.email.toLowerCase(), "nobody@example.invalid"];
  const byAddresses = await expect({ addresses: wanted });
  await shows(byAddresses, "批量收件地址");
  const both2 = (await expect({}, { kind: "accounts", ids: [first.id] })).total + (await expect({}, { kind: "accounts", ids: [second.id] })).total;
  assert(byAddresses.total === both2, "写的是已添加的邮箱时，这两个邮箱里的邮件都应算上：" + byAddresses.total + " / " + both2);
  assert(await addressChip.innerText() === "收件地址 3 个" && await addressChip.getAttribute("aria-pressed") === "true", "按钮上应写明正在按几个地址筛选");
  assert(await addressChip.evaluate(el => el === document.activeElement), "关掉对话框后焦点应回到打开它的按钮");
  await p.getByText("已按 3 个收件地址筛选").waitFor();
  // 和搜索词一起用
  await box.fill("验证码");
  const narrowed = await expect({ addresses: wanted, text: "验证码" });
  await shows(narrowed, "批量地址加搜索词");
  assert(narrowed.total > 0 && narrowed.total < byAddresses.total, "搜索词应在批量地址的结果里再筛");
  await box.fill("");
  await shows(byAddresses, "去掉搜索词");
  results.byAddresses = byAddresses.total;

  at("再次打开时回填，可以取消");
  await quiet();
  await addressChip.click();
  await area.waitFor();
  assert(await area.inputValue() === wanted.join("\n"), "再次打开应回填地址，每行一个，不带别的内容：" + await area.inputValue());
  await dialog.getByRole("button", { name: "取消", exact: true }).click();
  await dialog.waitFor({ state: "detached" });
  await shows(byAddresses, "取消不改筛选");
  await addressChip.click();
  await dialog.getByRole("button", { name: "不按收件地址筛选", exact: true }).click();
  await dialog.waitFor({ state: "detached" });
  await shows(everything, "取消批量筛选");
  assert(await addressChip.innerText() === "批量收件地址…", "取消后按钮应恢复原样");

  at("数量上限");
  await addressChip.click();
  await area.fill(Array.from({ length: 5001 }, (_, n) => "u" + n + "@example.invalid").join("\n"));
  await dialog.getByText("一次最多按 5000 个收件地址筛选", { exact: true }).waitFor();
  assert(await dialog.getByRole("button", { name: "筛选", exact: true }).isDisabled(), "超过上限时不能筛选");
  await p.keyboard.press("Escape");
  await dialog.waitFor({ state: "detached" });
  await shows(everything, "关掉对话框");

  at("往搜索框里粘贴一批地址");
  await quiet();
  assert(await paste(second.email + "\n" + third.email + "----密码"), "一次粘贴两个以上地址时，不应把它们填进搜索框");
  const pasted = await expect({ addresses: [second.email.toLowerCase(), third.email.toLowerCase()] });
  await shows(pasted, "粘贴两个地址");
  assert(await box.inputValue() === "" && await addressChip.innerText() === "收件地址 2 个", "粘贴的地址应变成批量筛选，搜索框保持为空");
  // 只有一个地址时照常粘贴成搜索词
  await clearAll.click();
  await shows(everything, "清除");
  assert(!(await paste(first.email)), "只有一个地址时应照常粘贴");
  assert(await addressChip.innerText() === "批量收件地址…", "只粘贴一个地址不应变成批量筛选");

  at("没有结果时的说明");
  await quiet();
  await box.fill("这个词谁都没有");
  await p.getByRole("heading", { name: "没有符合条件的邮件" }).waitFor();
  assert(!(await p.getByRole("button", { name: "在所有邮箱里找" }).count()), "已经在所有邮箱里找时，不应再提供这个按钮");
  await p.getByText("共 0 封邮件").waitFor();
  // 只选中一个邮箱时搜另一个邮箱的地址：找不到，可以一键换到所有邮箱
  await p.locator('[data-account-id="' + first.id + '"]').click();
  await box.fill(second.email);
  await p.getByRole("heading", { name: "没有符合条件的邮件" }).waitFor();
  await p.getByRole("button", { name: "在所有邮箱里找", exact: true }).click();
  const elsewhere = await expect({ text: second.email });
  await shows(elsewhere, "换到所有邮箱");
  assert(elsewhere.total > 0 && elsewhere.items.every(row => row.email === second.email), "换到所有邮箱后应找到另一个邮箱里的邮件");
  await box.fill("还是没有");
  const empty = p.getByRole("heading", { name: "没有符合条件的邮件" });
  await empty.waitFor();
  await empty.locator("..").getByRole("button", { name: "清除筛选", exact: true }).click();
  await shows(everything, "空状态里清除筛选");

  at("筛选后翻页");
  await chip("未读").click();
  await shows(unread, "未读");
  assert(unread.total > 50, "示例数据里未读应超过一页");
  await p.getByRole("button", { name: "下一页邮件", exact: true }).click();
  await shows({ total: unread.total, items: (await expect({ unread: true }, { kind: "all" }, 50)).items }, "第二页");
  // 条件一变回到第一页
  await chip("验证码").click();
  await shows(unreadCodes, "换条件回到第一页");
  await clearAll.click();
  await shows(everything, "收尾");

  } catch (error) {
    throw Error("阶段「" + stage + "」失败：" + error.message);
  }
  return results;
}
