// Api 的模拟实现：在普通浏览器里预览界面时使用，不依赖 Rust 后端。
//
// 可用的地址栏参数（仅模拟实现识别）：
//   ?count=300   内置账号数量，默认 42
//   ?empty=1     以零账号、零分组启动；保留默认邮局，与新建数据库一致
//   ?fail=0.5    随机失败的概率（0 到 1），默认 0.2；fail=1 表示必定失败，fail=0 表示从不失败
//               （“保存为文件”时模拟用户点取消，用的也是这个概率）
//   ?probeMs=400 每个账号的通道检测固定用这么久（毫秒）；不给时按账号数随机 60 到 560 毫秒
//   ?receiveMs=1200 每个邮箱收取用多久（毫秒），缺省 420，见 mockReceive.ts
//   ?crashMail=编号 这封邮件的正文给成坏数据，阅读窗格渲染时出错（验收错误边界用，见 mockReceive.ts）
//   ?startupFail=keyring|keyfile|keymissing|keyfilemissing|keymismatch|newer|busy|corrupt|storage|other|copy|upgrade|nodir|newer-empty|upgrade-busy
//     启动失败，只显示对应类别的说明页；
//               throw 让问启动情况的接口本身报错（应照常进入主界面）；不认识的值或不带时照常启动（见 mockStartup.ts）
//   ?startupOs=macos|windows|linux 说明页按哪个系统写，不给时按浏览器判断
//   ?used=0      内置账号一个都不预先标为已用（默认每九个里有一个已用）
//   ?problems=12 内置账号里状态异常（需重新授权、出错）的最多这么多个，多出的改成可用；用来造侧栏页签的各种计数
//
// 另外有几个固定的触发方式，方便稳定复现错误态：
//   · 服务器地址包含 "timeout" 或 "bad"：连接这一步失败
//   · 自定义 IMAP 的密码为 "wrong"：登录这一步失败

import { createMockReceive } from "./mockReceive";
import { probeControl, usedControl } from "./mockControl";
import { createMockLocalApi } from "./mockLocalApi";
import { createMockProxy } from "./mockProxy";
import { createMockForward } from "./mockForward";
import { createMockBackup } from "./mockBackup";
import { createMockStartup } from "./mockStartup";
import { createMockAttachments } from "./mockAttachments";
import { createMockWatch } from "./mockWatch";
import { aliasLoginHint, createMockAliases } from "./mockAliases";
import { MAX_LINES, SEPARATOR, parseImportText, tooManyLines, type ParsedImport, type ParsedMicrosoft, type ParsedPassword } from "./importParse";
import builtins from "../../shared/mail-providers.json";
import { usesMicrosoftMail } from "@/lib/microsoftMail";
import { applePrivateMailHint, isApplePrivateDomain } from "@/lib/applePrivateMail";
import { TOKEN_STALE_DAYS } from "@/lib/account";
import type { Api, ApiEvents } from "./api";
import type {
  AccountDto,
  AppError,
  Channel,
  ConnTestReport,
  ConnTestStep,
  ConnTestStepName,
  ExportSkipped,
  TokenStatus,
  GroupDto,
  ImapConfigInput,
  ImapPreset,
  ImapSecurity,
  ImportDomainCount,
  ImportOptions,
  ImportPick,
  ImportPreview,
  ImportRow,
  ImportRowStatus,
  ImportRunResult,
  ImportServerCount,
  MsLoginFinishedEvent,
  ServerDto,
  ServerInput,
} from "./types";

// ---------- 基础工具 ----------

const params = new URLSearchParams(window.location.search);

function numberParam(name: string, fallback: number): number {
  const raw = params.get(name);
  if (raw === null || raw.trim() === "") return fallback;
  const value = Number(raw);
  return Number.isFinite(value) ? value : fallback;
}

const FAIL_RATE = Math.min(1, Math.max(0, numberParam("fail", 0.2)));
const PROBE_MS = Math.max(0, numberParam("probeMs", 0));
const SEED_COUNT = params.get("empty") === "1" ? 0 : Math.max(0, Math.floor(numberParam("count", 42)));

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));
const between = (min: number, max: number) => min + Math.random() * (max - min);
const chance = (p: number) => Math.random() < p;

function appError(code: string, message: string): AppError {
  return { code, message };
}

let uidCounter = 0;
function uid(prefix: string): string {
  uidCounter += 1;
  return `${prefix}-${Date.now().toString(36)}-${uidCounter}`;
}

