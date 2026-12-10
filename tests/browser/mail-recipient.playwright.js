// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号。
// 覆盖：阅读窗格的"收件人"和"抄送"、登记隐藏地址后邮件列表上方的"收件地址"筛选、
// 从邮局服务器管理的苹果入口（按苹果类型筛选的别名簿）"打开收件邮箱"后只剩寄给该别名的邮件、
// 列表里的别名标记、换账号后筛选不生效、先收信后登记别名、升级前的旧缓存没有收件人时的说明与补齐。
// 启动 pnpm dev 后，在项目根目录运行（脚本会自己刷新页面，从空的模拟数据开始）：
//   npx --package @playwright/cli playwright-cli -s=mail-recipient open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=mail-recipient run-code --filename=tests/browser/mail-recipient.playwright.js
//   npx --package @playwright/cli playwright-cli -s=mail-recipient close
async (p) => {
  const assert = (ok, message) => { if (!ok) throw Error(message); };
  const guard = async () => {
    assert(["localhost", "127.0.0.1"].includes(new URL(p.url()).hostname), "仅限本地开发预览");
    await p.getByText("预览模式：", { exact: false }).waitFor();
    assert(await p.evaluate(() => !("__TAURI_INTERNALS__" in window)), "禁止在真实桌面邮箱运行");
  };
  const origin = new URL(p.url()).origin;
  // 两个虚构的隐藏地址；模拟数据按字母顺序轮流把邮件寄给它们
  const ALIAS_A = "calm-otter2k@icloud.com";
  const ALIAS_B = "sample-alias9x@icloud.com";
  const fetchButton = p.getByRole("button", { name: "收取邮件", exact: true });
  const filter = p.getByRole("combobox", { name: "收件地址", exact: true });
  const rows = p.locator("li[data-mail-row]");
  const marks = p.locator("li[data-mail-row] [data-mail-alias]");
  const shown = p.locator("[data-mail-recipients]");
  const counted = n => p.getByText("共 " + n + " 封邮件", { exact: true }).waitFor();
  const listFor = (accountId, recipient) => p.evaluate(async ([id, to]) => {
    const { api } = await import("/src/ipc/index.ts");
    return api.mailList({ kind: "accounts", ids: [id] }, "all", 0, 50, to);
  }, [accountId, recipient]);
  // 等一次新的收信任务结束
  const receive = async (start) => {
    const before = await p.evaluate(async () => (await (await import("/src/ipc/index.ts")).api.receiveStatus())?.id ?? null);
    await start();
    await p.waitForFunction(async old => {
      const { api } = await import("/src/ipc/index.ts"); const job = await api.receiveStatus();
      return !!job && job.id !== old && !job.running;
    }, before);
    await p.getByText("收信结束", { exact: true }).waitFor();
  };
  const dialog = p.getByRole("dialog");
  const form = dialog.locator("[data-alias-form]");
  const openDirectory = async () => {
    await p.getByRole("button", { name: "更多", exact: true }).click();
    await p.getByRole("menuitem", { name: "邮局服务器管理" }).click();
    await dialog.getByRole("button", { name: /Apple 隐私邮箱/ }).click();
    await form.getByLabel("别名地址").waitFor();
    assert(await dialog.getByRole("combobox", { name: "按类型筛选" }).inputValue() === "apple", "苹果入口打开的别名簿应按苹果类型筛选");
  };
  // 在别名簿里登记一条"别名 → 收信邮箱"，类型按地址自动猜成苹果隐藏地址
  const link = async (address, accountId) => {
    await form.getByLabel("别名地址").fill(address);
    assert(await form.getByLabel("类型").inputValue() === "apple", "iCloud 地址应自动猜成苹果隐藏地址");
    await form.getByLabel("收信邮箱").selectOption(String(accountId));
    await form.getByRole("button", { name: "登记", exact: true }).click();
    await dialog.locator('li[data-alias="' + address + '"]').waitFor();
  };
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("挑选账号");
  await p.goto(origin + "/");
  await guard();
  // 两个侧栏里看得见、能正常收信的账号：一个关联隐藏地址，一个用来对照
  await p.locator("[data-account-id]").first().waitFor();
  const visible = await p.locator("[data-account-id]").evaluateAll(els => els.map(el => Number(el.dataset.accountId)));
  const usable = await p.evaluate(async ids => {
    const { api } = await import("/src/ipc/index.ts");
    return (await api.accountList())
      .filter(a => ids.includes(a.id) && a.state !== "error" && a.state !== "auth_required" && !/@(icloud|me|mac)\.com$/i.test(a.email))
      .map(a => ({ id: a.id, email: a.email.toLowerCase() }));
  }, visible);
  assert(usable.length >= 2, "模拟数据里可用的账号不足两个");
  const [owner, other] = usable;
  const sidebar = id => p.locator('[data-account-id="' + id + '"]');

  at("没有关联隐藏地址的账号");
  await sidebar(other.id).click();
  await receive(() => fetchButton.click());
  const plain = await listFor(other.id, null);
  assert(plain.total === 54, "示例邮件数量不对：" + plain.total);
  assert(plain.items.every(row => Array.isArray(row.recipients) && row.recipients.length > 0), "收下来的邮件都应带收件人");
  await counted(54);
  assert(await filter.count() === 0, "没有关联隐藏地址的账号不应出现收件地址筛选");
  assert(await marks.count() === 0, "没有关联隐藏地址时不应出现别名标记");

  at("阅读窗格显示收件人和抄送");
  const withCc = plain.items.find(row => row.recipients.some(r => r.kind === "cc"));
  assert(withCc, "示例邮件里应有带抄送的");
  await p.locator('button[data-mail-id="' + withCc.id + '"]').click();
  await shown.waitFor();
  assert((await shown.innerText()).trim() === other.email, "收件人一行应是账号自己的地址：" + await shown.innerText());
  await p.getByText("抄送示例 <cc@example.invalid>", { exact: true }).waitFor();
  const withoutCc = plain.items.find(row => !row.recipients.some(r => r.kind === "cc"));
  await p.locator('button[data-mail-id="' + withoutCc.id + '"]').click();
  await p.getByText("抄送示例 <cc@example.invalid>", { exact: true }).waitFor({ state: "detached" });
  await shown.waitFor();

  at("登记两个隐藏地址");
  await openDirectory();
  await link(ALIAS_B, owner.id);
  await link(ALIAS_A, owner.id);

  at("从目录打开收件邮箱");
  await dialog.locator("li").filter({ hasText: ALIAS_B }).getByRole("button", { name: "打开收件邮箱" }).click();
  await dialog.waitFor({ state: "hidden" });
  await filter.waitFor();
  assert(await filter.inputValue() === ALIAS_B, "从目录打开后应已按这个别名筛选");
  assert((await filter.locator("option").allInnerTexts()).join("|") === ["全部收件地址", ALIAS_A, ALIAS_B].join("|"), "筛选项应是全部加两个别名");
  assert(await sidebar(owner.id).getAttribute("aria-selected") === "true", "应定位到收件账号");
  // 还没收取过：筛选生效但没有邮件，要说明原因而不是显示账号概览
  await p.getByText("没有寄给这个地址的邮件", { exact: true }).waitFor();

  at("收取后只剩寄给该别名的邮件");
  await receive(() => fetchButton.click());
  const toB = await listFor(owner.id, ALIAS_B);
  const toA = await listFor(owner.id, ALIAS_A);
  const everything = await listFor(owner.id, null);
  results.totals = { all: everything.total, toA: toA.total, toB: toB.total };
  assert(everything.total === 54 && toA.total === 9 && toB.total === 9, "示例邮件的分布不对：" + JSON.stringify(results.totals));
  assert(toB.items.every(row => row.recipients.some(r => r.address === ALIAS_B && r.kind === "to")), "按别名查到的邮件都应寄给它");
  await counted(9);
  assert(await rows.count() === 9, "列表应只剩寄给这个别名的 9 封");
  assert((await marks.allInnerTexts()).every(text => text === "寄给 " + ALIAS_B) && await marks.count() === 9, "每一行都应标出寄给哪个别名");

  at("阅读窗格显示别名");
  await p.locator('button[data-mail-id="' + toB.items[0].id + '"]').click();
  await shown.waitFor();
  assert((await shown.innerText()).trim() === "Hide My Email <" + ALIAS_B + ">", "收件人一行应显示别名，且不显示投递地址：" + await shown.innerText());
  results.reading = (await shown.innerText()).trim();

  at("换一个别名、回到全部");
  await filter.selectOption(ALIAS_A);
  await p.waitForFunction(text => [...document.querySelectorAll("li[data-mail-row] [data-mail-alias]")].every(el => el.textContent === text)
    && document.querySelectorAll("li[data-mail-row]").length === 9, "寄给 " + ALIAS_A);
  assert(await shown.count() === 0, "换筛选后上一封邮件不应留在阅读窗格");
  await filter.selectOption("");
  await counted(54);
  const marked = everything.items.filter(row => row.recipients.some(r => r.address === ALIAS_A || r.address === ALIAS_B)).length;
  await p.waitForFunction(n => document.querySelectorAll("li[data-mail-row] [data-mail-alias]").length === n, marked);
  assert(marked > 0 && marked < await rows.count(), "全部邮件里只有一部分带别名标记");
  results.markedOnFirstPage = marked;

  at("换账号后筛选不生效");
  await filter.selectOption(ALIAS_A);
  await counted(9);
  await sidebar(other.id).click();
  await counted(54);
  assert(await filter.count() === 0, "别的账号不应带着上一个账号的筛选");
  assert(await marks.count() === 0, "别的账号的邮件不应带别名标记");
  await sidebar(owner.id).click();
  await filter.waitFor();
  assert(await filter.inputValue() === ALIAS_A, "回到原账号后筛选仍在");
  await counted(9);

  at("移除别名后仍能改回全部");
  await openDirectory();
  const entry = dialog.locator("li").filter({ hasText: ALIAS_A });
  await entry.getByRole("button", { name: "移除别名 " + ALIAS_A }).click();
  await entry.getByRole("button", { name: "确认移除" }).click();
  await entry.waitFor({ state: "detached" });
  await p.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  // 正在用的筛选不会凭空消失：选项里还留着它，改回全部后才不再出现
  assert(await filter.inputValue() === ALIAS_A, "移除别名后正在用的筛选应保留到用户改回全部");
  await filter.selectOption("");
  await counted(54);
  assert((await filter.locator("option").allInnerTexts()).join("|") === ["全部收件地址", ALIAS_B].join("|"), "移除的别名应从筛选项里消失");

  at("先收信后关联别名");
  // other 早就收过信了；这时才关联别名，再收取一次就能按别名筛出邮件
  await openDirectory();
  await link(ALIAS_A, other.id);
  await dialog.locator("li").filter({ hasText: ALIAS_A }).getByRole("button", { name: "打开收件邮箱" }).click();
  await dialog.waitFor({ state: "hidden" });
  await filter.waitFor();
  assert(await sidebar(other.id).getAttribute("aria-selected") === "true", "应定位到新关联的收件账号");
  await receive(() => fetchButton.click());
  const late = await listFor(other.id, ALIAS_A);
  assert(late.total === 18, "只有一个别名时，每三封里有一封寄给它：" + late.total);
  await counted(18);
  assert((await marks.allInnerTexts()).every(text => text === "寄给 " + ALIAS_A), "标记应是刚关联的别名");
  results.linkedAfterReceive = late.total;

  at("旧缓存没有收件人");
  // 模拟升级前收下来的邮件：第一次收取没有收件人，再收取一次补上
  await p.goto(origin + "/?oldCache=1");
  await guard();
  await sidebar(owner.id).click();
  await receive(() => fetchButton.click());
  const stale = await listFor(owner.id, null);
  assert(stale.total === 54 && stale.items.every(row => row.recipients === null), "旧缓存的邮件不应有收件人");
  await p.locator('button[data-mail-id="' + stale.items[0].id + '"]').click();
  await shown.waitFor();
  assert((await shown.innerText()).trim() === "升级前收下来的邮件没有记录收件人，再收取一次这个文件夹后显示", "旧缓存应说明为什么没有收件人：" + await shown.innerText());
  await receive(() => fetchButton.click());
  await p.waitForFunction(email => document.querySelector("[data-mail-recipients]")?.textContent.trim() === email, owner.email);
  assert((await listFor(owner.id, null)).items.every(row => Array.isArray(row.recipients)), "再收取一次后收件人应全部补上");

  } catch (error) {
    throw Error("阶段「" + stage + "」失败：" + error.message);
  }
  return results;
}
