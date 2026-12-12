// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，不监听任何端口，也不需要测试账号。
// 覆盖：本地 API 服务的设置窗口（默认值、开启与停止、端口被占用、密钥和监听地址的校验、
// 不验证时的警告、读取设置失败后重试）、侧栏「更多」按钮上的运行记号和菜单项里的状态、邮箱单独令牌与文档里的
// 测试向量一致、示例地址、账号右键复制接口地址；「允许脚本领取和标记邮箱」开关（默认关闭、不验证时关掉并置灰、
// 打开后多一条领取示例：显示占位、复制带真实访问密钥，保存后再打开仍是开着的）。
// 启动 pnpm dev 后，在项目根目录运行（脚本会自己刷新页面，从全新的模拟数据开始）：
//   npx --package @playwright/cli playwright-cli -s=local-api open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=local-api run-code --filename=tests/browser/local-api.playwright.js
//   npx --package @playwright/cli playwright-cli -s=local-api close
async (p) => {
  const assert = (ok, message) => { if (!ok) throw Error(message); };
  const guard = async () => {
    assert(["localhost", "127.0.0.1"].includes(new URL(p.url()).hostname), "仅限本地开发预览");
    await p.getByText("预览模式：", { exact: false }).waitFor();
    assert(await p.evaluate(() => !("__TAURI_INTERNALS__" in window)), "禁止在真实桌面邮箱运行");
  };
  // 文档 docs/local-api.md 里的测试向量
  const KEY = "freemail-demo-key-0001";
  const VECTOR = "50ec42c13395631629cc7c77663f557144ff08aef600b7c818907c1cfe9ad9eb";
  const origin = new URL(p.url()).origin;
  const eq = (actual, expected, what) => assert(actual === expected, what + "：期望 " + expected + "，实际 " + actual);

  await guard();
  await p.goto(origin + "/");
  await guard();
  // 剪贴板换成记在页面里的假实现，不碰系统剪贴板
  await p.evaluate(() => {
    window.__copied = [];
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (text) => { window.__copied.push(text); } } });
  });
  const lastCopied = () => p.evaluate(() => window.__copied.at(-1));

  // 入口在侧栏顶部的「更多」菜单里；运行记号和提示在「更多」按钮上
  const more = p.getByRole("button", { name: "更多", exact: true });
  const openEntry = async () => {
    await more.click();
    await p.getByRole("menuitem", { name: "本地 API 服务" }).click();
  };
  const entryIs = (value) => p.locator('[data-local-api-entry="' + value + '"]').waitFor();
  // 窗口开着时页面其余部分对读屏隐藏，按角色找不到入口按钮，读它的提示要按属性找
  const entryTitle = () => p.locator("[data-local-api-entry]").getAttribute("title");
  const dialog = p.getByRole("dialog", { name: "本地 API 服务" });
  const status = dialog.locator("[data-local-api-status]");
  const statusIs = (value) => dialog.locator('[data-local-api-status="' + value + '"]').waitFor();
  const enable = dialog.getByRole("switch", { name: "开启本地 API 服务" });
  const host = dialog.getByLabel("监听地址");
  const port = dialog.getByLabel("端口");
  const key = dialog.getByLabel("访问密钥", { exact: true });
  const mailbox = dialog.getByLabel("邮箱", { exact: true });
  const token = dialog.locator("[data-local-api-token]");
  const examples = dialog.locator("[data-local-api-example]");
  const save = dialog.getByRole("button", { name: "保存并应用" });
  const footerError = dialog.locator("footer [role=alert]");
  const toastSays = (text) => p.locator("[data-sonner-toast]").filter({ hasText: text }).first().waitFor();
  const saved = () => p.evaluate(async () => (await (await import("/src/ipc/index.ts")).api.localApiState()));
  // 反复查到条件成立为止。这里的 waitForFunction 不等异步的判断函数出结果，所以自己轮询
  const until = async (check, what, timeout = 8000) => {
    for (const end = Date.now() + timeout; ;) {
      if (await check()) return;
      assert(Date.now() < end, "等待超时：" + what);
      await p.waitForTimeout(100);
    }
  };

  // ---- 默认值：关闭、所有网卡、要求令牌，密钥已经生成 ----
  await entryIs("stopped");
  eq(await more.locator("span[aria-hidden]").count(), 0, "没开启时「更多」按钮上不应有记号");
  await openEntry();
  await dialog.waitFor();
  await statusIs("stopped");
  eq(await status.innerText(), "未运行", "默认状态");
  eq(await enable.getAttribute("aria-checked"), "false", "默认不开启");
  eq(await host.inputValue(), "0.0.0.0", "默认监听地址");
  eq(await port.inputValue(), "18765", "默认端口");
  assert(await dialog.getByRole("radio", { name: /^验证令牌/ }).isChecked(), "默认要求令牌");
  eq(await key.getAttribute("type"), "password", "访问密钥默认不显示");
  assert(/^[0-9a-f]{32}$/.test(await key.inputValue()), "第一次打开时应已生成访问密钥");
  assert(await dialog.getByRole("alert").filter({ hasText: "任何人都能读取" }).count() === 0, "验证令牌时不应有警告");

  // ---- 单独令牌与测试向量一致，示例地址带上它 ----
  await key.fill(KEY);
  await mailbox.fill("User@Example.com");
  await dialog.locator('[data-local-api-token]:text-is("' + VECTOR + '")').waitFor();
  eq(await examples.nth(0).innerText(), "http://127.0.0.1:18765/api/mails/latest?email=user@example.com&token=" + VECTOR, "最新一封的地址");
  eq(await examples.nth(1).innerText(), "http://127.0.0.1:18765/api/mails/latest?email=user@example.com&refresh=1&token=" + VECTOR, "先收取的地址");
  eq(await examples.nth(2).innerText(), "http://127.0.0.1:18765/api/mails?email=user@example.com&limit=20&token=" + VECTOR, "列表的地址");
  await dialog.getByRole("button", { name: "复制单独令牌" }).click();
  eq(await lastCopied(), VECTOR, "复制的单独令牌");
  await dialog.getByRole("button", { name: "复制「最新一封」的地址" }).click();
  eq(await lastCopied(), await examples.nth(0).innerText(), "复制的地址");
  await dialog.getByRole("button", { name: "显示访问密钥" }).click();
  eq(await key.getAttribute("type"), "text", "点了显示之后应看得到访问密钥");
  await dialog.getByRole("button", { name: "复制访问密钥" }).click();
  eq(await lastCopied(), KEY, "复制的访问密钥");
  await dialog.getByText("有还没保存的改动", { exact: false }).waitFor();

  // ---- 开启并保存：状态变成正在运行，窗口不关 ----
  await enable.click();
  await save.click();
  await statusIs("running");
  eq(await status.innerText(), "正在运行：0.0.0.0:18765", "运行状态");
  await toastSays("已保存，本地 API 服务正在运行");
  assert(await dialog.isVisible(), "保存后窗口应留着");
  eq((await saved()).settings.key, KEY, "保存的访问密钥");
  await dialog.getByText("地址里的 127.0.0.1 只能在本机访问", { exact: false }).waitFor();
  // 不打开窗口也看得出服务开着
  await entryIs("running");
  assert((await entryTitle()).split("\n").includes("本地 API 服务（正在运行：0.0.0.0:18765）"), "「更多」按钮的提示：" + await entryTitle());
  eq(await p.locator("[data-more-entry] [data-more-dot]").count(), 1, "「更多」按钮上应有运行记号");

  // ---- 密钥太短、端口越界：不保存，在底部说明原因 ----
  await key.fill("short");
  eq(await token.innerText(), "—", "密钥不合格时不显示令牌");
  await save.click();
  await footerError.filter({ hasText: "访问密钥要 16 到 128 位" }).waitFor();
  eq((await saved()).settings.key, KEY, "不合格的密钥不应保存");
  await key.fill(KEY);
  await port.fill("70000");
  await dialog.locator("form").evaluate((form) => form.noValidate = true);
  await save.click();
  await footerError.filter({ hasText: "端口要在 1 到 65535 之间" }).waitFor();
  eq((await saved()).settings.port, 18765, "越界的端口不应保存");

  // ---- 端口被占用：设置已保存，状态里写明原因；换回可用端口后恢复 ----
  await port.fill("18766");
  await save.click();
  await statusIs("error");
  assert((await status.innerText()).includes("端口 18766 已被别的程序占用，请换一个端口"), "应写明端口被占用");
  await footerError.filter({ hasText: "端口 18766 已被别的程序占用" }).waitFor();
  eq((await saved()).settings.port, 18766, "监听失败时设置仍然保存");
  await entryIs("error");
  assert((await entryTitle()).includes("端口 18766 已被别的程序占用"), "入口按钮应提示没有运行的原因");
  await port.fill("18765");
  await save.click();
  await statusIs("running");

  // ---- 监听地址：不是 IP 的不收，localhost 存成 127.0.0.1 ----
  for (const wrong of ["mail.example.com", "01.2.3.4", ":::", "256.1.1.1"]) {
    await host.fill(wrong);
    await save.click();
    await footerError.filter({ hasText: "监听地址要填 IP 地址" }).waitFor();
    eq((await saved()).settings.host, "0.0.0.0", "不是 IP 的监听地址不应保存：" + wrong);
    await host.fill("0.0.0.0");
    await footerError.filter({ hasText: "监听地址要填 IP 地址" }).waitFor({ state: "detached" }).catch(() => {});
    eq(await footerError.innerText(), "", "改动之后应清掉上一次的错误");
  }
  await host.fill("localhost");
  await save.click();
  await dialog.locator('[data-local-api-status="running"]:has-text("127.0.0.1:18765")').waitFor();
  eq(await host.inputValue(), "127.0.0.1", "localhost 应存成 127.0.0.1");
  await host.fill("0.0.0.0");
  await save.click();
  await dialog.locator('[data-local-api-status="running"]:has-text("0.0.0.0:18765")').waitFor();

  // ---- 重新生成访问密钥：换成新的 32 位，旧令牌随之变化 ----
  await dialog.getByRole("button", { name: "重新生成" }).click();
  await p.waitForFunction((old) => document.querySelector("[data-local-api-token]")?.textContent?.length === 64 && document.querySelector("[data-local-api-token]").textContent !== old, VECTOR);
  assert(/^[0-9a-f]{32}$/.test(await key.inputValue()), "重新生成的访问密钥应是 32 位十六进制");
  eq((await saved()).settings.key, KEY, "重新生成后要保存才生效");
  await key.fill(KEY);
  await dialog.locator('[data-local-api-token]:text-is("' + VECTOR + '")').waitFor();

  // ---- 关闭窗口：焦点回到入口按钮；再打开时是保存过的设置 ----
  await dialog.getByRole("button", { name: "关闭" }).last().click();
  await dialog.waitFor({ state: "hidden" });
  // 焦点在窗口卸载后的下一拍才交还
  await p.waitForFunction(() => document.activeElement?.getAttribute("aria-label") === "更多");
  // 菜单项的名称固定，运行状态写在它下面
  await more.click();
  const apiItem = p.getByRole("menuitem", { name: "本地 API 服务", exact: true });
  eq(await p.evaluate((id) => document.getElementById(id)?.textContent, await apiItem.getAttribute("aria-describedby")), "正在运行：0.0.0.0:18765", "菜单项里写着运行状态");
  await p.keyboard.press("Escape");
  await apiItem.waitFor({ state: "detached" });

  // ---- 账号右键：复制读取最新一封的地址，带上这个邮箱的单独令牌 ----
  const row = p.locator("[data-account-id]").first();
  const email = await row.evaluate(async (node) => {
    const { api } = await import("/src/ipc/index.ts");
    return (await api.accountList()).find((account) => String(account.id) === node.dataset.accountId).email;
  });
  const expectedToken = await p.evaluate(async ([secret, address]) => {
    const encode = (text) => new TextEncoder().encode(text);
    const hmacKey = await crypto.subtle.importKey("raw", encode(secret), { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
    return Array.from(new Uint8Array(await crypto.subtle.sign("HMAC", hmacKey, encode(address))), (b) => b.toString(16).padStart(2, "0")).join("");
  }, [KEY, email.toLowerCase()]);
  const copyFromMenu = async () => {
    await row.click({ button: "right" });
    await p.getByRole("menuitem", { name: "复制本地 API 地址" }).click();
  };
  await copyFromMenu();
  await toastSays("已复制读取最新一封邮件的地址");
  eq(await lastCopied(), "http://127.0.0.1:18765/api/mails/latest?email=" + email.toLowerCase() + "&token=" + expectedToken, "右键复制的地址");

  // ---- 不验证：出现警告，不显示令牌，地址里不带令牌 ----
  await openEntry();
  await dialog.waitFor();
  await statusIs("running");
  eq(await key.inputValue(), KEY, "再打开时应是保存过的访问密钥");
  await dialog.getByRole("radio", { name: /^不验证/ }).check();
  await dialog.getByRole("alert").filter({ hasText: "能连上这个端口的任何人都能读取所有邮箱的邮件" }).waitFor();
  eq(await token.count(), 0, "不验证时不显示单独令牌");
  await mailbox.fill("user@example.com");
  eq(await examples.nth(0).innerText(), "http://127.0.0.1:18765/api/mails/latest?email=user@example.com", "不验证时的地址");
  await save.click();
  await toastSays("已保存，本地 API 服务正在运行");
  eq((await saved()).settings.auth, "none", "保存的验证方式");
  await p.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  const copiedBefore = await p.evaluate(() => window.__copied.length);
  await copyFromMenu();
  await p.waitForFunction((count) => window.__copied.length > count, copiedBefore);
  eq(await lastCopied(), "http://127.0.0.1:18765/api/mails/latest?email=" + email.toLowerCase(), "不验证时右键复制的地址");

  // ---- 停止服务后右键复制：提示还没有运行，可以直接去开启 ----
  await openEntry();
  await dialog.waitFor();
  await dialog.getByRole("radio", { name: /^验证令牌/ }).check();
  await enable.click();
  await save.click();
  await statusIs("stopped");
  await toastSays("已保存，本地 API 服务已停止");
  await p.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  const copies = await p.evaluate(() => window.__copied.length);
  await copyFromMenu();
  const off = p.locator("[data-sonner-toast]").filter({ hasText: "本地 API 服务还没有运行" }).first();
  await off.waitFor();
  eq(await p.evaluate(() => window.__copied.length), copies, "服务没运行时不应复制地址");
  await off.getByRole("button", { name: "去开启" }).click();
  await dialog.waitFor();
  await statusIs("stopped");

  // ---- 允许脚本领取和标记邮箱：默认关闭，只在验证令牌时能打开，打开后多一条领取示例 ----
  const claim = dialog.getByRole("switch", { name: "允许脚本领取和标记邮箱" });
  const claimHint = dialog.locator("[data-local-api-claim-hint]");
  const claimExample = examples.filter({ hasText: "/api/accounts/claim" });
  eq(await claim.getAttribute("aria-checked"), "false", "领取开关默认关闭");
  assert(!(await claim.isDisabled()), "验证令牌时可以打开");
  const claimText = await claimHint.innerText();
  assert(claimText.includes("访问密钥") && claimText.includes("默认关闭"), "说明写着访问密钥、默认关闭：" + claimText);
  eq(await examples.count(), 4, "开关关着时示例还是 4 条");
  eq(await claimExample.count(), 0, "开关关着时没有领取示例");
  await claim.click();
  eq(await claim.getAttribute("aria-checked"), "true", "打开了领取开关");
  await dialog.getByText("有还没保存的改动", { exact: false }).waitFor();
  eq(await examples.count(), 5, "打开后多一条示例");
  const command = (secret) => 'curl -X POST -H "Authorization: Bearer ' + secret + '" http://127.0.0.1:18765/api/accounts/claim';
  eq(await examples.nth(4).innerText(), command("访问密钥"), "领取示例排在最后，访问密钥没显示时只写占位");
  await dialog.getByRole("button", { name: "复制「领取一个未用邮箱」的命令" }).click();
  eq(await lastCopied(), command(KEY), "复制出来带真实的访问密钥");
  await dialog.getByRole("button", { name: "显示访问密钥" }).click();
  eq(await examples.nth(4).innerText(), command(KEY), "点了显示以后示例里写真实的访问密钥");
  // 不验证：开关关掉并置灰，说明写只认访问密钥，领取示例消失
  await dialog.getByRole("radio", { name: /^不验证/ }).check();
  eq(await claim.getAttribute("aria-checked"), "false", "选不验证时开关关掉");
  assert(await claim.isDisabled(), "不验证时开关置灰");
  assert((await claimHint.innerText()).includes("只认访问密钥"), "说明写只认访问密钥：" + await claimHint.innerText());
  eq(await claimExample.count(), 0, "领取示例消失");
  // 切回验证令牌：不会自己打开；打开并保存，再打开窗口仍是开着的
  await dialog.getByRole("radio", { name: /^验证令牌/ }).check();
  eq(await claim.getAttribute("aria-checked"), "false", "切回验证令牌时不会自己打开");
  await claim.click();
  await save.click();
  await until(async () => (await saved()).settings.allowClaim === true, "保存了领取开关");
  eq((await saved()).settings.auth, "token", "保存的验证方式");
  await dialog.getByText("有还没保存的改动", { exact: false }).waitFor({ state: "detached" });
  await dialog.getByRole("button", { name: "关闭" }).last().click();
  await dialog.waitFor({ state: "hidden" });
  await openEntry();
  await dialog.waitFor();
  await statusIs("stopped");
  eq(await claim.getAttribute("aria-checked"), "true", "再打开窗口仍是开着的");
  eq(await claimExample.count(), 1, "领取示例还在");

  await entryIs("stopped");

  // ---- 读取设置失败：窗口里说明原因并可以重试，不是一片空白 ----
  await p.goto(origin + "/?localApiFail=1");
  await guard();
  await openEntry();
  await dialog.waitFor();
  const failed = dialog.getByRole("alert").filter({ hasText: "模拟：读取本地 API 设置失败" });
  await failed.waitFor();
  eq(await save.count(), 0, "读不到设置时不应显示表单");
  await failed.getByRole("button", { name: "重试" }).click();
  await statusIs("stopped");
  eq(await host.inputValue(), "0.0.0.0", "重试成功后应显示设置");
  await p.goto(origin + "/");
  await guard();

  return "本地 API 服务：设置窗口与右键复制验收通过";
}
