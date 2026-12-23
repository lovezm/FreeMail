// 浏览器演示只生成本地示例邮件，不连接任何邮箱，也不持久化代理凭据。
//
// 地址栏参数：?receiveMs=毫秒 每个邮箱收取用多久，缺省 420；验收停止收取时调长一些，好在中途点停止。
//   ?authRetry=秒数 凭据失效的邮箱自动收取放慢到多久试一次，缺省和真实程序一样是 6 小时；验收脚本调短，不用真等。
//   一轮没有邮箱收成功、又有邮箱因网络失败时的快速重试只在真实程序的外壳里有，没有界面，这里不模拟（由 Rust 单元测试覆盖）。
//
// 验收脚本可以 import("/src/ipc/mockReceive.ts") 拿到 mockReceiveControl：
//   · failWith({ 邮箱编号: { code, message, revoked? } })：这些邮箱收取时按指定的类别和原因失败，一直生效到 reset；
//     多次调用会合并。code 和后端的错误类别一样（auth、network、invalid、protocol 等）。
//     revoked: true 表示确认凭据失效（IMAP 登录被拒、微软刷新令牌失效），这时和后端一样把账号标为需要重新授权
//   · reset()：都回到默认
//   没有指定时按邮箱状态推出失败：需要重新授权的算 auth（确认凭据失效）；连接出错的，原因里有"超时、解析、连接"的算 network，其余算 protocol
// 每次收完都和后端一样把结果记到账号上（见 recordReceive）
// 控制状态放在全局对象上：开发服务器热更新过这个文件以后，验收脚本拿到的可能是另一份模块，状态仍要是同一份。
import { normalizeSenderAddress } from "@/lib/mailAddress";
import { publicMailUrl } from "@/lib/mailUrl";
import { recipientMatches } from "@/features/aliases/aliasMatch";
import { AUTO_AUTH_RETRY_MS, autoReceiveDue } from "@/lib/account";
import { latestVerifications } from "@/features/mail/codeTable";
import type { Api, ApiEvents } from "./api";
import type { MockAttachmentStore } from "./mockAttachments";
import type { AccountDto, InlineMailImage, MailAlias, MailAttachment, MailContent, MailRow, MailScope, OutgoingMail, ReceiveFailure, ReceiveFolders, ReceiveJob, ReceiveMode, ReceiveSettings, ReceiveStatus } from "./types";

type Owner = Pick<AccountDto, "id" | "email" | "groupId" | "state" | "lastError" | "unread" | "fresh" | "autoReceive"
  | "lastProbeAt" | "lastReceiveAt" | "lastReceiveOkAt" | "lastReceiveError">;
/** revoked 只在模拟里用：这次失败是不是确认了凭据失效 */
type Failure = Pick<ReceiveFailure, "code" | "message"> & { revoked?: boolean };

interface Control { failures: Record<number, Failure> }
const shared = globalThis as { __freemailReceiveControl?: Control };
const control: Control = shared.__freemailReceiveControl ??= { failures: {} };

export const mockReceiveControl = {
  failWith(map: Record<number, Failure>) { control.failures = { ...control.failures, ...map }; },
  reset() { control.failures = {}; },
};

/** 这个邮箱这次收取会不会失败、按哪一类失败。和真实程序一样，原因原样交给界面 */
function failureOf(a: Owner): Failure | null {
  const forced = control.failures[a.id];
  if (forced) return { ...forced };
  const message = a.lastError || "示例账号连接失败，请检查登录状态";
  if (a.state === "auth_required") return { code: "auth", message, revoked: true };
  if (a.state === "error") return { code: /超时|解析|连接/.test(a.lastError ?? "") ? "network" : "protocol", message };
  return null;
}
/**
 * 把一次收取的结果记到账号上，规则和后端的 record_receive_result 一样：收取结果三项总是写；
 * 状态只在收取开始以后没检测过时才改：成功改回可用，确认凭据失效改成需要重新授权，其他失败不改。
 * 后端另外看收取开始以后有没有换过凭据；模拟里不记换凭据的时刻，这一条不模拟。
 */
function recordReceive(a: Owner, started: number, failed: Failure | null): void {
  const now = Date.now();
  a.lastReceiveAt = now;
  a.lastReceiveError = failed ? failed.message : null;
  if (!failed) a.lastReceiveOkAt = now;
  const notProbedSince = a.lastProbeAt === null || a.lastProbeAt < started;
  if (!notProbedSince) return;
  if (!failed) {
    a.state = "ok";
    a.lastError = null;
  } else if (failed.revoked) {
    a.state = "auth_required";
    a.lastError = failed.message;
  }
}
/**
 * 等验证码的模拟收一次这个邮箱：会不会失败按 failureOf 推出（failWith 指定的优先），结果和真实收取一样记到账号上。
 * 返回这次的失败，成功时为 null。
 */
export function receiveOnce(a: Owner): Failure | null {
  const started = Date.now();
  const failed = failureOf(a);
  recordReceive(a, started, failed);
  return failed;
}
export type ReceiveOwner = Owner;
type Emit = <K extends keyof ApiEvents>(event: K, payload: ApiEvents[K]) => void;
/** 给一个邮箱收下一封未读验证码邮件（kind 为 link 时是只带验证链接的邮件）；邮箱不在了返回 null */
export type DeliverCode = (ownerId: number, opts?: { receivedAt?: number; recipient?: string | null; kind?: "code" | "link" }) => MailRow | null;

