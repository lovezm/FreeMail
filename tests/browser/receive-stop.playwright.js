// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号。
// 覆盖：列表上方的「停止」：还没开始的邮箱不再收、正在收的收完，停止中写明等几个邮箱、按钮不能再点，
// 结束后标题「收信已停止」、写明还有几个没收（收完的加没收的等于总数，叫停不算失败），不出现「收信结束」；
// 编号对不上的叫停不生效；命令面板在收取中能找到「停止收取」并执行，空闲时找不到；
// 自动收取的一轮停在一半：「自动收取已停止」「下一轮按间隔照常收取」，之后确实来了新的一轮；
// 收到一半关掉了自动收取时停下的一轮不写「下一轮按间隔照常收取」，之后也确实没有下一轮，没有邮箱开着自动收取时同样不写，
// 开着的只剩凭据失效、被放慢的邮箱时也不写；
// 侧栏底部的检测任务条可以停止，剩下的账号不再检测、探测中的标记都清掉、提示「已停止检测」；
// 导入页的「停止检测」：标题「已停止检测」、统计里有「未检测」、写明怎么补测。
// 地址参数（脚本会自己带上刷新页面）：?count=60&fail=0&receiveMs=1200&probeMs=400&autoEvery=2
// 启动 pnpm dev 后，在项目根目录运行：
//   npx --package @playwright/cli playwright-cli -s=receive-stop open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=receive-stop run-code --filename=tests/browser/receive-stop.playwright.js
//   npx --package @playwright/cli playwright-cli -s=receive-stop close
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
  const until = async (check, what, timeout = 20000) => {
    for (const end = Date.now() + timeout; ;) {
      const value = await check();
      if (value) return value;
      assert(Date.now() < end, "等待超时：" + what);
      await p.waitForTimeout(100);
    }
  };
  // 停止中的文字可能一闪而过：从现在起把进度条和检测任务条上出现过的文字都记下来
  const watchTexts = () => p.evaluate(() => {
    window.__seen = new Set();
    const record = () => {
      for (const el of document.querySelectorAll("[data-job], [data-job-stop], [data-probe-indicator] [role=status], [data-receive-stop], [data-import-stop]")) window.__seen.add(el.textContent.trim());
    };
    window.__seenObserver?.disconnect();
    window.__seenObserver = new MutationObserver(record);
    window.__seenObserver.observe(document.body, { subtree: true, childList: true, characterData: true, attributes: true });
    record();
  });
  const seen = () => p.evaluate(() => [...window.__seen]);
  const fetchButton = p.getByRole("button", { name: "收取邮件", exact: true });
  const stopButton = p.locator("[data-receive-stop]");
  const stopLine = p.locator("[data-job-stop]");
  const title = p.locator("[data-job]");
  const status = () => call("receiveStatus");
  const palette = p.locator("[data-command-palette]");
  const input = palette.getByRole("combobox", { name: "搜索命令、邮箱、别名或分组" });
  const openPalette = async () => {
    await p.keyboard.press("ControlOrMeta+k");
    await palette.waitFor();
    await until(async () => await input.evaluate(el => el === document.activeElement).catch(() => false), "焦点进入面板的输入框", 3000);
  };
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("准备：并发设成 4");
  await p.goto(origin + "/?count=60&fail=0&receiveMs=1200&probeMs=400&autoEvery=2");
  await guard();
  await p.locator("[role=option][data-account-id]").first().waitFor();
  const accounts = await call("accountList");
  assert(accounts.length === 60, "应有 60 个邮箱：" + accounts.length);
  await call("receiveSettingsSave", { ...(await call("receiveSettings")), concurrency: 4 });
  assert(await status() === null, "开始前没有收取任务");

  at("列表上方的停止");
  await watchTexts();
  await fetchButton.click();
  await stopButton.waitFor();
  assert(await stopButton.innerText() === "停止" && await stopButton.isEnabled(), "收取中有可以点的「停止」");
  assert((await stopButton.getAttribute("title")).includes("正在收的收完"), "按钮提示写明正在收的收完再停");
  // 第一批四个收完、第二批四个刚开始时叫停：正在收的正好四个
  await until(async () => { const job = await status(); return job.done >= 4 && job.active === 4; }, "第二批四个邮箱开始收");
  await stopButton.click();
  await until(async () => await stopButton.isDisabled().catch(() => true), "点了以后按钮不能再点", 3000);
  assert((await seen()).includes("正在停止，等 4 个邮箱收完"), "停止中写明等 4 个邮箱收完：" + JSON.stringify(await seen()));
  assert((await seen()).includes("正在停止"), "按钮文字换成正在停止");
  const stoppedJob = await until(async () => { const job = await status(); return !job.running && job; }, "叫停后正在收的收完");
  assert(stoppedJob.stopped > 0 && stoppedJob.done + stoppedJob.stopped === stoppedJob.total, "收完的加没收的等于总数：" + JSON.stringify({ done: stoppedJob.done, stopped: stoppedJob.stopped, total: stoppedJob.total }));
  assert(stoppedJob.done === 8, "叫停前开工的两批都收完：" + stoppedJob.done);
  assert(stoppedJob.active === 0 && stoppedJob.stopping, "结束后没有在收的");
  assert(stoppedJob.errors.every(e => e.code !== "cancelled") && stoppedJob.failed === stoppedJob.errors.length, "叫停不算失败");
  await until(async () => (await title.innerText()).includes("收信已停止"), "标题换成收信已停止");
  assert(await stopLine.innerText() === "还有 " + stoppedJob.stopped + " 个邮箱没收", "写明还有几个没收：" + await stopLine.innerText());
  assert(await p.getByText("收信结束", { exact: true }).count() === 0, "叫停后不写收信结束");
  assert(await stopButton.count() === 0, "结束后没有停止按钮");
  results.stopped = { done: stoppedJob.done, stopped: stoppedJob.stopped };

  at("编号对不上的叫停不生效");
  await fetchButton.click();
  await stopButton.waitFor();
  const running = await status();
  assert(running.running && running.id !== stoppedJob.id && running.stopped === 0 && !running.stopping, "新一轮从头开始");
  const wrong = await call("receiveCancel", stoppedJob.id);
  assert(wrong.id === running.id && wrong.running && !wrong.stopping, "旧编号叫不停新的一轮");
  assert(await stopButton.isEnabled(), "按钮照常能点");

  at("命令面板里停止收取");
  await openPalette();
  await input.fill("停止收取");
  const stopCommand = palette.locator('[data-command="stopReceive"]');
  await stopCommand.waitFor();
  assert(await palette.locator("[role=option]").first().getAttribute("data-command") === "stopReceive", "第一项就是停止收取");
  await p.keyboard.press("Enter");
  await palette.waitFor({ state: "detached" });
  await until(async () => (await status()).stopping, "面板里执行后开始停止");
  const paletteStopped = await until(async () => { const job = await status(); return !job.running && job; }, "面板叫停的一轮结束");
  assert(paletteStopped.id === running.id && paletteStopped.stopped > 0, "停的是正在跑的这一轮");
  await openPalette();
  await input.fill("停止收取");
  await p.waitForTimeout(300);
  assert(await stopCommand.count() === 0, "空闲时找不到停止收取");
  await p.keyboard.press("Escape");
  await palette.waitFor({ state: "detached" });

  at("自动收取停在一半，下一轮照常");
  const auto = accounts.filter(a => a.state === "ok").slice(0, 8).map(a => a.id);
  assert(auto.length === 8, "要 8 个状态正常的邮箱");
  await watchTexts();
  await call("accountSetAutoReceive", auto, true);
  const round = await until(async () => { const job = await status(); return job.auto && job.running && job.active === 4 && job.done === 0 && job; }, "自动收取的一轮开始");
  await stopButton.click();
  const halted = await until(async () => { const job = await status(); return job.id === round.id && !job.running && job; }, "叫停的一轮结束");
  assert(halted.stopped === 4 && halted.done === 4, "收了一半，另一半没收：" + JSON.stringify({ done: halted.done, stopped: halted.stopped }));
  const next = await until(async () => { const job = await status(); return job.auto && job.id !== round.id && !job.running && job; }, "下一轮自动收取照常来", 20000);
  assert(next.stopped === 0 && next.done === 8, "下一轮全部收完");
  const texts = await seen();
  assert(texts.some(t => t.startsWith("自动收取已停止")), "标题写自动收取已停止：" + JSON.stringify(texts));
  assert(texts.includes("还有 4 个邮箱没收，下一轮按间隔照常收取"), "写明下一轮照常：" + JSON.stringify(texts));
  await call("accountSetAutoReceive", auto, false);
  await until(async () => !(await status()).running, "自动收取停下");
  results.auto = { stopped: halted.stopped, next: next.id !== round.id };

  at("收到一半关掉自动收取，停下的一轮不写下一轮照常");
  await call("accountSetAutoReceive", auto, true);
  const lastRound = await until(async () => { const job = await status(); return job.auto && job.running && job.id !== next.id && job.active === 4 && job.done === 0 && job; }, "又一轮自动收取开始");
  await stopButton.click();
  await call("receiveSettingsSave", { ...(await call("receiveSettings")), autoReceive: false });
  const haltedOff = await until(async () => { const job = await status(); return job.id === lastRound.id && !job.running && job; }, "叫停的一轮结束");
  assert(haltedOff.stopped === 4, "这一轮也收了一半：" + haltedOff.stopped);
  await until(async () => (await stopLine.innerText().catch(() => "")) === "还有 4 个邮箱没收", "只写还有几个没收");
  await p.waitForTimeout(2500);
  assert((await status()).id === lastRound.id, "自动收取关着，没有下一轮");
  assert(await stopLine.innerText() === "还有 4 个邮箱没收", "一直不写下一轮照常：" + await stopLine.innerText());
  results.autoOff = await stopLine.innerText();
  // 先关掉这几个邮箱的自动收取再把设置改回来，免得中间又起一轮。没有邮箱开着自动收取，同样不会有下一轮
  await call("accountSetAutoReceive", auto, false);
  await call("receiveSettingsSave", { ...(await call("receiveSettings")), autoReceive: true });
  // 界面要等设置和账号清单重新读回来，等一会儿再看
  await p.waitForTimeout(800);
  assert(await stopLine.innerText() === "还有 4 个邮箱没收", "没有邮箱开着自动收取时也不写下一轮照常：" + await stopLine.innerText());

  at("开着的只剩被放慢的邮箱，也不写下一轮照常");
  // 挑上次收取或检测在 5 小时以内的需要重新授权的邮箱：自动收取放慢到每 6 小时试一次，打开以后不会马上起新的一轮
  const slowed = (await call("accountList")).filter(a => a.state === "auth_required" && !a.probing && Date.now() - Math.max(a.lastReceiveAt ?? 0, a.lastProbeAt ?? 0) < 5 * 3_600_000).map(a => a.id);
  assert(slowed.length > 0, "模拟数据里要有最近试过的需要重新授权的邮箱");
  await call("accountSetAutoReceive", slowed, true);
  // 等过一个自动收取的间隔，界面也早把账号清单重新读回来了
  await p.waitForTimeout(2500);
  assert((await status()).id === lastRound.id, "被放慢的邮箱没到时候，不起新的一轮");
  assert((await call("accountList")).filter(a => slowed.includes(a.id)).every(a => a.autoReceive && a.state === "auth_required"), "这几个开着自动收取、仍需要重新授权");
  assert(await stopLine.innerText() === "还有 4 个邮箱没收", "只剩被放慢的邮箱开着时不写下一轮照常：" + await stopLine.innerText());
  results.slowedOnly = slowed.length;
  await call("accountSetAutoReceive", slowed, false);

  at("侧栏底部停止检测");
  await watchTexts();
  const ids = accounts.map(a => a.id);
  await p.evaluate(async (ids) => { const { reprobeAccounts } = await import("/src/features/accounts/actions.ts"); await reprobeAccounts(ids); }, ids);
  const indicator = p.locator("[data-probe-indicator]");
  await indicator.waitFor();
  await until(async () => (await call("accountList")).filter(a => !a.probing).length >= 2, "先测完两个");
  const probeStop = p.locator("[data-probe-stop]");
  assert((await probeStop.getAttribute("title")).includes("正在检测的测完"), "按钮提示写明正在测的测完");
  await probeStop.click();
  await indicator.waitFor({ state: "detached", timeout: 5000 });
  assert((await seen()).some(t => t.startsWith("正在停止检测")), "停止中写正在停止检测：" + JSON.stringify(await seen()));
  const toast = p.locator("[data-sonner-toast]").filter({ hasText: "已停止检测" });
  await toast.waitFor();
  assert((await toast.innerText()).includes("个未检测"), "提示写明几个没检测：" + await toast.innerText());
  const afterProbe = await call("accountList");
  assert(afterProbe.every(a => !a.probing), "探测中的标记都清掉");
  results.probe = (await toast.innerText()).replace(/\s+/g, " ");
  // 等这条提示自己消失，下面好看导入页会不会再弹一条
  await toast.waitFor({ state: "detached", timeout: 15000 });

  at("导入页停止检测");
  await watchTexts();
  const dialog = p.getByRole("dialog", { name: "添加账号" });
  await p.locator("[data-add-account-entry]").click();
  await dialog.waitFor();
  await dialog.getByRole("tab", { name: "批量导入" }).click();
  const lines = Array.from({ length: 40 }, (_, i) => "stop-" + (i + 1) + "@example.com----example-pass-" + (i + 1)).join("\n");
  await dialog.getByLabel("要导入的账号文本").fill(lines);
  const run = dialog.locator("[data-import-run]");
  await run.filter({ hasText: "导入 40 个" }).waitFor();
  await run.click();
  const importStop = dialog.locator("[data-import-stop]");
  await importStop.waitFor();
  await until(async () => Number(await dialog.locator("[data-import-ok]").innerText()) >= 2, "先测完两个");
  await importStop.click();
  const resultTitle = dialog.locator("[data-import-result-title]");
  await until(async () => (await resultTitle.innerText()) === "已停止检测", "标题换成已停止检测");
  assert((await seen()).some(t => t.includes("正在停止")), "停止中按钮写正在停止");
  const left = Number(await dialog.locator("[data-import-stopped]").innerText());
  assert(left > 0 && left < 40, "统计里有未检测的个数：" + left);
  const hint = await dialog.locator("[data-import-stopped-hint]").innerText();
  assert(hint.startsWith(left + " 个账号没有检测") && hint.includes("重新检测通道") && hint.includes("下次启动也会自动补测") && hint.includes("代理"), "写明怎么补测：" + hint);
  assert(await importStop.count() === 0, "结束后没有停止按钮");
  const imported = (await call("accountList")).filter(a => a.email.startsWith("stop-"));
  assert(imported.length === 40 && imported.every(a => !a.probing), "导入的账号都在、探测中的标记都清掉");
  assert(imported.filter(a => a.state === "new").length === left, "没测的仍是新账号");
  assert(await p.locator("[data-sonner-toast]").filter({ hasText: "已停止检测" }).count() === 0, "盯着导入页时不另弹提示");
  results.import = { left };
  await dialog.getByRole("button", { name: "完成" }).click();

  return { ok: true, ...results };
  } catch (error) {
    throw Error("【" + stage + "】" + (error && error.message ? error.message : error));
  }
}
