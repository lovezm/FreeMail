// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，不监听任何端口，也不需要测试账号。
// 覆盖：本地 API 设置窗口里「全部邮箱清单」的示例地址：只在验证令牌时出现、排在三个邮件示例之后、
// 访问密钥没点「显示」时地址里只写占位、复制的是带真实访问密钥的地址、密钥不合格时不能复制、
// 邮箱栏为空时邮件示例不能复制而邮箱清单照样能复制、跟着监听地址和端口变、写着只认访问密钥和三种筛选参数；不验证时整条不列。
// 启动 pnpm dev 后，在项目根目录运行（脚本会自己刷新页面，从全新的模拟数据开始）：
//   npx --package @playwright/cli playwright-cli -s=local-api-accounts open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=local-api-accounts run-code --filename=tests/browser/local-api-accounts.playwright.js
//   npx --package @playwright/cli playwright-cli -s=local-api-accounts close
async (p) => {
  const assert = (ok, message) => { if (!ok) throw Error(message); };
  const guard = async () => {
    assert(["localhost", "127.0.0.1"].includes(new URL(p.url()).hostname), "仅限本地开发预览");
    await p.getByText("预览模式：", { exact: false }).waitFor();
    assert(await p.evaluate(() => !("__TAURI_INTERNALS__" in window)), "禁止在真实桌面邮箱运行");
  };
  const KEY = "freemail-demo-key-0001";
  const origin = new URL(p.url()).origin;
  const eq = (actual, expected, what) => assert(actual === expected, what + "：期望 " + expected + "，实际 " + actual);
  // 等一个异步条件成立；p.waitForFunction 传异步函数不会等
  const until = async (check, what, timeout = 10000) => {
    const end = Date.now() + timeout;
    for (;;) {
      const value = await check();
      if (value) return value;
      if (Date.now() > end) throw Error("等待超时：" + what);
      await p.waitForTimeout(100);
    }
  };

  await guard();
  await p.goto(origin + "/");
  await guard();
  // 剪贴板换成记在页面里的假实现，不碰系统剪贴板
  await p.evaluate(() => {
    window.__copied = [];
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (text) => { window.__copied.push(text); } } });
  });
  const copiedCount = () => p.evaluate(() => window.__copied.length);
  const lastCopied = () => p.evaluate(() => window.__copied.at(-1));

  const more = p.getByRole("button", { name: "更多", exact: true });
  await more.click();
  await p.getByRole("menuitem", { name: "本地 API 服务" }).click();
  const dialog = p.getByRole("dialog", { name: "本地 API 服务" });
  await dialog.waitFor();
  const key = dialog.getByLabel("访问密钥", { exact: true });
  const host = dialog.getByLabel("监听地址");
  const port = dialog.getByLabel("端口");
  const mailbox = dialog.getByLabel("邮箱", { exact: true });
  const examples = dialog.locator("[data-local-api-example]");
  const item = dialog.locator("li").filter({ hasText: "全部邮箱清单" });
  const shown = item.locator("[data-local-api-example]");
  const copyList = dialog.getByRole("button", { name: "复制「全部邮箱清单」的地址" });
  await key.waitFor();

  // ---- 验证令牌时有第四条示例，排在三个邮件示例之后 ----
  await key.fill(KEY);
  await mailbox.fill("user@example.com");
  await until(async () => await examples.count() === 4, "示例应有四条");
  eq(await item.count(), 1, "应只有一条邮箱清单示例");
  eq(await examples.nth(3).innerText(), await shown.innerText(), "邮箱清单应排在最后");
  assert((await examples.nth(0).innerText()).includes("/api/mails/latest?email=user@example.com&token="), "第一条仍是最新一封");
  assert((await examples.nth(2).innerText()).includes("/api/mails?email=user@example.com&limit=20&token="), "第三条仍是邮件列表");

  // ---- 访问密钥没显示时，地址里只写占位；复制的是真实地址 ----
  eq(await key.getAttribute("type"), "password", "访问密钥默认不显示");
  eq(await shown.innerText(), "http://127.0.0.1:18765/api/accounts?token=访问密钥", "密钥隐藏时的地址");
  assert(!(await dialog.innerText()).includes("token=" + KEY), "密钥隐藏时页面上不应出现带密钥的地址");
  const hint = await item.innerText();
  for (const text of ["只认访问密钥本身", "带着能读全部邮箱的访问密钥", "不要在浏览器里打开", "分组、状态、备注和未读数", "&group=分组名", "&ungrouped=1", "&status=ok", "&used=0", "以及是否标为已用", "+ 写成 %2B"]) {
    assert(hint.includes(text), "说明里应写着「" + text + "」：" + hint);
  }
  let before = await copiedCount();
  await copyList.click();
  await until(async () => await copiedCount() > before, "复制邮箱清单地址");
  eq(await lastCopied(), "http://127.0.0.1:18765/api/accounts?token=" + KEY, "复制的邮箱清单地址");

  // ---- 点了显示以后地址里是真实密钥，再藏起来又换回占位 ----
  await dialog.getByRole("button", { name: "显示访问密钥" }).click();
  await until(async () => await shown.innerText() === "http://127.0.0.1:18765/api/accounts?token=" + KEY, "显示后地址带上密钥");
  await dialog.getByRole("button", { name: "隐藏访问密钥" }).click();
  await until(async () => (await shown.innerText()).endsWith("token=访问密钥"), "隐藏后地址换回占位");

  // ---- 跟着监听地址和端口变：所有网卡写成回环地址，指定的地址照写 ----
  await host.fill("192.168.1.20");
  await port.fill("18800");
  await until(async () => await shown.innerText() === "http://192.168.1.20:18800/api/accounts?token=访问密钥", "地址跟着监听地址和端口变");
  await host.fill("0.0.0.0");
  await port.fill("18765");
  await until(async () => (await shown.innerText()).startsWith("http://127.0.0.1:18765/"), "改回默认地址");

  // ---- 密钥不合格时不能复制，改回来又能复制 ----
  await key.fill("short");
  await until(async () => await copyList.isDisabled(), "密钥不合格时复制按钮应不可用");
  await key.fill(KEY);
  await until(async () => await copyList.isEnabled(), "密钥合格后复制按钮应恢复");

  // ---- 邮箱清单不需要邮箱地址：邮箱栏清空后，邮件示例不能复制，邮箱清单照样能复制 ----
  const copyLatest = dialog.getByRole("button", { name: "复制「最新一封」的地址" });
  await mailbox.fill("");
  await until(async () => await copyLatest.isDisabled(), "邮箱栏为空时「最新一封」不能复制");
  assert(await copyList.isEnabled(), "邮箱栏为空时邮箱清单仍应能复制");
  before = await copiedCount();
  await copyList.click();
  await until(async () => await copiedCount() > before, "邮箱栏为空时复制邮箱清单地址");
  eq(await lastCopied(), "http://127.0.0.1:18765/api/accounts?token=" + KEY, "邮箱栏为空时复制的邮箱清单地址");
  await mailbox.fill("user@example.com");
  await until(async () => await copyLatest.isEnabled(), "填回邮箱后「最新一封」恢复可复制");

  // ---- 不验证：这个接口不开放，整条不列；切回验证令牌又出现 ----
  await dialog.getByRole("radio", { name: /^不验证/ }).check();
  await until(async () => await examples.count() === 3, "不验证时只剩三条示例");
  eq(await item.count(), 0, "不验证时不应列出邮箱清单");
  eq(await examples.nth(0).innerText(), "http://127.0.0.1:18765/api/mails/latest?email=user@example.com", "不验证时的最新一封地址");
  await dialog.getByRole("radio", { name: /^验证令牌/ }).check();
  await until(async () => await item.count() === 1, "切回验证令牌后邮箱清单重新出现");

  // ---- 保存以后再打开：示例照样在，用的是保存过的密钥 ----
  await dialog.getByRole("button", { name: "保存并应用" }).click();
  await p.locator("[data-sonner-toast]").filter({ hasText: "已保存" }).first().waitFor();
  await dialog.getByRole("button", { name: "关闭" }).last().click();
  await dialog.waitFor({ state: "hidden" });
  await more.click();
  await p.getByRole("menuitem", { name: "本地 API 服务" }).click();
  await dialog.waitFor();
  await until(async () => await item.count() === 1, "再打开时邮箱清单示例在");
  before = await copiedCount();
  await copyList.click();
  await until(async () => await copiedCount() > before, "再次复制邮箱清单地址");
  eq(await lastCopied(), "http://127.0.0.1:18765/api/accounts?token=" + KEY, "再打开后复制的地址用保存过的密钥");
  await p.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });

  await p.goto(origin + "/");
  await guard();
  return "本地 API 服务：邮箱清单示例地址验收通过";
}
