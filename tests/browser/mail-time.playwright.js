// 仅限本机 Vite 模拟数据；此脚本不打开桌面邮箱，也不需要测试账号。
// 覆盖：邮件列表里的时间写法（刚刚、几分钟前、今天的时刻、昨天、日期）、鼠标停留时精确到秒的完整时间和标准 dateTime、
// 时间跟着钟走（几分钟前、比本机晚 5 分钟以内写刚刚、更晚的写绝对时间、第二天写昨天）而列表不重新挂载、
// 共用时钟的三条校准路径（窗口 focus、visibilitychange、30 秒定时检查）、
// 发件人只写名字（bdi 隔开方向，鼠标停留看完整原文，阅读窗格仍是完整发件人）、冒充写法照旧写完整原文、
// 方向控制符去掉以后屏幕上的字序和实际一致、名字全是看不见的字符时写地址。
// 拨钟靠替换页面里的 Date.now；共用时钟换了一分钟才通知，所以先拨到目标前 10 分钟再拨到目标，每一步都发 focus。
// 启动 pnpm dev 后，在项目根目录运行（脚本会自己刷新页面，从空的模拟数据开始）：
//   npx --package @playwright/cli playwright-cli -s=mail-time open http://localhost:1420
//   npx --package @playwright/cli playwright-cli -s=mail-time run-code --filename=tests/browser/mail-time.playwright.js
//   npx --package @playwright/cli playwright-cli -s=mail-time close
async (p) => {
  const assert = (ok, message) => { if (!ok) throw Error(message); };
  const guard = async () => {
    assert(["localhost", "127.0.0.1"].includes(new URL(p.url()).hostname), "仅限本地开发预览");
    await p.getByText("预览模式：", { exact: false }).waitFor();
    assert(await p.evaluate(() => !("__TAURI_INTERNALS__" in window)), "禁止在真实桌面邮箱运行");
  };
  const origin = new URL(p.url()).origin;
  const MINUTE = 60_000;
  // 六种写法：刚刚、N 分钟前、今天的时刻、昨天加时刻、今年的月日、别的年份的完整日期
  const SHAPES = [/^刚刚$/, /^\d+ 分钟前$/, /^\d{2}:\d{2}$/, /^昨天 \d{2}:\d{2}$/, /^\d{1,2}月\d{1,2}日$/, /^\d{4}\/\d{1,2}\/\d{1,2}$/];
  const ABSOLUTE = /^(\d{2}:\d{2}|\d{1,2}月\d{1,2}日|\d{4}\/\d{1,2}\/\d{1,2})$/;
  const expect = (query = null, offset = 0) => p.evaluate(async ([query, offset]) => {
    const { api } = await import("/src/ipc/index.ts");
    return api.mailList({ kind: "all" }, "all", offset, 50, null, query);
  }, [query, offset]);
  // 等列表变成给定的结果：这一页的编号对上
  const shows = async (page, what) => {
    await p.waitForFunction(ids => [...document.querySelectorAll("li[data-mail-row]")].map(li => Number(li.dataset.mailRow)).join() === ids.join(),
      page.items.map(row => row.id), { timeout: 5000 }).catch(() => { throw Error(what + "：列表没有变成预期的样子"); });
  };
  // 反复查到条件成立为止。这里的 waitForFunction 不等异步的判断函数出结果，所以自己轮询
  const until = async (check, what, timeout = 15000) => {
    for (const end = Date.now() + timeout; ;) {
      const value = await check();
      if (value) return value;
      assert(Date.now() < end, "等待超时：" + what);
      await p.waitForTimeout(150);
    }
  };
  // 把页面里的钟拨到某个时刻；event 是拨完以后发的事件：focus、visible（document 上的 visibilitychange）或不发
  const clockAt = (at, event = "focus") => p.evaluate(([at, event]) => {
    window.__realNow ??= Date.now.bind(Date);
    const offset = at - window.__realNow();
    Date.now = () => window.__realNow() + offset;
    if (event === "focus") window.dispatchEvent(new Event("focus"));
    if (event === "visible") document.dispatchEvent(new Event("visibilitychange"));
  }, [at, event]);
  // 先拨到前 10 分钟再拨到目标：保证换了一分钟，共用时钟才会通知
  const setClock = async at => { await clockAt(at - 10 * MINUTE); await clockAt(at); };
  const restoreClock = async () => {
    const real = await p.evaluate(() => (window.__realNow ?? Date.now)());
    await clockAt(real - 10 * MINUTE);
    await p.evaluate(() => { if (window.__realNow) Date.now = window.__realNow; window.dispatchEvent(new Event("focus")); });
  };
  const timeOf = id => p.locator('li[data-mail-row="' + id + '"] time');
  const timeText = id => timeOf(id).innerText();
  const waitText = (id, wanted, what, timeout) => until(async () => {
    const text = await timeText(id);
    return (typeof wanted === "string" ? text === wanted : wanted.test(text)) ? text : null;
  }, what + "：应写成 " + wanted, timeout);
  const kept = async what => assert(await p.locator("[data-mail-list] ul[data-qa-keep]").count() === 1, what + "：列表不应重新挂载");
  const results = {};
  let stage = "准备";
  const at = name => { stage = name; };
  try {

  at("收取全部邮箱");
  await p.goto(origin + "/");
  await guard();
  await p.locator("[data-account-id]").first().waitFor();
  const before = await p.evaluate(async () => (await (await import("/src/ipc/index.ts")).api.receiveStatus())?.id ?? null);
  await p.getByRole("button", { name: "收取邮件", exact: true }).click();
  await p.waitForFunction(async old => {
    const { api } = await import("/src/ipc/index.ts"); const job = await api.receiveStatus();
    return !!job && job.id !== old && !job.running;
  }, before);
  await p.getByText("收信结束", { exact: true }).waitFor();
  const page = await expect();
  await shows(page, "收取之后");
  assert(page.items.length === 50, "第一页应是满的");

  at("写法");
  const shown = await p.evaluate(() => [...document.querySelectorAll("li[data-mail-row]")].map(li => {
    const time = li.querySelector("time");
    return { id: Number(li.dataset.mailRow), text: time.textContent, dateTime: time.getAttribute("datetime"), title: time.getAttribute("title"), cls: time.className };
  }));
  // 用页面里同样的 Intl 写法算出完整时间，和鼠标停留的提示对照
  const fulls = await p.evaluate(stamps => {
    const full = new Intl.DateTimeFormat("zh-CN", { year: "numeric", month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23" });
    return stamps.map(ms => full.format(ms));
  }, page.items.map(row => row.receivedAt));
  page.items.forEach((row, n) => {
    const cell = shown[n];
    assert(cell.id === row.id, "第 " + (n + 1) + " 行不是预期的邮件");
    assert(cell.dateTime === new Date(row.receivedAt).toISOString(), "datetime 应是标准写法：" + cell.dateTime);
    assert(/^\d{4}\/\d{1,2}\/\d{1,2} \d{2}:\d{2}:\d{2}$/.test(cell.title) && cell.title === fulls[n], "鼠标停留时应显示精确到秒的完整时间：" + cell.title);
    assert(SHAPES.some(shape => shape.test(cell.text)), "时间写法不在六种之内：" + cell.text);
    assert(cell.cls === "shrink-0 text-[10.5px] text-faint tabular-nums", "时间的样式不应变：" + cell.cls);
  });
  assert(/^(刚刚|\d+ 分钟前)$/.test(shown[0].text), "最新的一封应写刚刚或几分钟前：" + shown[0].text);
  results.texts = [...new Set(shown.map(cell => cell.text.replace(/\d+/g, "N")))];

  at("时间跟着走");
  const newest = page.items[0];
  await p.locator("[data-mail-list] ul").evaluate(el => { el.dataset.qaKeep = "1"; });
  await setClock(newest.receivedAt + 3.5 * MINUTE);
  await waitText(newest.id, "3 分钟前", "拨到收到后 3 分半");
  await setClock(newest.receivedAt - 3 * MINUTE);
  await waitText(newest.id, "刚刚", "本机钟比邮件时间慢 3 分钟");
  await setClock(newest.receivedAt - 10 * MINUTE);
  const ahead = await waitText(newest.id, ABSOLUTE, "本机钟比邮件时间慢 10 分钟");
  assert(!ahead.includes("-"), "不应写出负数：" + ahead);
  const clock = await p.evaluate(ms => new Intl.DateTimeFormat("zh-CN", { hour: "2-digit", minute: "2-digit", hourCycle: "h23" }).format(ms), newest.receivedAt);
  const nextNoon = await p.evaluate(ms => { const d = new Date(ms); d.setDate(d.getDate() + 1); return d.setHours(12, 0, 0, 0); }, newest.receivedAt);
  await setClock(nextNoon);
  await waitText(newest.id, "昨天 " + clock, "拨到第二天中午");
  // 拨到三天以后：第一页每行都写日期，今年的写月日，别的年份写完整日期
  const later = newest.receivedAt + 3 * 24 * 60 * MINUTE;
  const dates = await p.evaluate(([stamps, now]) => {
    const monthDay = new Intl.DateTimeFormat("zh-CN", { month: "long", day: "numeric" });
    const date = new Intl.DateTimeFormat("zh-CN", { year: "numeric", month: "numeric", day: "numeric" });
    return stamps.map(ms => (new Date(ms).getFullYear() === new Date(now).getFullYear() ? monthDay : date).format(ms));
  }, [page.items.map(row => row.receivedAt), later]);
  await setClock(later);
  await waitText(newest.id, dates[0], "拨到三天以后");
  const cells = await p.locator("li[data-mail-row] time").allInnerTexts();
  assert(cells.join() === dates.join(), "三天以后每行都应写日期：" + cells.slice(0, 3).join("、"));
  await kept("拨钟");
  results.yesterday = "昨天 " + clock;

  at("校准的三条路");
  assert(await p.evaluate(() => document.visibilityState) === "visible", "预览页应是可见的");
  await setClock(newest.receivedAt + 20.5 * MINUTE);
  await waitText(newest.id, "20 分钟前", "窗口 focus 后马上校准");
  // 只换钟、不发事件，再发一次 visibilitychange：马上更新，不等 30 秒的定时检查
  await clockAt(newest.receivedAt + 25.5 * MINUTE, null);
  assert(await timeText(newest.id) === "20 分钟前", "没发事件时不应马上变");
  await clockAt(newest.receivedAt + 25.5 * MINUTE, "visible");
  await waitText(newest.id, "25 分钟前", "窗口重新显示后马上校准", 2000);
  // 什么都不发：最多等 40 秒，30 秒一次的定时检查到点后更新
  await clockAt(newest.receivedAt + 30.5 * MINUTE, null);
  const waited = Date.now();
  await waitText(newest.id, "30 分钟前", "定时检查", 40_000);
  results.timerSeconds = Math.round((Date.now() - waited) / 1000);
  await kept("校准");
  await restoreClock();
  await waitText(newest.id, /^(刚刚|\d+ 分钟前)$/, "拨回真实时间");

  at("发件人");
  const senders = await p.evaluate(() => [...document.querySelectorAll("li[data-mail-row]")].map(li => {
    const cell = li.querySelector("[data-mail-sender]");
    return { id: Number(li.dataset.mailRow), text: cell.textContent, title: cell.getAttribute("title"), bdi: cell.querySelector(":scope > bdi")?.textContent ?? null, block: cell.classList.contains("block") };
  }));
  page.items.forEach((row, n) => {
    const cell = senders[n];
    assert(cell.title === row.sender, "鼠标停留时应显示完整发件人：" + cell.title);
    assert(cell.bdi === cell.text, "名字应放在 bdi 里隔开方向");
    assert(["示例通讯", "Example 账号"].includes(cell.text), "示例邮件只写名字：" + cell.text);
    assert(!cell.block, "发件人不加 block 类，键盘验收脚本按 span.block 找主题");
  });
  // 阅读窗格里仍是完整的发件人
  const opened = page.items.find(row => row.sender.startsWith("示例通讯"));
  await p.locator('button[data-mail-id="' + opened.id + '"]').click();
  const reader = p.locator("article").filter({ has: p.getByRole("heading", { name: opened.subject, exact: true }) });
  await reader.waitFor();
  await reader.getByText("示例通讯 <news@example.invalid>", { exact: true }).waitFor();
  // 冒充写法：名字里写着另一个地址（半角或全角 @），照旧写完整原文；名字就是真实地址或全是看不见的字符时写地址。
  // 每项是 [发件人原文, 列表里写的, 鼠标停留提示]，方向控制符都要去掉，否则屏幕上看到的字序和实际不一样
  const spoofed = [
    ["service@bank.example <notice@phish.example.net>", "service@bank.example <notice@phish.example.net>", "service@bank.example <notice@phish.example.net>"],
    ["service＠bank.example <notice@phish.example.net>", "service＠bank.example <notice@phish.example.net>", "service＠bank.example <notice@phish.example.net>"],
    // 原样显示是「>ten.elpmaxe.hsihp@eciton< service@bank.example」
    ["\u202eelpmaxe.knab@ecivres <notice@phish.example.net>", "elpmaxe.knab@ecivres <notice@phish.example.net>", "elpmaxe.knab@ecivres <notice@phish.example.net>"],
    // 原样显示是「service@bank.example」，真实地址被藏起来
    ["service@\u202eknab\u202c.example <service@knab.example>", "service@knab.example", "service@knab.example <service@knab.example>"],
    ["\u200b <evil@phish.example.net>", "evil@phish.example.net", "\u200b <evil@phish.example.net>"],
  ];
  await p.evaluate(async senders => {
    const { api } = await import("/src/ipc/index.ts");
    window.__realMailList = api.mailList;
    api.mailList = async (...args) => {
      const result = await window.__realMailList(...args);
      return { ...result, items: result.items.map((row, n) => n < senders.length ? { ...row, sender: senders[n] } : row) };
    };
  }, spoofed.map(([raw]) => raw));
  const unread = p.getByRole("group", { name: "快速筛选" }).getByRole("button", { name: "未读", exact: true });
  await unread.click();
  await unread.click();
  const cellOf = n => p.locator("li[data-mail-row]").nth(n).locator("[data-mail-sender]");
  // 屏幕上从左到右的字：逐字取位置，按横坐标排序后拼起来
  const onScreen = n => cellOf(n).locator("bdi").evaluate(el => {
    const node = el.firstChild;
    const range = document.createRange();
    const chars = [...node.textContent].map((ch, i) => { range.setStart(node, i); range.setEnd(node, i + 1); return { ch, x: range.getBoundingClientRect().left }; });
    return chars.sort((a, b) => a.x - b.x).map(c => c.ch).join("");
  });
  const BIDI = /[\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/;
  for (const [n, [raw, shown, title]] of spoofed.entries()) {
    await until(async () => await cellOf(n).innerText() === shown, "第 " + (n + 1) + " 行应写 " + shown + "（原文 " + JSON.stringify(raw) + "）");
    assert(await onScreen(n) === shown, "第 " + (n + 1) + " 行屏幕上的字序应是 " + shown + "：" + await onScreen(n));
    assert(await cellOf(n).getAttribute("title") === title, "鼠标停留时是去掉方向控制符的完整原文：" + JSON.stringify(await cellOf(n).getAttribute("title")));
    assert(!BIDI.test(shown + title), "不应留着方向控制符");
  }
  assert(await cellOf(spoofed.length).innerText() !== page.items[spoofed.length].sender, "没被改的行照旧只写名字");
  await p.evaluate(async () => {
    const { api } = await import("/src/ipc/index.ts");
    api.mailList = window.__realMailList;
  });
  await unread.click();
  await unread.click();
  await until(async () => ["示例通讯", "Example 账号"].includes(await cellOf(0).innerText()), "恢复以后第一行只写名字");
  results.spoofed = spoofed.length;

  } catch (error) {
    throw Error("阶段「" + stage + "」失败：" + error.message);
  }
  return results;
}
