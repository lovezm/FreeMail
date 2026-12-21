// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号。
// 覆盖：列表里的回形针标记、「有附件」快速筛选（和未读组合、清除、命令面板切换）、阅读窗格的附件区域
// （名字、类型、大小，内嵌图片默认收起）、只用键盘保存（Tab 到下一个保存按钮按 Enter）、单个保存和「在访达中显示」、
// 大附件先确认（按 Esc 关掉确认框后焦点回到保存按钮）、保存中先说明正在连接再画进度、保存中取消（显示正在取消）、
// 保存途中切到别的邮件再切回来进度和取消都还在、全部保存两个大附件先确认且中途点 X 取消、
// 在保存对话框里取消、全部保存时重名加序号不覆盖、部分失败时列出失败项且提示条不自动消失、
// 登录失败时同一原因只写一次、可执行文件的提示且没有「打开」按钮、云端链接附件不能保存且摘要只算可下载的、
// 已缓存的内嵌图片直接显示且展开后能单独保存、没缓存的内嵌图片点「加载内嵌图片」补上、只补回一部分时能再试、
// 清单截断时说明还有几个没列出、很早版本的缓存提示重新收取、升级前的旧缓存打开时补上清单、
// 用 J 翻到的旧缓存停留满 1 秒才去取附件清单（连按翻过的不发请求，鼠标点开的马上取）、
// 取清单失败时低调说明并能重试、「有附件」筛选为空时说明增量收取补不上并能全量重新收取。
// 真实的系统保存对话框、访达、下载来源标记只有桌面程序里才有，这里用模拟数据的虚拟文件夹代替。
// 启动 pnpm dev 后，在项目根目录运行（脚本会自己带上参数刷新页面，从空的模拟数据开始）：
//   npx --package @playwright/cli playwright-cli -s=attachments open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=attachments run-code --filename=tests/browser/attachments.playwright.js
//   npx --package @playwright/cli playwright-cli -s=attachments close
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
  const saved = () => p.evaluate(async () => (await import("/src/ipc/mockAttachments.ts")).mockSavedFiles());
  const revealed = () => p.evaluate(async () => (await import("/src/ipc/mockAttachments.ts")).mockRevealed());
  // 反复查到条件成立为止。这里的 waitForFunction 不等异步的判断函数出结果，所以自己轮询
  const until = async (check, what, timeout = 15000) => {
    for (const end = Date.now() + timeout; ;) {
      const value = await check();
      if (value) return value;
      assert(Date.now() < end, "等待超时：" + what);
      await p.waitForTimeout(150);
    }
  };
  const chip = name => p.getByRole("group", { name: "快速筛选" }).getByRole("button", { name, exact: true });
  const clearAll = p.getByRole("group", { name: "快速筛选" }).getByRole("button", { name: "清除筛选", exact: true });
  const section = p.locator("[data-mail-attachments]");
  const toast = text => p.locator("[data-sonner-toast]").filter({ hasText: text });
  const NONE = { text: "", addresses: [], unread: false, since: null, verification: false, attachments: false, from: null };
  const expect = query => call("mailList", { kind: "all" }, "all", 0, 50, null, { ...NONE, ...query });
  // 等列表变成给定的结果：这一页的编号都对上
  const shows = async (page, what) => {
    await p.waitForFunction(ids => {
      const now = [...document.querySelectorAll("li[data-mail-row]")].map(li => Number(li.dataset.mailRow));
      return now.join() === ids.join();
    }, page.items.map(row => row.id), { timeout: 5000 }).catch(() => { throw Error(what + "：列表没有变成预期的 " + page.total + " 封"); });
  };
  const receiveAll = async () => {
    await p.locator("[data-account-id]").first().waitFor();
    const before = await p.evaluate(async () => (await (await import("/src/ipc/index.ts")).api.receiveStatus())?.id ?? null);
    await p.getByRole("button", { name: "收取邮件", exact: true }).click();
    await until(async () => { const job = await call("receiveStatus"); return job && job.id !== before && !job.running; }, "收取结束");
    await p.getByText("收信结束", { exact: true }).waitFor();
  };
  // 在最新的那个邮箱里找带某个附件的邮件（模拟数据里邮箱很多，全部的有附件邮件不止一页）
  const mailWith = async (fileName) => {
    const owner = (await expect({ attachments: true })).items[0].accountId;
    const rows = (await call("mailList", { kind: "accounts", ids: [owner] }, "all", 0, 50, null, { ...NONE, attachments: true })).items;
    for (const row of rows) {
      const list = await call("mailAttachments", row.id);
      if (list.items.some(item => item.fileName === fileName)) return row;
    }
    throw Error("示例邮件里没有带「" + fileName + "」的邮件");
  };
  // 用所属邮箱和主题搜出这一封再打开：不管它在第几页
  const open = async (row) => {
    await p.getByRole("searchbox", { name: "搜索邮件" }).fill(row.email + " " + row.subject);
    await p.locator(`button[data-mail-id="${row.id}"]`).click();
    await p.locator("article h2").filter({ hasText: row.subject }).waitFor();
  };
  // 正文框架和应用不同源，外层读不到里面：到框架里去数。补图是发消息给框架里的脚本填的，断言都要等
  const frameImages = async selector => {
    const frame = await (await p.$("article iframe"))?.contentFrame();
    return frame ? frame.evaluate(s => document.querySelectorAll(s).length, selector).catch(() => -1) : -1;
  };
  const quiet = async () => { await p.mouse.move(700, 500); await until(async () => !(await p.locator("[data-sonner-toast]").count()), "提示条消失", 10000); };
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("收取全部邮箱");
  await p.goto(origin + "/");
  await guard();
  await receiveAll();

  at("列表里的回形针标记");
  const everything = await expect({});
  await shows(everything, "收取之后");
  const marked = await p.locator("li[data-mail-row]").evaluateAll(lis => lis.map(li => [Number(li.dataset.mailRow), !!li.querySelector("[data-mail-attachment]")]));
  const byId = new Map(everything.items.map(row => [row.id, row]));
  for (const [id, has] of marked) {
    assert(has === (byId.get(id).attachmentCount > 0), "第 " + id + " 封的回形针标记和附件个数对不上");
  }
  assert(marked.some(([, has]) => has) && marked.some(([, has]) => !has), "第一页应有带附件和不带附件的邮件");
  const label = await p.locator("[data-mail-attachment]").first().getAttribute("aria-label");
  assert(/^有 \d+ 个附件$/.test(label), "标记应说明有几个附件：" + label);
  results.markedOnFirstPage = marked.filter(([, has]) => has).length;

  at("有附件筛选");
  await chip("有附件").click();
  assert(await chip("有附件").getAttribute("aria-pressed") === "true", "按钮应显示按下");
  const withAttachments = await expect({ attachments: true });
  await shows(withAttachments, "有附件");
  assert(withAttachments.total > 0 && withAttachments.items.every(row => row.attachmentCount > 0), "结果应都有附件");
  assert(await p.locator("li[data-mail-row]").count() === await p.locator("li[data-mail-row] [data-mail-attachment]").count(), "筛选后每一行都有回形针");
  await chip("未读").click();
  const unreadWith = await expect({ attachments: true, unread: true });
  await shows(unreadWith, "有附件加未读");
  assert(unreadWith.total < withAttachments.total && unreadWith.items.every(row => !row.seen), "两个条件同时生效");
  await clearAll.click();
  await shows(everything, "清除筛选");
  assert(await chip("有附件").getAttribute("aria-pressed") === "false");
  // 命令面板里搜得到，执行一次打开、再执行一次关掉
  const palette = p.locator("[data-command-palette]");
  for (const pressed of ["true", "false"]) {
    await p.keyboard.press("ControlOrMeta+k");
    await palette.waitFor();
    await palette.getByRole("combobox").fill("只看有附件的");
    await until(async () => await palette.locator('[data-command="filterAttachments"]').count() > 0, "命令面板里出现「只看有附件的」");
    await palette.locator('[data-command="filterAttachments"]').click();
    await palette.waitFor({ state: "detached" });
    await until(async () => await chip("有附件").getAttribute("aria-pressed") === pressed, "命令面板切换有附件筛选");
  }
  results.withAttachments = withAttachments.total;

  at("阅读窗格列出附件");
  await chip("有附件").click();
  const report = await mailWith("项目周报.pdf");
  await open(report);
  await section.waitFor();
  await section.getByText("2 个附件 · 共 1.2 MB").waitFor();
  const items = section.locator("li[data-attachment-part]");
  assert(await items.count() === 2, "两个附件都列出来");
  await items.filter({ hasText: "项目周报.pdf" }).getByText("PDF · 1.2 MB").waitFor();
  await items.filter({ hasText: "数据.xlsx" }).getByText("表格 · 47.5 KB").waitFor();

  at("只用键盘保存");
  await section.getByRole("button", { name: "保存附件：项目周报.pdf" }).focus();
  await p.keyboard.press("Tab");
  assert(await p.evaluate(() => document.activeElement?.getAttribute("aria-label")) === "保存附件：数据.xlsx", "Tab 到下一个保存按钮");
  await p.keyboard.press("Enter");
  await toast("已保存 数据.xlsx").waitFor();
  assert((await saved()).some(f => f.folder === "下载" && f.fileName === "数据.xlsx"), "按 Enter 存好");
  await quiet();

  at("单个保存和在访达中显示");
  const revealLabel = await p.evaluate(() => /Mac OS X|Macintosh/.test(navigator.userAgent) ? "在访达中显示" : /Windows/.test(navigator.userAgent) ? "在资源管理器中显示" : "打开所在文件夹");
  await section.getByRole("button", { name: "保存附件：项目周报.pdf" }).click();
  await toast("已保存 项目周报.pdf").waitFor();
  assert((await saved()).some(f => f.folder === "下载" && f.fileName === "项目周报.pdf" && f.mailId === report.id), "虚拟的下载文件夹里应有这个文件");
  await toast("已保存 项目周报.pdf").getByRole("button", { name: revealLabel }).click();
  await until(async () => (await revealed()).length === 1, "在访达中显示记下了保存记录");
  await items.filter({ hasText: "项目周报.pdf" }).getByRole("button", { name: revealLabel }).click();
  await until(async () => (await revealed()).length === 2, "附件旁边的在访达中显示");
  await quiet();

  at("全部保存时重名加序号不覆盖");
  const before = (await saved()).find(f => f.folder === "下载/示例附件" && f.fileName === "数据.xlsx");
  assert(before, "全部保存的文件夹里事先有一个数据.xlsx");
  await section.getByRole("button", { name: "全部保存…" }).click();
  await toast("已保存 2 个附件").waitFor();
  const allSaved = (await saved()).filter(f => f.folder === "下载/示例附件").map(f => f.fileName).sort();
  assert(JSON.stringify(allSaved) === JSON.stringify(["数据 (1).xlsx", "数据.xlsx", "项目周报.pdf"]), "结果：" + allSaved.join("、"));
  assert((await saved()).find(f => f.folder === "下载/示例附件" && f.fileName === "数据.xlsx").bytes === before.bytes, "原来的数据.xlsx 没被覆盖");
  await quiet();

  at("大附件先确认、保存中可以取消");
  const big = await mailWith("设计稿.zip");
  await open(big);
  const zip = section.getByRole("button", { name: "保存附件：设计稿.zip" });
  // 用键盘打开确认框，按 Esc 关掉：焦点回到保存按钮
  await zip.focus();
  await p.keyboard.press("Enter");
  const confirm = p.getByRole("alertdialog");
  await confirm.getByText("约 230 MB", { exact: false }).waitFor();
  await p.keyboard.press("Escape");
  await confirm.waitFor({ state: "detached" });
  await until(async () => await p.evaluate(() => document.activeElement?.getAttribute("aria-label")) === "保存附件：设计稿.zip", "关掉确认框后焦点回到保存按钮");
  assert(!(await saved()).some(f => f.fileName === "设计稿.zip"), "取消确认什么也不存");
  // 确认后开始保存：先说明正在连接，再画进度条；中途取消时先显示正在取消
  await zip.click();
  await confirm.getByRole("button", { name: "保存" }).click();
  await section.locator('[data-attachment-stage="connecting"]').getByText("正在连接邮箱服务器…").waitFor();
  await section.getByRole("progressbar").waitFor();
  const cancelZip = section.getByRole("button", { name: "取消保存：设计稿.zip" });
  await cancelZip.click();
  await section.locator('[data-attachment-stage="cancelling"]').waitFor({ timeout: 2000 });
  await until(async () => await section.getByRole("button", { name: "保存附件：设计稿.zip" }).count() === 1, "取消后回到可以保存的样子");
  assert(!(await saved()).some(f => f.fileName === "设计稿.zip"), "中途取消不留文件");
  assert(!(await p.locator("[data-sonner-toast]").count()), "取消不算出错");

  at("保存途中切到别的邮件再切回来");
  await zip.click();
  await confirm.getByRole("button", { name: "保存" }).click();
  await section.getByRole("progressbar").waitFor();
  await open(report);
  assert(!(await section.getByRole("progressbar").count()), "别的邮件没有这个进度");
  await open(big);
  await section.getByRole("progressbar").waitFor();
  assert(await cancelZip.count() === 1, "切回来以后「取消」还在");
  assert(!(await zip.count()), "切回来以后不能再保存一次");
  await cancelZip.click();
  await until(async () => await zip.count() === 1, "切回来以后点取消能停下");
  await p.waitForTimeout(400);
  assert(!(await saved()).some(f => f.fileName === "设计稿.zip"), "切回来取消也不留文件");
  assert(!(await p.locator("[data-sonner-toast]").count()), "取消不算出错，也没有重复保存");

  at("大附件确认后存完");
  await zip.click();
  await confirm.getByRole("button", { name: "保存" }).click();
  await section.getByRole("progressbar").waitFor();
  await toast("已保存 设计稿.zip").waitFor({ timeout: 15000 });
  assert((await saved()).filter(f => f.fileName === "设计稿.zip").length === 1, "确认后存好，只存一份");
  await quiet();

  at("已缓存的内嵌图片直接显示");
  await until(async () => await frameImages('img[src^="data:image"]') >= 1, "已缓存的内嵌图片显示出来");
  assert(await section.locator("li[data-attachment-part]").count() === 1, "内嵌图片默认不列");
  await section.getByRole("button", { name: "另有 1 张内嵌图片" }).click();
  assert(await section.locator("li[data-attachment-part]").count() === 2, "点开以后列出内嵌图片");
  await section.getByText("内嵌图片 · ", { exact: false }).waitFor();
  await section.getByRole("button", { name: "保存附件：附件-2.png" }).click();
  await toast("已保存 附件-2.png").waitFor();
  assert((await saved()).some(f => f.folder === "下载" && f.fileName === "附件-2.png"), "展开以后内嵌图片能单独保存");
  await quiet();

  at("全部保存两个大附件先确认且中途可以取消");
  const videos = await mailWith("录像-上.mp4");
  await open(videos);
  await section.getByText("2 个附件 · 共约 270 MB").waitFor();
  await section.getByRole("button", { name: "全部保存…" }).click();
  await confirm.getByText("2 个附件共 约 270 MB", { exact: false }).waitFor();
  await confirm.getByRole("button", { name: "保存" }).click();
  await section.getByRole("progressbar", { name: "正在保存…" }).waitFor();
  await section.getByRole("button", { name: "取消全部保存" }).click();
  await toast("已取消，保存了 0 个附件").waitFor();
  assert(!(await saved()).some(f => f.fileName.startsWith("录像")), "取消全部保存不留文件");
  await section.getByRole("button", { name: "全部保存…" }).waitFor();
  await quiet();

  at("云端链接附件不能保存");
  const shared = await mailWith("预算.xlsx");
  await open(shared);
  await section.getByText("2 个附件 · 可下载的共 32 KB").waitFor();
  const link = section.locator("li[data-attachment-part]").filter({ hasText: "共享方案" });
  await link.getByText("云端附件，暂不支持下载").waitFor();
  assert(!(await link.getByRole("button").count()), "云端链接没有保存按钮");
  assert(!(await section.getByRole("button", { name: "全部保存…" }).count()), "能保存的只有一个，不显示全部保存");

  at("可执行文件的提示且没有打开按钮");
  const exe = await mailWith("安装程序.exe");
  await open(exe);
  await section.locator("li[data-attachment-part]").filter({ hasText: "安装程序.exe" }).locator("[data-attachment-risky]").waitFor();
  assert(!(await section.locator("li[data-attachment-part]").filter({ hasText: "会议纪要.eml" }).locator("[data-attachment-risky]").count()), "邮件附件不算可执行");
  await section.locator("li").filter({ hasText: "会议纪要.eml" }).getByText("邮件 · ", { exact: false }).waitFor();
  assert(!(await section.getByRole("button", { name: "打开", exact: true }).count()), "附件区域不提供打开");

  at("没缓存的内嵌图片点了才补");
  const chart = await mailWith("说明.txt");
  await open(chart);
  const hint = p.locator("[data-missing-cid]");
  await hint.getByText("有 2 张内嵌图片没有随缓存保存").waitFor();
  await until(async () => await frameImages("img[data-fm-cid]:not([src])") === 2, "没缓存的图片先空着");
  await hint.getByRole("button", { name: "加载内嵌图片" }).click();
  await hint.waitFor({ state: "detached" });
  await until(async () => await frameImages('img[data-fm-cid][src^="data:image"]') === 2, "补回来的图片填上了");
  await section.getByRole("button", { name: "另有 2 张内嵌图片" }).click();
  assert(await section.locator("li[data-attachment-part]").count() === 3);

  at("在保存对话框里取消");
  await p.goto(origin + "/?saveDialog=cancel");
  await guard();
  await receiveAll();
  await chip("有附件").click();
  const again = await mailWith("项目周报.pdf");
  await open(again);
  await section.getByRole("button", { name: "保存附件：项目周报.pdf" }).click();
  await until(async () => await section.getByRole("button", { name: "保存附件：项目周报.pdf" }).isEnabled(), "取消后按钮恢复");
  await p.waitForTimeout(300);
  assert(!(await saved()).some(f => f.folder === "下载"), "对话框里取消什么也不存");
  assert(!(await p.locator("[data-sonner-toast]").count()), "取消不弹提示");

  at("全部保存部分失败");
  await p.goto(origin + "/?attachFail=1");
  await guard();
  await receiveAll();
  await chip("有附件").click();
  await open(await mailWith("项目周报.pdf"));
  await section.getByRole("button", { name: "全部保存…" }).click();
  const partial = toast("保存了 1 个附件，1 个没有保存");
  await partial.waitFor();
  await partial.getByText("数据.xlsx：附件已不在服务器上", { exact: false }).waitFor();
  const partialSaved = (await saved()).filter(f => f.folder === "下载/示例附件").map(f => f.fileName).sort();
  assert(JSON.stringify(partialSaved) === JSON.stringify(["数据.xlsx", "项目周报.pdf"]), "其余照存：" + partialSaved.join("、"));
  // 有没存成的：提示条不自动消失，用户自己关
  await p.mouse.move(700, 500);
  await p.waitForTimeout(4500);
  assert(await partial.count() === 1, "部分失败的提示条不会过几秒就消失");
  await partial.getByRole("button", { name: "关闭提示" }).click();
  await quiet();

  at("登录失败时同一原因只写一次");
  await p.goto(origin + "/?attachFail=auth");
  await guard();
  await receiveAll();
  await chip("有附件").click();
  await open(await mailWith("项目周报.pdf"));
  await section.getByRole("button", { name: "全部保存…" }).click();
  const denied = toast("保存了 0 个附件，2 个没有保存");
  await denied.waitFor();
  const reasons = denied.locator("[data-attachment-failures] li");
  assert(await reasons.count() === 1, "两项同一个原因，只列一行");
  assert((await reasons.innerText()).startsWith("2 个附件：邮箱密码不正确"), "写成几个附件加原因：" + await reasons.innerText());
  assert(await denied.locator("[data-attachment-failures]").evaluate(el => getComputedStyle(el).whiteSpace) === "pre-line", "说明里的换行要生效");
  await denied.getByRole("button", { name: "关闭提示" }).click();
  await quiet();

  at("只补回一部分内嵌图片时能再试");
  await p.goto(origin + "/?inlineFail=1");
  await guard();
  await receiveAll();
  await chip("有附件").click();
  await open(await mailWith("说明.txt"));
  const missing = p.locator("[data-missing-cid]");
  await missing.getByRole("button", { name: "加载内嵌图片" }).click();
  await missing.getByText("还有 1 张内嵌图片没能取回").waitFor();
  await until(async () => await frameImages('img[data-fm-cid][src^="data:image"]') === 1, "补回来的那张先填上");
  await missing.getByRole("button", { name: "再试一次" }).click();
  await missing.waitFor({ state: "detached" });
  await until(async () => await frameImages('img[data-fm-cid][src^="data:image"]') === 2, "再试一次补齐");

  at("清单截断时说明还有几个没列出");
  await p.goto(origin + "/?attachList=truncated");
  await guard();
  await receiveAll();
  await chip("有附件").click();
  await open(await mailWith("项目周报.pdf"));
  await section.getByText("5 个附件 · 可下载的共 1.2 MB").waitFor();
  await section.getByText("还有 3 个附件没有列出").waitFor();

  at("很早版本的缓存提示重新收取");
  await p.goto(origin + "/?attachList=legacy");
  await guard();
  await receiveAll();
  await chip("有附件").click();
  await open((await expect({ attachments: true })).items[0]);
  await section.getByText("这封邮件来自旧版缓存，重新收取这个邮箱后才能看附件。").waitFor();
  await section.getByRole("button", { name: "重新收取此邮箱" }).waitFor();

  at("有附件筛选为空时说明增量收取补不上");
  await p.goto(origin + "/?oldCache=1");
  await guard();
  await receiveAll();
  await chip("有附件").click();
  const emptyHint = p.getByText("升级前收下来的邮件还不知道有没有附件，要打开一次或全量重新收取后才算；增量收取只下载新邮件，不会补上。");
  await emptyHint.waitFor();
  // 普通的收取是增量的：不给旧邮件补附件个数
  await receiveAll();
  assert((await expect({ attachments: true })).total === 0, "增量收取以后还是不知道");
  await emptyHint.waitFor();
  const lastJob = await call("receiveStatus");
  await p.getByRole("button", { name: "全量重新收取" }).click();
  await until(async () => { const job = await call("receiveStatus"); return job && job.id !== lastJob?.id && !job.running; }, "全量收取结束");
  const refilled = await expect({ attachments: true });
  assert(refilled.total > 0 && refilled.items.every(row => row.attachmentCount > 0), "全量收取以后补上了附件个数");
  await shows(refilled, "全量收取以后");

  at("取清单失败时低调说明并能重试");
  await p.goto(origin + "/?oldCache=1&attachList=fail");
  await guard();
  await receiveAll();
  const unknown = (await expect({})).items.find(row => row.subject === "收件确认 · 2");
  await open(unknown);
  const offline = section.getByText("暂时不知道有没有附件：网络错误：连不上邮箱服务器", { exact: false });
  await offline.waitFor();
  assert(!(await p.locator('[data-mail-attachments][role="alert"]').count()), "不当成错误显示");
  await section.getByRole("button", { name: "重试" }).click();
  await section.locator("li[data-attachment-part]").filter({ hasText: "项目周报.pdf" }).waitFor();

  at("升级前的旧缓存打开时补上清单");
  await p.goto(origin + "/?oldCache=1");
  await guard();
  await receiveAll();
  const stale = (await expect({})).items.find(row => row.subject === "收件确认 · 2");
  assert(stale && stale.attachmentCount === null, "第一次收下来的旧缓存还不知道附件");
  await shows(await expect({}), "旧缓存的列表");
  assert(!(await p.locator(`li[data-mail-row="${stale.id}"] [data-mail-attachment]`).count()), "还不知道的不标回形针");
  await open(stale);
  await section.getByText("正在获取附件信息…").waitFor();
  await section.locator("li[data-attachment-part]").filter({ hasText: "项目周报.pdf" }).waitFor();
  await p.locator(`li[data-mail-row="${stale.id}"] [data-mail-attachment]`).waitFor();
  assert((await expect({})).items.find(row => row.id === stale.id).attachmentCount === 2, "补上以后列表里的个数也有了");

  at("用键盘翻到的旧缓存停留够了才去取附件清单");
  await p.getByRole("searchbox", { name: "搜索邮件" }).fill("");
  const page = await expect({});
  await shows(page, "回到全部邮件");
  // 挨着的三封都还不知道附件：J 连按经过第一封、停在第二封；第三封用鼠标点开
  const from = page.items.findIndex((row, n) => n >= 1 && page.items.slice(n, n + 3).length === 3 && page.items.slice(n, n + 3).every(item => item.attachmentCount === null));
  assert(from >= 1, "要有挨着的三封还不知道附件的旧缓存");
  const [passed, stay, clicked] = page.items.slice(from, from + 3);
  await p.evaluate(async () => {
    const { api } = await import("/src/ipc/index.ts");
    window.__attachCalls = [];
    window.__realAttachments ??= api.mailAttachments;
    api.mailAttachments = (id) => { window.__attachCalls.push(id); return window.__realAttachments(id); };
  });
  const attachCalls = () => p.evaluate(() => window.__attachCalls.slice());
  await p.locator(`button[data-mail-id="${page.items[from - 1].id}"]`).focus();
  await p.keyboard.press("j");
  await p.locator("article h2").filter({ hasText: passed.subject }).waitFor();
  await p.keyboard.press("j");
  const stayedAt = Date.now();
  await p.locator("article h2").filter({ hasText: stay.subject }).waitFor();
  await section.getByText("正在获取附件信息…").waitFor();
  await p.waitForTimeout(Math.max(0, 800 - (Date.now() - stayedAt)));
  assert((await attachCalls()).length === 0, "停留不到 1 秒不应去取附件清单：" + (await attachCalls()).join("、"));
  await p.waitForTimeout(Math.max(0, 1300 - (Date.now() - stayedAt)));
  await until(async () => (await attachCalls()).includes(stay.id), "停留满 1 秒后去取停下的那封", 2000);
  assert(!(await attachCalls()).includes(passed.id), "连按翻过的那封不应发请求");
  // 鼠标点开的马上去取
  const clickedAt = Date.now();
  await p.locator(`button[data-mail-id="${clicked.id}"]`).click();
  await until(async () => (await attachCalls()).includes(clicked.id), "鼠标点开的马上去取", 600);
  results.attachDwell = { passed: passed.id, stay: stay.id, clickedMs: Date.now() - clickedAt };
  await p.evaluate(async () => { const { api } = await import("/src/ipc/index.ts"); api.mailAttachments = window.__realAttachments; });

  } catch (error) {
    throw Error("阶段「" + stage + "」失败：" + error.message);
  }
  return results;
}