/** 整域登记的别名在示例邮件里轮流寄给这几个地址 */
const DOMAIN_LOCALS = ["shop", "bank", "news"];
/** 示例里的内嵌图片（1×1 的 PNG） */
const DEMO_PNG = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLbtAAAAABJRU5ErkJggg==";
const XLSX = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

interface DemoAttachments {
  items: MailAttachment[];
  /** 正文里要加的内嵌图片引用 */
  html: string;
  /** 正文缓存里带着的内嵌图片 */
  cached: InlineMailImage[];
  /** 缓存里没有、要"联网"补的内嵌图片 */
  missing: Record<string, string>;
}

/**
 * 「设计稿评审邀请」那几封的正文末尾多一张福利清单：几条链接的文字都是「这个链接」、地址各不相同，
 * 验收正文里的链接能直接点开，点哪一个就打开哪一个的地址
 */
const PERKS_HTML = `<ul><li><strong>甲云服务：</strong>访问<a href="https://example.invalid/perks/cloud">这个链接</a>领取额度。</li>` +
  `<li><strong>乙广告平台：</strong>访问<a href="https://example.invalid/perks/ads">这个链接</a>领取。</li>` +
  `<li><strong>丙设计工具：</strong>免费用 12 个月，<a href="https://example.invalid/perks/design">点这里</a>。</li></ul>`;

/** 来信里第 i 封带不带验证码或验证链接：每六封有一封带验证码，另有少数只带验证链接 */
function verificationOf(i: number): "code" | "link" | null {
  return i % 6 === 2 ? "code" : i % 18 === 5 ? "link" : null;
}

/** 来信里第 i 封是第几封带附件的示例邮件（每五封一封，验证码邮件除外）；不带附件时为 null */
function demoSlot(i: number): number | null {
  const carries = (n: number) => n % 5 === 1 && !verificationOf(n);
  if (!carries(i)) return null;
  let slot = 0;
  for (let n = 0; n < i; n++) if (carries(n)) slot++;
  return slot;
}

/**
 * 示例邮件的附件，六种组合轮流：PDF 加表格；230 MB 的压缩包加一张已缓存的内嵌图；可执行文件加转发的邮件；
 * 两张没缓存的内嵌图加文本；表格加一个云端链接附件；两个超过 100 MB 的视频（全部保存要先确认）。
 */
function demoAttachments(slot: number): DemoAttachments {
  const file = (part: string, name: string, mime: string, size: number, extra: Partial<MailAttachment> = {}): MailAttachment =>
    ({ part, name, fileName: name, mime, size, approx: false, inline: false, kind: "file", risky: false, ...extra });
  switch (slot % 6) {
    case 0:
      return { items: [file("2", "项目周报.pdf", "application/pdf", 1_258_291), file("3", "数据.xlsx", XLSX, 48_640)], html: "", cached: [], missing: {} };
    case 1:
      return {
        items: [file("2", "设计稿.zip", "application/zip", 230 * 1024 * 1024, { approx: true }), file("3", "", "image/png", 2_310, { inline: true, fileName: "附件-2.png" })],
        html: `<p><img src="cid:logo@example.invalid" width="40" height="40" alt="示例标志"></p>`, cached: [{ cid: "logo@example.invalid", dataUrl: DEMO_PNG }], missing: {},
      };
    case 2:
      return { items: [file("2", "安装程序.exe", "application/x-msdownload", 3_145_728, { risky: true }), file("3", "会议纪要.eml", "message/rfc822", 18_432, { kind: "message" })], html: "", cached: [], missing: {} };
    case 3:
      return {
        items: [
          file("2", "", "image/png", 5_120, { inline: true, fileName: "附件-1.png" }), file("3", "说明.txt", "text/plain", 1_024),
          file("4", "", "image/png", 3_072, { inline: true, fileName: "附件-3.png" }),
        ],
        html: `<p><img src="cid:chart@example.invalid" width="60" height="30" alt="示例图表"><img src="cid:flow@example.invalid" width="60" height="30" alt="示例流程图"></p>`,
        cached: [], missing: { "chart@example.invalid": DEMO_PNG, "flow@example.invalid": DEMO_PNG },
      };
    case 4:
      return { items: [file("2", "预算.xlsx", XLSX, 32_768), file("ref-1", "共享方案", "application/octet-stream", 0, { kind: "link" })], html: "", cached: [], missing: {} };
    default:
      return {
        items: [file("2", "录像-上.mp4", "video/mp4", 150 * 1024 * 1024, { approx: true }), file("3", "录像-下.mp4", "video/mp4", 120 * 1024 * 1024, { approx: true })],
        html: "", cached: [], missing: {},
      };
  }
}