/** 可复现的伪随机数，保证每次刷新看到的内置数据一致。 */
function seededRandom(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function cleanAccountNote(raw: string | null): string | null {
  const note = raw?.trim() || null;
  if (note && Array.from(note).length > 128) throw appError("invalid", "账号备注最多 128 个字符");
  return note;
}

function domainOf(email: string): string {
  return email.slice(email.lastIndexOf("@") + 1).trim().toLowerCase();
}

// ---------- 事件 ----------

type Handler<K extends keyof ApiEvents> = (payload: ApiEvents[K]) => void;

const listeners: { [K in keyof ApiEvents]: Set<Handler<K>> } = {
  "accounts://changed": new Set(),
  "groups://changed": new Set(),
  "servers://changed": new Set(),
  "probe://progress": new Set(),
  "probe://finished": new Set(),
  "auth://ms-finished": new Set(),
  "receive://changed": new Set(),
  "receive://settings": new Set(),
  "mail://open": new Set(),
  "forward://changed": new Set(),
  "backup://progress": new Set(),
  "attachment://progress": new Set(),
  "mail://watch": new Set(),
};

function emit<K extends keyof ApiEvents>(event: K, payload: ApiEvents[K]): void {
  for (const handler of [...listeners[event]]) handler(payload);
}

// ---------- 数据：邮局、分组、账号 ----------

type MockServer = Omit<ServerDto, "accountCount">;

/** 账号在模拟库里的样子：界面看到的字段，加上不会随列表下发的凭据。刷新记录另存在 tokenStatuses 里，下发时再填 */
interface MockAccount extends Omit<AccountDto, "tokenRefreshedAt"> {
  password: string | null;
  refreshToken: string | null;
}

/** FreeMail 内置应用的标识（模拟值） */
const BUILTIN_CLIENT_ID = "f4ee3a11-0000-4000-8000-0f4ee3a11000";

const MS_DOMAINS = ["outlook.example.com", "hotmail.example.com", "live.example.com"];
/** 写成二段式会被判为格式错误的微软域名 */
const mockMicrosoftDomain = (domain: string) => usesMicrosoftMail(domain) || MS_DOMAINS.includes(domain) || domain === "outlook.jp";
const CUSTOM_DOMAINS = ["example.com", "example.org", "example.net", "mail.example.com"];
const MANAGED_DOMAINS = new Set(builtins.flatMap((provider) => provider.domains));

function seedServers(): MockServer[] {
  const examples: MockServer[] = SEED_COUNT > 0 ? [
    { id: 1, name: "示例邮局", host: "imap.example.com", port: 993, security: "tls", acceptInvalidCerts: false, domains: ["example.com", "mail.example.com"], smtp: { host: "smtp.example.com", port: 465, security: "tls" } },
    { id: 2, name: "公司邮局", host: "mail.example.org", port: 993, security: "tls", acceptInvalidCerts: true, domains: ["example.org"], smtp: { host: "mail.example.org", port: 587, security: "starttls" } },
    { id: 3, name: "内网测试", host: "192.0.2.10", port: 143, security: "none", acceptInvalidCerts: false, domains: ["example.net"], smtp: null },
  ] : [];
  return [...examples, ...builtins.map((preset, index) => ({
    ...preset,
    id: examples.length + index + 1,
    security: preset.security as ImapSecurity,
    smtp: { ...preset.smtp, security: preset.smtp.security as ImapSecurity },
    domains: [...preset.domains],
    acceptInvalidCerts: false,
  }))];
}

function seedGroups(): GroupDto[] {
  return [
    { id: 1, name: "采购组", proxy: { mode: "inherit" } },
    { id: 2, name: "客服", proxy: { mode: "inherit" } },
    { id: 3, name: "海外仓", proxy: { mode: "inherit" } },
    // 空分组，用来试重命名和删除
    { id: 4, name: "待清理", proxy: { mode: "inherit" } },
  ];
}

type SeedKind =
  | "ms-imap-ok"
  | "ms-graph-ok"
  | "custom-ok"
  | "ms-new"
  | "custom-new"
  | "ms-auth"
  | "custom-auth"
  | "ms-error-probe"
  | "ms-error-net"
  | "custom-error"
  | "ms-probing-new"
  | "ms-probing-ok"
  | "custom-probing";

const SEED_MIX: [SeedKind, number][] = [
  ["ms-imap-ok", 14],
  ["ms-graph-ok", 7],
  ["custom-ok", 6],
  ["ms-new", 2],
  ["custom-new", 1],
  ["ms-auth", 3],
  ["custom-auth", 1],
  ["ms-error-probe", 2],
  ["ms-error-net", 1],
  ["custom-error", 2],
  ["ms-probing-new", 1],
  ["ms-probing-ok", 1],
  ["custom-probing", 1],
];

const GIVEN_NAMES = [
  "harper", "noah", "mia", "liam", "ava", "ethan", "zoe", "lucas", "ivy", "owen",
  "nora", "felix", "ruby", "hugo", "elsa", "jonas", "cora", "theo", "luna", "miles",
];
const FAMILY_NAMES = [
  "lin", "walker", "chen", "meyer", "tanaka", "novak", "silva", "park", "rossi", "kim",
  "berg", "santos", "wu", "dubois", "ivanov", "zhao", "moreno", "hale", "ortiz", "yang",
];
const NOTES = ["主力号", "备用", "已绑定手机", "三月到期", "只收验证码", "客户转交"];

const ERR_MS_AUTH = "刷新令牌已失效（AADSTS70000），请重新登录授权";
const ERR_CUSTOM_AUTH = "登录失败：密码或授权码不正确";
const ERR_MS_PROBE = [
  "IMAP 与 Graph 通道均不可用：该账号未授予邮件读取权限",
  "通道探测失败：令牌缺少 IMAP.AccessAsUser.All 权限，可尝试改用 Graph 授权",
];
const ERR_MS_NET = "连接 outlook.office365.com:993 超时，请检查网络或代理设置";
const ERR_CUSTOM = ["服务器证书校验失败：证书已过期", "无法解析主机名，请检查服务器地址是否正确"];

function randomToken(random: () => number, length: number): string {
  const alphabet = "abcdefghijkmnpqrstuvwxyz23456789";
  let out = "";
  for (let i = 0; i < length; i += 1) out += alphabet[Math.floor(random() * alphabet.length)];
  return out;
}

function randomGuid(random: () => number): string {
  const hex = (n: number) => {
    let out = "";
    for (let i = 0; i < n; i += 1) out += Math.floor(random() * 16).toString(16);
    return out;
  };
  return `${hex(8)}-${hex(4)}-4${hex(3)}-a${hex(3)}-${hex(12)}`;
}

function fakeRefreshToken(random: () => number): string {
  return `M.C5${Math.floor(random() * 90 + 10)}_BAY.0.U.-${randomToken(random, 56)}`;
}

function buildSeedAccounts(count: number, seedServerList: MockServer[], seedGroupList: GroupDto[]): MockAccount[] {
  if (count <= 0) return [];
  const random = seededRandom(20261201);
  const pick = <T,>(items: T[]) => items[Math.floor(random() * items.length)];

  // 先按固定配比铺一轮，再洗牌，保证数量少时每种状态都出现。
  const baseKinds: SeedKind[] = SEED_MIX.flatMap(([kind, n]) => Array<SeedKind>(n).fill(kind));
  const kinds: SeedKind[] = [];
  while (kinds.length < count) {
    const round = [...baseKinds];
    for (let i = round.length - 1; i > 0; i -= 1) {
      const j = Math.floor(random() * (i + 1));
      [round[i], round[j]] = [round[j], round[i]];
    }
    kinds.push(...round);
  }
  kinds.length = count;

  const used = new Set<string>();
  const now = Date.now();
  // 只在前三个分组里放账号，第四个留空
  const filledGroups = seedGroupList.slice(0, 3);

  return kinds.map((kind, index) => {
    const isMs = kind.startsWith("ms-");
    let email = "";
    do {
      const style = random();
      const local =
        style < 0.45
          ? `${pick(GIVEN_NAMES)}.${pick(FAMILY_NAMES)}`
          : style < 0.7
            ? `${pick(GIVEN_NAMES)}${Math.floor(random() * 9000 + 1000)}`
            : randomToken(random, 9 + Math.floor(random() * 4));
      email = `${local}@${pick(isMs ? MS_DOMAINS : CUSTOM_DOMAINS)}`;
    } while (used.has(email));
    used.add(email);

    // 自定义账号：多数按域名归到对应的邮局，少数是手动指定到 QQ、163 的
    let serverId: number | null = null;
    if (!isMs) {
      const byDomain = seedServerList.find((server) => server.domains.includes(domainOf(email)));
      serverId = random() < 0.3 ? pick([4, 5]) : (byDomain?.id ?? 1);
    }

    const groupRoll = random();
    const group = groupRoll < 0.72 ? filledGroups[Math.floor((groupRoll / 0.72) * filledGroups.length)] : null;
    // 少数账号的凭据不在钥匙串里，导出时会被跳过
    const lostSecrets = random() < 0.05;

    const account: MockAccount = {
      id: index + 1,
      email,
      displayName: null,
      provider: isMs ? "microsoft" : "imap",
      channel: null,
      state: "ok",
      probing: false,
      lastError: null,
      lastProbeAt: null,
      lastReceiveAt: null,
      lastReceiveOkAt: null,
      lastReceiveError: null,
      groupId: group?.id ?? null,
      note: random() < 0.15 ? pick(NOTES) : null,
      loginName: !isMs && random() < 0.15 ? email.split("@")[0] : null,
      serverId,
      // 下面四项在下发时按所属邮局重新填写
      serverName: null,
      imapHost: null,
      imapPort: null,
      imapSecurity: null,
      clientId: isMs && random() < 0.7 ? randomGuid(random) : null,
      unread: 0,
      fresh: 0,
      createdAt: now - Math.floor(random() * 60) * 86_400_000 - index * 60_000,
      autoReceive: false,
      proxy: { mode: "inherit" },
      // 每九个里有一个已用：按序号算，不取随机数，免得打乱固定种子的序列；预览里能直接看到已用标记
      usedAt: index % 9 === 4 ? now - (index + 1) * 3_600_000 : null,
      password: lostSecrets ? null : `Pw-${randomToken(random, 10)}`,
      refreshToken: isMs && !lostSecrets ? fakeRefreshToken(random) : null,
    };

    const someUnread = () => (random() < 0.45 ? Math.floor(random() * 40) + 1 : 0);

    switch (kind) {
      case "ms-imap-ok":
        account.channel = "imap";
        account.unread = someUnread();
        break;
      case "ms-graph-ok":
        account.channel = "graph";
        account.unread = someUnread();
        break;
      case "custom-ok":
        account.channel = "imap";
        account.unread = random() < 0.3 ? Math.floor(random() * 300) + 100 : someUnread();
        break;
      case "ms-new":
      case "custom-new":
        account.state = "new";
        break;
      case "ms-auth":
        account.state = "auth_required";
        account.channel = random() < 0.5 ? "imap" : "graph";
        account.lastError = ERR_MS_AUTH;
        break;
      case "custom-auth":
        account.state = "auth_required";
        account.channel = "imap";
        account.lastError = ERR_CUSTOM_AUTH;
        break;
      case "ms-error-probe":
        account.state = "error";
        account.lastError = pick(ERR_MS_PROBE);
        break;
      case "ms-error-net":
        account.state = "error";
        account.channel = "imap";
        account.lastError = ERR_MS_NET;
        break;
      case "custom-error":
        account.state = "error";
        account.channel = "imap";
        account.lastError = pick(ERR_CUSTOM);
        break;
      case "ms-probing-new":
        account.state = "new";
        account.probing = true;
        break;
      case "ms-probing-ok":
        account.channel = "imap";
        account.probing = true;
        break;
      case "custom-probing":
        account.state = "new";
        account.probing = true;
        break;
    }
    // 初次进入演示时还没有本地缓存邮件。
    account.unread = 0;
    // 检测过的（状态不是未检测）给一个过去的检测时刻。按序号算，不再取随机数：多取一次会打乱固定种子的序列，别的验收脚本依赖的示例数据就变了
    if (account.state !== "new") account.lastProbeAt = Math.max(account.createdAt, now - ((index % 48) + 1) * 3_600_000);
    return account;
  });
}

let servers = seedServers();
let groups: GroupDto[] = SEED_COUNT > 0 ? seedGroups() : [];
let accounts: MockAccount[] = buildSeedAccounts(SEED_COUNT, servers, groups);
// ?used=0、?problems= 在种子建好以后再改，不多取随机数，别的账号的数据和不带参数时一样
{
  if (params.get("used") === "0") for (const a of accounts) a.usedAt = null;
  const cap = Math.max(0, Math.floor(numberParam("problems", Infinity)));
  let problems = 0;
  for (const a of accounts) {
    if (a.probing || (a.state !== "auth_required" && a.state !== "error") || ++problems <= cap) continue;
    a.state = "ok";
    a.lastError = null;
    a.channel ??= "imap";
  }
}
// 预览只记录本次会话的模拟兑换，不把导入或打开窗口当作成功。
const tokenStatuses = new WeakMap<MockAccount, TokenStatus>();
const emptyTokenStatus = (): TokenStatus => ({ lastRefreshedAt: null, lastRotatedAt: null, accessExpiresAt: null });
// 预览里一部分微软邮箱带本机刷新记录：近期刷新过、很久没刷新、没有记录三种都看得到。按出现顺序轮着分配、按序号算天数，
// 不取随机数（多取一次会打乱固定种子的序列）。未检测、正在检测、没存刷新令牌的不给记录
{
  const at = Date.now();
  let k = 0;
  for (const a of accounts) {
    if (a.provider !== "microsoft" || a.state === "new" || a.probing || !a.refreshToken) continue;
    const slot = k++ % 4;
    if (slot === 3) continue;
    const days = slot === 1 ? TOKEN_STALE_DAYS + 1 + k : k % 20;
    tokenStatuses.set(a, { lastRefreshedAt: at - days * 86_400_000 - 3_600_000, lastRotatedAt: null, accessExpiresAt: null });
  }
}
function microsoftAccount(id: number): MockAccount {
  const account = accounts.find(a => a.id === id);
  if (!account) throw appError("not_found", "账号已移除");
  if (account.provider !== "microsoft") throw appError("invalid", "请选择微软账号");
  return account;
}
function simulateExchange(account: MockAccount, rotate: boolean): TokenStatus {
  const now = Date.now();
  if (rotate) account.refreshToken = fakeRefreshToken(Math.random);
  const status = { lastRefreshedAt: now, lastRotatedAt: rotate ? now : tokenStatuses.get(account)?.lastRotatedAt ?? null, accessExpiresAt: now + 3600_000 };
  tokenStatuses.set(account, status);
  return { ...status };
}
let nextAccountId = accounts.length + 1;
let nextServerId = servers.length + 1;
let nextGroupId = groups.length + 1;

function findByEmail(email: string): MockAccount | undefined {
  const key = email.trim().toLowerCase();
  return accounts.find((a) => a.email.toLowerCase() === key);
}

function findServer(id: number | null | undefined): MockServer | undefined {
  return id == null ? undefined : servers.find((server) => server.id === id);
}

/** 下发给界面的账号：去掉凭据，并按所属邮局填好只读的服务器字段。 */
function toDto(account: MockAccount): AccountDto {
  const { password: _password, refreshToken: _refreshToken, ...dto } = account;
  const server = findServer(account.serverId);
  return {
    ...dto,
    serverName: server?.name ?? null,
    imapHost: server?.host ?? null,
    imapPort: server?.port ?? null,
    imapSecurity: server?.security ?? null,
    // 和编辑窗的授权面板用同一份记录：换令牌、换客户端 ID 时一起清掉
    tokenRefreshedAt: account.provider === "microsoft" ? (tokenStatuses.get(account)?.lastRefreshedAt ?? null) : null,
  };
}

function toServerDto(server: MockServer): ServerDto {
  return {
    ...server,
    smtp: server.smtp ? { ...server.smtp } : null,
    domains: [...server.domains],
    accountCount: accounts.filter((account) => account.serverId === server.id).length,
  };
}

// 别名簿：自动发现按收下来的示例邮件现算，邮件由下面的 createMockReceive 生成
const aliasBook = createMockAliases(() => accounts, () => mailRows());
/** 登记成别名的完整地址不能作为登录账号添加，返回给用户的说明；不是别名时为 null */
function aliasHint(email: string): string | null {
  const kind = aliasBook.exactKind(email);
  return kind ? aliasLoginHint(kind) : null;
}

function newAccount(fields: Partial<MockAccount> & Pick<MockAccount, "email" | "provider">): MockAccount {
  const hint = aliasHint(fields.email);
  if (hint) throw appError("invalid", hint);
  return {
    id: nextAccountId++,
    displayName: null,
    channel: null,
    state: "new",
    probing: false,
    lastError: null,
    lastProbeAt: null,
    lastReceiveAt: null,
    lastReceiveOkAt: null,
    lastReceiveError: null,
    groupId: null,
    note: null,
    loginName: null,
    serverId: null,
    serverName: null,
    imapHost: null,
    imapPort: null,
    imapSecurity: null,
    clientId: null,
    unread: 0,
    fresh: 0,
    createdAt: Date.now(),
    autoReceive: false,
    proxy: { mode: "inherit" },
    usedAt: null,
    password: null,
    refreshToken: null,
    ...fields,
  };
}

// ---------- 通道探测任务 ----------

interface ProbeOutcome {
  ok: boolean;
  channel: Channel | null;
  error: string | null;
}

function decideProbe(account: MockAccount): ProbeOutcome {
  // 验收脚本预设的失败：命中一次就从名单里去掉，不取随机数
  const preset = probeControl().failEmails;
  const at = preset.indexOf(account.email.toLowerCase());
  if (at >= 0) {
    preset.splice(at, 1);
    return { ok: false, channel: null, error: account.provider === "microsoft" ? ERR_MS_PROBE[0] : ERR_CUSTOM[0] };
  }
  if (chance(FAIL_RATE)) {
    if (account.provider === "microsoft") {
      return chance(0.5)
        ? { ok: false, channel: null, error: ERR_MS_AUTH }
        : { ok: false, channel: null, error: ERR_MS_PROBE[chance(0.5) ? 0 : 1] };
    }
    return chance(0.5)
      ? { ok: false, channel: null, error: ERR_CUSTOM_AUTH }
      : { ok: false, channel: null, error: ERR_CUSTOM[chance(0.5) ? 0 : 1] };
  }
  if (account.provider === "microsoft") {
    return { ok: true, channel: account.channel ?? (chance(0.7) ? "imap" : "graph"), error: null };
  }
  return { ok: true, channel: "imap", error: null };
}

function applyProbe(account: MockAccount, outcome: ProbeOutcome): void {
  account.probing = false;
  account.lastProbeAt = Date.now();
  if (outcome.ok) {
    account.state = "ok";
    account.channel = outcome.channel;
    account.lastError = null;
    // 和后端一样：检测要先用刷新令牌换访问令牌，兑换成功就记下刷新时刻（不轮换令牌）
    if (account.provider === "microsoft" && account.refreshToken) simulateExchange(account, false);
    return;
  }
  const authFailed = outcome.error === ERR_MS_AUTH || outcome.error === ERR_CUSTOM_AUTH;
  account.state = authFailed ? "auth_required" : "error";
  account.lastError = outcome.error;
  if (!authFailed && account.provider === "microsoft") account.channel = null;
}

/** 进行中的模拟探测任务，值是叫停标记。和后端一样：叫停以后没开始测的不再测，正在测的测完 */
const probeJobs = new Map<string, { cancelled: boolean }>();

/** 启动一个模拟探测任务：把账号标为探测中，然后逐个延时出结果并发出进度事件。 */
function startProbeJob(ids: number[]): string {
  const jobId = uid("probe");
  const total = ids.length;
  const fast = total > 30;
  const control = { cancelled: false };
  probeJobs.set(jobId, control);
  for (const id of ids) {
    const account = accounts.find((a) => a.id === id);
    if (account) account.probing = true;
  }

  void (async () => {
    let done = 0;
    let ok = 0;
    let failed = 0;
    let stopped = 0;
    for (const [index, id] of ids.entries()) {
      // 叫停了：剩下的不再测，状态不变，清掉探测中的标记
      if (control.cancelled) {
        for (const rest of ids.slice(index)) {
          const account = accounts.find((a) => a.id === rest);
          if (!account) continue;
          account.probing = false;
          stopped += 1;
        }
        emit("accounts://changed", null);
        break;
      }
      await sleep(PROBE_MS > 0 ? PROBE_MS : fast ? between(60, 160) : between(220, 560));
      const account = accounts.find((a) => a.id === id);
      done += 1;
      // 探测途中被删除的账号：记为失败，保证进度能走完。
      if (!account) {
        failed += 1;
        emit("probe://progress", {
          jobId,
          done,
          total,
          accountId: id,
          email: "",
          ok: false,
          channel: null,
          error: "账号已被删除",
        });
        continue;
      }
      const outcome = decideProbe(account);
      applyProbe(account, outcome);
      if (outcome.ok) ok += 1;
      else failed += 1;
      emit("probe://progress", {
        jobId,
        done,
        total,
        accountId: account.id,
        email: account.email,
        ok: outcome.ok,
        channel: outcome.channel,
        error: outcome.error,
      });
      emit("accounts://changed", null);
    }
    probeJobs.delete(jobId);
    emit("probe://finished", { jobId, total, ok, failed, stopped });
    emit("accounts://changed", null);
  })();

  return jobId;
}

// ---------- 内置的服务器预设 ----------

const IMAP_PRESETS: Record<string, ImapPreset> = {
  "qq.com": {
    host: "imap.qq.com",
    port: 993,
    security: "tls",
    hint: "QQ 邮箱需要先在网页版“设置 → 账号”中开启 IMAP 服务，并使用授权码而不是登录密码",
  },
  "foxmail.com": {
    host: "imap.qq.com",
    port: 993,
    security: "tls",
    hint: "Foxmail 邮箱与 QQ 邮箱共用服务器，需要使用授权码而不是登录密码",
  },
  "163.com": {
    host: "imap.163.com",
    port: 993,
    security: "tls",
    hint: "网易邮箱需要开启 IMAP 服务并使用客户端授权码",
  },
  "126.com": {
    host: "imap.126.com",
    port: 993,
    security: "tls",
    hint: "网易邮箱需要开启 IMAP 服务并使用客户端授权码",
  },
  "yeah.net": { host: "imap.yeah.net", port: 993, security: "tls", hint: "网易邮箱需要开启 IMAP 服务并使用客户端授权码" },
  "gmail.com": {
    host: "imap.gmail.com",
    port: 993,
    security: "tls",
    hint: "Gmail 需要开启两步验证后生成“应用专用密码”",
  },
  "icloud.com": {
    host: "imap.mail.me.com",
    port: 993,
    security: "tls",
    hint: "iCloud 邮箱需要在 Apple 账户页面生成 App 专用密码",
  },
  "yahoo.com": { host: "imap.mail.yahoo.com", port: 993, security: "tls", hint: "Yahoo 邮箱需要生成应用密码" },
  "aliyun.com": { host: "imap.aliyun.com", port: 993, security: "tls", hint: null },
  "sina.com": { host: "imap.sina.com", port: 993, security: "tls", hint: "新浪邮箱需要先开启 IMAP 服务" },
};

// ---------- 邮局 ----------

const DOMAIN_RE = /^[a-z0-9-]+(\.[a-z0-9-]+)+$/;

function uniqueServerName(base: string): string {
  const taken = new Set(servers.map((server) => server.name.toLowerCase()));
  if (!taken.has(base.toLowerCase())) return base;
  for (let n = 2; ; n += 1) {
    const candidate = `${base} (${n})`;
    if (!taken.has(candidate.toLowerCase())) return candidate;
  }
}

function sameConnection(a: Pick<MockServer, "host" | "port" | "security">, b: Pick<MockServer, "host" | "port" | "security">): boolean {
  return a.host.toLowerCase() === b.host.toLowerCase() && a.port === b.port && a.security === b.security;
}

/**
 * 给一份服务器配置找到或新建邮局，并尽量把 domain 归到它名下
 * （域名已经属于别的邮局时不抢）。
 */
function ensureServer(
  config: Pick<MockServer, "host" | "port" | "security" | "acceptInvalidCerts">,
  domain: string,
): MockServer {
  let server = servers.find((item) => sameConnection(item, config));
  if (!server) {
    server = {
      id: nextServerId++,
      name: uniqueServerName(config.host),
      host: config.host,
      port: config.port,
      security: config.security,
      acceptInvalidCerts: config.acceptInvalidCerts,
      domains: [],
      smtp: null,
    };
    servers.push(server);
  }
  const owned = servers.some((item) => item.domains.includes(domain));
  if (domain && !owned) server.domains.push(domain);
  return server;
}

function normalizeServerInput(input: ServerInput): Omit<MockServer, "id"> {
  const name = input.name.trim();
  const host = input.host.trim();
  if (name === "") throw appError("invalid", "邮局名称不能为空");
  if (host === "") throw appError("invalid", "服务器地址不能为空");
  if (!Number.isInteger(input.port) || input.port < 1 || input.port > 65535) {
    throw appError("invalid", "端口必须是 1 到 65535 之间的整数");
  }
  const domains: string[] = [];
  for (const raw of input.domains) {
    const domain = raw.trim().toLowerCase().replace(/^@/, "");
    if (domain === "") continue;
    if (!DOMAIN_RE.test(domain)) throw appError("invalid", `“${raw}”不是有效的域名`);
    if (!domains.includes(domain)) domains.push(domain);
  }
  const smtp = input.smtp ? { ...input.smtp, host: input.smtp.host.trim() } : null;
  if (smtp && (!smtp.host || /[\s/]/.test(smtp.host) || !Number.isInteger(smtp.port) || smtp.port < 1 || smtp.port > 65535)) {
    throw appError("invalid", "请填写有效的发信地址和端口");
  }
  return { name, host, port: input.port, security: input.security, acceptInvalidCerts: input.acceptInvalidCerts, domains, smtp };
}

// ---------- 连接测试 ----------

interface ConnTarget {
  host: string;
  port: number;
  security: ImapSecurity;
  acceptInvalidCerts: boolean;
}

interface StepPlan {
  name: ConnTestStepName;
  ms: number;
  detail: string;
}

/**
 * 分步延时执行一次模拟的连接测试。
 * login 为 null 时只测连接、加密、问候三步（邮局的连通性测试）。
 */
async function runConnTest(target: ConnTarget, login: { name: string; password: string } | null, protocol: "imap" | "smtp" = "imap"): Promise<ConnTestReport> {
  const host = target.host.trim().toLowerCase();
  const plan: StepPlan[] = [
    { name: "connect", ms: between(140, 380), detail: `已连接 ${target.host}:${target.port}` },
    ...(target.security === "none"
      ? []
      : [
          {
            name: "tls" as const,
            ms: between(120, 320),
            detail: target.security === "tls" ? "TLS 1.3 握手完成" : "STARTTLS 升级完成",
          },
        ]),
    { name: "greeting", ms: between(30, 120), detail: protocol === "smtp" ? "220 SMTP 就绪；EHLO 已获响应" : "* OK IMAP4rev1 Service Ready" },
    ...(login
      ? [
          { name: "login" as const, ms: between(260, 620), detail: `已作为 ${login.name} 登录` },
          { name: "list" as const, ms: between(80, 240), detail: "共 6 个文件夹" },
        ]
      : []),
  ];

  // 决定在哪一步失败（如果要失败的话）。
  let failAt: ConnTestStepName | null = null;
  let failDetail = "";
  let failError = "";
  if (host.includes("timeout") || host.includes("bad")) {
    failAt = "connect";
    failDetail = "连接超时（10 秒内没有响应）";
    failError = `无法连接到 ${target.host}:${target.port}，请检查服务器地址、端口和网络`;
  } else if (login?.password === "wrong") {
    failAt = "login";
    failDetail = "NO [AUTHENTICATIONFAILED] Invalid credentials";
    failError = "登录失败：密码或授权码不正确";
  } else if (chance(FAIL_RATE)) {
    const candidates: [ConnTestStepName, string, string][] = [
      ["connect", "连接被拒绝", `无法连接到 ${target.host}:${target.port}，服务器拒绝了连接`],
      ["tls", "证书校验失败：证书链不受信任", "服务器证书校验失败。如果是自建服务器，可以开启“接受自签名证书”后重试"],
      ["login", "NO [AUTHENTICATIONFAILED] Invalid credentials", "登录失败：密码或授权码不正确"],
    ];
    const usable = candidates.filter(
      ([name]) => plan.some((step) => step.name === name) && !(name === "tls" && target.acceptInvalidCerts),
    );
    [failAt, failDetail, failError] = usable[Math.floor(Math.random() * usable.length)];
  }

  const steps: ConnTestStep[] = [];
  for (const step of plan) {
    const ms = Math.round(step.name === failAt && failDetail.includes("超时") ? 1800 : step.ms);
    await sleep(ms);
    if (step.name === failAt) {
      steps.push({ name: step.name, ok: false, ms, detail: failDetail });
      return { ok: false, steps, error: failError, folders: [] };
    }
    steps.push({ name: step.name, ok: true, ms, detail: step.detail });
  }
  return {
    ok: true,
    steps,
    error: null,
    folders: login ? ["INBOX", "Sent", "Drafts", "Junk", "Trash", "Archive"] : [],
  };
}

/** 校验添加单个账号的输入，并给出实际要连接的服务器。 */
function resolveImapConfig(config: ImapConfigInput): ConnTarget & { serverId: number | null } {
  if (!EMAIL_RE.test(config.email.trim())) throw appError("invalid", "邮箱地址格式不正确");
  const domain = domainOf(config.email);
  if (isApplePrivateDomain(domain)) throw appError("invalid", applePrivateMailHint);
  const hint = aliasHint(config.email);
  if (hint) throw appError("invalid", hint);
  const host = config.host?.trim();
  const server = config.serverId != null ? findServer(config.serverId)
    : !host ? servers.find((s) => s.domains.includes(domain)) : undefined;
  if (mockMicrosoftDomain(domain) || usesMicrosoftMail("", server?.host ?? host)) {
    throw appError("invalid", "请使用微软登录或四段式导入");
  }
  if (config.password === "") throw appError("invalid", "密码不能为空");
  if (server) return { serverId: server.id, host: server.host, port: server.port, security: server.security, acceptInvalidCerts: server.acceptInvalidCerts };
  if (config.serverId != null) throw appError("invalid", "所选的邮局不存在，可能已经被删除");
  if (!host) throw appError("invalid", "没有匹配该域名的邮局，请手动选择邮局");
  const port = config.port ?? 993;
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    throw appError("invalid", "端口必须是 1 到 65535 之间的整数");
  }
  return { serverId: null, host, port, security: config.security ?? "tls", acceptInvalidCerts: config.acceptInvalidCerts ?? false };
}

