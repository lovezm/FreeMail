// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号。
// 覆盖：邮件列表每行右侧的验证码标签和验证链接标签、点标签直接复制而不打开邮件也不改已读、
// 在标签上右键弹出这一行的菜单、按住 Shift 或 Ctrl 点标签不改动勾选、
// 阅读窗格邮件头里的验证码一栏（复制验证码、复制和打开验证链接）、没有验证码的邮件和已发送里不出现这些东西；
// 顺带检查文件拖到 HTML 正文上时拦下默认行为、光标显示不能放。
// 启动 pnpm dev 后，在项目根目录运行（脚本会自己刷新页面，从空的模拟数据开始）：
//   npx --package @playwright/cli playwright-cli -s=mail-code open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=mail-code run-code --filename=tests/browser/mail-code.playwright.js
//   npx --package @playwright/cli playwright-cli -s=mail-code close
async (p) => {
  const assert = (ok, message) => { if (!ok) throw Error(message); };
  const guard = async () => {
    assert(["localhost", "127.0.0.1"].includes(new URL(p.url()).hostname), "仅限本地开发预览");
    await p.getByText("预览模式：", { exact: false }).waitFor();
    assert(await p.evaluate(() => !("__TAURI_INTERNALS__" in window)), "禁止在真实桌面邮箱运行");
  };
  const origin = new URL(p.url()).origin;
  const fetchButton = p.getByRole("button", { name: "收取邮件", exact: true });
  const rowOf = id => p.locator('li[data-mail-row="' + id + '"]');
  const panel = p.locator("[data-mail-verification]");
  const copied = () => p.evaluate(() => window.__copied.splice(0));
  const opened = () => p.evaluate(() => window.__opened.splice(0));
  const listFor = (accountId, folder = "all") => p.evaluate(async ([id, view]) => {
    const { api } = await import("/src/ipc/index.ts");
    return api.mailList({ kind: "accounts", ids: [id] }, view, 0, 50);
  }, [accountId, folder]);
  const receive = async (start) => {
    const before = await p.evaluate(async () => (await (await import("/src/ipc/index.ts")).api.receiveStatus())?.id ?? null);
    await start();
    await p.waitForFunction(async old => {
      const { api } = await import("/src/ipc/index.ts"); const job = await api.receiveStatus();
      return !!job && job.id !== old && !job.running;
    }, before);
    await p.getByText("收信结束", { exact: true }).waitFor();
  };
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("挑选账号并收取");
  await p.goto(origin + "/");
  await guard();
  // 剪贴板和"用浏览器打开"都换成记录，不碰系统剪贴板，也不真的开新标签页
  await p.evaluate(() => {
    window.__copied = []; window.__opened = [];
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (text) => { window.__copied.push(text); } } });
    window.open = (url) => { window.__opened.push(String(url)); return null; };
  });
  await p.locator("[data-account-id]").first().waitFor();
  const visible = await p.locator("[data-account-id]").evaluateAll(els => els.map(el => Number(el.dataset.accountId)));
  const owner = await p.evaluate(async ids => {
    const { api } = await import("/src/ipc/index.ts");
    return (await api.accountList()).find(a => ids.includes(a.id) && a.state !== "error" && a.state !== "auth_required");
  }, visible);
  assert(owner, "模拟数据里没有可用的账号");
  await p.locator('[data-account-id="' + owner.id + '"]').click();
  await receive(() => fetchButton.click());
  const page = await listFor(owner.id);
  const withCode = page.items.filter(row => row.code);
  const both = withCode.find(row => row.link);
  const codeOnly = withCode.find(row => !row.link);
  const linkOnly = page.items.find(row => !row.code && row.link);
  const plain = page.items.find(row => !row.code && !row.link);
  assert(both && codeOnly && linkOnly && plain, "示例邮件应覆盖：验证码加链接、只有验证码、只有链接、都没有");
  assert(withCode.every(row => /^\d{6}$/.test(row.code)), "示例验证码应是六位数字");
  results.onFirstPage = { code: withCode.length, linkOnly: page.items.filter(row => !row.code && row.link).length, total: page.items.length };

  at("列表里的标签");
  await rowOf(codeOnly.id).waitFor();
  const chips = p.locator("li[data-mail-row] button[data-mail-code]");
  assert(await chips.count() === withCode.length, "带验证码的每一行都应有标签：" + await chips.count() + " / " + withCode.length);
  assert((await chips.allInnerTexts()).join() === withCode.map(row => row.code).join(), "标签上应是各自的验证码");
  assert(await p.locator("li[data-mail-row] button[data-mail-link]").count() === page.items.filter(row => row.link).length, "带验证链接的每一行都应有链接标签");
  assert(await rowOf(plain.id).locator("[data-mail-code], [data-mail-link]").count() === 0, "没认出东西的邮件不应有标签");
  // 两样都有的那一行：验证码在上，链接在下
  assert((await rowOf(both.id).locator("button[data-mail-code], button[data-mail-link]").allInnerTexts()).join("|") === both.code + "|验证链接", "两样都有时应各有一个标签");

  at("点标签直接复制");
  const unread = withCode.find(row => !row.seen);
  assert(unread, "示例邮件里应有未读的验证码邮件");
  const chip = rowOf(unread.id).locator("button[data-mail-code]");
  assert(await chip.getAttribute("aria-label") === "复制验证码 " + unread.code, "标签要说明点了会做什么：" + await chip.getAttribute("aria-label"));
  await chip.click();
  await p.getByText("已复制验证码 " + unread.code, { exact: true }).waitFor();
  assert((await copied()).join() === unread.code, "剪贴板里应是这一行的验证码");
  // 没有打开邮件，也没有改成已读、没有勾选
  assert(await panel.count() === 0 && await p.locator('button[data-mail-id][aria-pressed="true"]').count() === 0, "点标签不应打开邮件");
  assert(await rowOf(unread.id).locator("input[type=checkbox]").isChecked() === false, "点标签不应勾选这一行");
  assert((await listFor(owner.id)).items.find(row => row.id === unread.id).seen === false, "点标签不应把邮件标成已读");
  // 用键盘也能复制
  await chip.focus();
  await p.keyboard.press("Enter");
  await p.waitForFunction(() => window.__copied.length === 1);
  assert((await copied()).join() === unread.code, "按回车也应复制验证码");
  // 只有链接的那一行：点一下复制链接
  const linkChip = rowOf(linkOnly.id).locator("button[data-mail-link]");
  assert(await linkChip.getAttribute("title") === linkOnly.link, "链接标签悬停时应给出完整地址");
  await linkChip.click();
  await p.getByText("已复制链接地址", { exact: true }).waitFor();
  assert((await copied()).join() === linkOnly.link, "剪贴板里应是验证链接");
  assert(await panel.count() === 0, "点链接标签也不应打开邮件");

  at("标签不干扰这一行的右键菜单和多选");
  await p.mouse.move(8, 420);
  await p.waitForFunction(() => !document.querySelector("[data-sonner-toast]"));
  // 在标签上右键：弹出的是这一行的菜单，不复制
  const menu = p.getByRole("menu");
  await chip.click({ button: "right" });
  await menu.waitFor();
  assert((await menu.innerText()).includes(unread.subject), "在标签上右键应弹出这一行的菜单");
  assert((await copied()).length === 0, "右键不应复制");
  await p.keyboard.press("Escape");
  await menu.waitFor({ state: "hidden" });
  // 按住 Shift 或 Ctrl 点标签：仍然只是复制，不勾选、不打开
  for (const modifier of ["Shift", "ControlOrMeta"]) {
    await chip.click({ modifiers: [modifier] });
    await p.waitForFunction(() => window.__copied.length === 1);
    assert((await copied()).join() === unread.code, "按住 " + modifier + " 点标签仍然是复制");
    assert(await p.locator("li[data-mail-row] input[type=checkbox]:checked").count() === 0, "按住 " + modifier + " 点标签不应改动勾选");
    assert(await panel.count() === 0, "按住 " + modifier + " 点标签不应打开邮件");
  }

  at("阅读窗格里的验证码一栏");
  await p.locator('button[data-mail-id="' + both.id + '"]').click();
  await panel.waitFor();
  // 文件拖到 HTML 正文上：正文里的拖放到不了外层的导入监听，要拦下默认行为并让光标显示不能放。
  // 正文框架和应用不同源，到框架里去造拖放事件（拦的是框架里的桥接脚本）
  let dropBlocked = false;
  for (let tries = 0; tries < 100 && !dropBlocked; tries++) {
    const frame = await (await p.$('iframe[title="邮件 HTML 正文"]'))?.contentFrame();
    dropBlocked = !!frame && await frame.evaluate(() => {
      const body = document.body;
      if (!body || !body.querySelector("p")) return false;
      const files = new DataTransfer();
      files.items.add(new File(["x"], "accounts.txt", { type: "text/plain" }));
      // 脚本造的 DataTransfer 改不了 dropEffect（总是 none），换成自己的属性，记下正文里的监听设成了什么
      let effect = "未设置";
      Object.defineProperty(files, "dropEffect", { configurable: true, get: () => effect, set: value => { effect = value; } });
      const passed = body.dispatchEvent(new DragEvent("dragover", { dataTransfer: files, bubbles: true, cancelable: true }));
      return !passed && effect === "none";
    }).catch(() => false);
    if (!dropBlocked) await p.waitForTimeout(100);
  }
  assert(dropBlocked, "文件拖到 HTML 正文上应拦下默认行为、光标显示不能放");
  assert((await panel.locator("[data-mail-code]").innerText()).trim() === both.code, "邮件头里应显示验证码");
  assert((await panel.innerText()).includes(both.link), "邮件头里应显示验证链接");
  await panel.getByRole("button", { name: "复制验证码", exact: true }).click();
  await p.waitForFunction(() => window.__copied.length === 1);
  assert((await copied()).join() === both.code, "邮件头里的按钮应复制验证码");
  await panel.getByRole("button", { name: "复制链接地址", exact: true }).click();
  await p.waitForFunction(() => window.__copied.length === 1);
  assert((await copied()).join() === both.link, "应复制验证链接");
  await panel.getByRole("button", { name: "用浏览器打开", exact: true }).click();
  await p.waitForFunction(() => window.__opened.length === 1);
  assert((await opened()).join() === both.link, "应打开验证链接本身");
  // 只有验证码的邮件：没有链接那一段；只有链接的邮件：没有验证码那一段
  await p.locator('button[data-mail-id="' + codeOnly.id + '"]').click();
  await p.waitForFunction(code => document.querySelector("[data-mail-verification] [data-mail-code]")?.textContent === code, codeOnly.code);
  assert(await panel.getByRole("button", { name: "用浏览器打开", exact: true }).count() === 0, "只有验证码时不应出现链接的按钮");
  await p.locator('button[data-mail-id="' + linkOnly.id + '"]').click();
  await p.waitForFunction(link => document.querySelector("[data-mail-verification]")?.textContent.includes(link), linkOnly.link);
  assert(await panel.locator("[data-mail-code]").count() === 0, "只有链接时不应出现验证码");
  // 都没有的邮件：整栏不出现
  await p.locator('button[data-mail-id="' + plain.id + '"]').click();
  await panel.waitFor({ state: "detached" });
  await p.locator("[data-mail-recipients]").waitFor();

  at("已发送里不识别");
  // 复制成功的提示浮在列表上方的按钮上，鼠标停在上面它就不收起：先挪开，等它们消失
  await p.mouse.move(8, 420);
  await p.waitForFunction(() => !document.querySelector("[data-sonner-toast]"));
  await p.getByRole("button", { name: "已发送", exact: true }).click();
  await receive(() => p.getByRole("button", { name: "获取已发送", exact: true }).click());
  const sent = await listFor(owner.id, "sent");
  assert(sent.total > 0 && sent.items.every(row => row.code === null && row.link === null), "自己发出去的邮件不应带验证码");
  await p.locator("li[data-mail-row]").first().waitFor();
  assert(await p.locator("li[data-mail-row] [data-mail-code], li[data-mail-row] [data-mail-link]").count() === 0, "已发送列表里不应有标签");

  } catch (error) {
    throw Error("阶段「" + stage + "」失败：" + error.message);
  }
  return results;
}