/**
 * `getAliases` 给出别名簿里归某个账号的别名；示例邮件里每三封有一封寄给其中一个（整个域名轮流寄给 shop@、bank@、news@）。
 * `onArrived` 收到每个邮箱这一轮新到的邮件（真实程序里是转发规则入队的那些）：第一次收取的积压不算。
 * 返回值里另有 `mailRows`：模拟收下来的全部邮件，别名簿的自动发现按它现算；
 * `deliverCode`：给一个邮箱收下一封刚到的未读验证码邮件（等验证码的模拟用它；kind 为 link 时只带验证链接），收件人默认是邮箱本身。
 */
export function createMockReceive(getAccounts: () => Owner[], onReceiveAuthorized: (id: number) => void, getAliases: (accountId: number) => MailAlias[] = () => [], emit: Emit = () => {}, onArrived: (rows: MailRow[]) => void = () => {}): Pick<Api,
  "mailTranslate" | "mailTranslateLocal" | "mailTranslationSettings" | "mailCopyLink" | "receiveStart" | "receiveStatus" | "receiveCancel" | "receiveSettings" | "receiveSettingsSave" | "mailSend" | "mailList" | "mailLatestVerifications" | "mailBody" | "mailContent" | "mailSetSeen" | "mailMarkAllRead" | "accountMarkViewed" | "mailDeleteLocal" | "mailPurge" | "mailOpenLink" | "mailImage"> & { mailRows(): MailRow[]; attachmentStore: MockAttachmentStore; deliverCode: DeliverCode; haltReceive(): void; forgetAccounts(ids: Iterable<number>): boolean } {
  let settings: ReceiveSettings = { concurrency: 40, proxyUrl: null, proxyPool: false, markReadOnOpen: true, autoReceive: true, autoIntervalMinutes: 5, notifyNewMail: true, notifyShowCode: true, keepInTray: false, historyDays: 365 };
  // 地址栏带 ?seenFail=1 时模拟"写回服务器失败"：本机照常改，结果里说明还没同步
  const seenFails = new URLSearchParams(location.search).get("seenFail") === "1";
  // 地址栏带 ?oldCache=1 时模拟"升级前的旧缓存"：每个账号第一次收下来的邮件没有收件人，再收取一次才补上
  const oldCache = new URLSearchParams(location.search).get("oldCache") === "1";
  // 地址栏带 ?found=1 时，示例邮件里另有一些寄给转发地址和加号地址的，给别名簿的"发现的地址"用：
  // 第 4、16、28…封寄给 team-<邮箱编号>@forward.example.net，第 10、22、34…封寄给"邮箱本地部分+news@域名"，
  // 投递地址都是邮箱本身。这两个位置和别名、抄送的位置都不重叠；不带参数时示例邮件和原来一样
  const found = new URLSearchParams(location.search).get("found") === "1";
  const refilled = new Set<string>();
  // 每个邮箱收取用多久
  const receiveMs = Math.max(0, Number(new URLSearchParams(location.search).get("receiveMs")) || 420);
  // 地址栏带 ?crashMail=邮件编号 时，这封邮件的正文故意给成坏数据（纯文本正文是数字、没有 HTML），
  // 阅读窗格的纯文本正文调用 matchAll 时出错，用来验收错误边界；只改正文，列表行、摘要和验证码不动。不带参数时和原来一样
  const crashMail = Number(new URLSearchParams(location.search).get("crashMail")) || 0;
  let job: ReceiveJob | null = null;
  // 当前任务的叫停开关，每次开始换一个新的
  let halt = { stop: false };
  // 上次手动收取的失败名单，和后端同一条规则：结束了、有失败的手动任务被下一次收取换下来时并进来；
  // 之后手动收取真正收过的邮箱（叫停没开工的不算）、删掉的账号从名单里去掉，去空了为 null；自动收取不动它
  let lastManual: ReceiveJob | null = null;
  const status = (): ReceiveStatus | null => job ? structuredClone({ ...job, lastManual }) : null;
  /** 从一个任务的失败名单里去掉这些账号，失败数跟着变；返回去掉了没有 */
  const dropFailures = (target: ReceiveJob, gone: (id: number) => boolean) => {
    const before = target.errors.length;
    target.errors = target.errors.filter((e) => !gone(e.accountId));
    target.failed = target.errors.length;
    return target.errors.length !== before;
  };
  const dropLastManual = (gone: (id: number) => boolean) => {
    if (!lastManual) return false;
    const changed = dropFailures(lastManual, gone);
    if (!lastManual.errors.length) lastManual = null;
    return changed;
  };
  /** 较新的手动任务并进留着的名单：同一个邮箱以新记录为准，旧的排在前面；名单用新任务的编号、文件夹和收取方式 */
  const mergeFailures = (kept: ReceiveJob, newer: ReceiveJob): ReceiveJob => {
    const ids = new Set(newer.errors.map((e) => e.accountId));
    const errors = [...kept.errors.filter((e) => !ids.has(e.accountId)), ...structuredClone(newer.errors)];
    return { ...structuredClone(newer), errors, failed: errors.length };
  };
  /** 叫停当前任务：编号对得上（不给编号时不看）、在跑、还没在停才起作用 */
  const stop = (jobId: string | null) => {
    if (!job?.running || job.stopping || (jobId !== null && job.id !== jobId)) return;
    job.stopping = true;
    halt.stop = true;
    emit("receive://changed", null);
  };
  // 自动收取一共来过几封新邮件，用来给它们编号
  let arrivals = 0;
  const rows = new Map<number, MailRow>();
  // 新邮件：真实程序里是"上次点开以后才收下来、还没读的"。第一次收下来的是积压，不算
  const freshIds = new Set<number>();
  const counting = new Set<number>();
  function recount(owner: Owner) {
    owner.fresh = [...freshIds].filter((id) => { const r = rows.get(id); return r && r.accountId === owner.id && !r.seen && r.kind !== "sent"; }).length;
  }
  const bodies = new Map<number, MailContent>();
  // 附件清单；?oldCache=1 时第一次收下来的还不知道，打开时过一会儿补上（真实程序在这时联网取一次结构）。
  // 和真实程序一样，增量收取不给旧邮件补附件个数，只有全量收取补
  const attachments = new Map<number, MailAttachment[]>();
  const unknownAttachments = new Set<number>();
  const missingImages = new Map<number, Record<string, string>>();
  const attachmentCount = (id: number) => (attachments.get(id) ?? []).filter((item) => !item.inline).length;
  const locallyHidden = new Set<number>();
  const serverPurged = new Set<number>();
  const sent: (OutgoingMail & { id: number; stamp: number })[] = [];
  const baseDate = Date.now();
  // 后台自动收取：真实程序里是外壳的定时任务，这里照样隔一段时间收一轮。
  // 地址栏带 ?autoEvery=秒数 时改用这个间隔，验收脚本不用真等上几分钟。
  const autoEvery = Number(new URLSearchParams(location.search).get("autoEvery")) || 0;
  // 真实程序收到新邮件会发系统通知，点通知回到窗口并打开那封邮件。浏览器里没有系统通知，
  // 地址栏带 ?autoOpen=1 时当作通知马上被点了。
  const autoOpen = new URLSearchParams(location.search).get("autoOpen") === "1";
  const authRetrySeconds = Number(new URLSearchParams(location.search).get("authRetry")) || 0;
  const authRetryMs = authRetrySeconds > 0 ? authRetrySeconds * 1000 : AUTO_AUTH_RETRY_MS;
  let lastAuto = Date.now();
  // 通知从哪个时刻算起：和真实程序一样，有邮箱收成功的那一轮才往前推，全部失败的轮次不动
  let notifyFrom = Date.now();
  setInterval(() => {
    const interval = autoEvery > 0 ? autoEvery * 1000 : settings.autoIntervalMinutes * 60000;
    if (!settings.autoReceive || job?.running || Date.now() - lastAuto < interval) return;
    // 和后端同一条规则：凭据失效的邮箱放慢，上次收取或检测以后不满放慢间隔的这一轮不收
    const targets = getAccounts().filter((a) => autoReceiveDue(a, Date.now(), authRetryMs));
    if (!targets.length) return;
    const since = notifyFrom - 600000;
    lastAuto = Date.now();
    const started = lastAuto;
    const known = new Set(rows.keys());
    const round = begin(targets, "incoming", "sync", true);
    emit("receive://changed", null);
    void round.finished.then((succeeded) => {
      if (succeeded > 0) notifyFrom = started;
      emit("accounts://changed", null);
      emit("receive://changed", null);
      // 和后端同一条规则：这一轮才入库、还没读、邮件时间在上一轮之后的才算新邮件
      const fresh = [...rows.values()].filter((r) => !known.has(r.id) && !r.seen && r.kind !== "sent" && r.receivedAt > since);
      if (autoOpen && settings.notifyNewMail && fresh.length) emit("mail://open", { mail: fresh.length === 1 ? fresh[0] : null });
    });
  }, 500);
  function members(scope: MailScope) {
    const ids = scope.kind === "accounts" ? new Set(scope.ids) : null;
    return getAccounts().filter((a) => scope.kind === "all" || (scope.kind === "group" ? a.groupId === scope.groupId : ids!.has(a.id)));
  }
  return {
    mailRows: () => [...rows.values()],
    // 和自动收取每一轮来的那封一样：未读、算进未读数和新邮件、交给转发规则
    deliverCode: (ownerId, opts = {}) => {
      const a = getAccounts().find((owner) => owner.id === ownerId);
      if (!a) return null;
      const id = a.id * 1000 + 500 + ++arrivals;
      const linkOnly = opts.kind === "link";
      const code = linkOnly ? null : String(100000 + (id * 7919) % 900000);
      const link = linkOnly ? `https://example.invalid/verify?t=watch${id}` : null;
      const row: MailRow = { id, accountId: a.id, email: a.email, folder: "INBOX", kind: "inbox", sender: "Example 账号 <no-reply@example.invalid>",
        recipients: [{ name: "", address: (opts.recipient ?? a.email).toLowerCase(), kind: "to" }], subject: linkOnly ? "请确认你的邮箱地址" : "你的登录验证码",
        receivedAt: opts.receivedAt ?? Date.now(), seen: false, code, link, attachmentCount: 0 };
      rows.set(id, row);
      bodies.set(id, link
        ? { text: `点击下面的链接完成邮箱验证。\n${link}`, html: `<!doctype html><html><body><p>点击下面的链接完成邮箱验证。</p><p><a href="${link}">验证邮箱地址</a></p></body></html>`, complete: true, legacy: false }
        : { text: `你的验证码是 ${code}，10 分钟内有效。请勿告诉他人。`, html: null, complete: true, legacy: false });
      a.unread++;
      if (counting.has(a.id)) { freshIds.add(id); onArrived([row]); }
      recount(a);
      return row;
    },
    attachmentStore: {
      items: (id) => {
        const row = rows.get(id);
        return row && getAccounts().some((a) => a.id === row.accountId) ? attachments.get(id) ?? [] : undefined;
      },
      known: (id) => !unknownAttachments.has(id),
      fill: (id) => {
        unknownAttachments.delete(id);
        const row = rows.get(id);
        if (row) rows.set(id, { ...row, attachmentCount: attachmentCount(id) });
      },
      missingImages: (id) => missingImages.get(id) ?? {},
    },
    receiveSettings: async () => ({ ...settings }),
    receiveSettingsSave: async (s) => {
      if (!Number.isInteger(s.autoIntervalMinutes) || s.autoIntervalMinutes < 1 || s.autoIntervalMinutes > 1440) throw new Error("自动收取的间隔必须在 1 分钟到 24 小时之间");
      if (!Number.isInteger(s.historyDays) || s.historyDays < 0 || s.historyDays > 36500) throw new Error("只收最近多少天的邮件：请填 0（不限）到 36500 之间");
      settings = { ...s };
      // 真实程序里托盘切换设置时发这个事件；浏览器里没有托盘，验收脚本直接改设置时靠它让界面上别处跟着刷新
      emit("receive://settings", null);
      return { ...s };
    },
    receiveStatus: async () => status(),
    receiveCancel: async (jobId) => { stop(jobId); return status(); },
    haltReceive: () => stop(null),
    // 删掉了这些账号：两份失败名单里都去掉，返回名单变了没有
    forgetAccounts: (ids) => {
      const gone = new Set(ids);
      const inCurrent = !!job && dropFailures(job, (id) => gone.has(id));
      return dropLastManual((id) => gone.has(id)) || inCurrent;
    },
    mailSend: async (draft) => {
      const a = getAccounts().find((a) => a.id === draft.accountId);
      if (!a || a.email !== draft.expectedFrom) throw new Error("发件账号已变更，请重新选择");
      if (a.state === "error" || a.state === "auth_required") throw new Error("示例发件账号连接失败");
      sent.push({ ...draft, id: -1 - sent.length, stamp: Date.now() });
    },
    receiveStart: async (scope, folders, mode = "full") => {
      if (job?.running) throw new Error("已有收信任务正在进行");
      const targets = members(scope);
      if (!targets.length) throw new Error("所选范围没有账号");
      begin(targets, folders, mode, false);
      // 和后端一样交回占位以后的整份状态
      return status()!;
    },
    mailList: async (scope, folder, offset, limit, recipient, query) => {
      const owners = new Set(members(scope).map((a) => a.id));
      const address = recipient?.trim().toLowerCase();
      // 搜索与筛选照后端的规则做：每个词出现在发件人、主题、收件地址或所属邮箱里；批量地址命中一个就算
      // 后端的数据库只会把英文字母转成小写，这里照做，免得预览里搜得到、真实程序里搜不到
      const lower = (text: string) => text.replace(/[A-Z]+/g, (letters) => letters.toLowerCase());
      if ([...(query?.text ?? "").trim()].length > 200) throw new Error("搜索内容最多 200 个字");
      const terms = [...new Set(lower(query?.text ?? "").split(/\s+/).filter(Boolean))];
      const wanted = new Set((query?.addresses ?? []).map((a) => a.trim().toLowerCase()).filter(Boolean));
      if (wanted.size > 5000) throw new Error("一次最多按 5000 个收件地址筛选");
      // 按发件地址：和后端一样先校验（只写空白等于不筛选），再只认纯地址或「名字 <地址>」，不看名字
      let from: string | null = null;
      if (query?.from != null && query.from.trim()) {
        from = normalizeSenderAddress(query.from);
        if (from === null) throw new Error("发件地址格式不对，要是一个完整的邮箱地址");
      }
      const matches = (r: MailRow) => {
        const to = (r.recipients ?? []).map((x) => x.address);
        const fields = [lower(r.sender), lower(r.subject), lower(r.email), ...to.map(lower)];
        return terms.every((term) => fields.some((field) => field.includes(term)))
          && (!wanted.size || wanted.has(r.email.toLowerCase()) || to.some((x) => wanted.has(x)))
          && (!query?.unread || !r.seen) && (query?.since == null || r.receivedAt >= query.since)
          && (!query?.verification || !!r.code || !!r.link)
          && (from === null || lower(r.sender) === from || lower(r.sender).endsWith(" <" + from + ">"))
          // 和后端一样：还不知道附件的旧缓存选不中
          && (!query?.attachments || (r.attachmentCount ?? 0) > 0);
      };
      const all = [...rows.values()].filter((r) => owners.has(r.accountId) && (folder === "all" ? r.kind !== "sent" : r.kind === folder)
        && (!address || !!r.recipients?.some((to) => recipientMatches(address, to.address))) && matches(r)).sort((a, b) => b.receivedAt - a.receivedAt || b.id - a.id);
      return { total: all.length, items: all.slice(offset, offset + limit) };
    },
    // 取码表：规则和后端逐条一致（见 codeTable.ts 的 latestVerifications），只看还在的邮箱的邮件
    mailLatestVerifications: async (ids, since, want) => {
      const existing = new Set(getAccounts().map((a) => a.id));
      const owned = function* () { for (const r of rows.values()) if (existing.has(r.accountId)) yield r; };
      return latestVerifications(owned(), ids, since, want, Date.now()).map((r) => ({ ...r }));
    },
    mailBody: async (id) => read(id).text,
    mailContent: async (id) => id === crashMail ? { ...read(id), html: null, text: 42 as unknown as string } : { ...read(id) },
    mailImage: async (url) => {
      // 浏览器演示只返回内存内样图，绝不向邮件中的远程主机发请求。
      if (url !== "https://example.invalid/weekly.png") throw new Error("演示模式不下载远程图片");
      return "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLbtAAAAABJRU5ErkJggg==";
    },
    mailTranslate: async (id) => { read(id); return "这是一封浏览器预览用的示例译文，未调用系统翻译。"; },
    mailTranslateLocal: async (id) => { read(id); return "这是一封浏览器预览用的示例译文，未连接本机翻译服务。"; },
    mailTranslationSettings: async () => { throw new Error("请在桌面程序里打开系统翻译设置"); },
    mailCopyLink: async (value) => {const url = publicMailUrl(value); if (!url) throw new Error("链接地址无效"); await navigator.clipboard.writeText(url);},
    mailOpenLink: async (value) => {
      const url = publicMailUrl(value);
      if (!url) throw new Error("该链接不是受支持的网页地址");
      window.open(url, "_blank", "noopener,noreferrer");
    },
    mailSetSeen: async (ids, seen) => {
      let changed = 0;
      for (const id of ids) {
        const row = rows.get(id);
        if (!row || row.seen === seen) continue;
        const owner = getAccounts().find((a) => a.id === row.accountId);
        rows.set(id, { ...row, seen });
        if (owner && row.kind !== "sent") owner.unread = Math.max(0, owner.unread + (seen ? -1 : 1));
        changed++;
      }
      getAccounts().forEach(recount);
      await new Promise((r) => setTimeout(r, 120));
      return seenFails && changed ? { synced: 0, pending: changed, errors: ["示例：邮箱服务器暂时连不上"] } : { synced: changed, pending: 0, errors: [] };
    },
    mailMarkAllRead: async (scope, folder) => {
      const owners = new Map(members(scope).map((a) => [a.id, a]));
      let marked = 0;
      for (const row of [...rows.values()]) {
        if (row.seen || !owners.has(row.accountId) || (folder === "all" ? row.kind === "sent" : row.kind !== folder)) continue;
        rows.set(row.id, { ...row, seen: true });
        if (row.kind !== "sent") { const owner = owners.get(row.accountId)!; owner.unread = Math.max(0, owner.unread - 1); }
        marked++;
      }
      owners.forEach(recount);
      if (marked) emit("accounts://changed", null);
      await new Promise((r) => setTimeout(r, 120));
      return seenFails && marked ? { marked, synced: 0, pending: marked, errors: ["示例：邮箱服务器暂时连不上"] } : { marked, synced: marked, pending: 0, errors: [] };
    },
    accountMarkViewed: async (ids) => {
      let changed = false;
      for (const owner of getAccounts().filter((a) => ids.includes(a.id) && counting.has(a.id))) {
        for (const id of [...freshIds]) if (rows.get(id)?.accountId === owner.id) freshIds.delete(id);
        changed ||= owner.fresh > 0;
        owner.fresh = 0;
      }
      if (changed) emit("accounts://changed", null);
    },
    mailDeleteLocal: async (id) => remove(id, locallyHidden),
    mailPurge: async (id) => remove(id, serverPurged),
  };
  /**
   * 开始收一批邮箱，返回任务和它结束的时刻（结束时给出收成功了几个）。`auto` 表示这是后台自动收取的一轮。
   * 收成功的个数另外数：任务上的失败数在删掉账号时会变，和后端一样不能拿完成数减失败数来算
   */
  function begin(targets: Owner[], folders: ReceiveFolders, mode: ReceiveMode, auto: boolean) {
    const current: ReceiveJob = { id: crypto.randomUUID(), mode, folders, auto, total: targets.length, done: 0, failed: 0, active: 0, stopped: 0, stopping: false, messages: 0, running: true, finishedAt: null, errors: [] };
    const replaced = job;
    // 换下来的是结束了、有失败的手动任务：名单并进上次手动收取，不管这次是手动还是自动
    if (replaced && !replaced.auto && !replaced.running && replaced.failed > 0) lastManual = lastManual ? mergeFailures(lastManual, replaced) : structuredClone(replaced);
    job = current;
    const flag = halt = { stop: false };
    let next = 0;
    let succeeded = 0;
    async function worker() {
      while (next < targets.length) {
        // 叫停以后排着的不再开工，记成这一轮没收的；正在收的照常收完
        if (flag.stop) {
          current.stopped += targets.length - next;
          next = targets.length;
          break;
        }
        const a = targets[next++];
        current.active++;
        // 这个邮箱这一轮新到的（不含第一次收取的积压），收完交给转发规则
        const arrived: number[] = [];
        const started = Date.now();
        await new Promise((r) => setTimeout(r, receiveMs));
        const failed = failureOf(a);
        recordReceive(a, started, failed);
        // 手动收取真正收过这个邮箱：从上次手动收取的名单里去掉，再失败的记在这一次上
        if (!auto) dropLastManual((id) => id === a.id);
        if (failed) {
          const { revoked: _revoked, ...shown } = failed;
          current.failed++;
          current.errors.push({ accountId: a.id, email: a.email, ...shown });
        } else {
          onReceiveAuthorized(a.id);
          if (folders === "sent") for (const m of sent.filter((m) => m.accountId === a.id)) {
            if (serverPurged.has(m.id) || locallyHidden.has(m.id)) continue;
            current.messages++;
            if (rows.has(m.id)) continue;
            rows.set(m.id, { id: m.id, accountId: a.id, email: a.email, folder: "Sent", kind: "sent", sender: a.email, recipients: [{ name: "", address: m.to.trim().toLowerCase(), kind: "to" }], subject: m.subject, receivedAt: m.stamp, seen: true, code: null, link: null, attachmentCount: 0 });
            bodies.set(m.id, { text: m.body, html: null, complete: true, legacy: false });
          }
          const aliases = getAliases(a.id);
          // 旧缓存只在这个账号、这类文件夹第一次收取时出现；之后的收取把收件人补上
          const stale = oldCache && !refilled.has(a.id + folders);
          refilled.add(a.id + folders);
          for (let i = 0; i < (folders === "sent" ? 2 : 54); i++) {
            const id = a.id * 1000 + i + (folders === "sent" ? 54 : 0);
            if (serverPurged.has(id) || locallyHidden.has(id)) continue;
            const known = rows.get(id);
            if (mode === "full" || !known || known.recipients === null) current.messages++;
            // 有登记的别名时，第 2、5、8…封寄给别名（轮流），其余寄给账号本身。
            // 示例邮件每次收取都按当前的别名簿重新算收件人：先收信、后登记别名，也能筛出邮件。
            const turn = (i - 1) / 3;
            const picked = folders !== "sent" && aliases.length && i % 3 === 1 ? aliases[turn % aliases.length] : null;
            const alias = !picked ? null : picked.kind === "domain" ? `${DOMAIN_LOCALS[Math.floor(turn / aliases.length) % DOMAIN_LOCALS.length]}@${picked.address.slice(2)}` : picked.address;
            const [local, domain] = [a.email.slice(0, a.email.lastIndexOf("@")), a.email.slice(a.email.lastIndexOf("@") + 1)].map((part) => part.toLowerCase());
            const extra = !found || folders === "sent" || alias ? null : i % 12 === 3 ? `team-${a.id}@forward.example.net` : i % 12 === 9 ? `${local}+news@${domain}` : null;
            const self = { name: "", address: a.email.toLowerCase(), kind: "delivered" } as const;
            const recipients: MailRow["recipients"] = stale ? null : alias
              ? [{ name: picked?.kind === "apple" ? "Hide My Email" : "", address: alias, kind: "to" }, self]
              : extra ? [{ name: "", address: extra, kind: "to" }, self]
              : [{ name: "", address: (folders === "sent" ? "friend@example.invalid" : a.email.toLowerCase()), kind: "to" }, ...(i % 9 === 4 ? [{ name: "抄送示例", address: "cc@example.invalid", kind: "cc" as const }] : [])];
            // 来信里每六封有一封带验证码（其中一半还带验证链接），另有少数只带验证链接；真实程序里这些是后端收信时认出来的
            const verification = folders === "sent" ? null : verificationOf(i);
            // 来信里每五封有一封带附件（验证码邮件除外）
            const slot = folders === "sent" ? null : demoSlot(i);
            const demo = slot === null ? null : demoAttachments(slot);
            attachments.set(id, demo?.items ?? []);
            if (demo) missingImages.set(id, demo.missing);
            if (stale) unknownAttachments.add(id); else if (mode === "full") unknownAttachments.delete(id);
            const count = unknownAttachments.has(id) ? null : attachmentCount(id);
            if (known) { rows.set(id, { ...known, recipients, attachmentCount: count }); continue; }
            if (counting.has(a.id)) { freshIds.add(id); arrived.push(id); }
            const base = { id, accountId: a.id, email: a.email, folder: folders === "sent" ? "Sent" : i % 7 ? "INBOX" : "Junk", kind: folders === "sent" ? "sent" : i % 7 ? "inbox" : "junk", recipients, receivedAt: baseDate - i * 3600000 - a.id * 1000, seen: i % 3 === 0, attachmentCount: count } as const;
            if (verification) {
              const code = verification === "code" ? String(100000 + (id * 7919) % 900000) : null;
              const link = verification === "link" || i % 12 === 2 ? `https://example.invalid/verify?t=demo${id}` : null;
              const subject = (code ? "你的登录验证码" : "请确认你的邮箱地址") + " · " + (i + 1);
              rows.set(id, { ...base, sender: "Example 账号 <no-reply@example.invalid>", subject, code, link });
              const text = [subject, "", code ? `你的验证码是 ${code}，10 分钟内有效。请勿告诉他人。` : "点击下面的链接完成邮箱验证。", ...(link ? [link] : [])].join("\n");
              const html = `<!doctype html><html><body><p>${code ? `你的验证码是 <strong style="font-size:20px;letter-spacing:2px">${code}</strong>，10 分钟内有效。` : "点击下面的按钮完成邮箱验证。"}</p>${link ? `<p><a href="${link}">验证邮箱地址</a></p>` : ""}</body></html>`;
              bodies.set(id, { text, html, complete: true, legacy: false });
              if (i % 3 !== 0) a.unread++;
              continue;
            }
            const subject = ["项目进展周报", "收件确认", "设计稿评审邀请", "下次会议安排"][i % 4] + " · " + (i + 1);
            // 每个邮箱的最后三封（第 51、52、53 封，都不是验证码邮件）的发件地址都是带大写的 Alerts@Example.invalid，验收「只看这个发件人」：
            // 前两封是纯地址（纯地址的入口和大小写），第 53 封的名字冒充示例通讯的地址（只看 news@ 时不能混进来，只看 alerts@ 时要算上）。
            // 它们是每个邮箱里最早的三封，在默认的「全部邮件」里排在第一页之后（只看收件箱时一个邮箱的邮件不满一页，会出现在第一页）
            const sender = i === 53 ? "news@example.invalid <Alerts@Example.invalid>" : i >= 51 ? "Alerts@Example.invalid" : "示例通讯 <news@example.invalid>";
            rows.set(id, { ...base, sender, subject, code: null, link: null });
            const text = subject + "\n\n这是一封浏览器预览使用的示例邮件。请在本周五前回复。\nhttps://example.invalid/weekly";
            const html = i % 4 === 3 && !demo?.html ? null : `<!doctype html><html><head><style>.letter {border-top: 3px solid #285c9a}</style></head><body><table class="letter" width="100%" cellpadding="14" style="background:#f1f5fa;color:#193c65"><tr><td><strong>${subject}</strong></td></tr></table><p>这是一封浏览器预览使用的示例邮件。</p><p>请在<strong>本周五前</strong>回复。</p><a href="https://example.invalid/weekly">查看周报</a><img src="https://example.invalid/weekly.png" width="24" height="12" alt="周报标记">${i % 4 === 2 ? PERKS_HTML : ""}${demo?.html ?? ""}</body></html>`;
            bodies.set(id, { text, html, complete: true, legacy: false, inlineImages: demo?.cached ?? [] });
            if (folders !== "sent" && i % 3 !== 0) a.unread++;
          }
        }
        if (auto && !failed) {
          // 自动收取的每一轮给每个邮箱来一封刚到的新邮件，单数次的带验证码
          const id = a.id * 1000 + 500 + ++arrivals;
          const code = arrivals % 2 ? String(100000 + (id * 7919) % 900000) : null;
          rows.set(id, { id, accountId: a.id, email: a.email, folder: "INBOX", kind: "inbox", sender: code ? "Example 账号 <no-reply@example.invalid>" : "示例通讯 <news@example.invalid>",
            recipients: [{ name: "", address: a.email.toLowerCase(), kind: "to" }], subject: code ? "你的登录验证码" : "有人回复了你", receivedAt: Date.now(), seen: false, code, link: null, attachmentCount: 0 });
          bodies.set(id, { text: code ? `你的验证码是 ${code}，10 分钟内有效。请勿告诉他人。` : "这是一封自动收取时刚到的示例邮件。", html: null, complete: true, legacy: false });
          a.unread++; current.messages++;
          if (counting.has(a.id)) { freshIds.add(id); arrived.push(id); }
        }
        if (arrived.length) onArrived(arrived.flatMap((id) => rows.get(id) ?? []));
        // 第一次收完才开始算新邮件
        if (!failed) { counting.add(a.id); succeeded++; }
        recount(a);
        current.active--;
        current.done++;
      }
    }
    const finished = Promise.all(Array.from({ length: Math.min(settings.concurrency, targets.length) }, worker)).then(() => {
      current.running = false; current.active = 0; current.finishedAt = Date.now();
      return succeeded;
    });
    return { current, finished };
  }
  function remove(id: number, target: Set<number>) {
    read(id);
    const row = rows.get(id)!;
    const owner = getAccounts().find((a) => a.id === row.accountId)!;
    if (!row.seen && row.kind !== "sent") owner.unread = Math.max(0, owner.unread - 1);
    target.add(id); rows.delete(id); bodies.delete(id); attachments.delete(id); freshIds.delete(id); recount(owner);
  }
  function read(id: number): MailContent {
    const body = bodies.get(id);
    if (!body || !getAccounts().some((a) => a.id === rows.get(id)?.accountId)) throw new Error("这封邮件已不存在");
    return body;
  }
}
