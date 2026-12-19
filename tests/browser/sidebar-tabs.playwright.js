// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号。
// 覆盖侧栏状态页签在任何宽度都不挤成省略号：页签不按固定的宽度门槛收紧，而是按实际放不放得下一档档收
// （开关的数字 → 圆点 → 页签内边距 → 文字和数字的间距 → 「全部」的数字），全收紧了还放不下，「未用」开关才换到下一行。
// 侧栏从 240 到 420 逐像素拖一遍，每次等宽度真的到位、页签定好档再量：每个页签和里面的字 scrollWidth 不大于 clientWidth，
// 也不越出筛选条和侧栏。需求点名的两种组合全程一行：异常 10 个以上、没有已用邮箱（没有开关）；总数四位、异常两位、开关开着。
// 数更多时（异常三位；四个数都上四位）也不挤，开关只在所有收紧都用完以后才换行。「全部」的数字不显示时读屏名称和悬停提示里有；
// 宽侧栏、计数少时一档都不收（圆点、开关上的数字都在）。
// 脚本会自己带上地址参数刷新页面：?count=100&used=0、?count=1200&problems=40、?count=1200、?count=9999（都带 fail=0）
// 启动 pnpm dev 后，在项目根目录运行：
//   npx --package @playwright/cli playwright-cli -s=sidebar-tabs open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=sidebar-tabs run-code --filename=tests/browser/sidebar-tabs.playwright.js
//   npx --package @playwright/cli playwright-cli -s=sidebar-tabs close
async (p) => {
  const assert = (ok, message) => { if (!ok) throw Error(message); };
  const guard = async () => {
    assert(["localhost", "127.0.0.1"].includes(new URL(p.url()).hostname), "仅限本地开发预览");
    await p.getByText("预览模式：", { exact: false }).waitFor();
    assert(await p.evaluate(() => !("__TAURI_INTERNALS__" in window)), "禁止在真实桌面邮箱运行");
  };
  const origin = new URL(p.url()).origin;
  const until = async (check, what, timeout = 15000) => {
    for (const end = Date.now() + timeout; ;) {
      const value = await check();
      if (value) return value;
      assert(Date.now() < end, "等待超时：" + what);
      await p.waitForTimeout(100);
    }
  };
  const MAX = 5;
  const load = async query => {
    await p.goto(origin + "/" + query);
    await p.evaluate(() => localStorage.setItem("freemail.layout", JSON.stringify({ state: { sidebarWidth: 312, listWidth: 352, collapsedGroups: [] }, version: 1 })));
    await p.reload();
    await guard();
    await p.locator("[role=tablist] [role=tab]").first().waitFor();
  };
  /** 四个页签上的数：读的是数字那一格（「全部」的数字藏起来时这里照样读得到） */
  const counts = () => p.locator("[role=tablist] [role=tab]").evaluateAll(els => Object.fromEntries(els.map(el => [el.querySelector("[data-tab-label]").textContent, Number(el.lastElementChild.textContent)])));
  /**
   * 在页面里把侧栏从 from 拖到 to（逐像素），每个宽度等侧栏真的到了、筛选条按这个宽度定好档（data-fit-width 等于实际宽度）再量。
   * 返回每个宽度的档位、换没换行、被挤的字和越界的
   */
  const sweep = (from = 240, to = 420) => p.evaluate(async ([from, to]) => {
    const url = performance.getEntriesByType("resource").map(e => e.name).find(n => /\/src\/stores\/ui\.ts(\?|$)/.test(n)) ?? "/src/stores/ui.ts";
    const { useUi } = await import(url);
    const frame = () => new Promise(r => requestAnimationFrame(r));
    const out = [];
    for (let width = from; width <= to; width += 1) {
      useUi.getState().setSidebarWidth(width);
      let settled = false;
      for (let i = 0; i < 60 && !settled; i += 1) {
        await frame();
        const side = document.querySelector("[data-shortcut-area=sidebar]");
        const bar = document.querySelector("[data-density]");
        settled = Math.round(side.getBoundingClientRect().width) === width && bar.dataset.fitWidth === String(bar.clientWidth);
      }
      const list = document.querySelector("[role=tablist]");
      const bar = list.parentElement;
      const edge = Math.min(bar.getBoundingClientRect().right, document.querySelector("[data-shortcut-area=sidebar]").getBoundingClientRect().right);
      const els = [...bar.querySelectorAll("[role=tab], [role=tab] span, [data-unused-filter], [data-unused-filter] span")].filter(el => el.getClientRects().length);
      const toggle = bar.querySelector("[data-unused-filter]");
      out.push({
        width, settled, density: Number(bar.dataset.density),
        squeezed: els.filter(el => el.scrollWidth > el.clientWidth).map(el => el.textContent),
        outside: els.filter(el => el.getBoundingClientRect().right > edge + 0.5).map(el => el.textContent),
        wrapped: !!toggle && toggle.getBoundingClientRect().top >= list.getBoundingClientRect().bottom - 1,
        allShown: !!list.firstElementChild.lastElementChild.getClientRects().length,
      });
    }
    useUi.getState().setSidebarWidth(312);
    return out;
  }, [from, to]);
  /** 每个宽度都要定好档、不挤、不越界；oneLine 为真时还要一行；换行只能发生在收到最紧一档以后。返回换了行的宽度 */
  const check = (what, rows, oneLine) => {
    for (const r of rows) {
      assert(r.settled, what + "：侧栏 " + r.width + " 宽时没等到定档");
      assert(r.squeezed.length === 0, what + "：侧栏 " + r.width + " 宽时这些字被挤成了省略号：" + r.squeezed.join("、"));
      assert(r.outside.length === 0, what + "：侧栏 " + r.width + " 宽时这些越出了边界：" + r.outside.join("、"));
      assert(!r.wrapped || r.density === MAX, what + "：侧栏 " + r.width + " 宽时还没收到最紧（第 " + r.density + " 档）就换了行");
      assert(r.allShown === r.density < MAX, what + "：侧栏 " + r.width + " 宽时「全部」的数字只在最紧一档才不显示");
    }
    const wrapped = rows.filter(r => r.wrapped).map(r => r.width);
    assert(!oneLine || wrapped.length === 0, what + "：开关换到了下一行：" + wrapped.join("、"));
    return wrapped;
  };
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("计数少、侧栏宽：一档都不收");
  await load("?count=42&fail=0");
  let rows = await sweep(420, 420);
  assert(rows[0].density === 0 && await p.locator("[role=tablist] [role=tab] .rounded-full:not(.hidden)").count() === 3, "420 宽时圆点都在、不收：" + JSON.stringify(rows[0]));

  at("异常 10 个以上、没有已用邮箱：没有「未用」开关，240 到 420 全程一行不挤");
  await load("?count=100&fail=0&used=0");
  assert(await p.locator("[data-unused-filter]").count() === 0, "没有已用的邮箱时没有「未用」开关");
  let c = await counts();
  assert(c["异常"] >= 10 && c["可用"] >= 10 && c["待检测"] >= 10, "三个数都是两位：" + JSON.stringify(c));
  rows = await sweep();
  check("没有开关", rows, true);
  results.none = rows.find(r => r.width === 240).density;

  at("总数四位、异常两位、「未用」开关开着：240 到 420 全程一行不挤");
  await load("?count=1200&fail=0&problems=40");
  const toggle = p.locator("[data-unused-filter]");
  await toggle.click();
  await until(async () => await toggle.getAttribute("aria-pressed") === "true", "开关打开");
  await until(async () => (await counts())["全部"] < 1200, "页签只数未用的");
  c = await counts();
  assert(c["全部"] >= 1000 && c["异常"] >= 10 && c["异常"] < 100, "总数四位、异常两位：" + JSON.stringify(c));
  rows = await sweep();
  check("总数四位、开关开着", rows, true);
  results.four = rows.find(r => r.width === 240).density;
  // 收到最紧时「全部」的数字不显示，读屏名称和悬停提示里有
  const allTab = p.locator("[role=tablist] [role=tab]").first();
  assert(await allTab.getAttribute("aria-label") === "全部 " + c["全部"] + " 个" && await allTab.getAttribute("title") === "全部 " + c["全部"] + " 个", "读屏名称和悬停提示里有总数");
  rows = await sweep(240, 240);
  assert(rows[0].density === MAX && !rows[0].allShown, "240 宽时收到最紧、「全部」后面不显示数字：" + JSON.stringify(rows[0]));

  at("数更多时也不挤：异常三位；四个数都上四位（开关只在全收紧以后才换行）");
  await load("?count=1200&fail=0");
  await toggle.click();
  await until(async () => (await counts())["全部"] < 1200, "页签只数未用的");
  c = await counts();
  assert(c["异常"] >= 100, "异常三位：" + JSON.stringify(c));
  results.wrap3 = check("异常三位", await sweep(), false);
  await load("?count=9999&fail=0");
  await toggle.click();
  await until(async () => (await counts())["全部"] < 9999, "页签只数未用的");
  c = await counts();
  assert(Object.values(c).every(n => n >= 1000), "四个数都是四位：" + JSON.stringify(c));
  results.wrap4 = check("四个数都是四位", await sweep(), false);
  results.wrap4 = results.wrap4.length ? results.wrap4[0] + "-" + results.wrap4.at(-1) + "（" + results.wrap4.length + " 个宽度）" : "无";

  await p.goto(origin + "/?count=42&fail=0");
  return JSON.stringify(results);
  } catch (error) {
    throw Error("[" + stage + "] " + error.message);
  }
}