// ---------- 导入 ----------
// 解析规则在 importParse.ts（和 Rust 的 crates/core/src/import.rs 逐字对应）；
// 这里补上邮局匹配、和库里已有账号比较凭据、按勾选写入，对应 crates/core/src/service/importing.rs。

const EMAIL_RE = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;
const GUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

type ImportTarget =
  | { kind: "server"; server: MockServer }
  | { kind: "preset"; preset: ImapPreset; domain: string }
  | { kind: "unmatched"; domain: string }
  /** 域名归属的邮局是微软收信服务器，不能用密码登录 */
  | { kind: "microsoftHost"; domain: string; server: string };

type ImportEntry =
  | { kind: "microsoft"; entry: ParsedMicrosoft }
  | { kind: "password"; entry: ParsedPassword };

interface PlannedRow {
  item: ImportEntry;
  status: ImportRowStatus;
  /** 二段式新账号的邮局 */
  target: ImportTarget | null;
  /** 库里已有的同一个邮箱 */
  account: MockAccount | null;
  /** 和库里比，哪几项凭据不同 */
  changes: { password: boolean; token: boolean; client: boolean };
}

interface ImportPlan {
  parsed: ParsedImport;
  rows: PlannedRow[];
}

const ROW_REASONS: Partial<Record<ImportRowStatus, string>> = {
  same: "库里已有这个账号，凭据相同",
  rotated: "库里已有这个账号，本机换过新令牌，文件里的可能是旧令牌",
  conflict: "库里已有这个邮箱，但一个是微软授权、一个是密码登录，不能覆盖",
};

