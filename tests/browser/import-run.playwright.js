// 在单独的浏览器模拟会话运行，绝不连接真实邮箱，也不访问真实剪贴板。失败时只报告断言名称。
// 覆盖批量导入的写库：逐行状态（新账号、凭据相同、凭据有变化、令牌已轮换、类型不同、重复、找不到邮局），
// 统计条各类加起来等于总行数、已存在的账号「跳过」和「更新密码和令牌」（方向键切换）、逐行勾选、
// 就地新建分组（焦点进输入框、Esc 只收起表单、重名报错）、指定邮局、微软账号只换存档密码时状态不变、
// 导入后不测试连接再「现在测试」、默认导入后直接测试。
// 启动 pnpm dev 后：
//   npx --package @playwright/cli playwright-cli -s=import-run open 'http://localhost:1420/?count=42&fail=0'
//   npx --package @playwright/cli playwright-cli -s=import-run run-code --filename=tests/browser/import-run.playwright.js
//   npx --package @playwright/cli playwright-cli -s=import-run close
async (p) => {
  const assert = (ok, reason) => { if (!ok) throw new Error(reason); };
  const url = new URL(p.url());
  assert(["localhost", "127.0.0.1"].includes(url.hostname) && url.searchParams.get("fail") === "0", "仅允许确定性的本机模拟会话 (?count=42&fail=0)");
  assert(await p.evaluate(() => !("__TAURI_INTERNALS__" in window)), "不允许连接原生邮箱");
  await p.goto(url.href);
  await p.getByText("预览模式：", { exact: false }).waitFor();
  await p.locator("[role=option][data-account-id]").first().waitFor();
  const call = (name, ...args) => p.evaluate(async ([name, args]) => {
    const { api } = await import("/src/ipc/index.ts");
    return api[name](...args);
  }, [name, args]);
  // 反复查到条件成立为止。这里的 waitForFunction 不等异步的判断函数出结果，所以自己轮询
  const until = async (check, what, timeout = 15000) => {
    for (const end = Date.now() + timeout; ;) {
      const value = await check();
      if (value) return value;
      assert(Date.now() < end, "等待超时：" + what);
      await p.waitForTimeout(150);
    }
  };
  const dialog = p.getByRole("dialog", { name: "添加账号" });
  const textarea = dialog.getByLabel("要导入的账号文本");
  const row = n => dialog.locator('[data-import-line="' + n + '"]');
  const box = n => row(n).getByRole("checkbox");
  const statuses = () => dialog.locator("[data-import-line]").evaluateAll(rows => rows.map(r => r.dataset.importLine + ":" + r.dataset.importStatus).join(" "));
  const runButton = dialog.locator("[data-import-run]");
  const noSecret = async where => {
    assert(!(await dialog.evaluate(el => el.innerText)).includes("SECRET"), where + "：对话框里出现了密码或令牌");
  };
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("把几个模拟邮箱设成已知凭据");
  const fixture = await p.evaluate(async () => {
    const { api } = await import("/src/ipc/index.ts");
    const accounts = await api.accountList();
    const edit = a => ({ groupId: a.groupId, serverId: a.serverId, loginName: a.loginName, note: a.note, clientId: a.clientId });
    const imap = accounts.filter(a => a.provider === "imap" && a.serverId !== null);
    const ms = accounts.filter(a => a.provider === "microsoft" && a.state === "ok" && !a.probing);
    if (imap.length < 3 || ms.length < 3) throw new Error("示例数据里的邮箱不够");
    const [same, changed, conflict] = imap;
    const [rotated, plain, archive] = ms;
    // 只把这几个模拟邮箱设成测试值，不读写其他邮箱的凭据
    await api.accountUpdate(same.id, { ...edit(same), password: "fixture-imap-same" });
    await api.accountUpdate(changed.id, { ...edit(changed), password: "fixture-imap-old" });
    await api.accountUpdate(rotated.id, { ...edit(rotated), refreshToken: "fixture-token-before-rotation" });
    await api.accountUpdate(plain.id, { ...edit(plain), password: "fixture-ms-pass", refreshToken: "fixture-token-plain" });
    await api.accountUpdate(archive.id, { ...edit(archive), password: "fixture-ms-archive-old", refreshToken: "fixture-token-archive" });
    return {
      same: { id: same.id, email: same.email },
      changed: { id: changed.id, email: changed.email },
      conflict: { id: conflict.id, email: conflict.email },
      rotated: { id: rotated.id, email: rotated.email, clientId: rotated.clientId ?? "f4ee3a11-0000-4000-8000-0f4ee3a11000" },
      plain: { id: plain.id, email: plain.email, clientId: plain.clientId ?? "f4ee3a11-0000-4000-8000-0f4ee3a11000" },
      archive: { id: archive.id, email: archive.email, clientId: archive.clientId ?? "f4ee3a11-0000-4000-8000-0f4ee3a11000" },
    };
  });
  // 改了令牌会自动检测一次通道，等它结束再造轮换
  const fixtureMs = [fixture.rotated.id, fixture.plain.id, fixture.archive.id];
  await until(async () => (await call("accountList")).filter(a => fixtureMs.includes(a.id)).every(a => !a.probing && a.state === "ok"), "检测结束");
  await call("accountTokenRefresh", fixture.rotated.id);
  const guid = "11111111-2222-3333-4444-555555555555";
  const text = [
    "run-new-1@example.com----SECRET-new-1----备用",
    "run-new-2@example.com----SECRET-new-2",
    "run-ms@example.org----SECRET-ms----" + guid + "----SECRET-token-ms----微软备注",
    fixture.same.email + "----fixture-imap-same",
    fixture.changed.email + "----SECRET-imap-new",
    fixture.rotated.email + "--------" + fixture.rotated.clientId + "----fixture-token-before-rotation",
    fixture.conflict.email + "----SECRET-p----" + guid + "----SECRET-token-conflict",
    "RUN-NEW-1@example.com,SECRET-dup",
    "run-unmatched@nowhere.test----SECRET-u",
    fixture.plain.email + "----fixture-ms-pass----" + fixture.plain.clientId + "----SECRET-token-plain-new",
    // 只有存档密码不同：更新后状态不变、不重新测试
    fixture.archive.email + "----SECRET-archive-new----" + fixture.archive.clientId + "----fixture-token-archive",
  ].join("\n");

  at("预检逐行给出状态");
  await p.locator("[data-add-account-entry]").click();
  await dialog.waitFor();
  await dialog.getByRole("tab", { name: "批量导入" }).click();
  await textarea.fill(text);
  const expected = "1:new 2:new 3:new 4:same 5:changed 6:rotated 7:conflict 8:duplicate 9:unmatched 10:changed 11:changed";
  await until(async () => await statuses() === expected, "预检状态：" + expected);
  for (const n of [4, 5, 6, 7, 8, 9, 10, 11]) assert(await box(n).isDisabled(), "「跳过」时第 " + n + " 行不能勾");
  for (const n of [1, 2, 3]) assert(await box(n).isChecked(), "新账号第 " + n + " 行默认勾上");
  assert((await row(5).innerText()).includes("保持原邮局"), "已存在的账号保持原邮局");
  assert((await row(3).innerText()).includes("微软授权"), "微软账号的目标写微软授权");
  assert((await row(8).innerText()).includes("和第 1 行的邮箱重复"), "重复的行说明和第几行重复");
  assert((await row(9).innerText()).includes("nowhere.test"), "找不到邮局的行写明域名");
  assert((await row(10).innerText()).includes("和文件里不同的有：令牌"), "凭据有变化的行写明哪一项不同：" + await row(10).innerText());
  assert((await row(11).innerText()).includes("存档"), "只有存档密码不同的行说明不用重新测试：" + await row(11).innerText());
  await runButton.filter({ hasText: "导入 3 个" }).waitFor();
  await noSecret("预检");

  at("统计条各类加起来等于总行数");
  const stat = async key => Number((await dialog.locator('[data-import-filter="' + key + '"]').innerText()).replace(/\D+/g, ""));
  const stats = {};
  for (const key of ["all", "new", "updatable", "same", "problem", "duplicate"]) stats[key] = await stat(key);
  assert(JSON.stringify(stats) === JSON.stringify({ all: 11, new: 3, updatable: 4, same: 1, problem: 2, duplicate: 1 }), "统计条：" + JSON.stringify(stats));
  assert(stats.new + stats.updatable + stats.same + stats.problem + stats.duplicate === stats.all, "各类加起来等于总行数");
  await dialog.locator('[data-import-filter="same"]').click();
  await until(async () => await statuses() === "4:same", "按“无需改动”筛选只剩凭据相同的行");
  await dialog.locator('[data-import-filter="same"]').click();
  await until(async () => await statuses() === expected, "再点一下回到全部");

  at("更新密码和令牌（方向键切换）");
  const skipRadio = dialog.getByRole("radio", { name: "跳过" });
  const updateRadio = dialog.getByRole("radio", { name: "更新密码和令牌" });
  await skipRadio.focus();
  await p.keyboard.press("ArrowRight");
  await until(async () => await updateRadio.isChecked() && !await skipRadio.isChecked(), "方向键切到「更新密码和令牌」");
  assert(await p.evaluate(() => document.activeElement?.getAttribute("type") === "radio" && document.activeElement.checked), "焦点跟着移到选中的一项");
  await until(async () => await box(5).isEnabled() && await box(5).isChecked() && await box(10).isChecked() && await box(11).isChecked(), "凭据有变化的行自动勾上");
  assert(await box(6).isEnabled() && !await box(6).isChecked(), "令牌已轮换的行能勾，但默认不勾");
  assert(await box(4).isDisabled() && await box(7).isDisabled(), "凭据相同、类型不同的行不能勾");
  await runButton.filter({ hasText: "导入 3 个，更新 3 个" }).waitFor();
  const footer = await dialog.innerText();
  assert(footer.includes("分组、邮局、备注不变") && footer.includes("client_id"), "说明会更新哪几项：" + footer);

  at("取消勾选一个新行");
  await box(2).uncheck();
  await runButton.filter({ hasText: "导入 2 个，更新 3 个" }).waitFor();

  at("就地新建分组");
  const groupSelect = dialog.getByRole("combobox", { name: "导入到分组" });
  const groupName = dialog.getByLabel("新分组名称");
  await groupSelect.click();
  await p.getByRole("option", { name: "新建分组…" }).click();
  await until(() => p.evaluate(() => document.activeElement?.getAttribute("aria-label") === "新分组名称"), "选了“新建分组…”后焦点在名称输入框里");
  await p.keyboard.type("临时");
  assert(await groupName.inputValue() === "临时", "直接打字就进名称输入框");
  await p.keyboard.press("Escape");
  await groupName.waitFor({ state: "hidden" });
  // 对话框关闭有动画，等一会儿再看
  await p.waitForTimeout(400);
  assert(await dialog.isVisible(), "Esc 只收起就地新建的表单，对话框还在");
  await until(() => p.evaluate(() => document.activeElement?.getAttribute("aria-label") === "导入到分组"), "收起后焦点回到分组选择框");
  await groupSelect.click();
  await p.getByRole("option", { name: "新建分组…" }).click();
  await groupName.fill("采购组");
  await dialog.getByRole("button", { name: "创建", exact: true }).click();
  await dialog.getByRole("alert").filter({ hasText: "已经有一个叫“采购组”的分组" }).waitFor();
  await groupName.fill("导入测试组");
  await dialog.getByRole("button", { name: "创建", exact: true }).click();
  await groupName.waitFor({ state: "hidden" });
  await until(async () => (await groupSelect.innerText()).includes("导入测试组"), "新建的分组自动选中");
  const group = (await call("groupList")).find(g => g.name === "导入测试组");
  assert(group, "分组已建好");

  at("指定邮局");
  const serverSelect = dialog.getByRole("combobox", { name: "邮局" });
  await serverSelect.click();
  assert(await p.getByRole("option", { name: /Hotmail/ }).count() === 0, "微软收信端点不列为可选邮局");
  await p.getByRole("option", { name: "公司邮局" }).click();
  await until(async () => (await statuses()).includes("9:new"), "指定邮局后找不到邮局的行可以导入");
  assert((await row(9).innerText()).includes("公司邮局") && (await row(1).innerText()).includes("公司邮局"), "目标邮局一列显示公司邮局");
  assert(await box(9).isChecked(), "变成新账号的行默认勾上");
  await runButton.filter({ hasText: "导入 3 个，更新 3 个" }).waitFor();

  at("不测试连接，导入");
  await dialog.getByRole("checkbox", { name: "导入后立即测试连接" }).uncheck();
  assert((await dialog.innerText()).includes("程序下次启动也会自动补测"), "说明没测试的账号会怎样");
  await runButton.click();
  const title = dialog.locator("[data-import-result-title]");
  await until(async () => (await title.count()) > 0 && (await title.innerText()).includes("没有测试连接"), "结果页写着没有测试连接");
  const summary = await dialog.locator("[data-import-summary]").innerText();
  for (const part of ["已导入 3 个、更新 3 个", "其中 1 个微软账号只换了存档密码", "跳过已存在的 2 个", "其中凭据相同 1 个", "未勾选 2 个"]) {
    assert(summary.includes(part), "结果摘要里应有“" + part + "”：" + summary);
  }
  await noSecret("结果页");

  at("核对写进库里的内容");
  const after = await call("accountList");
  const byEmail = email => after.find(a => a.email.toLowerCase() === email.toLowerCase());
  const n1 = byEmail("run-new-1@example.com");
  const ms = byEmail("run-ms@example.org");
  const unmatched = byEmail("run-unmatched@nowhere.test");
  const office = (await call("serverList")).find(s => s.name === "公司邮局");
  assert(n1 && n1.groupId === group.id && n1.serverId === office.id && n1.note === "备用" && n1.state === "new", "新账号的分组、邮局、备注、状态：" + JSON.stringify(n1));
  assert(ms && ms.provider === "microsoft" && ms.groupId === group.id && ms.note === "微软备注" && ms.clientId === guid, "微软新账号：" + JSON.stringify(ms));
  assert(unmatched && unmatched.serverId === office.id, "指定邮局后原来找不到邮局的行也导入了");
  assert(!byEmail("run-new-2@example.com"), "没勾选的行不导入");
  const secret = async id => p.evaluate(async id => {
    const { api } = await import("/src/ipc/index.ts");
    const s = await api.accountSecrets(id);
    return { password: s.password, token: s.refreshToken };
  }, id);
  assert((await secret(fixture.changed.id)).password === "SECRET-imap-new", "凭据有变化的已有账号更新了密码");
  assert((await secret(fixture.same.id)).password === "fixture-imap-same", "凭据相同的账号没动");
  assert((await secret(fixture.plain.id)).token === "SECRET-token-plain-new", "微软账号更新了令牌");
  assert((await secret(fixture.plain.id)).password === "fixture-ms-pass", "微软账号的密码相同，保持原样");
  assert((await secret(fixture.rotated.id)).token !== "fixture-token-before-rotation", "没勾选的轮换行不用旧令牌覆盖");
  const changed = after.find(a => a.id === fixture.changed.id);
  const conflict = after.find(a => a.id === fixture.conflict.id);
  assert(changed.state === "new", "更新过凭据的账号标为未检测");
  assert((await secret(fixture.archive.id)).password === "SECRET-archive-new", "微软账号的存档密码更新了");
  assert(after.find(a => a.id === fixture.archive.id).state === "ok", "只换了存档密码的微软账号状态不变");
  assert(conflict.provider === "imap", "类型不同的账号不被覆盖");

  at("现在测试");
  await dialog.getByRole("button", { name: "现在测试" }).click();
  const list = dialog.locator("[data-import-results]");
  await list.waitFor();
  await until(async () => (await title.innerText()).includes("检测完成"), "检测完成", 20000);
  const done = await list.locator("[data-import-result=ok]").count();
  assert(done === 5 && (await dialog.locator("[data-import-ok]").innerText()) === "5", "成功数等于写入的账号数：" + done);
  results.probed = done;

  at("再导入一批，默认测试连接");
  await dialog.getByRole("button", { name: "继续导入" }).click();
  await textarea.waitFor();
  const probe = dialog.getByRole("checkbox", { name: "导入后立即测试连接" });
  await probe.check();
  await dialog.getByRole("radio", { name: "跳过" }).click();
  await textarea.fill("run-again@example.com----SECRET-again\n" + fixture.changed.email + "----SECRET-imap-newer");
  await until(async () => await statuses() === "1:new 2:changed", "第二批的预检");
  assert(await box(2).isDisabled(), "改回跳过后已存在的行不能勾");
  await runButton.filter({ hasText: "导入 1 个" }).click();
  await dialog.locator("[data-import-results]").waitFor();
  await until(async () => (await title.innerText()).includes("检测完成"), "第二批检测完成", 20000);
  assert((await dialog.locator("[data-import-summary]").innerText()).includes("已导入 1 个、更新 0 个"), "第二批的摘要");
  assert((await secret(fixture.changed.id)).password === "SECRET-imap-new", "选择跳过时不更新已有账号");
  const again = (await call("accountList")).find(a => a.email === "run-again@example.com");
  assert(again && again.groupId === group.id && again.serverId === office.id, "导入选项留在这次会话里");
  await noSecret("第二批");

  return { ok: true, ...results };
  } catch (error) {
    throw Error("【" + stage + "】" + (error && error.message ? error.message : error));
  }
}
