// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号。
// 覆盖：邮件列表上方的搜索框（发件人、主题、收件地址、所属邮箱，多个词同时满足，停下来才查，回车立刻查，
// 输入法组字时不查，Esc 和清空按钮）、未读、验证码快速筛选和时间下拉以及它们的组合、清除筛选、
// 筛选状态下打开邮件不会因为它不再符合条件而被关掉、
// 按收件地址批量筛选（对话框里粘贴清单、只取邮箱地址并列出来、再次打开时回填、取消筛选、数量上限）、
// 往搜索框里一次粘贴多个邮箱地址先列出来确认再筛选、没有结果时的说明和「在所有邮箱里找」、筛选后翻页、
// 几种时段各自的起点和清除按钮、下拉里的「不限时间」、只用键盘操作时间下拉（回车、方向键、Esc）、按时段筛选时换一分钟列表不重新挂载（勾选和焦点都在）、
// 过了零点起点自动换到新的一天（翻页、勾选、滚动位置、焦点都在，「今天」不用操作就自己变空）、命令面板里开关时段、
// 只看这个发件人（右键菜单复制发件地址和只看、只用键盘从菜单选「只看」以后焦点回到正在读的那一行、
// 条件和别的筛选叠加、换邮箱时保留、已发送里没有「只看」、叉号和清除筛选、
// 阅读窗格里纯地址发件人的入口、只有名字时两个入口都不可用并说明原因、冒充写法用的是真实地址）。
// 拨钟靠替换页面里的 Date.now，再发一次窗口的 focus 事件让共用时钟马上校准。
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
  const periodButton = p.locator("[data-mail-period]");
  const periodClear = p.locator("[data-mail-period-clear]");
  // 在时间下拉里选一项；名字要完全一样，否则「今天」会同时命中「最近 7 天（含今天）」
  const pickPeriod = async label => {
    await periodButton.click();
    await p.getByRole("menuitemradio", { name: label, exact: true }).click();
    await p.getByRole("menu").waitFor({ state: "detached" });
  };
  // 反复查到条件成立为止。这里的 waitForFunction 不等异步的判断函数出结果，所以自己轮询
  const until = async (check, what, timeout = 15000) => {
    for (const end = Date.now() + timeout; ;) {
      const value = await check();
      if (value) return value;
      assert(Date.now() < end, "等待超时：" + what);
      await p.waitForTimeout(150);
    }
  };
  // 把页面里的钟拨快 ms 毫秒（0 是拨回真实时间），再发一次 focus 让共用时钟马上校准。只发 focus，列表不会因为窗口焦点重查
  const shiftClock = ms => p.evaluate(ms => {
    window.__realNow ??= Date.now.bind(Date);
    Date.now = ms ? () => window.__realNow() + ms : window.__realNow;
    window.dispatchEvent(new Event("focus"));
  }, ms);
  // 把页面里的钟拨到某个时刻
  const clockTo = at => p.evaluate(at => at - (window.__realNow ?? Date.now)(), at).then(shiftClock);
  // 按页面的本地日历算：at 那天往前推 days 天的零点（「今天」是 0 天，「最近 7 天」是 6 天）
  const dayStartAt = (at, days = 0) => p.evaluate(([at, days]) => { const d = new Date(at); d.setDate(d.getDate() - days); return d.setHours(0, 0, 0, 0); }, [at, days]);
  const pageNow = () => p.evaluate(() => Date.now());
  // 列表最近一次按时段查询用的起点（记录见「停下来才查」）；可以要求它满足某个条件，等到满足为止
  const usedSince = (ok = () => true, what = "列表按时段查询") => until(async () => {
    const since = await p.evaluate(() => window.__listQueries.filter(q => q?.since != null).at(-1)?.since);
    return since !== undefined && ok(since) ? since : null;
  }, what);
  const forgetQueries = () => p.evaluate(() => { window.__listQueries.length = 0; });
  const footer = p.locator("footer").filter({ hasText: /封邮件/ });
  const NONE = { text: "", addresses: [], unread: false, since: null, verification: false, from: null };
  // 用同一套模拟数据直接查，和界面上的结果对照
  const expect = (query, scope = { kind: "all" }, offset = 0) => p.evaluate(async ([scope, query, offset]) => {
    const { api } = await import("/src/ipc/index.ts");
    // 列表自己的查询另有记录（见「停下来才查」），对照用的这次不记进去
    return (window.__realMailList ?? api.mailList)(scope, "all", offset, 50, null, query);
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
    window.__listCalls = []; window.__listQueries = []; const real = api.mailList; window.__realMailList = real;
    api.mailList = (...args) => { window.__listCalls.push(args[5]?.text ?? null); window.__listQueries.push(args[5] ?? null); return real(...args); };
    return window.__listCalls.length;
  });
  await box.fill("");
  await shows(everything, "清空搜索框");
  await p.evaluate(() => { window.__listCalls.length = 0; });
  await box.pressSequentially("周报", { delay: 30 });
  await shows(await expect({ text: "周报" }), "逐字输入");
  calls = await p.evaluate(() => window.__listCalls.filter(text => text !== null));
  assert(calls.length >= 1 && calls.every(text => text === "周报"), "敲字过程中不应每个字查一次：" + JSON.stringify(calls));
  // 填字后马上按回车，一百多毫秒内就该查了，等不到停顿的那 250 毫秒
  const typeInPage = (text, then) => box.evaluate(async (el, [text, then]) => {
    const set = (value, type = "input") => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(el, value);
      el.dispatchEvent(new Event(type, { bubbles: true }));
    };
    const pause = ms => new Promise(done => setTimeout(done, ms));
    window.__listCalls.length = 0;
    if (then === "enter") {
      set(text); await pause(40);
      el.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); await pause(120);
    } else if (then === "compose") {
      // 输入法组字：框里先是拼音，停很久，上屏以后才是要搜的词
      el.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
      set("zhou'bao"); await pause(600);
      const during = window.__listCalls.slice();
      el.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", keyCode: 229, isComposing: true, bubbles: true })); await pause(40);
      const kept = el.value;
      set(text); el.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: text })); await pause(600);
      return { during, kept, after: window.__listCalls.slice() };
    } else {
      // 敲了字还没生效，就去点别处的按钮
      set(text); await pause(40);
      document.querySelector(then).click(); await pause(600);
    }
    return window.__listCalls.slice();
  }, [text, then]);
  await box.fill("");
  await shows(everything, "清空");
  calls = await typeInPage("评审", "enter");
  assert(calls.includes("评审"), "按回车应立刻查询，不等停顿：" + JSON.stringify(calls));
  await shows(await expect({ text: "评审" }), "回车");

  at("输入法组字时不查");
  await box.fill("");
  await shows(everything, "清空");
  const composed = await typeInPage("周报", "compose");
  assert(composed.during.every(text => text === null), "组字时框里的拼音不应拿去查：" + JSON.stringify(composed.during));
  assert(composed.kept === "zhou'bao", "组字时的 Esc 是取消候选，不应清空搜索框");
  assert(composed.after.includes("周报") && !composed.after.some(text => text?.includes("zhou")), "上屏以后才查：" + JSON.stringify(composed.after));
  await shows(await expect({ text: "周报" }), "上屏");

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
  assert(await periodButton.innerText() === "时间" && await periodButton.getAttribute("aria-pressed") === "false" && !(await periodClear.count()), "没选时段时按钮写「时间」，没有清除按钮");
  await forgetQueries();
  await pickPeriod("今天");
  const midnight = await usedSince();
  assert(midnight === await p.evaluate(() => new Date().setHours(0, 0, 0, 0)), "「今天」应从当天零点算起");
  const today = await expect({ since: midnight });
  await shows(today, "今天");
  assert(await periodButton.innerText() === "今天" && await periodButton.getAttribute("aria-pressed") === "true", "选了时段后按钮上应写所选时段，并处于按下状态");
  assert(today.total < everything.total && today.items.every(row => row.receivedAt >= midnight), "今天筛选下只应有今天零点以后的邮件");
  results.unread = unread.total; results.today = today.total; results.unreadCodes = unreadCodes.total;

  at("筛选时打开邮件不会被关掉");
  await periodClear.click();
  await chip("未读").click();
  await shows(unread, "未读");
  const target = unread.items[2];
  await p.locator('button[data-mail-id="' + target.id + '"]').click();
  const reader = p.locator("article").filter({ has: p.getByRole("heading", { name: target.subject, exact: true }) });
  await reader.waitFor();
  // 打开即标为已读，这封不再符合「未读」，从列表里出去；阅读窗格要留着
  const fewer = await expect({ unread: true });
  assert(fewer.total === unread.total - 1, "打开后这封应变成已读");
  await shows(fewer, "读过的那封离开未读列表");
  await p.waitForTimeout(400);
  assert(await reader.count() === 1, "邮件不再符合筛选条件时，阅读窗格不应被关掉");
  // 换一个条件、清掉条件，都还留着；回到全部邮件后列表里这一行是选中的
  await chip("验证码").click();
  await shows(await expect({ unread: true, verification: true }), "再加一个条件");
  assert(await reader.count() === 1, "换筛选条件时阅读窗格不应被关掉");
  await clearAll.click();
  await shows(everything, "清除");
  assert(await reader.count() === 1 && await p.locator('button[data-mail-id="' + target.id + '"]').getAttribute("aria-pressed") === "true", "清除筛选后这封仍是打开的");
  // 真的删掉时才关：在筛选状态下把正在读的这封仅从本机删除
  await box.fill(target.email);
  await shows(await expect({ text: target.email }), "按邮箱筛选");
  await p.locator('button[data-mail-id="' + target.id + '"]').click({ button: "right" });
  await p.getByRole("menuitem", { name: "仅本地删除右键这封邮件", exact: true }).click();
  await p.getByRole("alertdialog").getByRole("button", { name: /确认仅本地删除/ }).click();
  await reader.waitFor({ state: "detached" });
  await clearAll.click();
  everything.total -= 1; everything.items = (await expect({})).items;
  await shows(everything, "删除一封之后");
  unread.items = (await expect({ unread: true })).items; unread.total = (await expect({ unread: true })).total;

  at("清除筛选");
  await forgetQueries();
  await pickPeriod("今天");
  const todaySince = await usedSince();
  await box.fill("验证码");
  await chip("未读").click();
  await shows(await expect({ text: "验证码", unread: true, since: todaySince }), "三个条件一起");
  await clearAll.click();
  await shows(everything, "清除筛选");
  assert(await box.inputValue() === "", "清除筛选后搜索框应清空");
  assert(await p.getByRole("group", { name: "快速筛选" }).locator('button[aria-pressed="true"]').count() === 0, "清除筛选后不应有按下的筛选");
  assert(await periodButton.innerText() === "时间" && !(await periodClear.count()), "清除筛选后时间按钮回到「时间」，清除按钮不在");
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
  const wanted = [first.email.toLowerCase(), second.email.toLowerCase(), "nobody@example.invalid"];
  const listed = dialog.getByRole("list", { name: "认出的邮箱地址" }).getByRole("listitem");
  assert((await listed.allInnerTexts()).join() === wanted.join(), "筛选前应把认出的地址原样列出来：" + (await listed.allInnerTexts()).join());
  await dialog.getByRole("button", { name: "筛选", exact: true }).click();
  await dialog.waitFor({ state: "detached" });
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
  // 把框里的地址删光再点筛选，也是取消
  await addressChip.click();
  await area.fill(third.email);
  await dialog.getByRole("button", { name: "筛选", exact: true }).click();
  await dialog.waitFor({ state: "detached" });
  await shows(await expect({ addresses: [third.email.toLowerCase()] }), "按一个地址筛选");
  await quiet();
  await addressChip.click();
  await area.fill("");
  await dialog.getByRole("button", { name: "筛选", exact: true }).click();
  await dialog.waitFor({ state: "detached" });
  await shows(everything, "删光地址后筛选");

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
  assert(await paste(second.email + "----示例密码\n" + third.email + " 备注"), "一次粘贴两个以上地址时，不应把它们填进搜索框");
  // 先在对话框里列出认出的地址，确认以后才筛选；框里只有地址，粘贴内容里别的东西不带进来
  await area.waitFor();
  assert(await area.inputValue() === second.email.toLowerCase() + "\n" + third.email.toLowerCase(), "对话框里应只有认出的地址：" + await area.inputValue());
  await shows(everything, "确认之前不筛选");
  await dialog.getByRole("button", { name: "筛选", exact: true }).click();
  await dialog.waitFor({ state: "detached" });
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
  // 让别的条件（一个谁都没用过的收件地址）把结果筛空，搜索框本身是空的
  await box.fill("");
  await shows(everything, "清空搜索框");
  await addressChip.click();
  await area.fill("nobody@example.invalid");
  await dialog.getByRole("button", { name: "筛选", exact: true }).click();
  await dialog.waitFor({ state: "detached" });
  const empty = p.getByRole("heading", { name: "没有符合条件的邮件" });
  await empty.waitFor();
  await empty.locator("..").getByRole("button", { name: "清除筛选", exact: true }).evaluate(el => { el.dataset.qaClear = "1"; });
  // 框里刚敲了字、还没生效就点「清除筛选」：不能过一会儿又被这几个字筛一遍
  await typeInPage("周报", "[data-qa-clear]");
  assert(await box.inputValue() === "", "清除筛选应连搜索框里还没生效的字一起清掉");
  await shows(everything, "空状态里清除筛选");
  assert(!(await clearAll.count()), "清除之后不应又冒出筛选条件");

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
  await shows(everything, "回到全部邮件");

  at("几种时段");
  const counts = {};
  for (const [label, short] of [["最近 15 分钟", "最近 15 分钟"], ["最近 1 小时", "最近 1 小时"], ["最近 7 天（含今天）", "最近 7 天"], ["最近 30 天（含今天）", "最近 30 天"]]) {
    await forgetQueries();
    await pickPeriod(label);
    const since = await usedSince(undefined, label + "的查询");
    const found = await expect({ since });
    await shows(found, label);
    assert(found.items.every(row => row.receivedAt >= since), label + "：每封都不应早于起点");
    assert(await periodButton.innerText() === short && await periodButton.getAttribute("aria-pressed") === "true", label + "：按钮上应写「" + short + "」");
    counts[short] = found.total;
  }
  assert(counts["最近 15 分钟"] === accounts.length, "每个可用邮箱最新的一封只有几秒前，最近 15 分钟应正好各一封：" + counts["最近 15 分钟"] + " / " + accounts.length);
  assert(counts["最近 1 小时"] >= counts["最近 15 分钟"] && counts["最近 7 天"] >= counts["最近 1 小时"] && counts["最近 30 天"] >= counts["最近 7 天"], "时段越长结果越多：" + JSON.stringify(counts));
  // 下拉里选「不限时间」：等于清掉时段
  await pickPeriod("不限时间");
  await shows(everything, "选不限时间");
  assert(await periodButton.innerText() === "时间" && await periodButton.getAttribute("aria-pressed") === "false", "选不限时间以后按钮回到「时间」");
  assert(!(await periodClear.count()), "选不限时间以后叉号应消失");
  // 只用键盘：回车打开下拉，方向键挪到「最近 1 小时」，回车选中，焦点回到时间按钮；Esc 关掉不改选择
  const focusedItem = () => p.evaluate(() => document.activeElement?.getAttribute("role") === "menuitemradio" ? document.activeElement.textContent : null);
  const triggerFocused = () => periodButton.evaluate(el => el === document.activeElement);
  // 下拉刚打开时方向键会被忽略一小会儿，所以每按一次都等焦点真的挪了，没挪就再按
  const arrowTo = async name => {
    for (let tries = 0; await focusedItem() !== name; tries++) {
      assert(tries < 10, "方向键没把焦点挪到「" + name + "」：" + await focusedItem());
      const before = await focusedItem();
      await p.keyboard.press("ArrowDown");
      await until(async () => await focusedItem() !== before, "按方向键", 1000).catch(() => {});
    }
  };
  await periodButton.focus();
  await p.keyboard.press("Enter");
  await until(async () => await focusedItem() === "不限时间", "回车打开下拉以后焦点落在「不限时间」");
  await forgetQueries();
  await arrowTo("最近 1 小时");
  await p.keyboard.press("Enter");
  await p.getByRole("menu").waitFor({ state: "detached" });
  await until(async () => await periodButton.innerText() === "最近 1 小时", "键盘选中最近 1 小时");
  await until(triggerFocused, "键盘选中以后焦点回到时间按钮");
  await shows(await expect({ since: await usedSince(undefined, "键盘选中以后的查询") }), "键盘选中最近 1 小时");
  await p.keyboard.press("Enter");
  await until(async () => await focusedItem() !== null, "再次回车打开下拉");
  await p.keyboard.press("Escape");
  await p.getByRole("menu").waitFor({ state: "detached" });
  await until(triggerFocused, "Esc 关掉下拉以后焦点回到时间按钮");
  assert(await periodButton.innerText() === "最近 1 小时" && await periodButton.getAttribute("aria-pressed") === "true", "Esc 关掉下拉不改选择");
  await periodClear.click();
  await shows(everything, "清除时间筛选");
  assert(await periodButton.evaluate(el => el === document.activeElement), "点清除按钮以后焦点应回到时间按钮");
  assert(!(await periodClear.count()) && await periodButton.innerText() === "时间", "清除以后按钮回到「时间」");
  results.periods = counts;

  at("最近 1 小时，换一分钟列表不重新挂载");
  await forgetQueries();
  await pickPeriod("最近 1 小时");
  const hourSince = await usedSince();
  const hour = await expect({ since: hourSince });
  await shows(hour, "最近 1 小时");
  assert(hour.total >= 2, "最近 1 小时里应至少有两封");
  // 这两行都是最新的，拨快一分钟也不会掉出时段
  await rows.nth(1).locator('input[type="checkbox"]').check();
  const keptId = hour.items[0].id;
  await p.locator('button[data-mail-id="' + keptId + '"]').focus();
  await p.locator("[data-mail-list] ul").evaluate(el => { el.dataset.qaKeep = "1"; });
  await shiftClock(61_000);
  const nextSince = await usedSince(since => since > hourSince, "拨快一分钟后按新的起点查询");
  await shows(await expect({ since: nextSince }), "起点往后挪一分钟");
  assert(await p.locator("[data-mail-list] ul[data-qa-keep]").count() === 1, "起点往后挪时列表不应重新挂载，也不应闪一下「正在读取」");
  await p.getByText("已选 1 封", { exact: true }).waitFor({ timeout: 2000 });
  assert(await rows.nth(1).locator('input[type="checkbox"]').isChecked(), "勾选应还在");
  assert(await p.evaluate(id => document.activeElement?.dataset?.mailId === String(id), keptId), "键盘焦点应还在原来那一行");
  results.hourShift = nextSince - hourSince;

  at("跨零点");
  await shiftClock(0);
  await forgetQueries();
  await pickPeriod("最近 7 天（含今天）");
  const weekStart = await dayStartAt(await pageNow(), 6);
  const weekSince = await usedSince(since => since === weekStart, "最近 7 天的查询");
  const week = await expect({ since: weekSince });
  await shows(week, "最近 7 天");
  assert(week.total > 50, "最近 7 天应超过一页：" + week.total);
  await p.getByRole("button", { name: "下一页邮件", exact: true }).click();
  await shows({ total: week.total, items: (await expect({ since: weekSince }, { kind: "all" }, 50)).items }, "最近 7 天第二页");
  const pageCount = Math.ceil(week.total / 50);
  const checkedRow = rows.nth(0);
  const checkedId = Number(await checkedRow.getAttribute("data-mail-row"));
  await checkedRow.locator('input[type="checkbox"]').check();
  const focusedId = Number(await rows.nth(2).getAttribute("data-mail-row"));
  await p.locator('button[data-mail-id="' + focusedId + '"]').focus();
  await p.locator("[data-mail-list]").evaluate(el => { el.scrollTop = 160; });
  await p.locator("[data-mail-list] ul").evaluate(el => { el.dataset.qaKeep = "1"; });
  // 拨到明天中午，等列表按新的零点查询
  const tomorrowNoon = await p.evaluate(() => { const d = new Date(); d.setDate(d.getDate() + 1); return d.setHours(12, 0, 0, 0); });
  const movedStart = await dayStartAt(tomorrowNoon, 6);
  await clockTo(tomorrowNoon);
  const movedSince = await usedSince(since => since === movedStart, "过了零点按新的起点查询");
  assert(movedSince > weekSince, "过了零点起点应往后挪一天");
  const moved = await expect({ since: movedSince });
  await shows({ total: moved.total, items: (await expect({ since: movedSince }, { kind: "all" }, 50)).items }, "过了零点的第二页");
  const pager = footer.locator("span.tabular-nums");
  assert(await pager.innerText() === "2 / " + Math.ceil(moved.total / 50), "页码应还在第 2 页：" + await pager.innerText());
  assert(await p.locator("[data-mail-list] ul[data-qa-keep]").count() === 1, "过了零点列表不应重新挂载");
  assert(await p.locator('li[data-mail-row="' + checkedId + '"] input[type="checkbox"]').isChecked(), "勾选应还在");
  await p.getByText("已选 1 封", { exact: true }).waitFor({ timeout: 2000 });
  assert(await p.locator("[data-mail-list]").evaluate(el => el.scrollTop) === 160, "滚动位置应还在");
  assert(await p.evaluate(id => document.activeElement?.dataset?.mailId === String(id), focusedId), "键盘焦点应还在原来那一行");
  results.weekPages = [pageCount, Math.ceil(moved.total / 50)];
  // 「今天」开着过了零点：不用任何操作，列表自己变空。这就是改动前「下次刷新界面时才更新」的那条已知不足
  await shiftClock(0);
  await forgetQueries();
  await pickPeriod("今天");
  const todayStart = await dayStartAt(await pageNow());
  const todayAgain = await usedSince(since => since === todayStart, "今天的查询");
  const todayList = await expect({ since: todayAgain });
  await shows(todayList, "今天");
  await clockTo(tomorrowNoon);
  await p.getByRole("heading", { name: "没有符合条件的邮件" }).waitFor({ timeout: 5000 });
  await p.getByText("共 0 封邮件").waitFor();
  // 只按时间筛选为空：说明讲时间而不讲文字搜索，按钮只放开时间这一个条件
  await p.getByText("这段时间里还没有收到邮件", { exact: false }).waitFor();
  assert(!(await p.getByText("搜的是发件人、收件人和主题", { exact: false }).count()), "只按时间筛选时不应讲文字搜索");
  await p.locator("[data-period-any]").click();
  await until(async () => await periodButton.innerText() === "时间" && !(await periodClear.count()), "点「不限时间」后不再按时间筛选");
  await shows(await expect({}), "空状态里放开时间");
  await shiftClock(0);
  await pickPeriod("今天");
  await shows(todayList, "拨回今天");
  // 还有别的条件时照旧讲文字搜索，不给只放开时间的按钮
  await box.fill("没有这个词-qa");
  await p.getByRole("heading", { name: "没有符合条件的邮件" }).waitFor({ timeout: 5000 });
  assert(!(await p.locator("[data-period-any]").count()), "有搜索词时不应给只放开时间的按钮");
  await clearAll.click();
  await shows(await expect({}), "清除时段");

  at("命令面板里的时段");
  const palette = p.locator("[data-command-palette]");
  // 在命令面板里搜一个说法，点它对应的命令；返回点之前面板上写的开关状态
  const runCommand = async (text, id) => {
    await p.keyboard.press("ControlOrMeta+k");
    await palette.waitFor();
    await palette.getByRole("combobox", { name: "搜索命令、邮箱、别名或分组" }).fill(text);
    const option = palette.locator('[data-command="' + id + '"]');
    await option.waitFor();
    const state = await option.getAttribute("data-command-state");
    await option.click();
    await palette.waitFor({ state: "detached" });
    return state;
  };
  assert(await runCommand("最近一小时", "filterLast1h") === "off", "没按时段筛选时面板里应显示没开");
  await until(async () => await periodButton.innerText() === "最近 1 小时", "执行后按最近 1 小时筛选");
  assert(await runCommand("一周", "filterLast7d") === "off", "换一个时段之前，最近 7 天应显示没开");
  await until(async () => await periodButton.innerText() === "最近 7 天", "执行后换成最近 7 天");
  assert(await runCommand("一周", "filterLast7d") === "on", "正在按最近 7 天筛选时面板里应显示开着");
  await until(async () => await periodButton.innerText() === "时间" && !(await periodClear.count()), "再执行一次就不按时间筛选");
  await shows(await expect({}), "收尾");

  at("只看这个发件人");
  // 剪贴板换成记录，不碰系统剪贴板
  await p.evaluate(() => {
    window.__copied = [];
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (text) => { window.__copied.push(text); } } });
  });
  const fromChip = p.locator("[data-mail-from]");
  const menu = p.getByRole("menu");
  const rightClick = async id => {
    await menu.waitFor({ state: "hidden" });
    await p.locator('button[data-mail-id="' + id + '"]').click({ button: "right" });
    await menu.waitFor();
  };
  const NEWS = "news@example.invalid";
  const all = await expect({});
  const newsRow = all.items.find(row => row.sender === "示例通讯 <news@example.invalid>");
  assert(newsRow, "第一页要有一封示例通讯");
  await rightClick(newsRow.id);
  assert((await menu.getByRole("group", { name: "发件人" }).innerText()).includes("发件人 · " + NEWS), "菜单里写明发件地址");
  await menu.getByRole("menuitem", { name: "复制发件地址", exact: true }).click();
  await until(() => p.evaluate(address => window.__copied.at(-1) === address, NEWS), "复制发件地址");
  await p.locator("[data-sonner-toast]").filter({ hasText: "已复制发件地址 " + NEWS }).first().waitFor();
  await quiet();
  // 只用键盘：焦点放在这一行、回车打开，Shift+F10 打开菜单，选「只看」按回车。列表按新条件整个重建以后，
  // 焦点回到正在读的这一行，方向键接着走（鼠标从菜单里点的情形见下面「再设一次」）
  const mailFocus = () => p.evaluate(() => Number(document.activeElement?.getAttribute("data-mail-id") ?? NaN));
  await p.locator('button[data-mail-id="' + newsRow.id + '"]').focus();
  await p.keyboard.press("Enter");
  await until(async () => await p.locator('button[data-mail-id="' + newsRow.id + '"]').getAttribute("aria-pressed") === "true", "回车打开这封");
  await p.keyboard.press("Shift+F10");
  await menu.waitFor();
  await menu.getByRole("menuitem", { name: "只看这个发件人的邮件", exact: true }).focus();
  await p.keyboard.press("Enter");
  const byFrom = await expect({ from: NEWS });
  await shows(byFrom, "只看这个发件人");
  await until(async () => await mailFocus() === newsRow.id, "列表重建以后焦点回到正在读的这一行");
  const newsAt = byFrom.items.findIndex(row => row.id === newsRow.id);
  assert(newsAt >= 0 && newsAt + 1 < byFrom.items.length, "正在读的这封在结果第一页、后面还有一封");
  await p.keyboard.press("ArrowDown");
  await until(async () => await mailFocus() === byFrom.items[newsAt + 1].id, "方向键接着往下走");
  assert(byFrom.total > 0 && byFrom.total < all.total && byFrom.items.every(row => row.sender.endsWith("<" + NEWS + ">")), "结果应都是这个发件地址发来的");
  assert(await fromChip.textContent() === "发件人：" + NEWS, "条件上写明发件地址：" + await fromChip.textContent());
  assert((await fromChip.getAttribute("title")).includes(NEWS) && await fromChip.locator("bdi").getAttribute("dir") === "ltr", "鼠标停留看完整地址，地址隔开方向");
  assert(await clearAll.count() === 1, "有发件人条件时可以清除筛选");
  // 和别的条件叠加
  await chip("未读").click();
  await shows(await expect({ from: NEWS, unread: true }), "发件人加未读");
  await chip("未读").click();
  await shows(byFrom, "去掉未读");
  // 换到单个邮箱：条件留着
  await p.locator('[data-account-id="' + first.id + '"]').click();
  const firstFrom = await expect({ from: NEWS }, { kind: "accounts", ids: [first.id] });
  await shows(firstFrom, "换到单个邮箱");
  assert(await fromChip.count() === 1, "换邮箱时发件人条件应留着");
  // 只认发件地址：这个邮箱里名字冒充 news@、真实地址是别处的那封不算（示例数据里每个邮箱最早的一封）
  const firstEvery = [...(await expect({}, { kind: "accounts", ids: [first.id] })).items, ...(await expect({}, { kind: "accounts", ids: [first.id] }, 50)).items];
  const impostor = firstEvery.find(row => row.sender.startsWith(NEWS + " <"));
  assert(impostor, "示例数据里要有一封名字冒充 news@ 的邮件");
  assert(firstFrom.total === firstEvery.filter(row => row.sender.endsWith("<" + NEWS + ">")).length, "只看 news@ 时应正好是发件地址是它的那些：" + firstFrom.total);
  assert(!firstFrom.items.some(row => row.id === impostor.id) && firstFrom.total <= 50, "名字冒充的那封不应混进来");
  // 叉号：恢复这个邮箱的全部邮件，焦点回到搜索框
  await p.locator("[data-mail-from-clear]").click();
  const firstAll = await expect({}, { kind: "accounts", ids: [first.id] });
  await shows(firstAll, "点叉号");
  assert(!(await fromChip.count()) && await box.evaluate(el => el === document.activeElement), "点叉号以后条件消失、焦点回到搜索框");
  // 再设一次，用「清除筛选」也能清掉
  await rightClick(newsRow.id);
  await menu.getByRole("menuitem", { name: "只看这个发件人的邮件", exact: true }).click();
  await shows(firstFrom, "再设一次");
  await clearAll.click();
  await shows(firstAll, "清除筛选");
  assert(!(await fromChip.count()), "清除筛选以后发件人条件也没了");

  at("已发送里没有「只看」");
  await p.getByRole("group", { name: "邮件文件夹" }).getByRole("button", { name: "已发送", exact: true }).click();
  const sentFrom = await p.evaluate(async () => (await (await import("/src/ipc/index.ts")).api.receiveStatus())?.id ?? null);
  await p.getByRole("button", { name: "获取已发送", exact: true }).click();
  await until(() => p.evaluate(async old => { const job = await (await import("/src/ipc/index.ts")).api.receiveStatus(); return !!job && job.id !== old && !job.running; }, sentFrom), "收取已发送");
  const sentRow = p.locator("button[data-mail-id]").first();
  await sentRow.waitFor();
  await rightClick(Number(await sentRow.getAttribute("data-mail-id")));
  assert(await menu.getByRole("menuitem", { name: "复制发件地址", exact: true }).count() === 1, "已发送里照样可以复制发件地址");
  assert(await menu.getByRole("menuitem", { name: "只看这个发件人的邮件", exact: true }).count() === 0, "已发送里不应有「只看」");
  await p.keyboard.press("Escape");
  await menu.waitFor({ state: "hidden" });
  await sentRow.click();
  await p.locator("article [data-sender-copy]").waitFor();
  assert(await p.locator("article [data-sender-only]").count() === 0, "已发送的邮件在阅读窗格里只给复制");
  await p.getByRole("group", { name: "邮件文件夹" }).getByRole("button", { name: "全部邮件", exact: true }).click();
  await shows(firstAll, "回到全部邮件");

  at("纯地址的发件人");
  // 示例数据里每个邮箱最早的三封发件人是带大写的纯地址，在第 2 页
  await p.getByRole("button", { name: "下一页邮件", exact: true }).click();
  const secondPage = await expect({}, { kind: "accounts", ids: [first.id] }, 50);
  await shows({ total: firstAll.total, items: secondPage.items }, "单个邮箱第 2 页");
  const alerts = secondPage.items.find(row => row.sender === "Alerts@Example.invalid");
  assert(alerts, "第 2 页要有纯地址发件人的邮件");
  await p.locator('button[data-mail-id="' + alerts.id + '"]').click();
  const only = p.locator("article [data-sender-only]");
  await only.waitFor();
  assert(await only.getAttribute("aria-disabled") === null, "纯地址发件人的「只看」应可用");
  assert(await only.getAttribute("title") === "只看 alerts@example.invalid 发来的邮件（和现有的搜索与筛选同时生效）", "说明里写的是小写的地址：" + await only.getAttribute("title"));
  await only.click();
  const alertsOnly = await expect({ from: "alerts@example.invalid" }, { kind: "accounts", ids: [first.id] });
  await shows(alertsOnly, "只看纯地址发件人");
  assert(alertsOnly.total === 3 && alertsOnly.items.some(row => row.id === impostor.id), "每个邮箱有三封发件地址是 alerts@ 的邮件，名字冒充 news@ 的那封也算：" + alertsOnly.total);
  assert(await fromChip.textContent() === "发件人：alerts@example.invalid", "条件上写小写的地址");
  assert(await p.locator('button[data-mail-id="' + alerts.id + '"]').getAttribute("aria-pressed") === "true", "点「只看」以后正在读的这封照旧开着");
  await p.locator("article [data-sender-copy]").click();
  await until(() => p.evaluate(() => window.__copied.at(-1) === "alerts@example.invalid"), "阅读窗格里复制发件地址");
  await clearAll.click();
  await shows(firstAll, "清除");

  at("只有名字和冒充写法");
  // 照 mail-time 的写法改列表里的发件人：第一行只有名字，第二行是冒充写法；同时记下列表查询用的发件人条件
  await p.evaluate(async () => {
    const { api } = await import("/src/ipc/index.ts");
    window.__senderReal = window.__realMailList ?? api.mailList;
    window.__fromQueries = [];
    api.mailList = async (...args) => {
      window.__fromQueries.push(args[5]?.from ?? null);
      const result = await window.__senderReal(...args);
      const fake = ["只有名字的发件人", "service@bank.example <notice@phish.example.net>"];
      return { ...result, items: result.items.map((row, n) => n < fake.length ? { ...row, sender: fake[n] } : row) };
    };
  });
  await chip("未读").click();
  await chip("未读").click();
  await until(async () => await p.locator("li[data-mail-row]").first().locator("[data-mail-sender]").innerText() === "只有名字的发件人", "改过的发件人显示出来");
  const [nameOnly, spoofed] = await p.locator("button[data-mail-id]").evaluateAll(els => els.slice(0, 2).map(el => Number(el.dataset.mailId)));
  await rightClick(nameOnly);
  for (const name of ["复制发件地址", "只看这个发件人的邮件"]) {
    assert(await menu.getByRole("menuitem", { name, exact: true }).getAttribute("aria-disabled") === "true", "只有名字时「" + name + "」不可点");
  }
  assert((await menu.locator("[data-sender-note]").innerText()).includes("没有可用的地址"), "菜单里说明为什么不能用");
  await p.keyboard.press("Escape");
  await menu.waitFor({ state: "hidden" });
  await p.locator('button[data-mail-id="' + nameOnly + '"]').click();
  await p.locator("article [data-sender-copy]").waitFor();
  for (const sel of ["[data-sender-copy]", "[data-sender-only]"]) {
    const control = p.locator("article " + sel);
    assert(await control.getAttribute("aria-disabled") === "true" && (await control.getAttribute("title")).includes("没有可用的地址"), sel + " 应不可用并说明原因");
  }
  const copiedBefore = await p.evaluate(() => window.__copied.length);
  // aria-disabled 的按钮 Playwright 不让点，强制点一下
  await p.locator("article [data-sender-copy]").click({ force: true });
  await p.waitForTimeout(200);
  assert(await p.evaluate(() => window.__copied.length) === copiedBefore, "不可用时点了也不复制");
  // 冒充写法：只看的是尖括号里的真实地址
  await rightClick(spoofed);
  assert((await menu.getByRole("group", { name: "发件人" }).innerText()).includes("notice@phish.example.net"), "菜单里写的是真实地址");
  await menu.getByRole("menuitem", { name: "只看这个发件人的邮件", exact: true }).click();
  await until(async () => await fromChip.count() === 1 && await fromChip.textContent() === "发件人：notice@phish.example.net", "冒充写法用真实地址筛选");
  await until(() => p.evaluate(() => window.__fromQueries.at(-1) === "notice@phish.example.net"), "列表按真实地址查询");
  await p.evaluate(async () => {
    const { api } = await import("/src/ipc/index.ts");
    api.mailList = window.__senderReal;
  });
  await clearAll.click();
  await shows(firstAll, "收尾");
  results.fromNews = byFrom.total;

  } catch (error) {
    throw Error("阶段「" + stage + "」失败：" + error.message);
  }
  return results;
}
