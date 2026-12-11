// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号，改的密码只是模拟数据里的示例值。
// 覆盖每个邮箱的上次收取结果：收取成功后悬停提示里有上次成功收取和上次检测的时间，没有出错横幅；
// 密码账号收取时确认凭据失效（登录被拒）：状态灯变成需要重新授权，列表里的邮件还在，列表上方的横幅写明原因，
// 有「修改密码」和「重新检测通道」，可以收起、展开；用键盘点「重新检测通道」以后检测期间横幅整个收起（不改口说收取失败），
// 焦点交给邮件列表；点「修改密码」打开编辑窗、焦点直接在密码框里，改完保存后检测通过，
// 状态回到可用、横幅消失、「上次检测」更新、焦点没有掉到页面最外层；网络之类的普通失败不改状态灯，行内多一个收取失败的小标记，
// 横幅标题是「最近一次收取失败」并带原因，悬停提示里有失败原因，上次成功收取的时刻不变；重新检测通过或再收成功一次都会清掉；
// 等验证码的收取成功了（验证码还没到）同样清掉，不用等这次等待结束；
// 微软账号收取被拒（403）只记原因，确认刷新令牌失效才改成需要重新授权，横幅里是「重新登录」而没有「修改密码」；
// 未检测的账号收取失败、又没有邮件时，横幅只写原因，「检测通道」只有账号状态页那一个，用键盘点了以后焦点交给邮件列表；
// 本来就需要重新授权、没有缓存邮件的密码账号，中栏账号状态页给「修改密码」和新的提示，不再重复显示横幅；
// 从那里用键盘打开编辑窗再取消，焦点回到「修改密码」。
// 地址参数（脚本会自己带上刷新页面）：?count=42&fail=0&receiveMs=150&probeMs=1200（检测放慢，好看清检测期间的样子）
// 启动 pnpm dev 后，在项目根目录运行：
//   npx --package @playwright/cli playwright-cli -s=receive-result open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=receive-result run-code --filename=tests/browser/receive-result.playwright.js
//   npx --package @playwright/cli playwright-cli -s=receive-result close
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
    return [...useUi.getState().selectedIds];
  }, [method ?? null, args]);
  const control = (method, arg) => p.evaluate(async ([method, arg]) => {
    const { mockReceiveControl } = await import("/src/ipc/mockReceive.ts");
    mockReceiveControl[method](arg);
  }, [method, arg ?? null]);
  const watchControl = (method, arg) => p.evaluate(async ([method, arg]) => {
    const { mockWatchControl } = await import("/src/ipc/mockWatch.ts");
    mockWatchControl[method](arg);
  }, [method, arg ?? null]);
  /** 焦点在哪：邮件列表、页面最外层，或者元素的标签和名字 */
  const focused = () => p.evaluate(() => {
    const el = document.activeElement;
    if (!el || el === document.body) return "body";
    if (el.hasAttribute("data-mail-list")) return "mail-list";
    return el.tagName + ":" + (el.getAttribute("aria-label") || el.textContent || "").trim();
  });
  // 反复查到条件成立为止。这里的 waitForFunction 不等异步的判断函数出结果，所以自己轮询
  const until = async (check, what, timeout = 15000) => {
    for (const end = Date.now() + timeout; ;) {
      const value = await check();
      if (value) return value;
      assert(Date.now() < end, "等待超时：" + what);
      await p.waitForTimeout(120);
    }
  };
  const status = () => call("receiveStatus");
  const accountOf = async id => (await call("accountList")).find(a => a.id === id);
  const row = id => p.locator('[role=option][data-account-id="' + id + '"]');
  // 状态灯：可用是实心的 bg-ok，需要重新授权是 border-warn 的空心环
  const dotClass = async id => await row(id).locator('span[aria-hidden="true"]').first().locator("span").first().getAttribute("class") ?? "";
  const banner = p.locator("[data-account-issue]");
  const mails = p.locator("li[data-mail-row]");
  // 和界面同一种写法的时间
  const stamp = at => p.evaluate(at => new Intl.DateTimeFormat("zh-CN", { dateStyle: "medium", timeStyle: "short" }).format(new Date(at)), at);
  // 鼠标挪开：提示离开触发区以后还要再动一下才会关（中间有一块通往提示的缓冲区），所以分几步挪、到了再动一下
  const away = async () => {
    const size = p.viewportSize() ?? { width: 1280, height: 800 };
    await p.mouse.move(size.width - 8, size.height - 8, { steps: 4 });
    await p.mouse.move(size.width - 4, size.height - 4);
    await until(async () => await p.locator("[data-account-tooltip]").count() === 0, "悬停提示关掉");
  };
  /** 悬停这一行，读出提示的文字 */
  const tooltipOf = async id => {
    await away();
    await row(id).hover();
    const tip = p.locator("[data-account-tooltip]");
    await tip.waitFor();
    const text = await tip.innerText();
    await away();
    return text;
  };
  /** 只看这一个邮箱，点「收取邮件」收一次，等收完、界面上的账号也刷新了 */
  const receive = async id => {
    const before = (await accountOf(id)).lastReceiveAt;
    const old = (await status())?.id ?? null;
    await p.getByRole("button", { name: "收取邮件", exact: true }).click();
    await until(async () => { const job = await status(); return job && job.id !== old && !job.running; }, "收取结束");
    const after = await until(async () => { const a = await accountOf(id); return a.lastReceiveAt !== before ? a : null; }, "收取结果记到账号上");
    return after;
  };
  const select = async id => {
    await ui("revealAccounts", [id]);
    await until(async () => (await ui()).join() === String(id), "选中邮箱");
    await row(id).waitFor();
  };
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("准备：挑出几个邮箱");
  await p.goto(origin + "/?count=42&fail=0&receiveMs=150&probeMs=1200");
  await guard();
  await p.locator("[role=option][data-account-id]").first().waitFor();
  await control("reset");
  const accounts = await call("accountList");
  const fine = a => a.state === "ok" && !a.probing;
  const imap = accounts.find(a => a.provider === "imap" && fine(a));
  const ms = accounts.find(a => a.provider === "microsoft" && fine(a));
  const other = accounts.find(a => fine(a) && a !== imap && a !== ms);
  const lost = accounts.find(a => a.provider === "imap" && a.state === "auth_required" && !a.probing);
  const unprobed = accounts.find(a => a.provider === "imap" && a.state === "new" && !a.probing);
  assert(imap && ms && other && lost && unprobed, "模拟数据里要有可用的密码账号、微软账号、需要重新授权的密码账号，以及未检测的密码账号");
  assert(accounts.every(a => a.lastReceiveAt === null && a.lastReceiveError === null), "还没收过");
  assert(imap.lastProbeAt !== null && accounts.filter(a => a.state === "new").every(a => a.lastProbeAt === null), "检测过的才有上次检测");

  at("收取成功：没有横幅，悬停提示里有上次成功收取和上次检测");
  await select(imap.id);
  let now = await receive(imap.id);
  assert(now.lastReceiveOkAt === now.lastReceiveAt && now.lastReceiveError === null && now.state === "ok", "成功写三项");
  await mails.first().waitFor();
  assert(await banner.count() === 0, "收取成功没有横幅");
  let tip = await tooltipOf(imap.id);
  assert(tip.includes("上次成功收取：" + await stamp(now.lastReceiveOkAt)), "提示里有上次成功收取的时间：" + tip);
  assert(tip.includes("上次检测：" + await stamp(now.lastProbeAt)), "提示里有上次检测的时间：" + tip);
  assert(!tip.includes("还没有"), "两项都有时间");

  at("密码账号登录被拒：改成需要重新授权，横幅写明原因和处理按钮");
  const rejected = "登录被拒绝：请检查登录名、密码或邮箱授权码";
  await control("failWith", { [imap.id]: { code: "auth", message: rejected, revoked: true } });
  now = await receive(imap.id);
  assert(now.state === "auth_required" && now.lastError === rejected && now.lastReceiveError === rejected, "确认凭据失效时改状态并同步原因");
  assert(now.lastReceiveOkAt < now.lastReceiveAt, "上次成功收取的时刻保留");
  await until(async () => (await dotClass(imap.id)).includes("border-warn"), "侧栏的状态灯变成需要重新授权");
  await until(async () => await banner.getAttribute("data-account-issue") === "state", "横幅出现");
  assert(await mails.count() > 0, "列表里的邮件还在");
  assert((await banner.innerText()).includes("需要重新授权"), "横幅标题按状态");
  assert(await banner.locator("[data-account-issue-reason]").innerText() === rejected, "横幅写明原因");
  assert(await banner.locator("[data-account-issue-receive]").count() === 0, "收取原因和状态原因一样时不重复");
  assert(await row(imap.id).locator("[data-receive-failed]").count() === 0, "状态灯已经说明了同一个原因，侧栏不再加收取失败的小标记");
  assert((await banner.innerText()).includes("修改密码」更新即可"), "密码账号有改密码的提示");
  assert(await banner.getByRole("button", { name: "修改密码" }).isVisible(), "有修改密码");
  assert(await banner.getByRole("button", { name: "重新检测通道" }).isVisible(), "有重新检测通道");
  const toggle = banner.locator("[data-account-issue-toggle]");
  assert(await toggle.getAttribute("aria-expanded") === "true", "默认展开");
  await toggle.click();
  assert(await toggle.getAttribute("aria-expanded") === "false", "收起");
  assert(!await banner.locator("[data-account-issue-reason]").isVisible(), "收起后原因看不到");
  await toggle.click();
  assert(await toggle.getAttribute("aria-expanded") === "true" && await banner.locator("[data-account-issue-reason]").isVisible(), "再展开");
  results.revoked = { state: now.state, reason: rejected };

  at("用键盘点重新检测通道：检测期间横幅整个收起，不改口说收取失败，焦点交给邮件列表");
  const reprobeButton = banner.getByRole("button", { name: "重新检测通道" });
  await reprobeButton.focus();
  await p.keyboard.press("Enter");
  await until(async () => (await accountOf(imap.id)).probing && await banner.count() === 0, "检测期间横幅收起");
  assert(await focused() === "mail-list", "焦点交给邮件列表：" + await focused());
  // 一直看到检测结束：期间不出现「最近一次收取失败」
  await until(async () => {
    if (await banner.count() > 0) throw Error("检测期间不该出横幅：" + await banner.getAttribute("data-account-issue"));
    return !(await accountOf(imap.id)).probing;
  }, "检测结束");
  await until(async () => (await accountOf(imap.id)).state === "ok", "检测通过");
  // 再收一次，又被拒：回到需要重新授权，接着验修改密码
  now = await receive(imap.id);
  assert(now.state === "auth_required" && now.lastError === rejected, "再次确认凭据失效");
  await until(async () => await banner.getAttribute("data-account-issue") === "state", "横幅再出现");

  at("点修改密码：焦点直接在密码框，保存后检测通过、横幅消失");
  const probedBefore = now.lastProbeAt;
  await banner.getByRole("button", { name: "修改密码" }).click();
  const dialog = p.getByRole("dialog");
  await dialog.waitFor();
  const password = dialog.getByLabel("密码", { exact: true });
  await password.waitFor();
  await until(() => password.evaluate(el => el === document.activeElement), "焦点在密码框");
  assert(await password.evaluate(el => el.selectionStart === 0 && el.selectionEnd === el.value.length), "原值整个选中，直接输入就替换");
  await password.fill("Example-New-Pw-1");
  await dialog.getByRole("button", { name: "保存", exact: true }).click();
  await dialog.waitFor({ state: "hidden" });
  now = await until(async () => { const a = await accountOf(imap.id); return a.state === "ok" && !a.probing && a.lastProbeAt !== probedBefore ? a : null; }, "检测通过");
  assert(now.lastProbeAt > now.lastReceiveAt && now.lastReceiveError === rejected, "收取记录不清，检测更晚");
  await until(async () => await banner.count() === 0, "横幅消失");
  assert(await focused() !== "body", "保存以后按钮收起，焦点没有掉到页面最外层");
  await until(async () => (await dotClass(imap.id)).includes("bg-ok"), "状态灯回到可用");
  assert(await row(imap.id).locator("[data-receive-failed]").count() === 0, "检测通过以后不算收取失败");
  tip = await tooltipOf(imap.id);
  assert(tip.includes("上次检测：" + await stamp(now.lastProbeAt)), "上次检测更新：" + tip);
  assert(!tip.includes("最近一次收取失败"), "提示里不再说收取失败");

  at("普通失败：状态灯不变，行内标记、横幅和提示说明原因");
  await control("reset");
  await select(other.id);
  now = await receive(other.id);
  const okAt = now.lastReceiveOkAt;
  assert(okAt !== null && now.state === "ok", "先成功收一次");
  await mails.first().waitFor();
  const timeout = "连接 imap.example.com:993 超时";
  await control("failWith", { [other.id]: { code: "network", message: timeout } });
  now = await receive(other.id);
  assert(now.state === "ok" && now.lastError === null && now.lastReceiveError === timeout && now.lastReceiveOkAt === okAt, "只记原因，状态和上次成功收取不变");
  await until(async () => await row(other.id).locator("[data-receive-failed]").count() === 1, "行内出现收取失败的标记");
  assert(await row(other.id).locator("[data-receive-failed]").getAttribute("aria-label") === "最近一次收取失败", "标记读得出来");
  assert((await dotClass(other.id)).includes("bg-ok"), "状态灯仍是可用");
  await until(async () => await banner.getAttribute("data-account-issue") === "receive", "收取类横幅");
  assert((await banner.locator("[data-account-issue-toggle]").innerText()).startsWith("最近一次收取失败（" + await stamp(now.lastReceiveAt) + "）"), "横幅标题带时间");
  assert(await banner.locator("[data-account-issue-reason]").innerText() === timeout, "横幅写明原因");
  assert(await banner.getByRole("button", { name: "修改密码" }).count() === 0, "普通失败不叫人改密码");
  tip = await tooltipOf(other.id);
  assert(tip.includes("最近一次收取失败：" + timeout), "提示里有失败原因：" + tip);
  assert(tip.includes("上次成功收取：" + await stamp(okAt)), "提示里上次成功收取不变");

  at("重新检测通过以后标记和横幅都消失；再失败、再收成功一次同样清掉");
  const reprobedFrom = (await accountOf(other.id)).lastProbeAt;
  await banner.getByRole("button", { name: "重新检测通道" }).click();
  // 检测期间横幅和标记都先收起；要等检测真的结束，再看结论
  await until(async () => { const a = await accountOf(other.id); return !a.probing && a.lastProbeAt !== reprobedFrom; }, "检测结束");
  await until(async () => await banner.count() === 0, "检测通过后横幅消失");
  await until(async () => await row(other.id).locator("[data-receive-failed]").count() === 0, "检测通过后标记消失");
  await receive(other.id);
  await until(async () => await banner.getAttribute("data-account-issue") === "receive", "再失败一次，横幅又出现");
  await control("reset");
  now = await receive(other.id);
  assert(now.lastReceiveError === null && now.lastReceiveOkAt === now.lastReceiveAt, "收取成功清掉原因");
  await until(async () => await banner.count() === 0 && await row(other.id).locator("[data-receive-failed]").count() === 0, "收取成功后横幅和标记都消失");

  at("等验证码的收取成功、验证码还没到：横幅和标记也跟着消失，不用等这次等待结束");
  await control("failWith", { [other.id]: { code: "network", message: timeout } });
  await receive(other.id);
  await until(async () => await banner.getAttribute("data-account-issue") === "receive" && await row(other.id).locator("[data-receive-failed]").count() === 1, "先失败一次");
  await control("reset");
  await watchControl("reset");
  await watchControl("arriveAfter", 0);
  // 只等寄给一个没用过的地址的：已经收下来的验证码邮件不会被当成等到了，这次等待一直在跑
  const watch = await call("mailWatchStart", [other.id], 60, "watch-check@example.net", []);
  await until(async () => await banner.count() === 0 && await row(other.id).locator("[data-receive-failed]").count() === 0, "等待中收取成功，横幅和标记消失");
  assert((await call("mailWatchStatus"))?.id === watch.id, "还在等：是等的过程中刷新的，不是等完才兜底");
  now = await accountOf(other.id);
  assert(now.lastReceiveError === null && now.lastReceiveOkAt === now.lastReceiveAt, "等验证码的收取记到账号上");
  await call("mailWatchCancel", watch.id);
  await until(async () => await call("mailWatchStatus") === null, "取消等待");
  await watchControl("reset");

  at("微软账号：403 只记原因，确认令牌失效才要重新登录");
  await select(ms.id);
  await receive(ms.id);
  await mails.first().waitFor();
  const denied = "Graph 收信授权无效或缺少读取权限（403）";
  await control("failWith", { [ms.id]: { code: "auth", message: denied } });
  now = await receive(ms.id);
  assert(now.state === "ok" && now.lastReceiveError === denied, "缺权限不等于凭据失效，状态不变");
  await until(async () => await banner.getAttribute("data-account-issue") === "receive", "收取类横幅");
  const expired = "令牌已失效，需要重新授权";
  await control("failWith", { [ms.id]: { code: "auth", message: expired, revoked: true } });
  now = await receive(ms.id);
  assert(now.state === "auth_required" && now.lastError === expired, "确认令牌失效后改成需要重新授权");
  await until(async () => await banner.getAttribute("data-account-issue") === "state", "状态类横幅");
  assert(await banner.getByRole("button", { name: "重新登录" }).isVisible(), "微软账号给重新登录");
  assert(await banner.getByRole("button", { name: "修改密码" }).count() === 0, "微软账号没有修改密码");
  assert(!(await banner.innerText()).includes("修改密码」更新即可"), "微软账号没有改密码的提示");

  at("未检测的账号收取失败、没有邮件：横幅只写原因，检测通道只有状态页那一个");
  await select(unprobed.id);
  await p.getByRole("heading", { name: "还没有检测通道" }).waitFor();
  const probeButtons = p.getByRole("button", { name: "检测通道", exact: true });
  assert(await probeButtons.count() === 1, "收取前只有状态页的检测通道");
  await control("failWith", { [unprobed.id]: { code: "network", message: timeout } });
  now = await receive(unprobed.id);
  assert(now.state === "new" && now.lastReceiveError === timeout, "普通失败不改未检测");
  await until(async () => await banner.getAttribute("data-account-issue") === "receive", "收取类横幅");
  assert(await banner.locator("[data-account-issue-reason]").innerText() === timeout, "横幅写明原因");
  assert(await banner.locator("[data-account-actions]").count() === 0, "横幅不再给处理按钮");
  assert(await probeButtons.count() === 1, "检测通道只有一个");
  await probeButtons.focus();
  await p.keyboard.press("Enter");
  await p.getByRole("heading", { name: "正在检测通道…" }).waitFor();
  await until(async () => await focused() === "mail-list", "状态页的按钮收起以后焦点交给邮件列表");
  await until(async () => { const a = await accountOf(unprobed.id); return a.state === "ok" && !a.probing; }, "检测通过");
  await until(async () => await banner.count() === 0, "检测通过以后横幅消失");
  await control("reset");

  at("本来就需要重新授权、没有邮件的密码账号：账号状态页给修改密码，不重复显示横幅");
  await control("reset");
  await select(lost.id);
  const state = p.getByRole("heading", { name: "需要重新授权" });
  await state.waitFor();
  assert(await p.getByRole("button", { name: "修改密码" }).count() === 1, "账号状态页有修改密码");
  assert(await p.getByText("点「修改密码」更新即可，不用删除账号", { exact: false }).isVisible(), "新的提示文字");
  assert(await p.getByText("上次成功收取", { exact: true }).isVisible(), "账号信息里有上次成功收取");
  assert(await banner.count() === 0, "状态页已经写了，不再重复横幅");
  results.lost = lost.id;

  at("从状态页用键盘打开编辑窗再取消：焦点回到修改密码");
  const editButton = p.getByRole("button", { name: "修改密码" });
  await editButton.focus();
  await p.keyboard.press("Enter");
  const editor = p.getByRole("dialog");
  await editor.waitFor();
  const field = editor.getByLabel("密码", { exact: true });
  await field.waitFor();
  await until(() => field.evaluate(el => el === document.activeElement), "焦点在密码框");
  await p.keyboard.press("Escape");
  await editor.waitFor({ state: "hidden" });
  await until(() => editButton.evaluate(el => el === document.activeElement), "焦点回到修改密码：" + await focused());

  await control("reset");
  return { ok: true, ...results };
  } catch (error) {
    throw Error("【" + stage + "】" + (error && error.message ? error.message : error));
  }
}