/** 参与登录的凭据有没有变。微软账号的密码只是存档，只变了它不用重新验证 */
function reauth(row: PlannedRow): boolean {
  return row.item.kind === "password" ? row.changes.password : row.changes.token || row.changes.client;
}

/** 凭据有变化的行的说明：只写哪几项不同，不带内容 */
function changedReason(row: PlannedRow): string {
  if (!reauth(row)) return "库里已有这个账号，只有存档的密码和文件里的不同；微软账号的密码不参与登录，更新后不用重新测试";
  const items = ([[row.changes.password, "密码"], [row.changes.token, "令牌"], [row.changes.client, "client_id"]] as const)
    .filter(([changed]) => changed)
    .map(([, item]) => item);
  return `库里已有这个账号，和文件里不同的有：${items.join("、")}`;
}

function compareExisting(item: ImportEntry, account: MockAccount): PlannedRow {
  const changes = { password: false, token: false, client: false };
  const row: PlannedRow = { item, status: "changed", target: null, account, changes };
  if (account.provider !== (item.kind === "microsoft" ? "microsoft" : "imap")) return { ...row, status: "conflict" };
  if (item.kind === "password") {
    changes.password = account.password !== item.entry.password;
  } else {
    const entry = item.entry;
    changes.client = (account.clientId ?? BUILTIN_CLIENT_ID).toLowerCase() !== entry.clientId;
    changes.token = account.refreshToken !== entry.refreshToken;
    // 文件里没写密码时保留原有的密码，不算变化
    changes.password = entry.password !== "" && account.password !== entry.password;
  }
  if (!changes.password && !changes.token && !changes.client) row.status = "same";
  else if (changes.token && tokenStatuses.get(account)?.lastRotatedAt) row.status = "rotated";
  return row;
}

