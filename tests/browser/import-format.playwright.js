// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号，不读写系统剪贴板。
// 覆盖批量导入的写法：格式说明和三张示例卡片（复制示例能原样导入）、首次预检出结果前的样子、八种分隔符、
// 冒号歧义、段数混用、像令牌的备注、带表头的表格、表头有误时其余行不按段数猜、按统计条筛选、
// 选择文件（GBK 的 CSV、带标记的 UTF-8、Excel 文件报错）、把文件拖进窗口（不支持的文件不打开对话框、
// 落在别的输入框上不接、导入请求没返回时不换掉文本）、最小窗口里报错滚到能看见。
// 全程检查对话框里看不到任何密码和令牌（测试数据里的密码和令牌都带 SECRET 字样）。
// 解析规则本身由 Rust 和 node 共用样例覆盖，这里验的是界面。真实程序窗口里的拖放由维护者点验。
// 启动 pnpm dev 后，在项目根目录运行（脚本会自己刷新页面）：
//   npx --package @playwright/cli playwright-cli -s=import open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=import run-code --filename=tests/browser/import-format.playwright.js
//   npx --package @playwright/cli playwright-cli -s=import close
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
  // 反复查到条件成立为止。这里的 waitForFunction 不等异步的判断函数出结果，所以自己轮询
  const until = async (check, what, timeout = 10000) => {
    for (const end = Date.now() + timeout; ;) {
      const value = await check();
      if (value) return value;
      assert(Date.now() < end, "等待超时：" + what);
      await p.waitForTimeout(120);
    }
  };
  const dialog = p.getByRole("dialog", { name: "添加账号" });
  const textarea = dialog.getByLabel("要导入的账号文本");
  const line = n => dialog.locator('[data-import-line="' + n + '"]');
  const lines = () => dialog.locator("[data-import-line]").evaluateAll(rows => rows.map(row => ({
    line: Number(row.dataset.importLine), status: row.dataset.importStatus, delimiter: row.dataset.importDelimiter,
    detail: row.lastElementChild.textContent,
  })));
  const fileInput = dialog.locator("input[data-import-file]");
  const toast = text => p.locator("[data-sonner-toast]").filter({ hasText: text });
  const noSecret = async where => {
    const shown = await dialog.evaluate(el => el.innerText);
    assert(!shown.includes("SECRET"), where + "：对话框里出现了密码或令牌");
  };
  // 粘贴后等预检跟上：表格里的行号正好是期望的这些
  const paste = async (text, expected) => {
    await textarea.fill(text);
    return until(async () => {
      const got = await lines();
      return JSON.stringify(got.map(r => r.line)) === JSON.stringify(expected) && await dialog.locator("[aria-busy=true]").count() === 0 ? got : null;
    }, "预检结果：" + expected.join(","));
  };
  const openImport = async () => {
    await p.locator("[data-add-account-entry]").click();
    await dialog.waitFor();
    await dialog.getByRole("tab", { name: "批量导入" }).click();
    await textarea.waitFor();
  };
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("格式说明和三张示例卡片");
  await p.goto(origin + "/");
  await guard();
  await openImport();
  const help = dialog.locator("[data-import-help]");
  await help.waitFor();
  assert(await dialog.getByRole("button", { name: "格式说明" }).getAttribute("aria-expanded") === "true", "文本为空时格式说明默认展开");
  assert(await help.locator("[data-import-example]").count() === 3, "应有三张示例卡片");
  const rules = await help.innerText();
  for (const word of ["制表符", "竖线", "冒号", "表头", "备注", "明文"]) assert(rules.includes(word), "规则里应提到" + word);
  await p.evaluate(() => {
    window.__copied = [];
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async text => { window.__copied.push(text); } } });
  });
  const expectRows = { password: 2, microsoft: 1, table: 1 };
  for (const [kind, rows] of Object.entries(expectRows)) {
    const card = help.locator('[data-import-example="' + kind + '"]');
    await card.getByRole("button", { name: "复制示例" }).click();
    await card.getByRole("button", { name: "已复制示例" }).waitFor();
    const copied = await p.evaluate(() => window.__copied.at(-1));
    const preview = await call("importPreview", copied);
    assert(preview.valid === rows && preview.invalid.length === 0, kind + " 示例应能原样导入 " + rows + " 个：" + JSON.stringify({ valid: preview.valid, invalid: preview.invalid }));
  }
  results.examples = expectRows;

  at("八种分隔符各一行");
  // 第一次预检出结果之前：表格说正在预检，统计条显示“–”，不能闪出“这一类没有行”
  await p.evaluate(() => {
    const seen = window.__firstPreview = { placeholders: [], dash: false };
    const look = () => {
      document.querySelectorAll("[data-import-table-placeholder]").forEach(el => seen.placeholders.push(el.dataset.importTablePlaceholder));
      const all = document.querySelector('[data-import-filter="all"]');
      if (all && all.innerText.includes("–")) seen.dash = true;
    };
    window.__firstObserver = new MutationObserver(look);
    window.__firstObserver.observe(document.body, { childList: true, subtree: true, characterData: true });
  });
  const eight = [
    "fmt-dashes@example.com----SECRET-1",
    "fmt-tab@example.com\tSECRET-2",
    "fmt-pipe@example.com|SECRET-3",
    "fmt-comma@example.com,SECRET-4",
    "fmt-full@example.com，SECRET-5",
    "fmt-spaces@example.com   SECRET 6",
    "fmt-colon@example.com:SECRET-7",
    "fmt-space@example.com SECRET-8",
  ];
  const got = await paste(eight.join("\n"), [1, 2, 3, 4, 5, 6, 7, 8]);
  const first = await p.evaluate(() => { window.__firstObserver.disconnect(); return window.__firstPreview; });
  assert(!first.placeholders.includes("empty"), "首次预检出结果前不该显示“这一类没有行”");
  assert(first.placeholders.includes("loading") && first.dash, "首次预检出结果前表格说正在预检、统计条显示“–”：" + JSON.stringify(first));
  assert((await dialog.locator('[data-import-filter="all"]').innerText()).includes("8"), "出结果后统计条显示数字");
  const delimiters = ["dashes", "tab", "pipe", "comma", "fullComma", "spaces", "colon", "space"];
  got.forEach((row, i) => {
    assert(row.status === "new", "第 " + row.line + " 行应能导入：" + JSON.stringify(row));
    assert(row.delimiter === delimiters[i], "第 " + row.line + " 行的分隔符应是 " + delimiters[i] + "：" + row.delimiter);
  });
  assert(await dialog.getByRole("button", { name: "格式说明" }).getAttribute("aria-expanded") === "false", "有了文本以后收起格式说明");
  assert((await line(2).innerText()).includes("制表符"), "分隔一列显示分隔符名称");
  await dialog.getByRole("button", { name: "导入 8 个" }).waitFor();
  await noSecret("八种分隔符");

  at("分不清的行报错");
  const token = "M.C5xx_BAY.0.U.-SECRETabcdef0123456789*value!";
  const unclear = [
    "amb-colon@example.com:SECRET:note",
    "mix-a@example.org,SECRET-a",
    "mix-b@example.org,SECRET,b",
    "note-token@example.net----SECRET-p----" + token,
    "ok@example.net----SECRET-ok",
  ];
  const rows = await paste(unclear.join("\n"), [1, 2, 3, 4, 5]);
  const status = rows.map(r => r.status);
  assert(JSON.stringify(status) === JSON.stringify(["invalid", "new", "invalid", "invalid", "new"]), "状态不对：" + status);
  assert(rows[0].detail.includes("冒号"), "冒号歧义的原因：" + rows[0].detail);
  assert(rows[2].detail.includes("同样用英文逗号分隔的其他行只有两段"), "段数混用的原因：" + rows[2].detail);
  assert(rows[3].detail.includes("像是令牌"), "像令牌的备注的原因：" + rows[3].detail);
  await noSecret("分不清的行");

  at("统计条兼筛选");
  const problem = dialog.locator('[data-import-filter="problem"]');
  assert((await problem.innerText()).includes("3"), "有问题的应是 3 行");
  await problem.click();
  await until(async () => JSON.stringify((await lines()).map(r => r.line)) === "[1,3,4]", "只看有问题的行");
  assert(await problem.getAttribute("aria-pressed") === "true", "筛选按钮应标为按下");
  await problem.click();
  await until(async () => (await lines()).length === 5, "再点一下回到全部");

  at("带表头的表格");
  const table = await paste("备注\t邮箱\t密码\n工作号\ttable-a@example.com\tSECRET-ta\n\ttable-b@example.com\tSECRET-tb", [2, 3]);
  const header = dialog.locator("[data-import-header]");
  await header.waitFor();
  assert((await header.innerText()).includes("第 1 行是表头"), "应说明第 1 行是表头");
  assert((await line(1).count()) === 0, "表头那一行不进表格");
  assert(table[0].status === "new" && table[0].detail.includes("工作号"), "第 2 行的备注：" + JSON.stringify(table[0]));
  assert((await dialog.locator('[data-import-filter="all"]').innerText()).includes("2"), "总行数不含表头");
  await noSecret("表头");

  at("表头有误时其余行不按段数猜");
  // 授权码和密码都归到密码列：数据行的授权码不能落成明文备注，声明为备注的列也不能当成密码
  const badHeader = await paste("邮箱,授权码,密码\nhdr-a@example.com,abcdefghijklmnop,SECRET-h1\nhdr-b@example.com,SECRET-h2", [1, 2, 3]);
  assert(badHeader.every(r => r.status === "invalid"), "表头有误时每一行都报错：" + JSON.stringify(badHeader));
  assert(badHeader[0].detail.includes("两列都是密码"), "第 1 行说明表头的问题：" + badHeader[0].detail);
  assert(badHeader[1].detail.includes("第 1 行的表头有误") && badHeader[2].detail.includes("第 1 行的表头有误"), "其余行说明要先改表头");
  assert(!(await dialog.evaluate(el => el.innerText)).includes("abcdefghijklmnop"), "授权码不能当成备注显示出来");
  await dialog.getByRole("button", { name: "导入", exact: true }).waitFor();
  assert(await dialog.locator("[data-import-run]").isDisabled(), "没有能导入的行时导入按钮不可用");
  await noSecret("表头有误");

  at("选择 GBK 编码的 CSV");
  const gbk = (hex) => Buffer.from(hex, "hex");
  const csv = Buffer.concat([
    gbk("d3cacfe42cc3dcc2eb2cb1b8d7a2"), // 邮箱,密码,备注
    Buffer.from("\r\nfile-gbk@example.com,SECRET-file,"),
    gbk("b9a4d7f7bac5"), // 工作号
    Buffer.from("\r\n"),
  ]);
  await fileInput.setInputFiles({ name: "账号.csv", mimeType: "text/csv", buffer: csv });
  await until(async () => (await textarea.inputValue()).includes("工作号"), "读入 GBK 文件");
  const info = dialog.locator("[data-import-file-info]");
  assert((await info.innerText()).includes("账号.csv") && (await info.innerText()).includes("GBK"), "提示读入的文件和编码：" + await info.innerText());
  const gbkRows = await until(async () => { const r = await lines(); return r.length === 1 && r[0].line === 2 ? r : null; }, "GBK 文件的预检");
  assert(gbkRows[0].status === "new" && gbkRows[0].detail.includes("工作号"), "GBK 文件的数据行：" + JSON.stringify(gbkRows));

  at("带标记的 UTF-8 和读不了的文件");
  await fileInput.setInputFiles({ name: "accounts.txt", mimeType: "text/plain", buffer: Buffer.from("\ufeffbom@example.com----SECRET-bom\n") });
  await until(async () => (await textarea.inputValue()).startsWith("bom@example.com"), "读入带标记的 UTF-8，标记去掉");
  assert((await info.innerText()).includes("UTF-8"), "提示 UTF-8 编码");
  const before = await textarea.inputValue();
  await fileInput.setInputFiles({ name: "accounts.xlsx", mimeType: "application/octet-stream", buffer: Buffer.from("PK\x03\x04xx") });
  await toast("只支持 .txt、.csv、.tsv 文件").waitFor();
  await fileInput.setInputFiles({ name: "导出.csv", mimeType: "text/csv", buffer: Buffer.from("PK\x03\x04xx") });
  await toast("读不了这个文件").filter({ hasText: "Excel" }).waitFor();
  assert(await textarea.inputValue() === before, "读不了的文件不改动文本框");
  await noSecret("读文件");

  at("不支持的文件和落在别的输入框上的文件");
  await dialog.getByRole("button", { name: "关闭" }).first().click();
  await dialog.waitFor({ state: "hidden" });
  const unsupportedBefore = await toast("只支持 .txt、.csv、.tsv 文件").count();
  await p.evaluate(() => {
    const files = new DataTransfer();
    files.items.add(new File(["PNG"], "photo.png", { type: "image/png" }));
    document.body.dispatchEvent(new DragEvent("dragenter", { dataTransfer: files, bubbles: true, cancelable: true }));
    document.body.dispatchEvent(new DragEvent("drop", { dataTransfer: files, bubbles: true, cancelable: true }));
  });
  await until(async () => await toast("只支持 .txt、.csv、.tsv 文件").count() > unsupportedBefore, "拖入 .png 时提示只支持哪几种文件");
  await p.waitForTimeout(300);
  assert(await dialog.count() === 0, "拖入不支持的文件不打开添加账号对话框");
  const foreign = await p.evaluate(() => {
    const field = document.querySelector('input[aria-label="搜索邮箱、别名、备注、分组或服务器"]');
    if (!field) return null;
    const files = new DataTransfer();
    files.items.add(new File(["foreign@example.com----SECRET-foreign\n"], "foreign.txt", { type: "text/plain" }));
    // 脚本造的 DataTransfer 改不了 dropEffect（总是 none），换成自己的属性，记下监听设成了什么
    let effect = "未设置";
    Object.defineProperty(files, "dropEffect", { configurable: true, get: () => effect, set: value => { effect = value; } });
    field.dispatchEvent(new DragEvent("dragenter", { dataTransfer: files, bubbles: true, cancelable: true }));
    const over = field.dispatchEvent(new DragEvent("dragover", { dataTransfer: files, bubbles: true, cancelable: true }));
    const overlay = !!document.querySelector("[data-import-drop-overlay]");
    const dropBlocked = !field.dispatchEvent(new DragEvent("drop", { dataTransfer: files, bubbles: true, cancelable: true }));
    return { overBlocked: !over, effect, overlay, dropBlocked };
  });
  assert(foreign, "找不到侧栏的搜索框");
  assert(foreign.overBlocked && foreign.dropBlocked, "落在别的输入框上也要拦下默认行为：" + JSON.stringify(foreign));
  assert(foreign.effect === "none" && !foreign.overlay, "落在别的输入框上光标显示不能放、不显示遮罩：" + JSON.stringify(foreign));
  await p.waitForTimeout(300);
  assert(await dialog.count() === 0, "落在别的输入框上的文件不打开导入页");

  at("把文件拖进窗口");
  const dragged = await p.evaluate(() => {
    const files = new DataTransfer();
    files.items.add(new File(["drop-a@example.com----SECRET-drop\ndrop-b@example.com,SECRET-drop-b\n"], "拖进来的.txt", { type: "text/plain" }));
    window.__drop = files;
    const text = new DataTransfer();
    text.setData("text/plain", "只是一段文字");
    // 拖文字不显示遮罩，也不拦
    const plain = document.body.dispatchEvent(new DragEvent("dragover", { dataTransfer: text, bubbles: true, cancelable: true }));
    const showedForText = !!document.querySelector("[data-import-drop-overlay]");
    document.body.dispatchEvent(new DragEvent("dragenter", { dataTransfer: files, bubbles: true, cancelable: true }));
    const over = document.body.dispatchEvent(new DragEvent("dragover", { dataTransfer: files, bubbles: true, cancelable: true }));
    return { plain, showedForText, overBlocked: !over };
  });
  assert(dragged.plain && !dragged.showedForText, "拖文字时不该拦也不显示遮罩");
  assert(dragged.overBlocked, "拖文件经过窗口时要拦下默认行为，免得网页被导航到文件");
  const overlay = p.locator("[data-import-drop-overlay]");
  await overlay.waitFor();
  assert((await overlay.innerText()).includes("松开即可导入账号文件"), "遮罩上的说明");
  const dropped = await p.evaluate(() => !document.body.dispatchEvent(new DragEvent("drop", { dataTransfer: window.__drop, bubbles: true, cancelable: true })));
  assert(dropped, "松手时要拦下默认行为");
  await overlay.waitFor({ state: "hidden" });
  await dialog.waitFor();
  assert(await dialog.getByRole("tab", { name: "批量导入" }).getAttribute("aria-selected") === "true", "松手后打开批量导入页");
  await until(async () => (await textarea.inputValue()).includes("drop-a@example.com"), "拖进来的文件读入文本框");
  assert((await info.innerText()).includes("拖进来的.txt"), "提示读入的文件名");
  await until(async () => (await lines()).filter(r => r.status === "new").length === 2, "拖进来的两行都能导入");

  at("一次拖进两个文件只读第一个");
  await p.evaluate(() => {
    const files = new DataTransfer();
    files.items.add(new File(["two-a@example.com----SECRET-two\n"], "第一个.csv", { type: "text/csv" }));
    files.items.add(new File(["two-b@example.com----SECRET-two\n"], "第二个.csv", { type: "text/csv" }));
    document.body.dispatchEvent(new DragEvent("dragenter", { dataTransfer: files, bubbles: true, cancelable: true }));
    document.body.dispatchEvent(new DragEvent("drop", { dataTransfer: files, bubbles: true, cancelable: true }));
  });
  await toast("一次只能读入一个文件").waitFor();
  await until(async () => (await textarea.inputValue()).includes("two-a@example.com"), "读入第一个文件");
  assert(!(await textarea.inputValue()).includes("two-b@example.com"), "第二个文件不读");
  await noSecret("拖放");

  at("清空");
  await dialog.getByRole("button", { name: "清空" }).click();
  assert(await textarea.inputValue() === "", "清空文本");
  assert(await info.count() === 0, "清空时不再提示读入的文件");
  await dialog.locator("[data-import-help]").waitFor();

  at("导入请求没返回时拖入文件");
  await paste("race-a@example.com----SECRET-race-a", [1]);
  await dialog.getByRole("checkbox", { name: "导入后立即测试连接" }).uncheck();
  await dialog.locator("[data-import-run]").click();
  await p.evaluate(() => {
    const files = new DataTransfer();
    files.items.add(new File(["race-b@example.com----SECRET-race-b\n"], "race.txt", { type: "text/plain" }));
    document.body.dispatchEvent(new DragEvent("dragenter", { dataTransfer: files, bubbles: true, cancelable: true }));
    document.body.dispatchEvent(new DragEvent("drop", { dataTransfer: files, bubbles: true, cancelable: true }));
  });
  await toast("正在导入，请等这一批写完再读入新文件").waitFor();
  assert(!(await textarea.inputValue()).includes("race-b"), "导入请求没返回时不换掉文本框");
  const resultTitle = dialog.locator("[data-import-result-title]");
  await resultTitle.waitFor();
  assert((await dialog.locator("[data-import-summary]").innerText()).includes("已导入 1 个"), "只导入了提交时的那一行");
  const accounts = await call("accountList");
  assert(accounts.some(a => a.email === "race-a@example.com") && !accounts.some(a => a.email === "race-b@example.com"), "拖进来的文件没有被导入");
  await dialog.getByRole("button", { name: "继续导入" }).click();
  await textarea.waitFor();
  // 导入结束后再拖就能读进来
  await p.evaluate(() => {
    const files = new DataTransfer();
    files.items.add(new File(["race-b@example.com----SECRET-race-b\n"], "race.txt", { type: "text/plain" }));
    document.body.dispatchEvent(new DragEvent("dragenter", { dataTransfer: files, bubbles: true, cancelable: true }));
    document.body.dispatchEvent(new DragEvent("drop", { dataTransfer: files, bubbles: true, cancelable: true }));
  });
  await until(async () => (await textarea.inputValue()).includes("race-b@example.com"), "导入结束后拖进来的文件照常读入");
  await dialog.getByRole("button", { name: "清空" }).click();
  await noSecret("导入时拖入");

  at("最小窗口里报错滚到能看见");
  const viewport = p.viewportSize();
  await p.setViewportSize({ width: 900, height: 600 });
  try {
    const { server } = await call("serverSave", { name: "临时邮局", host: "imap.narrow.example", port: 993, security: "tls", acceptInvalidCerts: false, domains: ["narrow.example"] });
    const many = Array.from({ length: 40 }, (_, i) => "narrow-" + i + "@narrow.example----SECRET-n" + i);
    await textarea.fill(many.join("\n"));
    const run40 = dialog.locator("[data-import-run]").filter({ hasText: "导入 40 个" });
    await until(async () => await run40.count() === 1 && await run40.isEnabled(), "40 行的预检");
    const tableHeight = await dialog.getByRole("table", { name: "预检结果" }).evaluate(el => el.getBoundingClientRect().height);
    assert(tableHeight >= 120, "最小窗口里预检表至少露出几行：" + tableHeight);
    // 预检之后把邮局删掉：导入时这些行找不到邮局，整批被拒
    await call("serverRemove", server.id);
    await run40.click();
    const alert = dialog.getByRole("alert").filter({ hasText: "现在不能导入" });
    await alert.waitFor();
    results.narrowError = await until(() => alert.evaluate(el => {
      const box = el.closest(".overflow-y-auto").getBoundingClientRect();
      const r = el.getBoundingClientRect();
      return r.top >= box.top - 1 && r.bottom <= box.bottom + 1 ? { bottom: Math.round(r.bottom), visibleBottom: Math.round(box.bottom) } : null;
    }), "报错滚到能看见的地方");
    await dialog.getByRole("button", { name: "清空" }).click();
    await noSecret("最小窗口");
  } finally {
    if (viewport) await p.setViewportSize(viewport);
  }

  return { ok: true, ...results };
  } catch (error) {
    throw Error("【" + stage + "】" + (error && error.message ? error.message : error));
  }
}
