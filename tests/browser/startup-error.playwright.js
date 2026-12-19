// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号。
// 覆盖启动失败时的说明页（模拟数据见 src/ipc/mockStartup.ts）：
// 十二类启动失败（钥匙串、密钥文件、钥匙串里没有主密钥、密钥文件不在、主密钥和库对不上、库比程序新、升级前没能留副本、升级没成功、
// 被占用、损坏、读写出错、其他）各自显示说明页，主界面不挂；
// 预览横幅、标题、原因、处理办法、四个按钮都在，焦点在「重试」上；能滚动的正文容器本身不设拖动区域、里面那层撑满可见高度；
// 最小窗口下内容超出一屏时，打开停在顶部，不因焦点落在「重试」上把标题滚走；
// 数据目录以 ~ 开头，页面上没有用户目录名、邮箱地址和令牌
// （其他类的原始说明里故意混进外壳漏换的用户目录、虚构邮箱和 40 位令牌，验证界面兜底打码）；
// 钥匙串的说明按 macOS、Windows、Linux 分开写，密钥文件出问题时不提钥匙串；
// 主密钥找不到、对不上时按系统写主密钥在哪（钥匙串访问、凭据管理器、密钥环），密钥文件不在时不提系统的密钥存储，
// 都写明没有生成新密钥或没改数据、换电脑走「备份与恢复」、从头开始只改名不删，也没有删除或改名的按钮；库比程序新时列出两份可以退回的副本和退回步骤
// （三个文件挪走另存、不覆盖不删除），损坏时的换用步骤同样只挪不删，并提醒副本可能很旧；
// 升级前没能留副本时说明没有升级、提到磁盘空间和可以删的 upgrade-tmp- 文件夹；升级没成功时写出刚留下的副本名、说明已整体撤回、最多留两份；
// 后端真会给出的另外三种情况：拿不到数据目录（显示数据目录置灰）、库比程序新但没有能退回的副本（不说「下面列出的」）、
// 升级没成功而里层是库被占着（按被占着说，照样写出刚留的副本）；原始说明里的「[数据目录]」原样显示；
// 复制诊断信息：有版本、系统、类别、错误码、结构版本，没有数据目录、邮箱地址、用户目录名和令牌，页底说明如实列全这几项（含副本名和复制时间）；
// 剪贴板写不进时给全选好的只读文本框；
// 重试、显示数据目录、退出在预览里报错，原因写在状态行；问启动情况本身出错、不带参数、参数不认识时都照常进入主界面。
// 地址参数：从根地址起跑，脚本自己带上 ?fail=0&startupFail=<类别> 刷新页面。
// 启动 pnpm dev 后，在项目根目录运行：
//   npx --package @playwright/cli playwright-cli -s=startup-error open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=startup-error run-code --filename=tests/browser/startup-error.playwright.js
//   npx --package @playwright/cli playwright-cli -s=startup-error close
async (p) => {
  const assert = (ok, message) => { if (!ok) throw Error(message); };
  const guard = async () => {
    assert(["localhost", "127.0.0.1"].includes(new URL(p.url()).hostname), "仅限本地开发预览");
    await p.getByText("预览模式：", { exact: false }).waitFor();
    assert(await p.evaluate(() => !("__TAURI_INTERNALS__" in window)), "禁止在真实桌面邮箱运行");
  };
  const origin = new URL(p.url()).origin;
  // 反复查到条件成立为止。这里的 waitForFunction 不等异步的判断函数出结果，所以自己轮询
  const until = async (check, what, timeout = 15000) => {
    for (const end = Date.now() + timeout; ;) {
      const value = await check();
      if (value) return value;
      assert(Date.now() < end, "等待超时：" + what);
      await p.waitForTimeout(100);
    }
  };
  // 剪贴板换成记录，不碰系统剪贴板
  const recordClipboard = () => p.evaluate(() => {
    window.__copied = [];
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (text) => { window.__copied.push(text); } } });
  });
  const refuseClipboard = () => p.evaluate(() => {
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async () => { throw new DOMException("不允许写剪贴板", "NotAllowedError"); } } });
  });
  const copiedCount = () => p.evaluate(() => window.__copied.length);
  const lastCopied = () => p.evaluate(() => window.__copied[window.__copied.length - 1]);
  const EMAIL_LIKE = /[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+\.[A-Za-z]/;
  const MAC_HOME = /\/Users\/(?!\*\*\*)[^/\s]+/;
  const WINDOWS_HOME = /[A-Za-z]:\\Users\\(?!\*\*\*)/;
  // 和 mockStartup.ts 里的虚构令牌一样
  const TOKEN = "Zx9kQ2mV7pL4tR8wB1nC6dF3gH5jK0sA2eY7uI9o";
  const clean = (text, what) => {
    assert(!EMAIL_LIKE.test(text), what + "里不应有邮箱地址：" + EMAIL_LIKE.exec(text)?.[0]);
    assert(!MAC_HOME.test(text), what + "里不应有用户目录名：" + MAC_HOME.exec(text)?.[0]);
    assert(!WINDOWS_HOME.test(text), what + "里不应有 Windows 用户目录名");
    assert(!text.includes(TOKEN) && !text.includes("someone"), what + "里不应有令牌和用户名");
  };
  const page = () => p.locator("[data-startup-error]");
  const buttons = () => page().locator("button").evaluateAll(els => els.map(el => el.textContent.trim()));
  const status = () => page().locator("[data-startup-status]").innerText();
  const open = async (query) => {
    await p.goto(origin + "/?fail=0" + query);
    await guard();
    await page().waitFor();
    await recordClipboard();
    return page().innerText();
  };
  const KINDS = {
    keyring: { kind: "keyring", title: "读不到加密数据用的密钥", phrases: ["点「重试」", "钥匙串"] },
    keyfile: { kind: "key_file", title: "本机的密钥文件读不出来", phrases: ["master.key", "不要随手删掉", "还没有 freemail.db"] },
    keymissing: {
      kind: "key_missing", title: "找不到加密数据用的主密钥",
      phrases: ["没有生成新密钥", "没有改动任何数据", "钥匙串访问", "com.freemail.desktop", "master-key", "搜不到说明这一条已经不在了", "时间机器",
        "master.key", "拷文件夹带不过来", "备份与恢复", "先点「显示数据目录」", "再点「退出」", "改个名字", "没有删掉", "存一把新的主密钥"],
    },
    keyfilemissing: {
      kind: "key_file_missing", title: "数据目录里的密钥文件不见了",
      phrases: ["master.key", "没有生成新密钥", "没有改动任何数据", "整机备份", "只拷了 freemail.db", "先点「显示数据目录」", "改个名字", "没有删掉", "改了名的旧文件夹"],
    },
    keymismatch: {
      kind: "key_mismatch", title: "本机的主密钥和这份数据对不上",
      phrases: ["解不开", "另一台电脑", "悄悄换过一把新密钥", "没有改动任何数据", "钥匙串访问", "master.key", "拷文件夹带不过来", "备份与恢复",
        "先点「显示数据目录」", "改个名字", "没有删掉", "这台电脑现在的主密钥"],
    },
    newer: { kind: "schema_newer", title: "这份数据来自更新版本的 FreeMail", phrases: ["第 22 版", "第 21 版", "装回新版本", "没有改动这份数据", "下面列出的"] },
    busy: { kind: "db_busy", title: "数据库正被别的程序占着", phrases: ["另一个 FreeMail", "网盘"] },
    corrupt: {
      kind: "db_corrupt", title: "数据库文件读不出来",
      phrases: ["先不要删除", "pre-restore-", "pre-upgrade-", "三个文件一起挪进去", "退回前的数据", "很久以前", "副本之后的新数据", "别删"],
    },
    storage: { kind: "storage", title: "读写数据目录时出错", phrases: ["剩余空间", "能不能读写", "[数据目录]/freemail.db"] },
    other: { kind: "other", title: "FreeMail 没能启动", phrases: ["复制诊断信息", "维护者"] },
    copy: { kind: "upgrade_copy", title: "升级前没能留下副本，所以没有升级", phrases: ["没有升级", "磁盘空间", "有损坏", "upgrade-tmp-", "第 20 版", "第 21 版"] },
    upgrade: { kind: "upgrade_failed", title: "数据库升级没有成功", phrases: ["整体撤回", "pre-upgrade-v20-20261213-101500", "装回之前的版本", "最多保留最近两份"] },
  };
  // 退回、换用副本的步骤只挪不删：不能再出现覆盖、删掉 -wal 的写法
  const NOT_DESTRUCTIVE = ["覆盖", "删掉同目录"];
  // 能滚动的容器本身不能设拖动区域：Windows、Linux 上点滚动条时按下的就是它，会变成拖窗口
  const scrollDrag = () => page().locator("[data-tauri-drag-region]").evaluateAll(els => els.filter(el => ["auto", "scroll"].includes(getComputedStyle(el).overflowY)).map(el => el.className));
  // 滚动容器里那一层撑满可见高度，空白处照样能拖
  const fillsScroller = () => page().evaluate(el => {
    const scroller = [...el.querySelectorAll("div")].find(node => getComputedStyle(node).overflowY === "auto");
    const inner = scroller?.firstElementChild;
    return !!inner && inner.hasAttribute("data-tauri-drag-region") && inner.getBoundingClientRect().height >= scroller.clientHeight - 1;
  });
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("准备");
  await p.goto(origin + "/?fail=0");
  await guard();

  for (const [param, expected] of Object.entries(KINDS)) {
    at("类别 " + param);
    const text = await open("&startupFail=" + param + "&startupOs=macos");
    assert(await page().getAttribute("data-startup-error") === expected.kind, "类别：" + await page().getAttribute("data-startup-error"));
    assert(await p.locator("[data-account-id]").count() === 0, "启动失败时主界面不挂");
    assert(await page().locator("h1").innerText() === expected.title, "标题：" + await page().locator("h1").innerText());
    for (const phrase of expected.phrases) assert(text.includes(phrase), "缺少「" + phrase + "」：\n" + text);
    assert(JSON.stringify(await buttons()) === JSON.stringify(["重试", "显示数据目录", "复制诊断信息", "退出"]), "按钮：" + JSON.stringify(await buttons()));
    assert(await page().locator("header[data-tauri-drag-region]").count() === 1, "顶部要有可拖动窗口的条带");
    assert(JSON.stringify(await scrollDrag()) === "[]", "滚动容器本身设了拖动区域：" + JSON.stringify(await scrollDrag()));
    assert(await fillsScroller(), "滚动容器里那一层应撑满可见高度并能拖动窗口");
    for (const word of NOT_DESTRUCTIVE) assert(!text.includes(word), param + " 不应再写「" + word + "」：\n" + text);
    assert(await p.evaluate(() => document.activeElement?.textContent?.trim()) === "重试", "焦点应在「重试」上");
    const dataDir = await page().locator("[data-startup-data-dir]").innerText();
    assert(dataDir.startsWith("~"), "数据目录应以 ~ 开头：" + dataDir);
    clean(text, param + " 页面");
    assert((await page().locator("[data-startup-copies]").count() > 0) === (expected.kind === "schema_newer"), "只有库比程序新时列副本");
    assert((await page().locator("[data-startup-kept]").count() > 0) === (param === "upgrade"), "这几个样例里只有升级没成功的带着刚留的副本");
    results[param] = "ok";
  }

  at("钥匙串分系统");
  const keyringTexts = { macos: ["钥匙串", "再弹一次授权框"], windows: ["凭据管理器"], linux: ["密钥服务", "GNOME 密钥环"] };
  for (const [os, phrases] of Object.entries(keyringTexts)) {
    const text = await open("&startupFail=keyring&startupOs=" + os);
    for (const phrase of [...phrases, "只有已有数据时"]) assert(text.includes(phrase), os + " 缺少「" + phrase + "」：\n" + text);
    for (const other of ["钥匙串", "凭据管理器", "密钥服务"].filter(word => !phrases.includes(word))) {
      assert(!text.includes(other), os + " 不应写别的系统的「" + other + "」");
    }
    const dataDir = await page().locator("[data-startup-data-dir]").innerText();
    assert(dataDir.startsWith(os === "windows" ? "~\\" : "~/"), os + " 数据目录：" + dataDir);
    // 主密钥在数据目录的 master.key 里时，跟系统的密钥存储无关
    const fileText = await open("&startupFail=keyfile&startupOs=" + os);
    for (const word of ["钥匙串", "凭据管理器", "密钥服务", "只有已有数据时"]) assert(!fileText.includes(word), os + " 密钥文件页不应写「" + word + "」");
  }

  at("主密钥找不到、对不上分系统");
  // 主密钥在系统的密钥存储里时按系统写它在哪（工具里实际看到的名字）；在 master.key 里时不提系统的密钥存储，也不写换电脑那一条
  const storeTexts = {
    macos: { phrases: ["钥匙串访问"], name: "master-key", missing: ["搜不到说明这一条已经不在了", "时间机器"] },
    windows: { phrases: ["凭据管理器", "「Windows 凭据」下的「普通凭据」"], name: "master-key.com.freemail.desktop", missing: ["换了账户"] },
    linux: { phrases: ["密钥环", "GNOME 密钥环"], name: "keyring:master-key@com.freemail.desktop", missing: ["原来的密钥环"] },
  };
  const storeWords = ["钥匙串", "凭据管理器", "密钥环"];
  for (const [os, store] of Object.entries(storeTexts)) {
    for (const param of ["keymissing", "keymismatch"]) {
      const text = await open("&startupFail=" + param + "&startupOs=" + os);
      for (const phrase of [...store.phrases, store.name, "com.freemail.desktop", "备份与恢复", "改个名字"]) {
        assert(text.includes(phrase), os + " " + param + " 缺少「" + phrase + "」：\n" + text);
      }
      // 找不到时怎么找回只写在找不到那一页
      for (const phrase of store.missing) assert(text.includes(phrase) === (param === "keymissing"), os + " " + param + "「" + phrase + "」");
      for (const other of storeWords.filter(word => !store.phrases.some(phrase => phrase.includes(word)))) {
        assert(!text.includes(other), os + " " + param + " 不应写别的系统的「" + other + "」");
      }
      assert(await page().locator("[data-startup-key-store]").count() === 1, os + " " + param + " 有一条按系统写的主密钥位置");
      // 技术名称等宽、不在连字符处折行
      const names = await page().locator("[data-startup-key-store] code").evaluateAll(els => els.map(el => [el.textContent, getComputedStyle(el).whiteSpace]));
      assert(names.some(([name, wrap]) => name === store.name && wrap === "nowrap"), os + " " + param + " 技术名称：" + JSON.stringify(names));
      assert(names.every(([, wrap]) => wrap === "nowrap"), os + " " + param + " 技术名称都不折行：" + JSON.stringify(names));
      assert(JSON.stringify(await buttons()) === JSON.stringify(["重试", "显示数据目录", "复制诊断信息", "退出"]), "不给删除或改名的按钮");
    }
    const fileText = await open("&startupFail=keyfilemissing&startupOs=" + os);
    // 数据目录一栏里有 com.freemail.desktop，这里看钥匙串条目的账户名 master-key
    for (const word of [...storeWords, "密钥服务", "master-key", "拷文件夹带不过来"]) assert(!fileText.includes(word), os + " 密钥文件不在时不应写「" + word + "」");
    assert(await page().locator("[data-startup-key-store]").count() === 0, os + " 密钥文件不在时不写系统的密钥存储");
  }

  at("窗口最小时内容超出一屏");
  // tauri.conf.json 的最小窗口：内容超出时出滚动条，焦点落在「重试」上但不把标题滚出视野
  const viewport = p.viewportSize();
  await p.setViewportSize({ width: 900, height: 600 });
  try {
    await open("&startupFail=newer");
    const scroller = await page().evaluate(el => {
      const node = [...el.querySelectorAll("div")].find(div => getComputedStyle(div).overflowY === "auto");
      return { top: node.scrollTop, overflow: node.scrollHeight > node.clientHeight };
    });
    assert(scroller.overflow, "最小窗口下这一页应超出一屏，否则这一步测不到东西");
    assert(scroller.top === 0, "打开时应停在顶部，实际滚到了 " + scroller.top);
    assert(await p.evaluate(() => document.activeElement?.textContent?.trim()) === "重试", "焦点照样在「重试」上");
    // 三类主密钥说明页更长：同样停在顶部，滚到底四个按钮都在可见范围里
    for (const param of ["newer", "keymissing", "keyfilemissing", "keymismatch"]) {
      await open("&startupFail=" + param + "&startupOs=windows");
      const seen = await page().evaluate(el => {
        const node = [...el.querySelectorAll("div")].find(div => getComputedStyle(div).overflowY === "auto");
        const top = node.scrollTop;
        node.scrollTop = node.scrollHeight;
        const box = node.getBoundingClientRect();
        const buttons = [...el.querySelectorAll("button")].map(button => {
          const rect = button.getBoundingClientRect();
          const inBox = rect.top >= box.top - 1 && rect.bottom <= box.bottom + 1;
          const inWindow = rect.top >= 0 && rect.bottom <= window.innerHeight + 1;
          return { name: button.textContent.trim(), inside: inBox && inWindow && rect.height > 0 };
        });
        return { top, overflow: node.scrollHeight > node.clientHeight, buttons };
      });
      assert(seen.top === 0, param + " 打开时应停在顶部，实际滚到了 " + seen.top);
      assert(JSON.stringify(seen.buttons.map(b => b.name)) === JSON.stringify(["重试", "显示数据目录", "复制诊断信息", "退出"]), param + " 按钮：" + JSON.stringify(seen.buttons));
      assert(seen.buttons.every(b => b.inside), param + " 滚到底时四个按钮都看得到：" + JSON.stringify(seen.buttons));
      if (param !== "newer") assert(seen.overflow, param + " 最小窗口下这一页应超出一屏，否则这一步测不到东西");
    }
  } finally {
    if (viewport) await p.setViewportSize(viewport);
  }

  at("库比程序新的副本列表");
  const newerText = await open("&startupFail=newer");
  const copies = page().locator("[data-startup-copy]");
  assert(await copies.count() === 2, "两份副本：" + await copies.count());
  assert(await copies.first().getAttribute("data-startup-copy") === "pre-upgrade-v21-20261210-091500", "新的在前");
  assert((await copies.first().innerText()).includes("和本程序一致"), "第一份和本程序一致");
  assert(!(await copies.nth(1).innerText()).includes("和本程序一致") && (await copies.nth(1).innerText()).includes("自动升级到第 21 版"), "第二份打开时会升级");
  for (const phrase of ["三个文件一起挪进去", "退回前的数据", "freemail.db-wal", "freemail.db-shm", "拷到数据目录", "副本之后的新数据", "别删", "按同样的办法换回来"]) {
    assert(newerText.includes(phrase), "退回步骤缺少「" + phrase + "」");
  }

  at("后端真会给出的另外三种情况");
  // 拿不到数据目录：显示数据目录置灰，写明不知道在哪
  const nodirText = await open("&startupFail=nodir");
  assert(await page().getAttribute("data-startup-error") === "other", "拿不到数据目录时按其他类说");
  assert(await page().locator("[data-startup-data-dir]").innerText() === "没能确定数据目录在哪里", "数据目录一栏：\n" + nodirText);
  assert(await page().getByRole("button", { name: "显示数据目录" }).isDisabled(), "显示数据目录应置灰");
  assert(await page().getByRole("button", { name: "重试" }).isEnabled(), "重试照常可点");
  // 库比程序新但没有能退回的副本：不说「下面列出的」，也不给退回步骤
  const emptyText = await open("&startupFail=newer-empty");
  assert(await page().locator("[data-startup-copies]").count() === 1 && await page().locator("[data-startup-copy]").count() === 0, "副本一栏在、但一份都没列");
  assert(emptyText.includes("没找到当前程序能用的升级前副本") && emptyText.includes("挤掉") && emptyText.includes("第 24 版"), "没有副本时的说明：\n" + emptyText);
  for (const word of ["下面列出的", "退回步骤", "更早的版本升级时不留副本"]) assert(!emptyText.includes(word), "没有副本时不应写「" + word + "」");
  // 升级没成功而里层是库被占着：按被占着说，照样写出刚留的副本，并说明重试也只留两份
  const busyText = await open("&startupFail=upgrade-busy");
  assert(await page().getAttribute("data-startup-error") === "db_busy", "按被占着说");
  assert(await page().locator("h1").innerText() === KINDS.busy.title, "标题：" + await page().locator("h1").innerText());
  const keptLine = await page().locator("[data-startup-kept]").innerText();
  assert(keptLine.includes("pre-upgrade-v20-20261213-101500") && keptLine.includes("最多保留最近两份"), "刚留的副本：" + keptLine);
  assert(busyText.includes("另一个 FreeMail"), "被占着的处理办法：\n" + busyText);
  await page().getByRole("button", { name: "复制诊断信息" }).click();
  await until(async () => await copiedCount() === 1, "upgrade-busy 复制了一份");
  const busyReport = await lastCopied();
  assert(busyReport.includes("\n类别：db_busy\n") && busyReport.includes("\n错误码：upgrade_failed\n") && busyReport.includes("\n升级前副本：pre-upgrade-v20-20261213-101500\n"), "诊断信息：\n" + busyReport);

  at("复制诊断信息");
  for (const param of ["other", "upgrade", "newer", "keymissing", "keymismatch"]) {
    await open("&startupFail=" + param + "&startupOs=windows");
    await page().getByRole("button", { name: "复制诊断信息" }).click();
    await until(async () => await copiedCount() === 1, param + " 复制了一份");
    await until(async () => (await status()) === "已复制", param + " 状态行写「已复制」");
    const report = await lastCopied();
    const lines = report.split("\n");
    assert(lines[0] === "FreeMail 启动失败详情", "报告标题：" + lines[0]);
    for (const head of ["版本：", "系统：windows aarch64", "类别：" + KINDS[param].kind, "错误码：", "结构版本：", "时间：", "原始说明："]) {
      assert(lines.some(line => line.startsWith(head)), param + " 报告缺少「" + head + "」：\n" + report);
    }
    const shownDir = await page().locator("[data-startup-data-dir]").innerText();
    assert(!report.includes(shownDir) && !lines.some(line => line.startsWith("数据目录")), "报告不带数据目录：\n" + report);
    clean(report, param + " 报告");
    if (param === "upgrade") {
      assert(lines.includes("升级前副本：pre-upgrade-v20-20261213-101500"), "升级没成功时报告写出副本名：\n" + report);
      assert(lines.includes("结构版本：库第 20 版，程序支持到第 21 版"), "结构版本：\n" + report);
    } else {
      assert(!report.includes("升级前副本："), param + " 不应有副本行");
    }
    if (param === "newer") assert(lines.includes("结构版本：库第 22 版，程序支持到第 21 版"), "结构版本：\n" + report);
    if (param === "other") {
      assert(lines.includes("结构版本：程序支持到第 21 版"), "结构版本：\n" + report);
      assert(report.includes("s***@e***.com") && report.includes("/Users/***/"), "原始说明打过码：\n" + report);
      results.otherReport = report;
    }
    const shownDetail = await page().locator("[data-startup-detail]").innerText();
    clean(shownDetail, param + " 页面上的原始说明");
    // 页面底部的说明如实列出诊断信息里有什么
    const hint = await page().getByText("诊断信息只有", { exact: false }).innerText();
    for (const item of ["版本", "系统", "类别", "错误码", "结构版本", "副本名", "复制时间", "打过码的原始说明", "不含数据目录"]) {
      assert(hint.includes(item), "页底说明缺少「" + item + "」：" + hint);
    }
  }

  at("三个动作在预览里报错");
  await open("&startupFail=storage");
  for (const [name, message] of [["重试", "浏览器预览：不会真的重新启动程序"], ["显示数据目录", "浏览器预览：不会真的打开数据目录"], ["退出", "浏览器预览：不会真的退出程序"]]) {
    await page().getByRole("button", { name, exact: true }).click();
    await until(async () => (await status()) === message, name + " 后状态行应为：" + message);
  }
  assert(await page().count() === 1 && await p.locator("[data-account-id]").count() === 0, "报错后仍停在说明页");

  at("剪贴板写不进");
  await open("&startupFail=upgrade");
  await refuseClipboard();
  await page().getByRole("button", { name: "复制诊断信息" }).click();
  const manual = page().locator("textarea[data-startup-manual]");
  await manual.waitFor();
  const manualText = await manual.inputValue();
  assert(manualText.startsWith("FreeMail 启动失败详情\n") && manualText.includes("升级前副本：pre-upgrade-v20-20261213-101500"), "手动复制框里是报告：\n" + manualText);
  clean(manualText, "手动复制框");
  assert(await manual.getAttribute("readonly") !== null, "手动复制框只读");
  await until(() => p.evaluate(() => {
    const box = document.activeElement;
    return box instanceof HTMLTextAreaElement && box.selectionStart === 0 && box.selectionEnd === box.value.length;
  }), "手动复制框获得焦点并全选");
  assert(await status() === "", "写不进时状态行不写「已复制」");

  at("照常进入主界面");
  for (const query of ["&startupFail=throw", "", "&startupFail=bogus", "&startupFail=toString"]) {
    await p.goto(origin + "/?fail=0" + query);
    await guard();
    await p.locator("[data-account-id]").first().waitFor();
    assert(await page().count() === 0, (query || "不带参数") + " 时不应显示说明页");
  }
  // 问启动情况本身出错：记进错误记录，照常挂上主界面
  await p.goto(origin + "/?fail=0&startupFail=throw");
  await guard();
  await p.locator("[data-account-id]").first().waitFor();
  const logged = await p.evaluate(async () => (await import("/src/lib/errorLog.ts")).recentErrors());
  assert(logged.some(entry => entry.source === "rejection" && entry.text.includes("模拟问启动情况时出错")), "问启动情况出错时记一条：" + JSON.stringify(logged));

  return { ok: true, ...results };
  } catch (error) {
    throw Error("【" + stage + "】" + (error && error.message ? error.message : error));
  } finally {
    await p.goto(origin + "/?fail=0").catch(() => {});
  }
}