/** 解析并决定每一行怎么处理：已存在的和库里比较凭据，二段式的新行找邮局。按行号排。 */
function planImport(text: string, options: ImportOptions | undefined): ImportPlan {
  if (tooManyLines(text)) throw appError("invalid", `一次最多导入 ${MAX_LINES} 行，请分批导入`);
  const forced = options?.serverId != null ? findServer(options.serverId) : undefined;
  if (options?.serverId != null && !forced) throw appError("invalid", "所选的邮局不存在，可能已被删除");
  if (options?.groupId != null && !groups.some((group) => group.id === options.groupId)) {
    throw appError("invalid", "所选的分组不存在，可能已被删除");
  }
  const parsed = parseImportText(text, {
    isMicrosoft: (email) => mockMicrosoftDomain(domainOf(email)),
    aliasHint,
    relayHint: (domain) => (isApplePrivateDomain(domain) ? applePrivateMailHint : null),
  });
  const items: ImportEntry[] = [
    ...parsed.microsoft.map((entry) => ({ kind: "microsoft" as const, entry })),
    ...parsed.password.map((entry) => ({ kind: "password" as const, entry })),
  ].sort((a, b) => a.entry.lineNo - b.entry.lineNo);

  const rows = items.map((item): PlannedRow => {
    const changes = { password: false, token: false, client: false };
    const account = findByEmail(item.entry.email);
    if (account) return compareExisting(item, account);
    if (item.kind === "microsoft") return { item, status: "new", target: null, account: null, changes };
    // 二段式：手动指定的邮局 > 域名归属的邮局 > 内置预设
    const domain = domainOf(item.entry.email);
    // 手动指定的邮局对所有二段式的行都生效，不能用就整批报错；按域名找到的只影响这一行
    if (forced && usesMicrosoftMail("", forced.host)) throw appError("invalid", "微软收信服务器需要微软授权，请使用微软登录或四段式导入");
    const saved = forced ?? servers.find((server) => server.domains.includes(domain));
    const target: ImportTarget = saved
      ? usesMicrosoftMail("", saved.host)
        ? { kind: "microsoftHost", domain, server: saved.name }
        : { kind: "server", server: saved }
      : !MANAGED_DOMAINS.has(domain) && IMAP_PRESETS[domain]
        ? { kind: "preset", preset: IMAP_PRESETS[domain], domain }
        : { kind: "unmatched", domain };
    const usable = target.kind === "server" || target.kind === "preset";
    return { item, status: usable ? "new" : "unmatched", target, account: null, changes };
  });
  return { parsed, rows };
}

/** 新行将使用的邮局：预设和某个已保存的邮局配置相同时，导入时直接复用它 */
function targetServer(target: ImportTarget | null): { id: number | null; name: string } | null {
  if (!target || target.kind === "unmatched" || target.kind === "microsoftHost") return null;
  if (target.kind === "server") return { id: target.server.id, name: target.server.name };
  const saved = servers.find((server) => sameConnection(server, target.preset));
  return saved ? { id: saved.id, name: saved.name } : { id: null, name: target.preset.host };
}

function previewRows(plan: ImportPlan): ImportRow[] {
  const rows: ImportRow[] = plan.rows.map((planned) => {
    const { item, status, target, account } = planned;
    const server = status === "new" ? targetServer(target) : null;
    return {
      lineNo: item.entry.lineNo,
      email: item.entry.email,
      kind: item.kind,
      delimiter: item.entry.delimiter,
      serverId: server?.id ?? null,
      serverName: server?.name ?? null,
      status,
      accountId: account?.id ?? null,
      firstLine: null,
      reason: target?.kind === "unmatched"
        ? `找不到 ${target.domain} 对应的邮局，可以在上面指定邮局，或先到邮局管理里添加`
        : target?.kind === "microsoftHost"
          ? `${target.domain} 归属的邮局“${target.server}”是微软收信服务器，要用四段式或微软登录导入；也可以在上面指定别的邮局`
          : status === "changed" ? changedReason(planned) : ROW_REASONS[status] ?? null,
      note: item.entry.note,
    };
  });
  for (const line of plan.parsed.invalid) {
    rows.push({ lineNo: line.lineNo, email: line.preview || null, kind: null, delimiter: line.delimiter, serverId: null, serverName: null,
      status: "invalid", accountId: null, firstLine: null, reason: line.reason, note: null });
  }
  for (const line of plan.parsed.duplicateLines) {
    rows.push({ lineNo: line.lineNo, email: line.email, kind: null, delimiter: line.delimiter, serverId: null, serverName: null,
      status: "duplicate", accountId: null, firstLine: line.firstLine, reason: `和第 ${line.firstLine} 行的邮箱重复，只导入第 ${line.firstLine} 行`, note: null });
  }
  return rows.sort((a, b) => a.lineNo - b.lineNo);
}

/** 核对勾选的行：行号要在、邮箱要对得上、那一行现在还能导入。文案和后端一致。 */
function checkPicks(plan: ImportPlan, picks: ImportPick[]): Set<number> {
  const byLine = new Map(previewRows(plan).map((row) => [row.lineNo, row]));
  const lines = new Set<number>();
  for (const pick of picks) {
    const mismatch = () => appError("invalid", `导入内容和预检时不一致（第 ${pick.lineNo} 行），请等预检刷新后再导入`);
    const row = byLine.get(pick.lineNo);
    if (!row) throw mismatch();
    if (["invalid", "duplicate", "unmatched", "conflict"].includes(row.status)) {
      throw appError("invalid", `第 ${pick.lineNo} 行现在不能导入：${row.reason ?? ""}，请重新预检`);
    }
    if (row.email?.toLowerCase() !== pick.email.trim().toLowerCase()) throw mismatch();
    lines.add(pick.lineNo);
  }
  return lines;
}

