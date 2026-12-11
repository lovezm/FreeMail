// 本机 Vite + Chromium；先验浏览器预览，再在新页面内替换桌面 IPC，不连接 GitHub、不下载文件。
// pnpm dev
// npx --package @playwright/cli playwright-cli -s=release-preview open 'http://localhost:1420/?empty=1&fail=0'
// npx --package @playwright/cli playwright-cli -s=release-preview run-code --filename=tests/browser/check-updates.playwright.js
// npx --package @playwright/cli playwright-cli -s=release-preview close
async p => {
  const assert = (v, message) => { if (!v) throw Error(message); };
  const url = new URL(p.url());
  assert(["localhost", "127.0.0.1"].includes(url.hostname) && url.searchParams.get("empty") === "1", "仅可测试本地空预览");
  assert(await p.evaluate(() => !("__TAURI_INTERNALS__" in window)), "禁止使用真实桌面会话");
  const footer = page => page.locator('aside footer[aria-label="软件版本与更新"]');
  const preview = footer(p);
  const previewVersion = await p.evaluate(async () => (await import("/src/ipc/index.ts")).api.appVersion());
  await preview.getByText("v" + previewVersion, { exact: true }).waitFor();
  const homeUrl = "https://github.com/lovezm/FreeMail";
  const home = page => footer(page).getByRole("link", { name: "打开 GitHub 项目主页" });
  assert(await home(p).getAttribute("href") === homeUrl && await home(p).getAttribute("target") === "_blank", "浏览器主页链接应指向仓库并另开标签页");
  await preview.getByRole("button", { name: "检测更新" }).click();
  await preview.getByText("模拟结果：尚未找到公开的正式版本。", { exact: true }).waitFor();

  const w = await p.context().newPage();
  const external = [];
  try {
    await w.route("**/*", r => {
      if (new URL(r.request().url()).origin === url.origin) return r.continue();
      external.push(r.request().url()); return r.abort();
    });
    await w.addInitScript(() => {
      const s = window.updateQA = { checks: 0, opens: 0, homes: [], hold: null, next: "pending", openFails: false };
      window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
      window.__TAURI_INTERNALS__ = {
        transformCallback() { return 1; },
        invoke: async (command, args = {}) => {
          if (command === "plugin:app|version") return "3.9.7";
          if (command === "check_app_update") {
            s.checks++;
            if (Object.keys(args).length) throw Error("不应传入账号或地址");
            if (s.next === "pending") await new Promise(resolve => { s.hold = resolve; });
            if (s.next === "error") throw { code: "update_network", message: "网络不可用（测试）。" };
            return { status: s.next === "ahead" ? "upToDate" : s.next, latestVersion: s.next === "available" ? "3.10.0" : s.next === "upToDate" ? "3.9.7" : s.next === "ahead" ? "3.8.0" : null };
          }
          if (command === "mail_open_link") { s.homes.push(args.url); return; }
          if (command === "open_app_releases") {
            if (Object.keys(args).length) throw Error("打开发布页不应接收外部地址");
            s.opens++; if (s.openFails) throw Error("测试打开浏览器失败"); return;
          }
          if (["account_list", "group_list", "server_list", "alias_list"].includes(command)) return [];
          if (command === "receive_status") return null;
          if (command === "mail_list") return { items: [], total: 0 };
          if (command.startsWith("plugin:event|")) return 1;
          throw Error("未预期的接口：" + command);
        },
      };
    });
    await w.goto(url.href);
    const f = footer(w);
    await f.getByText("v3.9.7", { exact: true }).waitFor();
    assert(await w.evaluate(() => window.updateQA.checks === 0), "启动只能读取本机版本");
    await home(w).focus();
    await home(w).press("Enter");
    await w.waitForFunction(() => window.updateQA.homes.length === 1);
    assert(await w.evaluate(u => window.updateQA.homes[0] === u && !window.updateQA.checks && !window.updateQA.opens, homeUrl), "主页图标只打开项目仓库，不检测更新或打开发行页");
    assert(w.url() === url.href, "邮箱窗口不应被主页替换");
    const check = f.getByRole("button", { name: "检测更新", exact: true });
    const open = f.getByRole("button", { name: "打开官方发布页" });
    await check.evaluate(el => { el.click(); el.click(); });
    await w.waitForFunction(() => !!window.updateQA.hold);
    assert(await f.getByRole("button", { name: "正在检测…" }).isDisabled(), "检测时必须锁定");
    await w.evaluate(() => { window.updateQA.next = "available"; window.updateQA.hold(); });
    await f.getByText(/发现新版本 v3\.10\.0/).waitFor();
    // 只允许运行一个实例：旧版没退出时打开新版只会叫出旧窗口，所以提示里要写清先退出旧版
    assert((await f.getByRole("status").innerText()).includes("安装或打开新版前先退出正在运行的旧版，留在托盘里的要在托盘菜单里选「退出 FreeMail」。"), "新版本提示应提醒先退出旧版");
    assert(await w.evaluate(() => window.updateQA.opens === 0 && window.updateQA.checks === 1), "不应自动开网页或重复检测");
    await w.evaluate(() => { window.updateQA.openFails = true; });
    await open.click(); await f.getByRole("alert").waitFor();
    await w.evaluate(() => { window.updateQA.openFails = false; });
    await open.click();
    assert(await w.evaluate(() => window.updateQA.opens === 2), "可重试打开官方发布页");
    for (const [next, text] of [["upToDate", "已是最新版本。"], ["ahead", "没有比当前版本更新的正式发布。"], ["noRelease", "尚未找到公开的正式版本。"], ["error", "网络不可用（测试）。"]]) {
      await w.evaluate(value => { window.updateQA.next = value; }, next);
      await check.click(); await f.getByText(text, { exact: true }).waitFor();
      assert(await open.count() === 0, "无新版本时不显示下载入口");
    }
    await w.evaluate(() => { window.updateQA.next = "available"; });
    await f.getByRole("button", { name: "重新检测" }).click();
    await open.waitFor();
    assert(external.length === 0, "前端不直接对外请求或下载");
    return "通过：左下角实际版本、手动检测、防连点、无发布／最新／新版本、离线重试和显式打开发行页。";
  } finally { await w.close(); }
}
