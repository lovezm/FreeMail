// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号。
// 覆盖 HTML 正文里的链接：正文框架和应用不同源、只运行带令牌的桥接脚本；直接点链接用浏览器打开对应的地址
// （几个链接都叫「这个链接」时点哪个开哪个）；焦点在链接上按回车打开；右键或 Shift+F10 弹出这个链接的菜单，
// 复制的是它的地址，菜单关掉以后焦点回到这个链接；脚本造的点击和按键不算；点了以后正文框架不跳走；链接清单照旧能用。
// 启动 pnpm dev 后，在项目根目录运行（脚本会自己刷新页面，从空的模拟数据开始）：
//   npx --package @playwright/cli playwright-cli -s=mail-links open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=mail-links run-code --filename=tests/browser/mail-links.playwright.js
//   npx --package @playwright/cli playwright-cli -s=mail-links close
async (p) => {
  const assert = (ok, message) => { if (!ok) throw Error(message); };
  const guard = async () => {
    assert(["localhost", "127.0.0.1"].includes(new URL(p.url()).hostname), "仅限本地开发预览");
    await p.getByText("预览模式：", { exact: false }).waitFor();
    assert(await p.evaluate(() => !("__TAURI_INTERNALS__" in window)), "禁止在真实桌面邮箱运行");
  };
  const origin = new URL(p.url()).origin;
  // 反复查到条件成立为止。waitForFunction 不等异步的判断函数出结果，所以自己轮询
  const until = async (check, what, timeout = 10000) => {
    for (const end = Date.now() + timeout; ;) {
      const value = await check();
      if (value) return value;
      assert(Date.now() < end, "等待超时：" + what);
      await p.waitForTimeout(100);
    }
  };
  const opened = () => p.evaluate(() => window.__opened.slice());
  const copied = () => p.evaluate(() => window.__copied.slice());
  const FRAME = 'iframe[title="邮件 HTML 正文"]';
  const body = p.frameLocator(FRAME);
  const bodyFrame = async () => (await p.$(FRAME))?.contentFrame();
  const menu = p.getByRole("menu");
  const PERKS = {
    cloud: "https://example.invalid/perks/cloud",
    ads: "https://example.invalid/perks/ads",
    design: "https://example.invalid/perks/design",
  };
  const linkIn = (service, name = "这个链接") => body.locator("li", { hasText: service }).getByRole("link", { name });
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("收取并打开一封带福利清单的邮件");
  await p.goto(origin + "/");
  await guard();
  // 剪贴板和「用浏览器打开」都换成记录，不碰系统剪贴板，也不真的开新标签页
  await p.evaluate(() => {
    window.__copied = []; window.__opened = [];
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (text) => { window.__copied.push(text); } } });
    window.open = (url) => { window.__opened.push(String(url)); return null; };
  });
  await p.locator("[data-account-id]").first().waitFor();
  const owner = await p.evaluate(async () => {
    const { api } = await import("/src/ipc/index.ts");
    return (await api.accountList()).find(a => a.state !== "error" && a.state !== "auth_required" && a.state !== "pending");
  });
  assert(owner, "模拟数据里没有可用的账号");
  await p.locator('[data-account-id="' + owner.id + '"]').click();
  await p.getByRole("button", { name: "收取邮件", exact: true }).click();
  await p.getByText("收信结束", { exact: true }).waitFor({ timeout: 20000 });
  const mail = await until(() => p.evaluate(async id => {
    const { api } = await import("/src/ipc/index.ts");
    const page = await api.mailList({ kind: "accounts", ids: [id] }, "all", 0, 50);
    return page.items.find(row => row.subject.startsWith("设计稿评审邀请"));
  }, owner.id), "列表里有一封「设计稿评审邀请」");
  await p.getByRole("searchbox", { name: "搜索邮件" }).fill(mail.subject);
  await p.locator('button[data-mail-id="' + mail.id + '"]').click();
  await p.locator("article h2").filter({ hasText: mail.subject }).waitFor();
  await linkIn("乙广告平台").waitFor();

  at("正文框架和应用不同源，只运行带令牌的桥接脚本");
  const isolation = await p.evaluate(selector => {
    const frame = document.querySelector(selector);
    const doc = frame.getAttribute("srcdoc");
    const nonce = /script-src 'nonce-([0-9a-f]{32})'/.exec(doc)?.[1] ?? null;
    return { sandbox: frame.getAttribute("sandbox"), readable: frame.contentDocument !== null, nonce,
      scripts: doc.split("<script").length - 1, tagged: nonce !== null && doc.includes('<script nonce="' + nonce + '">') };
  }, FRAME);
  assert(isolation.sandbox === "allow-scripts", "正文框架只给 allow-scripts：" + isolation.sandbox);
  assert(!isolation.readable, "应用页面不应读得到正文框架里的文档");
  assert(isolation.nonce && isolation.scripts === 1 && isolation.tagged, "正文里只应有一段带令牌的脚本：" + JSON.stringify(isolation));
  results.isolation = isolation.sandbox;

  at("直接点正文里的链接");
  await linkIn("乙广告平台").click();
  await until(async () => (await opened()).at(-1) === PERKS.ads, "点「乙广告平台」那一条的「这个链接」用浏览器打开它的地址");
  await linkIn("甲云服务").click();
  await until(async () => (await opened()).at(-1) === PERKS.cloud, "点「甲云服务」那一条打开的是它自己的地址");
  assert((await opened()).length === 2, "每点一次只打开一次：" + (await opened()).join("，"));
  assert((await bodyFrame()).url() === "about:srcdoc", "点了链接以后正文框架不应跳走");
  await body.getByRole("link", { name: "查看周报" }).click();
  await until(async () => (await opened()).at(-1) === "https://example.invalid/weekly", "段落外的链接也能点");

  at("键盘：回车打开、菜单键弹出菜单");
  const before = (await opened()).length;
  await linkIn("丙设计工具", "点这里").focus();
  await p.keyboard.press("Enter");
  await until(async () => (await opened()).length === before + 1 && (await opened()).at(-1) === PERKS.design, "回车打开焦点所在的链接");
  await p.keyboard.press("Shift+F10");
  await menu.waitFor();
  assert((await menu.innerText()).includes(PERKS.design), "Shift+F10 弹出的菜单写着这个链接的地址");
  await p.keyboard.press("Escape");
  await menu.waitFor({ state: "detached" });
  await until(() => p.evaluate(() => document.activeElement?.tagName === "IFRAME"), "菜单关掉以后焦点回到正文框架");
  assert(await (await bodyFrame()).evaluate(() => document.activeElement?.textContent) === "点这里", "框架里聚焦的仍是那个链接");

  at("右键链接弹出菜单，复制的是它的地址");
  await linkIn("甲云服务").click({ button: "right" });
  await menu.waitFor();
  assert((await menu.innerText()).includes(PERKS.cloud), "右键菜单写着「甲云服务」那个链接的地址");
  await menu.getByRole("menuitem", { name: "复制链接地址" }).click();
  await until(async () => (await copied()).at(-1) === PERKS.cloud, "复制的是右键的那个链接");
  await menu.waitFor({ state: "detached" });
  assert((await opened()).length === before + 1, "右键不应打开链接");

  at("脚本造的点击和按键不算");
  const count = (await opened()).length;
  await (await bodyFrame()).evaluate(() => {
    const link = [...document.querySelectorAll("a[data-fm-link]")].find(a => a.textContent === "这个链接");
    link.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, button: 0 }));
    link.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    link.click();
  });
  await p.waitForTimeout(400);
  assert((await opened()).length === count, "脚本造的点击不应打开链接");

  at("链接清单照旧能用");
  await p.locator("summary", { hasText: "邮件中的链接" }).click();
  const items = p.locator("details li");
  await until(async () => (await items.count()) === 4, "清单里有四个不同的链接");
  const listed = await items.locator("bdi").allInnerTexts();
  const expected = ["https://example.invalid/weekly", PERKS.cloud, PERKS.ads, PERKS.design];
  assert(JSON.stringify(listed) === JSON.stringify(expected), "清单里的地址：" + JSON.stringify(listed));
  await items.filter({ hasText: PERKS.ads }).getByRole("button", { name: "用浏览器打开" }).click();
  await until(async () => (await opened()).at(-1) === PERKS.ads, "清单里的「用浏览器打开」照旧能用");
  results.listed = listed.length;

  } catch (error) {
    throw Error("阶段「" + stage + "」失败：" + error.message);
  }
  return results;
}