function summarizeTargets(rows: PlannedRow[]): { servers: ImportServerCount[]; unmatched: ImportDomainCount[] } {
  const counts = new Map<string, ImportServerCount>();
  const unmatched = new Map<string, ImportDomainCount>();
  for (const { target } of rows) {
    if (!target) continue;
    if (target.kind === "unmatched" || target.kind === "microsoftHost") {
      const item = unmatched.get(target.domain) ?? { domain: target.domain, count: 0 };
      item.count += 1;
      unmatched.set(target.domain, item);
      continue;
    }
    const server = targetServer(target);
    if (!server) continue;
    const key = server.id !== null ? `s:${server.id}` : `p:${server.name}`;
    const item = counts.get(key) ?? { serverId: server.id, name: server.name, count: 0 };
    item.count += 1;
    counts.set(key, item);
  }
  return { servers: [...counts.values()], unmatched: [...unmatched.values()] };
}

// ---------- 导出 ----------

function buildExport(ids: number[] | null): { lines: string[]; skipped: ExportSkipped[] } {
  const byId = new Map(accounts.map(account => [account.id, account]));
  const lines: string[] = [];
  const skipped: ExportSkipped[] = [];
  for (const id of new Set(ids ?? byId.keys())) {
    const account = byId.get(id);
    if (!account) { skipped.push({ email: `账号 #${id}`, reason: "账号已不存在" }); continue; }
    const ms = account.provider === "microsoft";
    if (ms ? !account.refreshToken : !account.password) {
      skipped.push({ email: account.email, reason: ms ? "没有保存刷新令牌" : "没有保存密码" });
      continue;
    }
    const fields = [account.email, account.password ?? ""];
    if (ms) fields.push(account.clientId ?? BUILTIN_CLIENT_ID, account.refreshToken!);
    if (fields.some(s => s.trim() !== s || s.includes(SEPARATOR) || /[\r\n]/.test(s))) {
      skipped.push({ email: account.email, reason: "字段不符合可还原的导入格式" });
      continue;
    }
    lines.push(fields.join(SEPARATOR));
  }
  return { lines, skipped };
}

// ---------- 微软登录 ----------

interface ActiveFlow {
  flowId: string;
  timer: ReturnType<typeof setTimeout>;
}

let activeFlow: ActiveFlow | null = null;

const MS_LOGIN_ERRORS = [
  "登录未完成：授权页面已关闭或等待超时",
  "微软拒绝了授权请求（access_denied）：用户取消了授权",
];

function finishMsLogin(flowId: string, mode: "imap" | "graph", loginHint: string | undefined): void {
  if (activeFlow?.flowId !== flowId) return;
  activeFlow = null;

  if (chance(FAIL_RATE)) {
    const failed: MsLoginFinishedEvent = {
      flowId,
      ok: false,
      cancelled: false,
      account: null,
      error: MS_LOGIN_ERRORS[chance(0.5) ? 0 : 1],
    };
    emit("auth://ms-finished", failed);
    return;
  }

  if (loginHint && (isApplePrivateDomain(domainOf(loginHint)) || aliasHint(loginHint))) {
    emit("auth://ms-finished", { flowId, ok: false, cancelled: false, account: null, error: aliasHint(loginHint) ?? applePrivateMailHint });
    return;
  }

  // 申请 IMAP 权限时，少数账号最终只能走 Graph，用来演示“自动探测”。
  const channel: Channel = mode === "graph" ? "graph" : chance(0.85) ? "imap" : "graph";
  let account = loginHint ? findByEmail(loginHint) : undefined;
  if (account) {
    tokenStatuses.delete(account);
    account.refreshToken = fakeRefreshToken(Math.random);
    account.state = "ok";
    account.channel = channel;
    account.lastError = null;
    account.probing = false;
    // 和后端一样：登录完成后探测一次通道
    account.lastProbeAt = Date.now();
  } else {
    account = newAccount({
      email: loginHint?.trim() || `user${Math.floor(between(1000, 9999))}@outlook.example.com`,
      provider: "microsoft",
      channel,
      state: "ok",
      lastProbeAt: Date.now(),
      refreshToken: fakeRefreshToken(Math.random),
    });
    accounts.push(account);
  }
  // 和后端一样：登录后的那次检测要用新的刷新令牌换访问令牌，兑换成功就记下刷新时刻（不轮换令牌）。
  // 重新登录的旧记录上面已经清掉，这里记的是新令牌的
  simulateExchange(account, false);
  emit("accounts://changed", null);
  emit("auth://ms-finished", {
    flowId,
    ok: true,
    cancelled: false,
    account: toDto(account),
    error: null,
  });
}

// ---------- Api ----------

// 转发规则要查代理清单，代理清单删代理前要问转发规则：两边都用函数取对方，调用时都已建好
const forward = createMockForward(() => accounts, () => groups, () => proxyHosts(), emit);
const { hosts: proxyHosts, ...proxyApi } = createMockProxy(() => accounts, () => groups, () => mockApi.receiveSettings().then((settings) => settings.proxyPool),
  (what) => emit(what === "accounts" ? "accounts://changed" : "groups://changed", null), () => forward.proxyIdsInUse());

const { mailRows, attachmentStore, deliverCode, haltReceive, forgetAccounts: forgetFailures, ...receiveApi } = createMockReceive(() => accounts, id => {
  const account = accounts.find(a => a.id === id);
  if (account?.provider !== "microsoft" || !account.refreshToken) return;
  if ((tokenStatuses.get(account)?.accessExpiresAt ?? 0) <= Date.now() + 300_000) simulateExchange(account, false);
}, aliasBook.aliasesOf, emit, (rows) => forward.arrived(rows));

// 等验证码：示例验证码邮件按 mockWatchControl 的设置到达
const watchApi = createMockWatch({ accounts: () => accounts, deliver: deliverCode, rows: () => mailRows(), emit });

// 附件：清单来自示例邮件，"保存"只记在内存里的虚拟文件夹
const attachmentApi = createMockAttachments(emit, attachmentStore);

// 备份与恢复：估算按模拟账号数和收下来的邮件数算；生成时记下本地 API 开没开，恢复前等正在进行的收取结束
const { enabled: localApiEnabled, ...localApi } = createMockLocalApi();
const backup = createMockBackup({
  accounts: () => accounts.length, mails: () => mailRows().length, emit, localApiEnabled,
  receiving: async () => (await receiveApi.receiveStatus())?.running ?? false,
  stopReceiving: haltReceive,
});

