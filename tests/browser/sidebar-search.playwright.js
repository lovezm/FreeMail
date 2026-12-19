// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号。
// 覆盖侧栏搜索认得别名和分组名：占位文字（读屏名称一直是完整的，侧栏拖窄时换成放得下的短句；网页视图给不出字体简写时照样量得准）；
// 名下登记的地址按子串找到，行尾标「别名」，鼠标停留看完整原因、悬停提示里也写着，标记不改变行高；地址直接对上的不标；
// 输入完整地址时加号地址、整域登记找到收信邮箱（标「加号」「整域」）；只写了一半的加号地址不猜；
// 分组名（至少两个字）按子串找到整组，组头标「组名」、行里不标，「未分组」也认，单字不按组名列出整组；
// 输入组名以后按 N 只在列出的组里取号；只因别名列出的邮箱按 N 不会被取走；侧栏 240 宽时标记不挤、不出界；清掉搜索后标记消失。
// 每一步都先清掉搜索、等列表回到全部，再输入、等列出的正好是按规则算出来的那些（或者等「没有符合条件的账号」出现），不靠固定的等待。
// 地址参数（脚本会自己带上刷新页面）：?count=42&fail=0
// 启动 pnpm dev 后，在项目根目录运行：
//   npx --package @playwright/cli playwright-cli -s=sidebar-search open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=sidebar-search run-code --filename=tests/browser/sidebar-search.playwright.js
//   npx --package @playwright/cli playwright-cli -s=sidebar-search close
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
  const ui = (method, ...args) => p.evaluate(async ([method, args]) => {
    const url = performance.getEntriesByType("resource").map(e => e.name).find(n => /\/src\/stores\/ui\.ts(\?|$)/.test(n)) ?? "/src/stores/ui.ts";
    const { useUi } = await import(url);
    if (method) useUi.getState()[method](...args);
  }, [method ?? null, args]);
  // 反复查到条件成立为止。waitForFunction 不等异步的判断函数出结果，所以自己轮询
  const until = async (check, what, timeout = 15000) => {
    for (const end = Date.now() + timeout; ;) {
      const value = await check();
      if (value) return value;
      assert(Date.now() < end, "等待超时：" + what);
      await p.waitForTimeout(100);
    }
  };
  const LABEL = "搜索邮箱、别名、备注、分组或服务器";
  const search = p.getByRole("textbox", { name: LABEL, exact: true });
  const noMatch = p.getByText("没有符合条件的账号", { exact: true });
  const row = id => p.locator('[role=option][data-account-id="' + id + '"]');
  const listed = () => p.locator("[role=option][data-account-id]").evaluateAll(els => els.map(el => Number(el.dataset.accountId)).sort((a, b) => a - b));
  const sameSet = (a, b) => a.length === b.length && b.every(x => a.includes(x));
  const headers = () => p.locator("button[data-group-header]").evaluateAll(els => els.map(el => ({
    name: el.querySelector("span.truncate")?.textContent, hit: el.querySelector("[data-search-hit]")?.getAttribute("aria-label") ?? null,
  })));
  const toBody = () => p.evaluate(() => { if (document.activeElement instanceof HTMLElement) document.activeElement.blur(); });
  /** 侧栏宽度改了以后等它真的到了这个宽度，再等两帧让量宽度的回调跑完 */
  const setWidth = async width => {
    await ui("setSidebarWidth", width);
    await until(() => p.evaluate(w => Math.round(document.querySelector("[data-shortcut-area=sidebar]").getBoundingClientRect().width) === w, width), "侧栏到 " + width + " 宽");
    await p.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))));
  };
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("准备：默认栏宽、不折叠分组，剪贴板换成桩");
  await p.goto(origin + "/?count=42&fail=0");
  await p.evaluate(() => localStorage.setItem("freemail.layout", JSON.stringify({ state: { sidebarWidth: 312, listWidth: 352, collapsedGroups: [] }, version: 1 })));
  await p.reload();
  await guard();
  await p.locator("[role=option][data-account-id]").first().waitFor();
  await p.evaluate(() => {
    window.__copied = [];
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (text) => { window.__copied.push(text); } } });
  });
  const accounts = await call("accountList");
  const groups = await call("groupList");
  const bucket = a => (groups.some(g => g.id === a.groupId) ? a.groupId : null);
  const receiveFailed = a => a.lastReceiveError !== null && (a.lastProbeAt === null || (a.lastReceiveAt ?? 0) > a.lastProbeAt);
  const takeable = a => a.usedAt === null && !a.probing && a.state === "ok" && !receiveFailed(a);
  // A 登记一个转发地址（A 本身能取：只因别名列出时按 N 不取它，靠的是规则而不是它本来就取不了），B 整域登记一个域名
  const A = accounts.find(a => takeable(a) && !a.note && a.provider === "microsoft");
  const B = accounts.find(a => a.state === "ok" && a.id !== A.id && bucket(a) !== bucket(A));
  assert(A && B, "模拟种子里要有两个邮箱");
  const aliases = { [A.id]: ["relay.sidebar@forward.example.net"], [B.id]: ["*@catchall-sidebar.example"] };
  /** 按规则算出来该列出的：地址、显示名、备注、服务器、名下别名里有这段文字的，以及组名（至少两个字）里有这段文字的整组 */
  const expected = text => {
    const q = text.trim().toLowerCase();
    const named = [...q].length >= 2 ? new Set([...groups.filter(g => g.name.toLowerCase().includes(q)).map(g => g.id), ...("未分组".includes(q) ? [null] : [])]) : new Set();
    return accounts.filter(a => [a.email, a.displayName, a.note, a.serverName, a.imapHost, ...(aliases[a.id] ?? [])].some(v => v?.toLowerCase().includes(q))
      || named.has(bucket(a))).map(a => a.id);
  };
  /** 先清掉搜索、等列表回到全部，再输入，等列出的正好是 ids；ids 为空时等「没有符合条件的账号」出现 */
  const searchFor = async (text, ids) => {
    await search.fill("");
    await until(async () => (await listed()).length > Math.max(ids.length, 1), "清掉搜索后列表回到全部");
    await search.fill(text);
    if (ids.length === 0) await noMatch.waitFor();
    else await until(async () => sameSet(await listed(), ids), "「" + text + "」列出 " + ids.join("、") + "，实际 " + (await listed()).join("、"));
  };

  at("占位文字：读屏名称完整，侧栏拖窄时换成放得下的短句");
  const placeholder = () => p.evaluate(label => {
    const input = document.querySelector('input[aria-label="' + label + '"]');
    const style = getComputedStyle(input);
    const ctx = document.createElement("canvas").getContext("2d");
    ctx.font = style.font;
    const room = input.getBoundingClientRect().width - parseFloat(style.borderLeftWidth) - parseFloat(style.borderRightWidth)
      - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
    return { text: input.placeholder, fits: ctx.measureText(input.placeholder).width <= room };
  }, LABEL);
  let shown = await placeholder();
  assert(shown.text === LABEL && shown.fits, "默认栏宽放得下完整的占位文字：" + JSON.stringify(shown));
  await setWidth(240);
  await until(async () => (await placeholder()).text !== LABEL, "侧栏 240 宽时换成短句");
  shown = await placeholder();
  assert(shown.text === "搜索邮箱、别名、备注等" && shown.fits, "短句放得下：" + JSON.stringify(shown));
  assert(await search.getAttribute("aria-label") === LABEL, "读屏名称不变");
  await setWidth(312);
  await until(async () => (await placeholder()).text === LABEL, "拖宽以后换回完整的");
  // 有的网页视图（macOS 的 WKWebView）计算样式里的 font 简写从一开始就是空串：带着这个情形重新打开页面，照样按真实字号量，
  // 280 宽时完整的放不下。只在本页的会话存储里打了记号时才换掉 getComputedStyle，别的脚本不受影响
  await p.addInitScript(() => {
    if (sessionStorage.getItem("freemail-test-empty-font") !== "1") return;
    const real = window.getComputedStyle.bind(window);
    window.getComputedStyle = (el, pseudo) => new Proxy(real(el, pseudo), {
      get(target, key) {
        if (key === "font") return "";
        const value = Reflect.get(target, key);
        return typeof value === "function" ? value.bind(target) : value;
      },
    });
  });
  await p.evaluate(() => sessionStorage.setItem("freemail-test-empty-font", "1"));
  try {
    await p.reload();
    await guard();
    await search.waitFor();
    assert(await p.evaluate(() => getComputedStyle(document.body).font === ""), "字体简写确实是空串");
    await until(async () => (await placeholder()).text === LABEL, "字体简写是空串时默认栏宽仍放得下完整的");
    await setWidth(280);
    await until(async () => (await placeholder()).text !== LABEL, "字体简写是空串时 280 宽换成短句");
  } finally {
    await p.evaluate(() => sessionStorage.removeItem("freemail-test-empty-font"));
  }
  await p.reload();
  await guard();
  await p.locator("[role=option][data-account-id]").first().waitFor();
  await setWidth(312);
  await until(async () => (await placeholder()).text === LABEL, "回到正常页面、默认宽度时是完整的");

  at("别名按子串找到：行尾标「别名」，行高不变，鼠标停留看完整原因");
  // 占位文字那一步刷新过页面，模拟数据只在内存里：到这里再登记别名，剪贴板也重新换成桩
  await p.evaluate(() => {
    window.__copied = [];
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (text) => { window.__copied.push(text); } } });
  });
  await call("aliasSave", { address: "relay.sidebar@forward.example.net", accountId: A.id, kind: "other", note: "侧栏搜索验收" }, false);
  await call("aliasSave", { address: "*@catchall-sidebar.example", accountId: B.id, kind: "domain", note: null }, false);
  await p.evaluate(async () => {
    const { queryClient } = await import("/src/lib/queryClient.ts");
    await queryClient.invalidateQueries({ queryKey: ["aliases"] });
  });

  const plainHeight = await row(A.id).evaluate(el => el.getBoundingClientRect().height);
  assert(sameSet(expected("relay.SIDEBAR"), [A.id]), "按规则只有 A");
  await searchFor("relay.SIDEBAR", [A.id]);
  const tag = row(A.id).locator("[data-search-hit]");
  assert(await tag.getAttribute("data-search-hit") === "alias" && (await tag.innerText()).trim() === "别名", "标记写「别名」");
  assert(await tag.getAttribute("aria-label") === "别名 relay.sidebar@forward.example.net" && await tag.getAttribute("title") === "别名 relay.sidebar@forward.example.net",
    "完整原因写在读屏名称和悬停提示里");
  const box = await row(A.id).evaluate(el => {
    const t = el.querySelector("[data-search-hit]").getBoundingClientRect();
    const r = el.getBoundingClientRect();
    return { height: r.height, inside: t.top >= r.top && t.bottom <= r.bottom };
  });
  assert(box.height === plainHeight && box.inside, "加了标记行高不变、标记在行内：" + JSON.stringify(box) + " / " + plainHeight);
  await row(A.id).hover();
  const tip = p.locator("[data-account-tooltip]");
  await tip.waitFor();
  assert((await tip.locator("[data-search-hit-note]").innerText()).includes("relay.sidebar@forward.example.net"), "悬停提示里写着找到它的别名");
  const size = p.viewportSize() ?? { width: 1280, height: 800 };
  await p.mouse.move(size.width - 8, size.height - 8, { steps: 4 });
  await tip.waitFor({ state: "hidden" });

  at("只因别名列出的邮箱，按 N 不会被取走");
  await ui("showAllInboxes");
  await searchFor("relay.sidebar", [A.id]);
  let before = await call("accountList");
  await toBody();
  await p.keyboard.press("n");
  const note = p.locator("[data-sonner-toast]:not([data-removed=true])", { hasText: "没有邮箱" });
  await note.waitFor();
  assert((await note.innerText()).includes("只靠别名、加号地址或整域登记找到的不取"), "说明里写着只靠别名找到的不取");
  assert((await call("accountList")).every(a => a.usedAt === before.find(b => b.id === a.id).usedAt), "没有邮箱被标为已用");
  assert((await p.evaluate(() => window.__copied)).length === 0, "没有复制任何地址");

  at("地址直接对上的不标");
  const local = A.email.slice(0, A.email.lastIndexOf("@"));
  const domain = A.email.slice(A.email.lastIndexOf("@") + 1);
  const direct = expected(local);
  assert(direct.includes(A.id), "按规则 A 直接对上");
  await searchFor(local, direct);
  assert(await row(A.id).locator("[data-search-hit]").count() === 0, "地址直接对上的不标原因");

  at("完整地址：加号地址、整域登记找到收信邮箱");
  await searchFor(local + "+news@" + domain, [A.id]);
  assert(await row(A.id).locator("[data-search-hit=plus]").innerText() === "加号", "标「加号」");
  assert((await row(A.id).locator("[data-search-hit]").getAttribute("title")).includes(local + "+news@" + domain), "完整原因里有输入的地址");
  await searchFor("relay.sidebar+shop@forward.example.net", [A.id]);
  await searchFor("Anyone@CatchAll-Sidebar.example", [B.id]);
  const domainTag = row(B.id).locator("[data-search-hit]");
  assert(await domainTag.innerText() === "整域" && (await domainTag.getAttribute("title")).includes("*@catchall-sidebar.example"), "标「整域」，原因里写着登记的域名");
  await searchFor("catchall-sidebar", [B.id]);
  assert((await row(B.id).locator("[data-search-hit]").getAttribute("aria-label")) === "整域登记 *@catchall-sidebar.example", "子串对上整域登记时也标「整域」");

  at("只写了一半的加号地址不猜");
  for (const half of [local + "+", local + "+news", local + "+news@", local + "+news@" + domain.slice(0, 4)]) {
    assert(expected(half).length === 0, "按规则谁都对不上：" + half);
    await searchFor(half, []);
    assert(!(await listed()).includes(A.id), "不列出 A：" + half);
  }

  at("分组名：至少两个字，整组列出，组头标「组名」，行里不标；「未分组」也认");
  const group = groups.find(g => accounts.some(a => a.groupId === g.id));
  const members = accounts.filter(a => bucket(a) === group.id).map(a => a.id);
  const prefix = group.name.slice(0, 2);
  assert(sameSet(expected(prefix), members), "按规则列出的就是这个组");
  await searchFor(prefix, members);
  let heads = await headers();
  assert(heads.length === 1 && heads[0].name === group.name && heads[0].hit === "分组名里有这段文字，整组都列出", "组头标出来：" + JSON.stringify(heads));
  assert(await p.locator("[role=option] [data-search-hit]").count() === 0, "行里不再标");
  const loose = accounts.filter(a => bucket(a) === null).map(a => a.id);
  assert(loose.length > 0 && sameSet(expected("未分组"), loose), "模拟种子里要有未分组的邮箱");
  await searchFor("未分组", loose);
  heads = await headers();
  assert(heads.length === 1 && heads[0].name === "未分组" && heads[0].hit !== null, "「未分组」的组头标出来");
  // 单字不按组名列出整组
  for (const single of ["未", group.name.slice(0, 1)]) {
    const ids = expected(single);
    assert(!sameSet(ids, loose) && !sameSet(ids, members), "按规则单字不列整组：" + single);
    await searchFor(single, ids);
    assert(await p.locator("[data-search-hit=group]").count() === 0, "单字「" + single + "」时组头没有「组名」标记");
  }

  at("输入组名以后按 N 只在列出的组里取号");
  // 挑一个不含「全部邮箱里第一个能取的号」的分组：不看搜索条件取号的话会取到组外去
  const ordered = list => [...groups.map(g => list.filter(a => a.groupId === g.id)).flat(), ...list.filter(a => bucket(a) === null)];
  before = await call("accountList");
  const firstOverall = ordered(before).find(takeable);
  const pickGroup = groups.find(g => g.id !== bucket(firstOverall) && before.some(a => bucket(a) === g.id && takeable(a)));
  assert(firstOverall && pickGroup, "模拟种子里要有两个分组都有能取的号");
  const pickIds = expected(pickGroup.name);
  const want = ordered(before).find(a => pickIds.includes(a.id) && takeable(a));
  assert(bucket(want) === pickGroup.id, "按规则列出的第一个能取的号在这个组里");
  await ui("showAllInboxes");
  await searchFor(pickGroup.name, pickIds);
  await toBody();
  await p.keyboard.press("n");
  const taken = await until(async () => {
    const now = await call("accountList");
    return now.find(a => a.usedAt !== null && before.find(b => b.id === a.id).usedAt === null);
  }, "取到一个号");
  assert(taken.id === want.id, "取到的是这个组里第一个能取的号：" + taken.email + " / " + want.email);
  assert((await p.evaluate(() => window.__copied)).at(-1) === taken.email, "复制的是它");
  await call("accountSetUsed", [taken.id], false);

  at("侧栏 240 宽：标记不挤、不出界");
  await searchFor("relay.sidebar", [A.id]);
  await setWidth(240);
  const narrow = await row(A.id).evaluate(el => {
    const t = el.querySelector("[data-search-hit]");
    const side = document.querySelector("[data-shortcut-area=sidebar]").getBoundingClientRect();
    return { squeezed: t.scrollWidth > t.clientWidth, inside: t.getBoundingClientRect().right <= side.right && el.getBoundingClientRect().right <= side.right };
  });
  assert(!narrow.squeezed && narrow.inside, "侧栏 240 宽时标记不挤、不出界：" + JSON.stringify(narrow));
  await setWidth(312);

  at("清掉搜索：标记都不见");
  await p.getByRole("button", { name: "清空搜索", exact: true }).click();
  await until(async () => (await listed()).length > 1, "列表回来");
  assert(await p.locator("[data-search-hit]").count() === 0, "没有搜索时没有标记");

  await call("aliasRemove", "relay.sidebar@forward.example.net");
  await call("aliasRemove", "*@catchall-sidebar.example");
  return "通过：占位文字（含字体简写为空时）、别名子串、只因别名列出的不取号、加号地址、整域登记、只写一半不猜、分组名两个字起和未分组、输入组名后取号、窄侧栏下的标记";
  } catch (error) {
    throw Error("[" + stage + "] " + error.message);
  }
}
