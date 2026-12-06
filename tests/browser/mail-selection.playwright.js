// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号。
// 启动 pnpm dev 后，在项目根目录运行：
//   npx --package @playwright/cli playwright-cli -s=mail-qa open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=mail-qa run-code --filename=tests/browser/mail-selection.playwright.js
//   npx --package @playwright/cli playwright-cli -s=mail-qa close
async (p) => {
  const assert = (ok, message) => { if (!ok) throw Error(message); };
  assert(["localhost", "127.0.0.1"].includes(new URL(p.url()).hostname), "仅限本地开发预览");
  await p.getByText("预览模式：", { exact: false }).waitFor();
  assert(await p.evaluate(() => !("__TAURI_INTERNALS__" in window)), "禁止在真实桌面邮箱运行");
  const rows = p.locator("button[data-mail-id]");
  if (!await rows.count()) await p.getByRole("button", { name: "收取邮件", exact: true }).click();
  await rows.first().waitFor();
  await p.getByText("收信结束", { exact: true }).waitFor();
  await p.waitForFunction(async () => {
    const { api } = await import("/src/ipc/index.ts");
    const page = await api.mailList({kind:"all"}, "all", 0, 50);
    return [...document.querySelectorAll("button[data-mail-id]")].map(n => Number(n.dataset.mailId)).join() === page.items.map(r => r.id).join();
  });
  const data = await p.evaluate(async () => {
    const { api, isTauri } = await import("/src/ipc/index.ts");
    if (isTauri) throw Error("禁止访问原生邮箱");
    const data = (await api.mailList({ kind: "all" }, "all", 0, 50)).items;
    const originals = { mailDeleteLocal: api.mailDeleteLocal, mailPurge: api.mailPurge, mailTrash: api.mailTrash };
    for (const op of ["mailDeleteLocal", "mailPurge"]) {
      if (typeof originals[op] !== "function") throw Error(op + " 未接入模拟后端");
    }
    const state = window.__mailSelectionQa = { originals, events: [], failId: null };
    for (const op of ["mailDeleteLocal", "mailPurge"]) {
      api[op] = async id => {
        state.events.push({ op, id });
        await new Promise(resolve => setTimeout(resolve, 80));
        if (id === state.failId) throw Error("模拟操作失败");
        return originals[op](id);
      };
    }
    if (originals.mailTrash) api.mailTrash = async id => { state.events.push({ op: "mailTrash", id }); throw Error("误用废纸篓操作"); };
    return data;
  });
  const ids = xs => xs.map(x => x.id);
  const equal = (a, b) => a.length === b.length && b.every(x => a.includes(x));
  const row = x => p.locator('button[data-mail-id="' + x.id + '"]');
  const events = () => p.evaluate(() => window.__mailSelectionQa.events);
  const selected = () => p.locator("li[data-mail-row]:has(input:checked)").evaluateAll(rs => rs.map(r => +r.dataset.mailRow));
  const dialog = p.getByRole("alertdialog");
  const singleItem = group => group.getByRole("menuitem", { name: /右键这封邮件/ });
  const batchItem = group => group.getByRole("menuitem", { name: /所有选中邮件/ });
  const cancel = () => dialog.getByRole("button", { name: "取消", exact: true }).click();
  // 上一个菜单还在收起、确认窗口的焦点还没交还时就右键，新菜单会被刚交还的焦点关掉；人点不了这么快，脚本要等一下
  const right = async x => { await p.getByRole("menu").waitFor({ state: "hidden" }); await row(x).click({ button: "right" }); await p.getByRole("menu").waitFor(); };
  const results = [];
  try {
    assert(data.length >= 10, "请使用模拟账号的「全部收件箱 / 全部邮件」第一页");
    for (const [index, op] of ["mailDeleteLocal", "mailPurge"].entries()) {
      const purge = index === 1;
      const group = p.getByRole("group", { name: purge ? "从服务器永久删除" : "仅本地删除", exact: true });
      const [a, b, c, outside, untouched] = data.slice(index * 5, index * 5 + 5);
      const marks = [a, b, c];
      const confirm = dialog.getByRole("button", { name: purge ? /确认永久删除/ : /确认仅本地删除/ });
      const acknowledgment = dialog.getByRole("checkbox");
      const before = (await events()).length;
      const inspect = async (clicked, targets, isBatch) => {
        await right(clicked);
        assert(await p.getByRole("menuitem", { name: /移到.*废纸篓/ }).count() === 0, "不应出现旧的废纸篓操作");
        assert((await batchItem(group).innerText()).includes("3 封"), "右键改变了勾选范围");
        await (isBatch ? batchItem(group) : singleItem(group)).click();
        await dialog.waitFor();
        assert(await dialog.getByRole("button", { name: "取消", exact: true }).evaluate(button => button === document.activeElement), "默认焦点应为取消");
        assert((await confirm.innerText()).includes(targets.length + " 封"), "确认按钮数量错误");
        const listed = await dialog.locator("li").allTextContents();
        assert(listed.length === targets.length && targets.every((x,i) => listed[i].includes(x.email) && listed[i].includes(x.subject)), "弹窗列出的主题、邮箱、数量不符");
        if (purge) {
          assert(await confirm.isDisabled() && !await acknowledgment.isChecked(), "永久删除没有默认阻断");
        } else {
          assert(await confirm.isEnabled() && await acknowledgment.count() === 0, "本地删除确认异常");
        }
      };
      // 空选区下批量禁用；右键不主动勾选，菜单 Esc 不改变已有选区。
      if ((await selected()).length) await p.getByRole("button", { name: "清除选择" }).click();
      await right(outside);
      assert(await batchItem(group).getAttribute("aria-disabled") === "true", "零封时应禁用批量删除");
      await p.keyboard.press("Escape");
      await row(a).click();
      await row(c).click({ modifiers: ["Shift"] });
      assert(equal(await selected(), ids(marks)), "Shift 选区错误");
      await row(outside).focus();
      await p.keyboard.press("Shift+F10");
      await p.keyboard.press("Escape");
      assert(equal(await selected(), ids(marks)), "关闭键盘菜单丢失选区");

      await inspect(outside, marks, true);
      if (purge) {
        await acknowledgment.check();
        assert(await confirm.isEnabled(), "勾选后确认按钮未启用");
        await acknowledgment.uncheck();
        assert(await confirm.isDisabled(), "取消勾选后仍可执行");
      }
      await cancel();
      await inspect(b, [b], false);
      if (purge) await acknowledgment.check();
      await p.keyboard.press("Escape");
      await dialog.waitFor({state:"hidden"});
      assert((await events()).length === before && equal(await selected(), ids(marks)), "取消、Esc 或仅勾选发生了写操作或丢了选区");

      await inspect(outside, [outside], false);
      if (purge) await acknowledgment.check();
      // 同一事件循环内连击两次，覆盖 React 按钮尚未完成重绘的窗口。
      await confirm.evaluate(button => { button.click(); button.click(); });
      await row(outside).waitFor({ state: "detached" });
      let got = (await events()).slice(before);
      assert(got.length === 1 && got[0].op === op && got[0].id === outside.id, "单封误操作选区或双发");
      assert(equal(await selected(), ids(marks)), "删除勾选外邮件导致选区改变");

      await p.evaluate(id => { window.__mailSelectionQa.failId = id; }, b.id);
      await inspect(untouched, marks, true);
      if (purge) await acknowledgment.check();
      await confirm.evaluate(button => { button.click(); button.click(); });
      await dialog.getByText("模拟操作失败", { exact: true }).waitFor();
      const failed = await dialog.locator("li").allTextContents();
      assert(failed.length === 1 && failed[0].includes(b.subject) && failed[0].includes(b.email), "错误报告指向了别的邮件");
      assert(await confirm.count() === 0, "失败后不应重放整批操作");
      await dialog.getByRole("button", { name: "关闭", exact: true }).click();
      await row(a).waitFor({ state: "detached" }); await row(c).waitFor({ state: "detached" });
      assert(equal(await selected(), [b.id]) && await row(untouched).count() === 1, "应仅保留失败项和未选择的邮件");
      got = (await events()).slice(before);
      assert(got.every(x => x.op === op) && equal(got.map(x => x.id), ids([outside, ...marks])), "调用了错误接口或目标 ID 不符");
      results.push({ operation: op, single: outside.id, selection: ids(marks), stillSelected: b.id, neverTargeted: untouched.id, calls: got.length });
    }
    // 再次主动收信后，本地隐藏成功项与远端永久删除成功项均不应重新出现。
    const oldJob = await p.evaluate(async () => (await (await import("/src/ipc/index.ts")).api.receiveStatus()).id);
    await p.getByRole("button", { name: "收取邮件", exact: true }).click();
    await p.waitForFunction(async oldId => {
      const { api } = await import("/src/ipc/index.ts"); const job = await api.receiveStatus();
      return job && job.id !== oldId && !job.running;
    }, oldJob);
    const remaining = await p.evaluate(async () => {
      const { api } = await import("/src/ipc/index.ts");
      return (await api.mailList({ kind: "all" }, "all", 0, 50)).items.map(row => row.id);
    });
    for (const r of results) {
      assert(!remaining.includes(r.single) && r.selection.filter(x => x !== r.stillSelected).every(x => !remaining.includes(x)), "收信后已删除的模拟邮件再次出现");
      assert(remaining.includes(r.neverTargeted) && remaining.includes(r.stillSelected), "收信后无关或失败邮件丢失");
    }
    return results;
  } finally {
    await p.evaluate(async () => {
      const { api } = await import("/src/ipc/index.ts");
      for (const [op, original] of Object.entries(window.__mailSelectionQa.originals)) {
        if (original) api[op] = original;
      }
      delete window.__mailSelectionQa;
    });
  }
}