export const mockApi: Api = {
  appVersion: async () => __APP_VERSION__,
  // 浏览器不请求 GitHub，预览中的状态明确标为模拟结果。
  checkAppUpdate: async () => ({ status: "noRelease", latestVersion: null }),
  openAppReleases: async () => { window.open("https://github.com/lovezm/FreeMail/releases", "_blank", "noopener,noreferrer"); },
  ...createMockStartup(),
  ...receiveApi,
  ...attachmentApi,
  ...watchApi,
  copySensitive: async (text) => navigator.clipboard.writeText(await text),
  ...localApi,
  ...proxyApi,
  ...forward.api,
  ...aliasBook.api,
  ...backup,

  // ---------- 账号 ----------

  async accountList() {
    await sleep(between(180, 320));
    return accounts.map(toDto);
  },

  async accountRemove(ids) {
    await sleep(between(160, 300));
    const doomed = new Set(ids);
    accounts = accounts.filter((account) => !doomed.has(account.id));
    aliasBook.forget(doomed);
    // 和后端一样：收取失败名单里不再留着删掉的账号
    if (forgetFailures(doomed)) emit("receive://changed", null);
    emit("accounts://changed", null);
    emit("servers://changed", null);
  },

  async accountReprobe(ids) {
    await sleep(120);
    const targets = accounts.filter((account) => ids.includes(account.id));
    if (targets.length === 0) throw appError("invalid", "没有可检测的账号");
    const jobId = startProbeJob(targets.map((account) => account.id));
    emit("accounts://changed", null);
    return { jobId };
  },

  async probeCancel(jobId) {
    const job = probeJobs.get(jobId);
    if (job) job.cancelled = true;
  },

  async accountUpdate(id, edit) {
    await sleep(between(200, 380));
    const account = accounts.find((item) => item.id === id);
    if (!account) throw appError("invalid", "账号不存在，可能已经被删除");
    if (edit.groupId !== null && !groups.some((group) => group.id === edit.groupId)) {
      throw appError("invalid", "所选的分组不存在，可能已经被删除");
    }

    const note = cleanAccountNote(edit.note);
    let needsProbe = false;
    let serverChanged = false;
    if (account.provider === "microsoft") {
      const supplied = edit.clientId?.trim().toLowerCase() || null;
      const clientId = supplied === BUILTIN_CLIENT_ID ? null : supplied;
      if (clientId !== null && !GUID_RE.test(clientId)) throw appError("invalid", "client_id 不是有效的 GUID");
      if (edit.refreshToken !== undefined && (!edit.refreshToken.trim() || /\s/.test(edit.refreshToken.trim()))) {
        throw appError("invalid", "刷新令牌为空或含有空白字符");
      }
      const appChanged = (clientId ?? BUILTIN_CLIENT_ID) !== (account.clientId ?? BUILTIN_CLIENT_ID).toLowerCase();
      needsProbe = appChanged || edit.refreshToken !== undefined;
      if (appChanged || (edit.refreshToken !== undefined && edit.refreshToken.trim() !== account.refreshToken)) tokenStatuses.delete(account);
      if (appChanged) account.clientId = clientId;
      if (edit.password !== undefined) account.password = edit.password === "" ? null : edit.password;
      if (edit.refreshToken !== undefined) account.refreshToken = edit.refreshToken.trim();
    } else {
      const server = findServer(edit.serverId);
      if (!server) throw appError("invalid", "自定义账号必须选择一个邮局");
      if (usesMicrosoftMail("", server.host)) throw appError("invalid", "微软收信服务器需要微软授权，请使用微软登录或四段式导入");
      if (edit.password !== undefined && edit.password === "") throw appError("invalid", "密码不能为空");
      const name = edit.loginName?.trim() || null;
      const loginName = name?.toLowerCase() === account.email.toLowerCase() ? null : name;
      needsProbe = loginName !== account.loginName || edit.password !== undefined;
      if (server.id !== account.serverId) {
        needsProbe = true;
        serverChanged = true;
      }
      account.loginName = loginName;
      account.serverId = server.id;
      if (edit.password !== undefined) account.password = edit.password;
    }
    account.groupId = edit.groupId;
    account.note = note;

    const jobId = needsProbe ? startProbeJob([account.id]) : null;
    emit("accounts://changed", null);
    if (serverChanged) emit("servers://changed", null);
    return { account: toDto(account), jobId };
  },

  async accountSecrets(id) {
    await sleep(between(180, 360));
    const account = accounts.find((item) => item.id === id);
    if (!account) throw appError("invalid", "账号不存在，可能已经被删除");
    if (chance(FAIL_RATE / 4)) throw appError("keyring", "读取系统钥匙串失败，请稍后重试");
    return {
      password: account.password,
      refreshToken: account.refreshToken,
      clientId: account.provider === "microsoft" ? (account.clientId ?? BUILTIN_CLIENT_ID) : null,
    };
  },

  async accountTokenStatus(id) {
    return { ...(tokenStatuses.get(microsoftAccount(id)) ?? emptyTokenStatus()) };
  },

  async accountTokenRefresh(id) {
    const account = microsoftAccount(id);
    const previous = account.refreshToken, client = account.clientId;
    await sleep(between(220, 350));
    if (microsoftAccount(id) !== account || account.refreshToken !== previous || account.clientId !== client)
      throw appError("invalid", "账号授权资料已变化，请重新操作");
    if (!previous || account.state === "auth_required") throw appError("auth", "示例授权需要重新登录");
    if (chance(FAIL_RATE)) throw appError("network", "模拟网络连接失败");
    return simulateExchange(account, true);
  },

  async accountSetNote(ids, rawNote) {
    await sleep(between(80, 160));
    const note = cleanAccountNote(rawNote);
    const selected = new Set(ids);
    if (!selected.size) throw appError("invalid", "没有选中任何账号");
    const targets = accounts.filter((a) => selected.has(a.id));
    if (targets.length !== selected.size) throw appError("invalid", "所选账号已发生变化，请重新选择后再修改备注");
    targets.forEach((a) => { a.note = note; });
    emit("accounts://changed", null);
    return targets.length;
  },

  async accountSetAutoReceive(ids, on) {
    await sleep(between(60, 120));
    const selected = new Set(ids);
    if (!selected.size) throw appError("invalid", "请先选择要设置自动收取的邮箱");
    const targets = accounts.filter((a) => selected.has(a.id));
    if (targets.length !== selected.size) throw appError("invalid", "所选账号已发生变化，请重新选择后再设置自动收取");
    targets.forEach((a) => { a.autoReceive = on; });
    emit("accounts://changed", null);
    return targets.length;
  },

  async accountSetUsed(ids, used) {
    const control = usedControl();
    await sleep(control.delayMs ?? between(60, 120));
    const selected = new Set(ids);
    if (!selected.size) throw appError("invalid", "请先选择要标记的邮箱");
    const targets = accounts.filter((a) => selected.has(a.id));
    if (targets.length !== selected.size) throw appError("invalid", "所选邮箱已发生变化，请重新选择后再标记");
    if (control.failures > 0) {
      control.failures -= 1;
      throw appError("db", "模拟写库失败");
    }
    const now = Date.now();
    targets.forEach((a) => { a.usedAt = used ? (a.usedAt ?? now) : null; });
    emit("accounts://changed", null);
    return targets.length;
  },

  // 按 N 取号：只在仍未用时标上；和后端一样，成败都让界面刷新。写库耗时和失败次数与 accountSetUsed 共用
  async accountTake(id) {
    const control = usedControl();
    await sleep(control.delayMs ?? between(60, 120));
    const account = accounts.find((a) => a.id === id);
    if (!account) throw appError("not_found", "账号已移除");
    if (control.failures > 0) {
      control.failures -= 1;
      throw appError("db", "模拟写库失败");
    }
    if (control.stolen > 0) {
      // 模拟本地 API 的脚本抢先一步领走：库里已是已用，时刻比这次稍早
      control.stolen -= 1;
      account.usedAt = account.usedAt ?? Date.now() - 50;
      emit("accounts://changed", null);
      return false;
    }
    if (account.usedAt !== null) {
      emit("accounts://changed", null);
      return false;
    }
    account.usedAt = Date.now();
    emit("accounts://changed", null);
    return true;
  },

  async accountSetGroup(ids, groupId) {
    await sleep(between(120, 240));
    if (groupId !== null && !groups.some((group) => group.id === groupId)) {
      throw appError("invalid", "所选的分组不存在，可能已经被删除");
    }
    const wanted = new Set(ids);
    for (const account of accounts) {
      if (wanted.has(account.id)) account.groupId = groupId;
    }
    emit("accounts://changed", null);
  },

  async accountExport(ids) {
    await sleep(between(200, 400));
    const { lines, skipped } = buildExport(ids);
    return { text: lines.join("\n"), exported: lines.length, skipped };
  },

  async accountExportCopy(ids) {
    const { lines, skipped } = buildExport(ids);
    if (lines.length) await navigator.clipboard.writeText(lines.join("\n"));
    return { exported: lines.length, skipped };
  },

  async accountExportSave(ids) {
    // 真实后端在这里弹出系统的保存对话框；这里用一段延时代替，并偶尔模拟用户点了取消
    await sleep(between(500, 900));
    if (chance(FAIL_RATE)) return { saved: false, path: null, exported: 0, skipped: [] };
    const { lines, skipped } = buildExport(ids);
    if (!lines.length) return { saved: false, path: null, exported: 0, skipped };
    const stamp = new Date().toISOString().slice(0, 10).replace(/-/g, "");
    return {
      saved: true,
      path: `/Users/demo/Documents/freemail-accounts-${stamp}.txt`,
      exported: lines.length,
      skipped,
    };
  },

  // ---------- 分组 ----------

  async groupList() {
    await sleep(between(100, 200));
    return groups.map((group) => ({ ...group }));
  },

  async groupCreate(name) {
    await sleep(between(120, 240));
    const trimmed = name.trim();
    if (trimmed === "") throw appError("invalid", "分组名称不能为空");
    if (groups.some((group) => group.name.toLowerCase() === trimmed.toLowerCase())) {
      throw appError("invalid", `已经有一个叫“${trimmed}”的分组`);
    }
    const group: GroupDto = { id: nextGroupId++, name: trimmed, proxy: { mode: "inherit" } };
    groups.push(group);
    emit("groups://changed", null);
    return { ...group };
  },

  async groupRename(id, name) {
    await sleep(between(120, 240));
    const group = groups.find((item) => item.id === id);
    if (!group) throw appError("invalid", "分组不存在，可能已经被删除");
    const trimmed = name.trim();
    if (trimmed === "") throw appError("invalid", "分组名称不能为空");
    if (groups.some((item) => item.id !== id && item.name.toLowerCase() === trimmed.toLowerCase())) {
      throw appError("invalid", `已经有一个叫“${trimmed}”的分组`);
    }
    group.name = trimmed;
    emit("groups://changed", null);
    return { ...group };
  },

  async groupRemove(id) {
    await sleep(between(140, 260));
    if (!groups.some((group) => group.id === id)) throw appError("invalid", "分组不存在，可能已经被删除");
    groups = groups.filter((group) => group.id !== id);
    for (const account of accounts) {
      if (account.groupId === id) account.groupId = null;
    }
    emit("groups://changed", null);
    emit("accounts://changed", null);
  },

  // ---------- 邮局 ----------

  async serverList() {
    await sleep(between(100, 220));
    return servers.map(toServerDto);
  },

  async serverSave(input) {
    await sleep(between(220, 420));
    const next = normalizeServerInput(input);
    const editing = input.id != null ? findServer(input.id) : undefined;
    if (input.id != null && !editing) throw appError("invalid", "邮局不存在，可能已经被删除");

    const sameName = servers.find(
      (server) => server.id !== editing?.id && server.name.toLowerCase() === next.name.toLowerCase(),
    );
    if (sameName) throw appError("invalid", `已经有一个叫“${sameName.name}”的邮局`);
    for (const domain of next.domains) {
      const owner = servers.find((server) => server.id !== editing?.id && server.domains.includes(domain));
      if (owner) throw appError("invalid", `域名 ${domain} 已经归属邮局“${owner.name}”，一个域名只能归属一个邮局`);
    }

    if (!editing) {
      const created: MockServer = { id: nextServerId++, ...next };
      servers.push(created);
      emit("servers://changed", null);
      return { server: toServerDto(created), jobId: null };
    }

    const connectionChanged =
      !sameConnection(editing, next) || editing.acceptInvalidCerts !== next.acceptInvalidCerts;
    Object.assign(editing, next);
    const users = accounts.filter((account) => account.serverId === editing.id).map((account) => account.id);
    const jobId = connectionChanged && users.length > 0 ? startProbeJob(users) : null;
    emit("servers://changed", null);
    // 账号上的邮局名称、地址等只读字段跟着变了
    if (users.length > 0) emit("accounts://changed", null);
    return { server: toServerDto(editing), jobId };
  },

  async serverRemove(id) {
    await sleep(between(160, 300));
    const server = findServer(id);
    if (!server) throw appError("invalid", "邮局不存在，可能已经被删除");
    const users = accounts.filter((account) => account.serverId === id).length;
    if (users > 0) throw appError("invalid", `还有 ${users} 个账号在使用“${server.name}”，不能删除`);
    servers = servers.filter((item) => item.id !== id);
    emit("servers://changed", null);
  },

  async serverTest(input, protocol = "imap") {
    const target = protocol === "smtp" ? input.smtp : input;
    if (!target?.host.trim() || !Number.isInteger(target.port) || target.port < 1 || target.port > 65535) {
      throw appError("invalid", "请填写有效的服务器地址和端口");
    }
    return runConnTest({ ...target, acceptInvalidCerts: input.acceptInvalidCerts }, null, protocol);
  },

  // ---------- 导入 ----------

  async importPreview(text, options) {
    await sleep(between(80, 180));
    const plan = planImport(text, options);
    const fresh = plan.rows.filter((row) => row.status === "new");
    const microsoft = fresh.filter((row) => row.item.kind === "microsoft");
    const password = fresh.filter((row) => row.item.kind === "password");
    const preview: ImportPreview = {
      total: plan.parsed.total,
      valid: fresh.length,
      microsoft: microsoft.length,
      ...summarizeTargets(plan.rows),
      invalid: plan.parsed.invalid.map(({ lineNo, reason, preview, delimiter }) => ({ lineNo, reason, preview, delimiter })),
      duplicates: plan.parsed.duplicates,
      existing: plan.rows.filter((row) => row.account !== null).length,
      sample: [...microsoft, ...password].slice(0, 5).map((row) => row.item.entry.email),
      rows: previewRows(plan),
      header: plan.parsed.header,
      updatable: plan.rows.filter((row) => row.status === "changed" || row.status === "rotated").length,
    };
    return preview;
  },

  async importRun(text, options, choice) {
    await sleep(between(300, 520));
    const plan = planImport(text, options);
    const picked = choice?.picks ? checkPicks(plan, choice.picks) : null;
    const updateExisting = choice?.updateExisting ?? false;
    const selected = (row: PlannedRow) => (picked ? picked.has(row.item.entry.lineNo) : row.status !== "rotated");
    const groupId = options?.groupId ?? null;
    const result: ImportRunResult = {
      added: [], updated: [], archived: [], skippedExisting: 0, skippedSame: 0, unselected: 0,
      invalid: plan.parsed.invalid.length, unmatched: 0, jobId: null,
    };
    let serversTouched = false;

    for (const row of plan.rows) {
      const { item, status, account, changes } = row;
      if (status === "unmatched") { result.unmatched += 1; continue; }
      if (status === "same") { result.skippedExisting += 1; result.skippedSame += 1; continue; }
      if (status === "conflict") { result.skippedExisting += 1; continue; }
      if ((status === "changed" || status === "rotated") && !updateExisting) { result.skippedExisting += 1; continue; }
      if (!selected(row)) { result.unselected += 1; continue; }
      if (account) {
        // 只更新密码、令牌和 client_id，不动分组、邮局和备注；文件里没写密码的微软账号保留原密码
        if (changes.password) account.password = item.entry.password;
        if (item.kind === "microsoft") {
          if (changes.token) account.refreshToken = item.entry.refreshToken;
          if (changes.client) account.clientId = item.entry.clientId;
          if (changes.token || changes.client) tokenStatuses.delete(account);
        }
        // 微软账号只换了存档密码：不参与登录，状态不变，不用重新测试
        if (!reauth(row)) {
          result.archived.push(account.id);
          continue;
        }
        account.state = "new";
        account.lastError = null;
        result.updated.push(account.id);
        continue;
      }
      let created: MockAccount;
      if (item.kind === "microsoft") {
        created = newAccount({
          email: item.entry.email,
          provider: "microsoft",
          groupId,
          note: item.entry.note,
          clientId: item.entry.clientId,
          password: item.entry.password === "" ? null : item.entry.password,
          refreshToken: item.entry.refreshToken,
        });
      } else {
        const target = row.target;
        if (!target || target.kind === "unmatched" || target.kind === "microsoftHost") continue;
        // 内置预设在这里落地成邮局（已有相同配置的就复用）
        const server = target.kind === "server"
          ? target.server
          : ensureServer({ host: target.preset.host, port: target.preset.port, security: target.preset.security, acceptInvalidCerts: false }, target.domain);
        serversTouched = true;
        created = newAccount({ email: item.entry.email, provider: "imap", groupId, note: item.entry.note, serverId: server.id, password: item.entry.password });
      }
      accounts.push(created);
      result.added.push(created.id);
    }

    const written = [...result.added, ...result.updated];
    if (written.length > 0 && choice?.probe !== false) result.jobId = startProbeJob(written);
    if (written.length > 0 || result.archived.length > 0) emit("accounts://changed", null);
    if (serversTouched) emit("servers://changed", null);
    return result;
  },

  // ---------- 微软登录 ----------

  async msLoginStart(options) {
    await sleep(180);
    if (activeFlow) {
      // 同一时间只保留一个登录流程，旧的按取消处理。
      const previous = activeFlow;
      clearTimeout(previous.timer);
      activeFlow = null;
      emit("auth://ms-finished", {
        flowId: previous.flowId,
        ok: false,
        cancelled: true,
        account: null,
        error: null,
      });
    }
    const flowId = uid("flow");
    const mode = options?.mode ?? "imap";
    const loginHint = options?.loginHint;
    const timer = setTimeout(() => finishMsLogin(flowId, mode, loginHint), between(1900, 2500));
    activeFlow = { flowId, timer };
    return { flowId };
  },

  async msLoginCancel(flowId) {
    await sleep(60);
    if (activeFlow?.flowId !== flowId) return;
    clearTimeout(activeFlow.timer);
    activeFlow = null;
    emit("auth://ms-finished", { flowId, ok: false, cancelled: true, account: null, error: null });
  },

  // ---------- 单个自定义账号 ----------

  async imapPreset(email) {
    await sleep(between(120, 260));
    const domain = domainOf(email);
    if (!domain || isApplePrivateDomain(domain) || aliasBook.exactKind(email)) return null;
    return IMAP_PRESETS[domain] ?? null;
  },

  async imapTest(config) {
    const target = resolveImapConfig(config);
    return runConnTest(target, { name: config.loginName?.trim() || config.email.trim(), password: config.password });
  },

  async imapAdd(config) {
    const target = resolveImapConfig(config);
    const email = config.email.trim();
    if (findByEmail(email)) throw appError("invalid", `账号 ${email} 已经存在`);
    if (config.groupId != null && !groups.some((group) => group.id === config.groupId)) {
      throw appError("invalid", "所选的分组不存在，可能已经被删除");
    }
    const report = await runConnTest(target, { name: config.loginName?.trim() || email, password: config.password });
    if (!report.ok) {
      const failedStep = report.steps.find((step) => !step.ok);
      throw appError(failedStep?.name === "login" ? "auth" : "network", report.error ?? "连接测试未通过");
    }
    // 只有显式手填主机才可建邮局并绑定域名；已选邮局消失或连接参数变了就停止保存。
    const bound = findServer(target.serverId);
    if (target.serverId !== null && (!bound || !sameConnection(target, bound) || bound.acceptInvalidCerts !== target.acceptInvalidCerts)) {
      throw appError("invalid", "邮局配置已变更，请重新选择并验证");
    }
    if (findByEmail(email)) throw appError("invalid", `账号 ${email} 已经存在`);
    const server = bound ?? ensureServer(target, domainOf(email));
    const account = newAccount({
      email,
      provider: "imap",
      channel: "imap",
      state: "ok",
      groupId: config.groupId ?? null,
      loginName: config.loginName?.trim() || null,
      serverId: server.id,
      password: config.password,
    });
    accounts.push(account);
    emit("accounts://changed", null);
    emit("servers://changed", null);
    return toDto(account);
  },

  async on(event, handler) {
    listeners[event].add(handler);
    return () => {
      listeners[event].delete(handler);
    };
  },
};
