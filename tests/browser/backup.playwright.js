// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，不读写任何文件，也不需要测试账号。
// 覆盖：从「更多」打开备份与恢复；估算失败的提示，估算大小和关掉邮件后变小；备份密码的长度、两次不一致、强度分级；
// 切到恢复栏再切回来填好的密码还在；保存对话框里点取消、生成途中取消、生成失败（三种情况焦点都回到生成按钮），
// 正常生成（进度阶段、完成后的路径和上次备份时间、有解不开的数据时的提示、运行中按 Esc 不关窗口）；
// 恢复时密码错误（焦点回到密码框并选中原来的密码）、文件损坏、更新版本、不是备份四种报错（前两种文案不同），
// 读取中取消的说明，旧版本备份的概要写明会自动升级、切到备份栏再切回来概要还在，
// 确认框不勾选不能恢复，叫停收取、等正在收的收完时取消（说明当前数据没有改动、账号数不变、焦点回到确认框），
// 恢复这一步才报的错（确认后文件被换掉），恢复的进度、完成页的恢复前副本和本地 API 已关闭、完成后 Esc 关不掉窗口、立即重启；
// 重启后再生成一份并恢复它：同版本不经过升级阶段，本地 API 本来就关着时不提示，有解不开的数据时提示条数。
// 保存和选择文件的系统对话框、真实的重启只有桌面程序里才有，这里由模拟数据代替（src/ipc/mockBackup.ts）。
// 启动 pnpm dev 后，在项目根目录运行（脚本会自己刷新页面，从全新的模拟数据开始）：
//   npx --package @playwright/cli playwright-cli -s=backup open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=backup run-code --filename=tests/browser/backup.playwright.js
//   npx --package @playwright/cli playwright-cli -s=backup close
async (p) => {
  const assert = (ok, message) => { if (!ok) throw Error(message); };
  const guard = async () => {
    assert(["localhost", "127.0.0.1"].includes(new URL(p.url()).hostname), "仅限本地开发预览");
    await p.getByText("预览模式：", { exact: false }).waitFor();
    assert(await p.evaluate(() => !("__TAURI_INTERNALS__" in window)), "禁止在真实桌面邮箱运行");
  };
  const origin = new URL(p.url()).origin;
  const eq = (actual, expected, what) => assert(actual === expected, what + "：期望 " + expected + "，实际 " + actual);
  // 反复查到条件成立为止。这里的 waitForFunction 不等异步的判断函数出结果，所以自己轮询
  const until = async (check, what, timeout = 15000) => {
    for (const end = Date.now() + timeout; ;) {
      const value = await check();
      if (value) return value;
      assert(Date.now() < end, "等待超时：" + what);
      await p.waitForTimeout(100);
    }
  };
  const call = (name, ...args) => p.evaluate(async ([name, args]) => {
    const { api } = await import("/src/ipc/index.ts");
    return api[name](...args);
  }, [name, args]);
  // 模拟数据的控制（见 src/ipc/mockBackup.ts 开头）。和程序里用的是同一个模块
  const control = (method, ...args) => p.evaluate(async ([method, args]) => {
    const { mockBackupControl } = await import("/src/ipc/mockBackup.ts");
    mockBackupControl[method](...args);
  }, [method, args]);
  let stage = "开始";
  const at = (name) => { stage = name; };

  try {
  await guard();
  await p.goto(origin + "/");
  await guard();
  await p.evaluate(() => sessionStorage.removeItem("freemail-mock-restarted"));
  const SAMPLE_PASSWORD = await p.evaluate(async () => (await import("/src/ipc/mockBackup.ts")).MOCK_BACKUP_PASSWORD);
  // 先收一轮，有邮件才看得出"包含邮件"对大小的影响
  await call("receiveStart", { kind: "all" }, "incoming");
  await until(async () => { const job = await call("receiveStatus"); return job && !job.running; }, "收取结束", 30000);
  assert((await call("backupEstimate")).mails > 0, "收取后应有邮件");

  at("打开窗口：估算失败");
  const more = p.getByRole("button", { name: "更多", exact: true });
  const dialog = p.getByRole("dialog", { name: "备份与恢复" });
  const openDialog = async () => {
    await more.click();
    await p.getByRole("menuitem", { name: "备份与恢复" }).click();
    await dialog.waitFor();
  };
  await control("failNextEstimate");
  await openDialog();
  const backupTab = dialog.getByRole("tab", { name: "备份", exact: true });
  const restoreTab = dialog.getByRole("tab", { name: "恢复", exact: true });
  // 两栏一直挂着、没选中的藏起来，找控件时限定在显示着的那一栏里
  const backupPanel = dialog.getByRole("tabpanel", { name: "备份", exact: true });
  const restorePanel = dialog.getByRole("tabpanel", { name: "恢复", exact: true });
  await backupTab.waitFor();
  await restoreTab.waitFor();
  eq(await backupTab.getAttribute("aria-selected"), "true", "默认在备份栏");
  await dialog.locator("[data-backup-estimate]").filter({ hasText: "估算大小失败：模拟：读取数据库大小失败" }).waitFor();
  eq(await dialog.locator("[data-backup-size]").count(), 0, "估算失败时不显示预计大小");
  await dialog.getByRole("button", { name: "关闭", exact: true }).click();
  await dialog.waitFor({ state: "detached" });
  await openDialog();
  await dialog.getByText("包含：账号与凭据", { exact: false }).waitFor();

  at("估算大小");
  const size = dialog.locator("[data-backup-size]");
  await size.waitFor();
  const full = Number(await size.getAttribute("data-backup-size"));
  assert(full > 0, "应显示估算大小");
  const hint = await dialog.locator("[data-backup-estimate]").innerText();
  assert(/^约 .+，[\d,]+ 封；不包含时约 .+，恢复后邮件需要重新收取$/.test(hint), "估算的说明：" + hint);
  const mailSwitch = dialog.getByRole("switch", { name: "包含已缓存的邮件" });
  eq(await mailSwitch.getAttribute("aria-checked"), "true", "默认包含邮件");
  await mailSwitch.click();
  await until(async () => Number(await size.getAttribute("data-backup-size")) < full, "关掉邮件后估算变小");
  await mailSwitch.click();
  await until(async () => Number(await size.getAttribute("data-backup-size")) === full, "打开邮件后恢复原来的估算");
  await dialog.locator("[data-backup-last]").filter({ hasText: "还没有备份过" }).waitFor();

  at("密码校验");
  const pw = backupPanel.getByLabel("备份密码", { exact: true });
  const again = backupPanel.getByLabel("再输一次", { exact: true });
  const create = dialog.getByRole("button", { name: "选择位置并生成备份" });
  const strength = dialog.locator("[data-strength]");
  const note = dialog.locator("[data-backup-password-note]");
  assert(await create.isDisabled(), "没填密码时不能生成");
  await pw.fill("123456789");
  await note.filter({ hasText: "至少 10 个字符" }).waitFor();
  eq(await strength.getAttribute("data-strength"), "0", "9 个字符的强度");
  await again.fill("123456789");
  assert(await create.isDisabled(), "9 个字符时按钮不可点");
  await pw.fill("abcdefghik");
  await again.fill("abcdefghiz");
  await dialog.locator("[data-backup-mismatch]").filter({ hasText: "两次输入的密码不一致" }).waitFor();
  eq(await note.count(), 0, "够长以后不再提示长度");
  assert(await create.isDisabled(), "两次不一致时按钮不可点");
  for (const [sample, level] of [["abcdefghik", "1"], ["abcdefghik12", "2"], ["Correct-Horse-9", "3"]]) {
    await pw.fill(sample);
    eq(await strength.getAttribute("data-strength"), level, sample + " 的强度");
  }
  await dialog.getByText("密码强度：强", { exact: true }).waitFor();
  await pw.fill("abcdefghik");
  await dialog.getByText("可以用几个词连成一句话", { exact: false }).waitFor();
  const PASSWORD = "Correct-Horse-9";
  await pw.fill(PASSWORD);
  await again.fill(PASSWORD);
  eq(await dialog.locator("[data-backup-mismatch]").count(), 0, "一致以后不再提示");
  assert(await create.isEnabled(), "密码合格后可以生成");
  eq(await pw.getAttribute("type"), "password", "默认不显示密码");
  await dialog.getByRole("button", { name: "显示密码：备份密码" }).click();
  eq(await pw.getAttribute("type"), "text", "点了显示后看得到密码");
  await dialog.getByRole("button", { name: "隐藏密码：备份密码" }).click();
  await dialog.getByText("忘记备份密码就无法恢复，FreeMail 也找不回。", { exact: true }).waitFor();

  at("切到恢复栏再切回来");
  await restoreTab.click();
  await restorePanel.getByRole("button", { name: "选择备份文件" }).waitFor();
  eq(await backupPanel.count(), 0, "备份栏藏起来了");
  await backupTab.click();
  eq(await pw.inputValue(), PASSWORD, "切回来密码还在");
  eq(await again.inputValue(), PASSWORD, "切回来第二遍密码也在");
  assert(await create.isEnabled(), "切回来仍可以生成");

  // 任务结束、没生成成的时候，焦点回到生成按钮
  const focused = (locator) => locator.evaluate((el) => el === document.activeElement).catch(() => false);
  at("保存对话框里点取消");
  const busy = () => dialog.evaluate((el) => el.hasAttribute("data-backup-busy"));
  await control("cancelNextSave");
  await create.click();
  await until(async () => !(await busy()), "取消保存后任务结束");
  await create.waitFor();
  eq(await dialog.locator("[data-backup-notice]").count(), 0, "取消保存不提示");
  eq(await dialog.locator("[data-backup-done]").count(), 0, "没有生成");
  eq(await pw.inputValue(), PASSWORD, "密码留着");
  await until(() => focused(create), "取消保存后焦点回到生成按钮");

  at("生成途中取消");
  await create.click();
  const progress = dialog.locator("[data-backup-progress]");
  await progress.waitFor();
  await dialog.getByRole("button", { name: "取消", exact: true }).click();
  await dialog.locator('[data-backup-notice="info"]').filter({ hasText: "已取消，没有生成文件" }).waitFor();
  eq(await dialog.locator("[data-backup-done]").count(), 0, "取消后没有生成");
  eq((await call("backupEstimate")).lastBackupAt, null, "取消的不算上次备份");
  await until(() => focused(create), "取消生成后焦点回到生成按钮");

  at("生成失败");
  await control("failNextCreate", "模拟：磁盘已满，备份没有写完");
  await create.click();
  const failed = dialog.locator('[data-backup-notice="error"]');
  await failed.waitFor();
  eq(await failed.innerText(), "模拟：磁盘已满，备份没有写完", "照原样显示出错的原因");
  eq(await failed.getAttribute("role"), "alert", "出错用 alert 宣读");
  eq(await dialog.locator("[data-backup-done]").count(), 0, "失败后没有生成");
  eq((await call("backupEstimate")).lastBackupAt, null, "失败的不算上次备份");
  eq(await pw.inputValue(), PASSWORD, "失败后密码留着，可以直接重试");
  await until(() => focused(create), "生成失败后焦点回到生成按钮");

  at("正常生成");
  await control("unreadableNext", 2);
  await create.click();
  await progress.waitFor();
  await until(async () => (await dialog.locator("[data-backup-phase]").innerText()).startsWith("正在"), "进度的阶段文字");
  const phases = new Set();
  // 运行中按 Esc 和点关闭都不起作用：关闭按钮藏起来了
  await p.keyboard.press("Escape");
  eq(await dialog.getByRole("button", { name: "关闭", exact: true }).count(), 0, "运行中没有关闭按钮");
  assert(await restoreTab.isDisabled(), "运行中不能切到恢复");
  await until(async () => {
    const phase = await progress.getAttribute("data-backup-progress").catch(() => null);
    if (phase) phases.add(phase);
    return await dialog.locator("[data-backup-done]").count() > 0;
  }, "生成完成");
  assert(phases.has("write"), "应看到写入阶段：" + [...phases].join("、"));
  assert(await dialog.isVisible(), "运行中按 Esc 窗口仍开着");
  const path = await dialog.locator("[data-backup-path]").innerText();
  assert(/^保存在 ~\/Documents\/FreeMail-备份-\d{4}-\d{2}-\d{2}\.freemail-backup（.+）$/.test(path), "完成后显示文件和大小：" + path);
  await dialog.locator("[data-backup-last]").filter({ hasText: "上次备份：" }).waitFor();
  assert((await call("backupEstimate")).lastBackupAt > 0, "记下了上次备份的时间");
  eq(await dialog.locator('[data-backup-notice="error"]').count(), 0, "成功后不再显示上次的出错");
  await dialog.locator("[data-backup-done]").getByText("有 2 项数据本机已无法解密", { exact: false }).waitFor();
  await dialog.getByRole("button", { name: "再生成一份" }).click();
  await create.waitFor();
  eq(await pw.inputValue(), "", "生成后清掉密码");

  at("恢复：密码错误");
  await restoreTab.click();
  const pick = async (kind, button) => {
    await control("nextPick", kind);
    await dialog.getByRole("button", { name: button, exact: true }).click();
  };
  await pick("latest", "选择备份文件");
  const fileName = dialog.locator("[data-backup-file-name]");
  await until(async () => /^FreeMail-备份-.+\.freemail-backup$/.test(await fileName.innerText().catch(() => "")), "显示选中的文件名");
  const restorePw = restorePanel.getByLabel("备份密码", { exact: true });
  const read = dialog.getByRole("button", { name: "读取备份" });
  assert(await read.isDisabled(), "没填密码时不能读取");
  await restorePw.fill("wrong-password-01");
  await read.click();
  const passwordError = dialog.locator('[data-backup-error="password"]');
  await passwordError.waitFor();
  const passwordText = await passwordError.innerText();
  assert(passwordText.includes("备份密码不正确，注意区分大小写"), "密码错误的提示：" + passwordText);
  await until(() => focused(restorePw), "密码错误后焦点回到密码框");
  await p.keyboard.type("x");
  eq(await restorePw.inputValue(), "x", "原来的密码是选中的，直接输入就换掉");

  at("恢复：文件损坏");
  await pick("corrupt", "换一个");
  await until(async () => (await fileName.innerText()) === "损坏的备份.freemail-backup", "换成损坏的文件");
  eq(await restorePw.inputValue(), "", "换文件后清空密码");
  await restorePw.fill(SAMPLE_PASSWORD);
  await read.click();
  const corruptError = dialog.locator('[data-backup-error="corrupt"]');
  await corruptError.waitFor();
  const corruptText = await corruptError.innerText();
  assert(corruptText.includes("已损坏或被改动过"), "损坏的提示：" + corruptText);
  assert(corruptText !== passwordText, "密码错误和文件损坏的提示不同");

  at("恢复：更新版本、不是备份");
  const otherError = dialog.locator('[data-backup-error="other"]');
  await pick("tooNew", "换一个");
  await until(async () => (await fileName.innerText()) === "新版程序的备份.freemail-backup", "换成更新版本的文件");
  await restorePw.fill(SAMPLE_PASSWORD);
  await read.click();
  await otherError.filter({ hasText: "升级" }).waitFor();
  await pick("notBackup", "换一个");
  await until(async () => (await fileName.innerText()) === "账号清单.freemail-backup", "换成不是备份的文件");
  await restorePw.fill(SAMPLE_PASSWORD);
  await read.click();
  await otherError.filter({ hasText: "不是 FreeMail 备份" }).waitFor();
  // 选择对话框里点了取消：留在原来的文件上
  await pick("cancel", "换一个");
  await p.waitForTimeout(300);
  eq(await fileName.innerText(), "账号清单.freemail-backup", "点了取消不换文件");

  at("恢复：读取中取消");
  await pick("sample", "换一个");
  await until(async () => (await fileName.innerText()) === "FreeMail-备份-2026-12-01.freemail-backup", "换成内置样例");
  await restorePw.fill(SAMPLE_PASSWORD);
  await read.click();
  await progress.waitFor();
  await dialog.getByRole("button", { name: "取消", exact: true }).click();
  const readCancelled = dialog.locator('[data-backup-cancelled="read"]');
  await readCancelled.waitFor();
  eq(await readCancelled.innerText(), "已取消读取", "读取取消的说明");
  eq(await readCancelled.getAttribute("role"), "status", "说明用 status 宣读");
  eq(await restorePanel.locator("[data-backup-error]").count(), 0, "取消不算出错");
  eq(await dialog.locator("[data-backup-summary]").count(), 0, "取消后没有概要");
  await until(() => focused(restorePw), "读取取消后焦点回到密码框");

  at("恢复：旧版本备份的概要");
  await pick("old", "换一个");
  await until(async () => (await fileName.innerText()) === "FreeMail-备份-2026-03-15.freemail-backup", "换成旧版本的文件");
  await restorePw.fill(SAMPLE_PASSWORD);
  await read.click();
  // 读取时窗口锁住，不能切回备份栏
  await until(async () => await busy() || await dialog.locator("[data-backup-summary]").count() > 0, "开始读取");
  const summary = dialog.locator("[data-backup-summary]");
  await summary.waitFor();
  const field = (name) => summary.locator('[data-field="' + name + '"] dd').innerText();
  assert((await field("dbVersion")).includes("恢复时会自动升级到第 18 版"), "旧版本应写明自动升级：" + await field("dbVersion"));
  eq(await field("dbVersion"), "第 12 版，恢复时会自动升级到第 18 版", "数据库版本");
  eq(await field("accounts"), "8", "账号数");
  eq(await field("mails"), "含 2,400 封", "含邮件");
  eq(await field("appVersion"), "0.1.0", "程序版本");
  eq(await field("forwardRules"), "0", "转发规则数");
  eq(await readCancelled.count(), 0, "重新读取后不再显示取消的说明");
  await backupTab.click();
  await backupPanel.getByRole("button", { name: "选择位置并生成备份" }).waitFor();
  await restoreTab.click();
  eq(await field("accounts"), "8", "切到备份栏再切回来，读完的概要还在");

  at("恢复：确认");
  await dialog.getByRole("button", { name: "恢复这份备份" }).click();
  const confirm = dialog.getByRole("button", { name: "确认恢复" });
  await confirm.waitFor();
  const accounts = (await call("accountList")).length;
  await dialog.getByText("现有的 " + accounts + " 个账号、邮件和设置都会被备份里的内容取代", { exact: false }).waitFor();
  assert(await confirm.isDisabled(), "没勾选时不能恢复");
  const agree = dialog.getByRole("checkbox", { name: "我明白恢复会替换当前全部数据" });
  await agree.check();
  assert(await confirm.isEnabled(), "勾选后可以恢复");
  // 返回再进来要重新勾选
  await dialog.getByRole("button", { name: "返回", exact: true }).click();
  await dialog.getByRole("button", { name: "恢复这份备份" }).click();
  assert(await confirm.isDisabled(), "返回再进来要重新勾选");

  at("恢复：等正在收的收完时取消");
  await control("receivingFor", 8000);
  await agree.check();
  await confirm.click();
  await progress.waitFor();
  await until(async () => (await progress.getAttribute("data-backup-progress").catch(() => null)) === "drain", "先叫停收取、等正在收的收完");
  eq(await dialog.locator("[data-backup-phase]").innerText(), "正在停止收取，等正在收的邮箱收完", "等收取时的阶段文字");
  eq(await progress.getByText("已处理", { exact: false }).count(), 0, "等收取时不显示数字");
  await dialog.getByRole("button", { name: "取消", exact: true }).click();
  const restoreCancelled = dialog.locator('[data-backup-cancelled="restore"]');
  await restoreCancelled.waitFor({ timeout: 3000 });
  eq(await restoreCancelled.innerText(), "已取消恢复，当前数据没有改动", "恢复取消的说明");
  eq((await call("accountList")).length, accounts, "取消后账号数不变");
  eq(await dialog.locator("[data-backup-restored]").count(), 0, "取消后没有恢复");
  assert(!(await agree.isChecked()), "取消后要重新勾选");
  await until(() => focused(agree), "恢复取消后焦点回到确认框");

  at("恢复：这一步才报的错");
  await control("tamperNextRestore");
  await agree.check();
  await confirm.click();
  await dialog.locator('[data-backup-error="other"]').filter({ hasText: "确认后被改动" }).waitFor();
  eq(await restoreCancelled.count(), 0, "重新开始后不再显示取消的说明");
  eq(await dialog.locator("[data-backup-restored]").count(), 0, "出错后没有恢复");
  await until(() => focused(agree), "恢复出错后焦点回到确认框");

  at("恢复：确认后完成");
  await agree.check();
  await confirm.click();
  await progress.waitFor();
  const restorePhases = new Set();
  let cancelAtReplace = null;
  await until(async () => {
    const phase = await progress.getAttribute("data-backup-progress").catch(() => null);
    if (phase) restorePhases.add(phase);
    if (phase === "replace" && cancelAtReplace === null) {
      cancelAtReplace = await dialog.getByRole("button", { name: "取消", exact: true }).count();
    }
    return await dialog.locator("[data-backup-restored]").count() > 0;
  }, "恢复完成");
  for (const phase of ["decrypt", "upgrade", "replace"]) assert(restorePhases.has(phase), "恢复应经过 " + phase + "：" + [...restorePhases].join("、"));
  eq(cancelAtReplace, 0, "替换阶段不能取消");

  at("恢复完成");
  const pre = await dialog.locator("[data-backup-pre-restore]").innerText();
  assert(/pre-restore-\d{8}-\d{6}$/.test(pre), "显示恢复前的副本所在目录：" + pre);
  await dialog.locator("[data-backup-local-api-off]").filter({ hasText: "本地 API 服务已关闭" }).waitFor();
  await p.keyboard.press("Escape");
  await p.waitForTimeout(300);
  assert(await dialog.isVisible(), "恢复完成后按 Esc 窗口仍开着");
  eq(await dialog.getByRole("button", { name: "关闭", exact: true }).count(), 0, "恢复完成后没有关闭按钮");
  assert(await backupTab.isDisabled(), "恢复完成后不能切回备份栏");
  await dialog.getByRole("button", { name: "立即重启" }).click();
  await until(async () => (await p.evaluate(() => sessionStorage.getItem("freemail-mock-restarted")).catch(() => null)) === "1", "重启后页面重新加载");
  await guard();
  await dialog.waitFor({ state: "detached" });
  await p.evaluate(() => sessionStorage.removeItem("freemail-mock-restarted"));

  at("重启后：生成一份再恢复它");
  eq((await call("localApiState")).settings.enabled, false, "模拟的本地 API 默认关着");
  await openDialog();
  await pw.fill(PASSWORD);
  await again.fill(PASSWORD);
  await create.click();
  await dialog.locator("[data-backup-done]").waitFor();
  eq(await dialog.locator("[data-backup-done]").getByText("本机已无法解密", { exact: false }).count(), 0, "没有解不开的数据时不提示");
  await restoreTab.click();
  await pick("latest", "选择备份文件");
  await until(async () => /^FreeMail-备份-.+\.freemail-backup$/.test(await fileName.innerText().catch(() => "")), "选中刚生成的文件");
  await restorePw.fill(PASSWORD);
  await read.click();
  await summary.waitFor();
  eq(await field("dbVersion"), "第 18 版", "同版本的备份");
  await dialog.getByRole("button", { name: "恢复这份备份" }).click();
  await agree.check();
  await control("unreadableNext", 3);
  await confirm.click();
  const samePhases = new Set();
  await until(async () => {
    const phase = await progress.getAttribute("data-backup-progress").catch(() => null);
    if (phase) samePhases.add(phase);
    return await dialog.locator("[data-backup-restored]").count() > 0;
  }, "第二次恢复完成");
  assert(!samePhases.has("upgrade") && !samePhases.has("drain"), "同版本、没在收取时不经过升级和等待：" + [...samePhases].join("、"));
  eq(await dialog.locator("[data-backup-local-api-off]").count(), 0, "备份里本地 API 本来就关着时不提示");
  await dialog.locator("[data-backup-restored]").getByText("备份里有 3 项数据在原机器上就已无法解密", { exact: false }).waitFor();
  await dialog.getByRole("button", { name: "立即重启" }).click();
  await until(async () => (await p.evaluate(() => sessionStorage.getItem("freemail-mock-restarted")).catch(() => null)) === "1", "第二次重启后页面重新加载");
  await guard();
  await p.evaluate(() => sessionStorage.removeItem("freemail-mock-restarted"));

  return { ok: true, phases: [...phases], restorePhases: [...restorePhases], samePhases: [...samePhases] };
  } catch (error) {
    throw Error("【" + stage + "】" + (error && error.message ? error.message : error));
  }
}
