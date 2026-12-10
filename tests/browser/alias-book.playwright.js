// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号。
// 覆盖：别名簿的分块还在加载时按键不落到邮件列表上；从「更多」打开别名簿；邮箱多时"发现的地址"要点一下才统计全部邮箱；
// "发现的地址"列出转发地址并给出次数，同时收到的人不出现，加号地址默认隐藏、打开开关后标明已归邮箱本身；
// 被搜索词或类型挡掉时说"没有符合条件的地址"、不提示去收取；按钮的可访问名称带着地址；
// 「整域登记」按钮登记 *@域名，地址随即算作已被认出；「查看邮件」打开收信邮箱并按这个地址筛选；
// 忽略、显示已忽略的、恢复，关掉重开仍记得；一键登记、编辑备注；整个域名和苹果隐藏地址的登记（类型自动猜、苹果说明只出现一次）；
// 公共域名、邮箱本身、别的登录账号、登记到别的邮箱、类型和地址不符的报错（显示后端的原因）；
// 按类型、按邮箱、按备注筛选；编辑时换收信邮箱（加号地址不能单独换走、本体换走时加号地址跟着走）；
// 登记、编辑、保存、移除、忽略、一键登记以后焦点落在该去的地方；
// 整域登记后列表里每一行都标出寄给哪个地址、下拉选项带备注；移除别名后选项减少；
// 命令面板的「别名」一节和加号地址的跳转、「打开别名簿」命令；添加账号时输入别名的提示和「打开别名簿」；
// 添加账号页输入苹果隐私转发地址后「关联并打开收件邮箱」；转发规则「从别名簿添加」；
// 邮局服务器管理里的苹果那一项打开后按苹果类型筛选；没有收信邮箱时登记表单的说明和「添加邮箱」；读取别名簿、统计收件地址失败时的提示和重试。
// 启动 pnpm dev 后，在项目根目录运行（脚本会自己带上参数刷新页面，从空的模拟数据开始）：
//   npx --package @playwright/cli playwright-cli -s=alias-book open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=alias-book run-code --filename=tests/browser/alias-book.playwright.js
//   npx --package @playwright/cli playwright-cli -s=alias-book close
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
  // 反复查到条件成立为止。waitForFunction 不等异步的判断函数出结果，所以自己轮询
  const until = async (check, what, timeout = 15000) => {
    for (const end = Date.now() + timeout; ;) {
      const value = await check();
      if (value) return value;
      assert(Date.now() < end, "等待超时：" + what);
      await p.waitForTimeout(120);
    }
  };
  const fetchButton = p.getByRole("button", { name: "收取邮件", exact: true });
  const filter = p.getByRole("combobox", { name: "收件地址", exact: true });
  const rows = p.locator("li[data-mail-row]");
  const marks = p.locator("li[data-mail-row] [data-mail-alias]");
  const counted = n => p.getByText("共 " + n + " 封邮件", { exact: true }).waitFor();
  const receive = async () => {
    const before = (await call("receiveStatus"))?.id ?? null;
    await fetchButton.click();
    await until(async () => { const job = await call("receiveStatus"); return job && job.id !== before && !job.running; }, "收取结束");
    await p.getByText("收信结束", { exact: true }).waitFor();
  };
  const book = p.getByRole("dialog", { name: "别名簿" });
  const form = book.locator("[data-alias-form]");
  const savedRow = address => book.locator('li[data-alias="' + address + '"]');
  const foundRow = address => book.locator('li[data-found="' + address + '"]');
  const openBook = async () => {
    await p.getByRole("button", { name: "更多", exact: true }).click();
    await p.getByRole("menuitem", { name: "别名簿" }).click();
    await book.waitFor();
  };
  const closeBook = async () => {
    await p.keyboard.press("Escape");
    await book.waitFor({ state: "detached" });
  };
  // 邮箱多时不限邮箱要点一下才统计；同一个窗口里点过一次就记住
  const toFound = async () => {
    await book.getByRole("tab", { name: "发现的地址" }).click();
    const scanAll = book.getByRole("button", { name: "统计全部邮箱" });
    await until(async () => await scanAll.count() > 0 || await book.getByText("正在统计收件地址…").count() === 0, "发现的地址出来");
    if (await scanAll.count()) await scanAll.click();
    await until(async () => await book.getByText("正在统计收件地址…").count() === 0
      && await book.locator("[data-found-list]").or(book.getByText("没有发现还没登记的地址。", { exact: true })).or(book.locator("[data-found-hidden]")).count() > 0, "发现的地址算完");
  };
  // 焦点在哪：标签、可访问名称、所在的已登记行或发现行、是不是编辑按钮、是不是登记表单的地址框
  const focused = () => p.evaluate(() => {
    const el = document.activeElement;
    return {
      tag: el?.tagName ?? "", label: el?.getAttribute("aria-label") ?? el?.textContent?.trim() ?? "",
      alias: el?.closest("li[data-alias]")?.getAttribute("data-alias") ?? null, found: el?.closest("li[data-found]")?.getAttribute("data-found") ?? null,
      edit: !!el?.hasAttribute("data-alias-edit"), formAddress: !!el?.closest("[data-alias-form]") && el?.labels?.[0]?.textContent === "别名地址",
      type: el?.getAttribute("type") ?? "",
    };
  });
  const focusLands = (check, what) => until(async () => check(await focused()), what, 3000);
  const listed = () => book.locator("li[data-alias]").evaluateAll(els => els.map(el => el.dataset.alias));
  const register = async (address, mailbox, expectKind) => {
    await form.getByLabel("别名地址").fill(address);
    if (expectKind) assert(await form.getByLabel("类型").inputValue() === expectKind, address + " 应自动猜成 " + expectKind);
    await form.getByLabel("收信邮箱").selectOption(String(mailbox));
    await form.getByRole("button", { name: "登记", exact: true }).click();
  };
  const formError = async () => (await until(async () => {
    const error = form.locator("[data-alias-error]");
    return await error.count() ? await error.innerText() : null;
  }, "登记表单的报错")).trim();
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("挑选邮箱并收取");
  await p.goto(origin + "/?found=1&fail=0");
  await guard();
  await p.locator("[data-account-id]").first().waitFor();
  const visible = await p.locator("[data-account-id]").evaluateAll(els => els.map(el => Number(el.dataset.accountId)));
  const usable = (await call("accountList"))
    .filter(a => visible.includes(a.id) && a.state !== "error" && a.state !== "auth_required" && !/@(icloud|me|mac)\.com$/i.test(a.email))
    .map(a => ({ id: a.id, email: a.email.toLowerCase() }));
  assert(usable.length >= 2, "模拟数据里可用的邮箱不足两个");
  const [owner, other] = usable;
  const sidebar = id => p.locator('[data-account-id="' + id + '"]');
  const TEAM = "team-" + owner.id + "@forward.example.net";
  const PLUS = owner.email.replace("@", "+news@");
  const APPLE = "sample-alias9x@icloud.com";
  await sidebar(owner.id).click();

  at("别名簿还在加载时的按键");
  // 让别名簿的分块晚一点到，模拟第一次打开、还在加载的那段时间：这时按 R、? 都是给它的，不能开始收取或打开快捷键说明
  const chunk = "**/src/features/aliases/AliasBook.tsx*";
  let release = () => {};
  let requested = false;
  const gate = new Promise((resolve) => { release = resolve; });
  await p.route(chunk, async (route) => { requested = true; await gate; await route.continue().catch(() => {}); });
  const jobBefore = (await call("receiveStatus"))?.id ?? null;
  // 焦点放在页面本身：面板关掉后焦点还回这里，平时这时按 r 就是收取
  await p.evaluate(() => { if (document.activeElement instanceof HTMLElement) document.activeElement.blur(); });
  await p.keyboard.press("ControlOrMeta+k");
  const lazyPalette = p.locator("[data-command-palette]");
  await lazyPalette.waitFor();
  await lazyPalette.getByRole("combobox").fill("别名簿");
  await until(async () => await lazyPalette.locator("[role=option]").first().getAttribute("data-command") === "openAliases", "第一项是打开别名簿");
  await p.keyboard.press("Enter");
  await lazyPalette.waitFor({ state: "detached" });
  // 面板关掉后命令才执行（焦点先还回去）；等到别名簿开始加载，也就是窗口已经算开着
  await until(async () => requested, "开始加载别名簿的分块", 5000);
  await p.keyboard.press("r");
  await p.keyboard.press("Shift+Slash");
  await p.waitForTimeout(400);
  const early = await p.locator("[role=dialog]").evaluateAll(els => els.map(el => el.textContent.slice(0, 60)));
  assert(early.length === 0, "分块还没到，不该已经有窗口出来：" + early.join("、"));
  assert(((await call("receiveStatus"))?.id ?? null) === jobBefore, "别名簿还在加载时按 r 不应开始收取");
  assert(await p.locator("[data-shortcut-help]").count() === 0, "别名簿还在加载时按 ? 不应打开快捷键说明");
  release();
  await book.waitFor();
  await p.unroute(chunk);
  results.lazy = { blocked: true };
  await closeBook();
  await receive();

  at("从更多菜单打开，已登记页是空的");
  await openBook();
  await book.getByRole("tab", { name: "已登记（0）" }).waitFor();
  await book.getByText("还没有登记别名。", { exact: true }).waitFor();

  at("发现的地址");
  const teamMails = (await call("mailList", { kind: "accounts", ids: [owner.id] }, "all", 0, 50, TEAM)).total;
  assert(teamMails === 5, "示例里寄给转发地址的邮件数不对：" + teamMails);
  await book.getByRole("tab", { name: "发现的地址" }).click();
  // 示例里邮箱很多：不限邮箱时先说明，点了才统计
  await book.locator("[data-found-scope]").waitFor();
  assert(await book.locator("[data-found-list]").count() === 0, "点之前不该已经统计全部邮箱");
  await toFound();
  const team = foundRow(TEAM);
  await team.waitFor();
  assert(await team.getAttribute("data-found-account") === String(owner.id), "转发地址应出现在 owner 里");
  assert((await team.locator("[data-found-stats]").innerText()).startsWith("出现 " + teamMails + " 次 · 最近 "), "次数不对：" + await team.locator("[data-found-stats]").innerText());
  assert(await foundRow("cc@example.invalid").count() === 0, "和邮箱本身一起收到的抄送地址不应出现");
  assert(await foundRow(owner.email).count() === 0, "邮箱本身不应出现");
  assert(await foundRow(PLUS).count() === 0, "加号地址默认不显示");
  await book.getByText(/^另有 \d+ 个已被认出或已忽略的地址没有显示$/).waitFor();
  // 按钮的可访问名称带着地址，读屏时分得清是哪一行
  for (const name of ["登记 " + TEAM, "查看邮件（寄给 " + TEAM + "）", "忽略 " + TEAM]) {
    assert(await team.getByRole("button", { name, exact: true }).count() === 1, "缺少按钮 " + name);
  }
  // 被搜索词或类型挡掉：说没有符合条件的，不提示去收取
  const search = book.getByRole("searchbox", { name: "搜索地址、备注或收信邮箱" });
  await search.fill("no-such-address");
  await book.locator("[data-found-no-match]").waitFor();
  assert(await book.getByText("没有发现还没登记的地址。", { exact: true }).count() === 0, "被搜索挡掉时不该说没有发现");
  await search.fill("");
  await book.getByRole("combobox", { name: "按类型筛选" }).selectOption("domain");
  await book.locator("[data-found-no-match]").waitFor();
  await book.getByRole("combobox", { name: "按类型筛选" }).selectOption("all");
  await team.waitFor();
  await book.getByLabel("显示已被整域登记或加号认出的地址").check();
  await foundRow(PLUS).waitFor();
  assert((await foundRow(PLUS).locator("[data-found-rule]").innerText()) === "已归 " + owner.email, "加号地址应标明已归邮箱本身");
  results.found = { team: teamMails, rows: await book.locator("li[data-found]").count() };

  at("查看邮件");
  await team.getByRole("button", { name: "查看邮件" }).click();
  await book.waitFor({ state: "detached" });
  await filter.waitFor();
  assert(await filter.inputValue() === TEAM, "应已按这个地址筛选");
  await counted(teamMails);
  assert(await rows.count() === teamMails, "列表行数应等于出现次数");

  at("整域登记按钮");
  await openBook();
  await toFound();
  await team.getByRole("button", { name: "整域登记 *@forward.example.net", exact: true }).click();
  await team.waitFor({ state: "detached" });
  // 这一行没了：焦点放到别的发现行的按钮上，不掉回窗口
  await focusLands(f => (f.found !== null && f.tag === "BUTTON") || f.type === "checkbox", "整域登记后焦点留在发现页");
  await book.getByRole("tab", { name: "已登记（1）" }).click();
  const wholeSaved = savedRow("*@forward.example.net");
  await wholeSaved.waitFor();
  assert(await wholeSaved.getAttribute("data-alias-kind") === "domain", "应登记为整个域名");
  assert((await wholeSaved.locator("[data-alias-mailbox]").innerText()).includes(owner.email), "整域登记的收信邮箱应是发现它的邮箱");
  assert(await wholeSaved.getByRole("button", { name: "打开收件邮箱（*@forward.example.net）", exact: true }).count() === 1, "打开收件邮箱的按钮应带着地址");
  // 键盘移除：进入确认时焦点在取消上；一条不剩时焦点回到登记表单的地址框
  await wholeSaved.getByRole("button", { name: "移除别名 *@forward.example.net" }).press("Enter");
  await focusLands(f => f.label === "取消" && f.alias === "*@forward.example.net", "进入移除确认后焦点在取消上");
  await wholeSaved.getByRole("button", { name: "确认移除" }).click();
  await wholeSaved.waitFor({ state: "detached" });
  await focusLands(f => f.formAddress, "最后一条移除后焦点回到地址框");
  await closeBook();

  at("忽略、恢复、重开后仍记得");
  await openBook();
  await toFound();
  await team.getByRole("button", { name: "忽略 " + TEAM, exact: true }).press("Enter");
  await team.waitFor({ state: "detached" });
  await focusLands(f => (f.found !== null && f.tag === "BUTTON") || f.type === "checkbox", "忽略后焦点留在发现页");
  const showDismissed = book.getByLabel(/^显示已忽略的/);
  assert((await showDismissed.locator("xpath=..").innerText()).includes("显示已忽略的（1）"), "开关上应写着忽略了 1 个");
  await showDismissed.check();
  await team.waitFor();
  assert(await team.getAttribute("data-found-dismissed") === "true", "显示出来的应标着已忽略");
  await team.getByRole("button", { name: "恢复 " + TEAM, exact: true }).click();
  await until(async () => await team.getAttribute("data-found-dismissed") === null, "恢复以后不再标着已忽略");
  // 这一行还在：焦点回到刚才点的按钮
  await focusLands(f => f.found === TEAM && f.label === "忽略 " + TEAM, "恢复后焦点留在这一行");
  await team.getByRole("button", { name: "忽略 " + TEAM, exact: true }).click();
  await until(async () => await team.getAttribute("data-found-dismissed") === "true", "再次忽略");
  await closeBook();
  await openBook();
  await toFound();
  assert(await team.count() === 0, "重开以后忽略的地址仍然不显示");
  await book.getByLabel(/^显示已忽略的/).check();
  await team.waitFor();
  assert(await team.getAttribute("data-found-dismissed") === "true", "重开以后仍是忽略状态");

  at("一键登记并编辑备注");
  await team.getByRole("button", { name: "登记 " + TEAM, exact: true }).press("Enter");
  await team.waitFor({ state: "detached" });
  await focusLands(f => (f.found !== null && f.tag === "BUTTON") || f.type === "checkbox", "一键登记后焦点留在发现页");
  await book.getByRole("tab", { name: "已登记（1）" }).click();
  const teamSaved = savedRow(TEAM);
  await teamSaved.waitFor();
  assert(await teamSaved.getAttribute("data-alias-kind") === "other", "转发地址应登记为其他");
  assert((await teamSaved.locator("[data-alias-mailbox]").innerText()).includes(owner.email), "收信邮箱应是 owner");
  // 键盘编辑：进入编辑时焦点在类型下拉框，保存后回到编辑按钮
  await teamSaved.getByRole("button", { name: "编辑别名 " + TEAM }).press("Enter");
  await focusLands(f => f.tag === "SELECT" && f.alias === TEAM, "进入编辑后焦点在类型下拉框");
  await teamSaved.getByLabel("备注").fill("转发来的");
  await teamSaved.getByRole("button", { name: "保存", exact: true }).press("Enter");
  await until(async () => await teamSaved.locator("[data-alias-note]").count() && (await teamSaved.locator("[data-alias-note]").innerText()) === "转发来的", "备注保存");
  await focusLands(f => f.edit && f.alias === TEAM, "保存后焦点回到编辑按钮");

  at("登记整个域名和苹果隐藏地址");
  await register("*@CatchAll.example", owner.id, "domain");
  await savedRow("*@catchall.example").waitFor();
  assert(await savedRow("*@catchall.example").getAttribute("data-alias-kind") === "domain", "应登记为整个域名");
  await focusLands(f => f.formAddress, "登记以后焦点回到地址框");
  await form.getByLabel("别名地址").fill(APPLE);
  assert(await form.getByLabel("类型").inputValue() === "apple", "iCloud 地址应自动猜成苹果隐藏地址");
  await form.locator('[data-alias-hint="apple"]').waitFor();
  await form.getByLabel("收信邮箱").selectOption(String(owner.id));
  await form.getByRole("button", { name: "登记", exact: true }).click();
  await savedRow(APPLE).waitFor();
  await book.getByRole("tab", { name: "已登记（3）" }).waitFor();

  at("不能登记的几种情况");
  await register("*@gmail.com", owner.id, "domain");
  assert(await formError() === "公共邮箱的域名不能整域登记，请登记完整地址", "公共域名的报错不对");
  await register(owner.email, owner.id);
  assert(await formError() === "别名不能和收信邮箱本身相同", "邮箱本身的报错不对");
  await register(other.email, owner.id);
  assert(await formError() === "这个地址已经是登录账号，不能再登记为别名", "登录账号的报错不对");
  await register(APPLE, other.id, "apple");
  assert(await formError() === "这个地址已登记到 " + owner.email + "，要换收信邮箱请在别名簿里编辑", "登记到别的邮箱的报错不对");
  // 类型和地址对不上：不在前端拦下，显示后端说的原因
  await form.getByLabel("类型").selectOption("plus");
  await register("plain@example.com", owner.id);
  assert(await formError() === "加号别名的 @ 前面要有加号，例如 name+shop@example.com", "加号类型的报错不对");
  await form.getByLabel("类型").selectOption("apple");
  await register("x@example.com", owner.id);
  assert(await formError() === "苹果隐藏地址只能是 icloud.com 或苹果隐私转发域名下的地址", "苹果类型的报错不对");
  assert((await call("aliasList")).length === 3, "报错时不应多出别名");
  await form.getByLabel("别名地址").fill("");

  at("按类型、按邮箱、按备注筛选");
  const kindFilter = book.getByRole("combobox", { name: "按类型筛选" });
  await kindFilter.selectOption("apple");
  await until(async () => (await listed()).join() === APPLE, "按类型只剩苹果隐藏地址");
  await book.getByText("隐藏地址没有独立的收件箱或密码", { exact: false }).waitFor();
  assert(await book.getByText("隐藏地址没有独立的收件箱或密码", { exact: false }).count() === 1, "苹果的说明只该出现一次");
  await kindFilter.selectOption("all");
  const accountFilter = book.getByRole("combobox", { name: "按邮箱筛选" });
  await accountFilter.selectOption(String(other.id));
  await book.getByText("没有符合条件的别名。", { exact: true }).waitFor();
  await accountFilter.selectOption(String(owner.id));
  await until(async () => (await listed()).length === 3, "按邮箱筛选出三条");
  await accountFilter.selectOption("");
  await book.getByRole("searchbox", { name: "搜索地址、备注或收信邮箱" }).fill("转发来的");
  await until(async () => (await listed()).join() === TEAM, "按备注只剩转发地址");
  await book.getByRole("searchbox", { name: "搜索地址、备注或收信邮箱" }).fill("");

  at("编辑时换收信邮箱");
  const TEAM_PLUS = TEAM.replace("@", "+x@");
  const plusRow = savedRow(TEAM_PLUS);
  // 上面手动选过类型，表单不再按地址去猜
  await form.getByLabel("类型").selectOption("plus");
  await register(TEAM_PLUS, owner.id);
  await plusRow.waitFor();
  // 加号地址跟着本体，不能单独换到别的邮箱：报错显示在这一行，焦点回到保存按钮
  await plusRow.getByRole("button", { name: "编辑别名 " + TEAM_PLUS }).click();
  await plusRow.getByLabel("收信邮箱").selectOption(String(other.id));
  await plusRow.getByRole("button", { name: "保存", exact: true }).press("Enter");
  const rowError = await until(async () => {
    const error = plusRow.locator("[data-alias-error]");
    return await error.count() ? (await error.innerText()).trim() : null;
  }, "加号地址换邮箱的报错");
  assert(rowError === "这个加号地址本来就归 " + owner.email + " 这个邮箱，不能登记到别的邮箱", "加号地址换邮箱的报错不对：" + rowError);
  await focusLands(f => f.alias === TEAM_PLUS && f.label === "保存", "保存失败后焦点回到保存按钮");
  await plusRow.getByRole("button", { name: "取消", exact: true }).click();
  await focusLands(f => f.edit && f.alias === TEAM_PLUS, "取消后焦点回到编辑按钮");
  // 本体换到别的邮箱：加号地址一起换过去，备注不丢；再换回来
  const moveTeam = async (account) => {
    await teamSaved.getByRole("button", { name: "编辑别名 " + TEAM }).click();
    await teamSaved.getByLabel("收信邮箱").selectOption(String(account.id));
    await teamSaved.getByRole("button", { name: "保存", exact: true }).click();
    await until(async () => (await teamSaved.locator("[data-alias-mailbox]").innerText()).includes(account.email)
      && (await plusRow.locator("[data-alias-mailbox]").innerText()).includes(account.email), "本体和加号地址一起换到 " + account.email);
  };
  await moveTeam(other);
  assert((await teamSaved.locator("[data-alias-note]").innerText()) === "转发来的", "换邮箱不丢备注");
  assert((await call("aliasList")).filter(a => a.accountId === other.id).length === 2, "两条都应换到别的邮箱");
  await moveTeam(owner);
  // 移除加号地址：焦点放到下一行的编辑按钮
  await plusRow.getByRole("button", { name: "移除别名 " + TEAM_PLUS }).click();
  await plusRow.getByRole("button", { name: "确认移除" }).click();
  await plusRow.waitFor({ state: "detached" });
  await focusLands(f => f.edit && f.alias === TEAM, "移除后焦点到下一行的编辑按钮");
  results.move = { followed: true };
  await closeBook();

  at("整个域名的邮件");
  await receive();
  const domainMails = (await call("mailList", { kind: "accounts", ids: [owner.id] }, "all", 0, 50, "*@catchall.example")).total;
  assert(domainMails > 0, "收取以后应有寄到整个域名的邮件");
  await openBook();
  await savedRow("*@catchall.example").getByRole("button", { name: "打开收件邮箱" }).click();
  await book.waitFor({ state: "detached" });
  await filter.waitFor();
  assert(await filter.inputValue() === "*@catchall.example", "应按整个域名筛选：" + await filter.inputValue());
  await counted(domainMails);
  const texts = await marks.allInnerTexts();
  assert(texts.length === domainMails && texts.every(text => /^寄给 (shop|bank|news)@catchall\.example$/.test(text)), "每一行都应标出寄给哪个地址：" + texts.join("、"));
  assert(new Set(texts).size > 1, "示例里整个域名应轮流寄给不同的地址");
  const optionTexts = await filter.locator("option").allInnerTexts();
  for (const text of ["全部收件地址", "*@catchall.example（整个域名）", APPLE, TEAM + " · 转发来的"]) assert(optionTexts.includes(text), "下拉选项里缺少 " + text + "：" + optionTexts.join("、"));
  await filter.selectOption(TEAM);
  await until(async () => (await marks.allInnerTexts()).every(text => text === "寄给 " + TEAM + "（转发来的）") && await marks.count() > 0, "带备注的标记");
  results.domain = { mails: domainMails, marks: [...new Set(texts)].sort() };

  at("移除苹果别名后选项减少");
  await openBook();
  await savedRow(APPLE).getByRole("button", { name: "移除别名 " + APPLE }).press("Enter");
  await focusLands(f => f.label === "取消" && f.alias === APPLE, "进入移除确认后焦点在取消上");
  await savedRow(APPLE).getByRole("button", { name: "确认移除" }).click();
  await savedRow(APPLE).waitFor({ state: "detached" });
  await focusLands(f => f.edit && f.alias === TEAM, "移除后焦点到下一行的编辑按钮");
  await closeBook();
  await until(async () => !(await filter.locator("option").allInnerTexts()).includes(APPLE), "下拉选项里不再有移除的别名");
  assert((await filter.locator("option").count()) === optionTexts.length - 1, "下拉选项应少一项");

  at("命令面板");
  const palette = p.locator("[data-command-palette]");
  const input = palette.getByRole("combobox", { name: "搜索命令、邮箱、别名或分组" });
  const openPalette = async (text) => {
    await p.keyboard.press("ControlOrMeta+k");
    await palette.waitFor();
    await input.fill(text);
  };
  await sidebar(other.id).click();
  await until(async () => await sidebar(other.id).getAttribute("aria-selected") === "true", "先换到别的邮箱");
  await openPalette("team-");
  await palette.locator('[data-command-section="aliases"] [data-jump-alias="' + TEAM + '"]').waitFor();
  await until(async () => await palette.locator("[role=option]").first().getAttribute("data-jump-alias") === TEAM, "第一项是这个别名");
  await p.keyboard.press("Enter");
  await palette.waitFor({ state: "detached" });
  await until(async () => await sidebar(owner.id).getAttribute("aria-selected") === "true", "跳到收信邮箱");
  await until(async () => await filter.inputValue().catch(() => "") === TEAM, "按别名筛选");
  // 没有登记、但靠加号认得出收信邮箱的地址
  await openPalette(PLUS);
  await palette.locator('[data-jump-alias="' + PLUS + '"]').waitFor();
  assert((await palette.locator('[data-jump-alias="' + PLUS + '"]').innerText()).includes("查看寄给 " + PLUS + " 的邮件"), "应补一条查看寄给加号地址的邮件");
  await p.keyboard.press("Enter");
  await palette.waitFor({ state: "detached" });
  await until(async () => await filter.inputValue().catch(() => "") === PLUS, "按加号地址筛选");
  await openPalette("别名簿");
  await palette.locator('[data-command="openAliases"]').waitFor();
  await until(async () => await palette.locator("[role=option]").first().getAttribute("data-command") === "openAliases", "第一项是打开别名簿");
  await p.keyboard.press("Enter");
  await book.waitFor();
  await closeBook();

  at("添加账号时输入别名");
  await p.locator("[data-add-account-entry]").click();
  const add = p.getByRole("dialog").filter({ has: p.getByLabel("邮箱地址") });
  await add.getByLabel("邮箱地址").fill(TEAM.toUpperCase());
  await add.locator("[data-imap-alias]").waitFor();
  assert((await add.locator("[data-imap-alias]").innerText()) === "这个地址已在别名簿里登记为别名，邮件在 " + owner.email + " 里收。要作为登录账号添加，请先在别名簿里移除它。", "提示不对");
  assert(await add.getByRole("button", { name: "保存", exact: true }).count() === 0, "不应有保存按钮");
  assert(await add.locator("input[type=password]").count() === 0, "不应有密码栏");
  // 「打开别名簿」：关掉添加账号，别名簿按这个地址筛好
  await add.getByRole("button", { name: "打开别名簿", exact: true }).click();
  await add.waitFor({ state: "detached" });
  await book.waitFor();
  await until(async () => (await listed()).join() === TEAM, "别名簿按这个地址筛好");
  assert(await book.getByRole("searchbox", { name: "搜索地址、备注或收信邮箱" }).inputValue() === TEAM, "搜索框里应是这个地址");
  await closeBook();

  at("转发规则从别名簿添加");
  await p.getByRole("button", { name: "更多", exact: true }).click();
  await p.getByRole("menuitem", { name: "转发规则" }).click();
  const rules = p.getByRole("dialog");
  await rules.getByRole("button", { name: "新建规则" }).click();
  const picker = rules.getByRole("combobox", { name: "从别名簿添加" });
  await picker.selectOption(TEAM);
  const recipient = rules.getByLabel("收件地址包含");
  await until(async () => await recipient.inputValue() === TEAM, "收件地址框里出现别名");
  await recipient.fill("box@example.com，");
  await picker.selectOption("*@catchall.example");
  await picker.selectOption("*@catchall.example");
  await until(async () => await recipient.inputValue() === "box@example.com, *@catchall.example", "追加到已有的词后面且不重复：" + await recipient.inputValue());
  assert(await picker.inputValue() === "", "选完以后下拉框回到提示");
  // 编辑页里按 Esc 先回到规则列表，再按一次关掉窗口
  await p.keyboard.press("Escape");
  await rules.getByRole("button", { name: "新建规则" }).waitFor();
  await p.keyboard.press("Escape");
  await rules.waitFor({ state: "detached" });

  at("邮局服务器管理里的苹果入口");
  await p.getByRole("button", { name: "更多", exact: true }).click();
  await p.getByRole("menuitem", { name: "邮局服务器管理" }).click();
  const servers = p.getByRole("dialog");
  await servers.getByRole("button", { name: /Apple 隐私邮箱/ }).click();
  await until(async () => await servers.getByRole("combobox", { name: "按类型筛选" }).inputValue().catch(() => "") === "apple", "按苹果类型筛选");
  await servers.getByText("还没有登记别名。", { exact: false }).or(servers.getByText("没有符合条件的别名。", { exact: true })).waitFor();
  assert(await servers.getByText("隐藏地址没有独立的收件箱或密码", { exact: false }).count() === 1, "苹果入口里苹果的说明只该出现一次");
  await p.keyboard.press("Escape");
  await servers.waitFor({ state: "detached" });

  at("添加账号页关联苹果隐私转发地址");
  const RELAY = "relay-test@privaterelay.appleid.com";
  await p.locator("[data-add-account-entry]").click();
  const adder = p.getByRole("dialog").filter({ has: p.getByLabel("邮箱地址") });
  await adder.getByLabel("邮箱地址").fill(RELAY);
  await adder.getByLabel("实际接收转发邮件的账号").selectOption(String(owner.id));
  await adder.getByRole("button", { name: "关联并打开收件邮箱", exact: true }).click();
  await adder.waitFor({ state: "detached" });
  await until(async () => await sidebar(owner.id).getAttribute("aria-selected") === "true", "跳到收信邮箱");
  await until(async () => await filter.inputValue().catch(() => "") === RELAY, "按隐藏地址筛选");
  const relaySaved = (await call("aliasList")).find(a => a.address === RELAY);
  assert(relaySaved && relaySaved.kind === "apple" && relaySaved.accountId === owner.id, "隐藏地址应登记为苹果类型、收信邮箱是 owner");

  at("没有收信邮箱时的登记表单");
  await p.goto(origin + "/?empty=1&fail=0");
  await guard();
  await openBook();
  const none = form.locator("[data-alias-no-mailbox]");
  await none.waitFor();
  assert((await none.innerText()).includes("请先添加实际收信的邮箱，再登记别名。"), "应说明要先添加收信邮箱");
  await none.getByRole("button", { name: "添加邮箱", exact: true }).click();
  await book.waitFor({ state: "detached" });
  const addAfter = p.getByRole("dialog").filter({ has: p.getByLabel("邮箱地址") });
  await addAfter.waitFor();
  await p.keyboard.press("Escape");
  await addAfter.waitFor({ state: "detached" });

  at("读取别名簿失败");
  await p.goto(origin + "/?aliasFail=list&fail=0");
  await guard();
  await openBook();
  // 开头两次读取失败（程序启动时邮件列表可能已经用掉一次）：先出提示，重试到恢复为止
  const readAlert = book.getByRole("alert").filter({ hasText: "读取别名簿失败。" });
  await readAlert.waitFor();
  for (let tries = 0; tries < 3 && await readAlert.count(); tries++) {
    await readAlert.getByRole("button", { name: "重试" }).click();
    await p.waitForTimeout(300);
  }
  await book.getByRole("tab", { name: "已登记（0）" }).waitFor();
  await closeBook();

  at("统计收件地址失败");
  await p.goto(origin + "/?aliasFail=discover&found=1&fail=0");
  await guard();
  await openBook();
  await book.getByRole("tab", { name: "发现的地址" }).click();
  await book.getByRole("button", { name: "统计全部邮箱" }).click();
  const foundAlert = book.getByRole("alert").filter({ hasText: "统计收件地址失败。" });
  await foundAlert.waitFor();
  assert((await foundAlert.innerText()).includes("模拟：统计收件地址失败"), "应带上失败的原因");
  await foundAlert.getByRole("button", { name: "重试" }).click();
  await foundAlert.waitFor({ state: "detached" });
  await book.getByText("没有发现还没登记的地址。", { exact: true }).or(book.locator("[data-found-list]")).or(book.locator("[data-found-hidden]")).waitFor();
  await closeBook();

  } catch (error) {
    // 中途失败时不留下拦着分块的路由：同一个浏览器会话里后面的脚本还要用
    await p.unrouteAll({ behavior: "ignoreErrors" }).catch(() => {});
    throw Error("阶段「" + stage + "」失败：" + error.message);
  }
  return results;
}
