// Api 的模拟实现：在普通浏览器里预览界面时使用，不依赖 Rust 后端。
//
// 可用的地址栏参数（仅模拟实现识别）：
//   ?count=300   内置账号数量，默认 42
//   ?empty=1     以零账号启动，用于查看引导空状态
//   ?fail=0.5    随机失败的概率（0 到 1），默认 0.2；fail=1 表示必定失败
//
// 另外有几个固定的触发方式，方便稳定复现错误态：
//   · 自定义 IMAP 的服务器地址包含 "timeout" 或 "bad"：连接这一步失败
//   · 自定义 IMAP 的密码为 "wrong"：登录这一步失败

import type { Api, ApiEvents } from "./api";
import type {
  AccountDto,
  AppError,
  Channel,
  ConnTestReport,
  ConnTestStep,
  ConnTestStepName,
  ImapConfigInput,
  ImapPreset,
  ImapSecurity,
  ImportInvalidLine,
  ImportPreview,
  ImportRunResult,
  MsLoginFinishedEvent,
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

/** 可复现的伪随机数，保证每次刷新看到的内置账号一致。 */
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

// ---------- 事件 ----------

type Handler<K extends keyof ApiEvents> = (payload: ApiEvents[K]) => void;

const listeners: { [K in keyof ApiEvents]: Set<Handler<K>> } = {
  "accounts://changed": new Set(),
  "probe://progress": new Set(),
  "probe://finished": new Set(),
  "auth://ms-finished": new Set(),
};

function emit<K extends keyof ApiEvents>(event: K, payload: ApiEvents[K]): void {
  for (const handler of [...listeners[event]]) handler(payload);
}

// ---------- 内置账号 ----------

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

const MS_DOMAINS = ["outlook.example.com", "hotmail.example.com", "live.example.com"];
const CUSTOM_DOMAINS = ["example.com", "example.org", "example.net", "mail.example.com"];

interface MockServer {
  host: string;
  port: number;
  security: ImapSecurity;
}

const CUSTOM_SERVERS: MockServer[] = [
  { host: "imap.qq.com", port: 993, security: "tls" },
  { host: "imap.163.com", port: 993, security: "tls" },
  { host: "imap.gmail.com", port: 993, security: "tls" },
  { host: "mail.example.org", port: 993, security: "tls" },
  { host: "imap.corp.example.net", port: 143, security: "starttls" },
  { host: "192.0.2.10", port: 143, security: "none" },
];

const GIVEN_NAMES = [
  "harper", "noah", "mia", "liam", "ava", "ethan", "zoe", "lucas", "ivy", "owen",
  "nora", "felix", "ruby", "hugo", "elsa", "jonas", "cora", "theo", "luna", "miles",
];
const FAMILY_NAMES = [
  "lin", "walker", "chen", "meyer", "tanaka", "novak", "silva", "park", "rossi", "kim",
  "berg", "santos", "wu", "dubois", "ivanov", "zhao", "moreno", "hale", "ortiz", "yang",
];
const DISPLAY_NAMES = ["采购组", "客服一号", "海外仓", "市场部", "测试专用", "财务对账", "订阅收集"];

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

function buildSeedAccounts(count: number): AccountDto[] {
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

    const server = isMs ? null : pick(CUSTOM_SERVERS);
    const account: AccountDto = {
      id: index + 1,
      email,
      displayName: random() < 0.12 ? pick(DISPLAY_NAMES) : null,
      provider: isMs ? "microsoft" : "imap",
      channel: null,
      state: "ok",
      probing: false,
      lastError: null,
      imapHost: server?.host ?? null,
      imapPort: server?.port ?? null,
      imapSecurity: server?.security ?? null,
      clientId: isMs && random() < 0.7 ? randomGuid(random) : null,
      unread: 0,
      createdAt: now - Math.floor(random() * 60) * 86_400_000 - index * 60_000,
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
    return account;
  });
}

let accounts: AccountDto[] = buildSeedAccounts(SEED_COUNT);
let nextId = accounts.length + 1;

function findByEmail(email: string): AccountDto | undefined {
  const key = email.trim().toLowerCase();
  return accounts.find((a) => a.email.toLowerCase() === key);
}

// ---------- 通道探测任务 ----------

interface ProbeOutcome {
  ok: boolean;
  channel: Channel | null;
  error: string | null;
}

function decideProbe(account: AccountDto): ProbeOutcome {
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

function applyProbe(account: AccountDto, outcome: ProbeOutcome): void {
  account.probing = false;
  if (outcome.ok) {
    account.state = "ok";
    account.channel = outcome.channel;
    account.lastError = null;
    return;
  }
  const authFailed = outcome.error === ERR_MS_AUTH || outcome.error === ERR_CUSTOM_AUTH;
  account.state = authFailed ? "auth_required" : "error";
  account.lastError = outcome.error;
  if (!authFailed && account.provider === "microsoft") account.channel = null;
}

/** 启动一个模拟探测任务：逐个账号延时出结果并发出进度事件。 */
function startProbeJob(ids: number[]): string {
  const jobId = uid("probe");
  const total = ids.length;
  const fast = total > 30;

  void (async () => {
    let done = 0;
    let ok = 0;
    let failed = 0;
    for (const id of ids) {
      await sleep(fast ? between(60, 160) : between(220, 560));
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
    emit("probe://finished", { jobId, total, ok, failed });
    emit("accounts://changed", null);
  })();

  return jobId;
}

// ---------- 四段式导入 ----------

const EMAIL_RE = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;
const GUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const SEPARATOR = "----";

interface ImportEntry {
  lineNo: number;
  email: string;
  clientId: string;
}

interface ImportParsed {
  total: number;
  invalid: ImportInvalidLine[];
  duplicates: number;
  existing: number;
  /** 去重、去已存在之后真正要导入的条目 */
  fresh: ImportEntry[];
}

/** 只保留行首的邮箱部分，后面的密码与令牌一律隐去。 */
function maskLine(line: string): string {
  const cut = line.indexOf(SEPARATOR);
  const head = (cut === -1 ? line : line.slice(0, cut)).trim();
  const shown = head.length > 36 ? `${head.slice(0, 36)}…` : head;
  return cut === -1 ? shown : `${shown}${SEPARATOR}…`;
}

function parseImportText(text: string): ImportParsed {
  const result: ImportParsed = { total: 0, invalid: [], duplicates: 0, existing: 0, fresh: [] };
  const seen = new Set<string>();

  text.split(/\r?\n/).forEach((rawLine, index) => {
    const line = rawLine.trim();
    if (line === "") return;
    result.total += 1;
    const lineNo = index + 1;
    const reject = (reason: string) => {
      result.invalid.push({ lineNo, reason, preview: maskLine(line) });
    };

    const parts = line.split(SEPARATOR).map((part) => part.trim());
    if (parts.length !== 4) {
      reject(`应为 4 段，实际 ${parts.length} 段`);
      return;
    }
    const [email, password, clientId, refreshToken] = parts;
    if (!EMAIL_RE.test(email)) return reject("邮箱地址格式不正确");
    if (password === "") return reject("密码为空");
    if (!GUID_RE.test(clientId)) return reject("client_id 不是有效的 GUID");
    if (refreshToken.length < 16) return reject("refresh_token 为空或过短");

    const key = email.toLowerCase();
    if (seen.has(key)) {
      result.duplicates += 1;
      return;
    }
    seen.add(key);
    if (findByEmail(email)) {
      result.existing += 1;
      return;
    }
    result.fresh.push({ lineNo, email, clientId });
  });

  return result;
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

  // 申请 IMAP 权限时，少数账号最终只能走 Graph，用来演示“自动探测”。
  const channel: Channel = mode === "graph" ? "graph" : chance(0.85) ? "imap" : "graph";
  let account = loginHint ? findByEmail(loginHint) : undefined;
  if (account) {
    account.state = "ok";
    account.channel = channel;
    account.lastError = null;
    account.probing = false;
  } else {
    account = {
      id: nextId++,
      email: loginHint?.trim() || `user${Math.floor(between(1000, 9999))}@outlook.example.com`,
      displayName: null,
      provider: "microsoft",
      channel,
      state: "ok",
      probing: false,
      lastError: null,
      imapHost: null,
      imapPort: null,
      imapSecurity: null,
      clientId: null,
      unread: 0,
      createdAt: Date.now(),
    };
    accounts.push(account);
  }
  emit("accounts://changed", null);
  emit("auth://ms-finished", {
    flowId,
    ok: true,
    cancelled: false,
    account: { ...account },
    error: null,
  });
}

// ---------- 自定义 IMAP ----------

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
  "example.com": { host: "imap.example.com", port: 993, security: "tls", hint: null },
  "example.org": { host: "mail.example.org", port: 143, security: "starttls", hint: "这是一条模拟预设，用于预览提示语的样式" },
};

interface StepPlan {
  name: ConnTestStepName;
  ms: number;
  detail: string;
}

/** 分步延时执行一次模拟的连接测试。 */
async function runConnTest(config: ImapConfigInput): Promise<ConnTestReport> {
  const host = config.host.trim().toLowerCase();
  const plan: StepPlan[] = [
    { name: "connect", ms: between(140, 380), detail: `已连接 ${config.host}:${config.port}` },
    ...(config.security === "none"
      ? []
      : [
          {
            name: "tls" as const,
            ms: between(120, 320),
            detail: config.security === "tls" ? "TLS 1.3 握手完成" : "STARTTLS 升级完成",
          },
        ]),
    { name: "greeting", ms: between(30, 120), detail: "* OK IMAP4rev1 Service Ready" },
    { name: "login", ms: between(260, 620), detail: `已作为 ${config.loginName?.trim() || config.email} 登录` },
    { name: "list", ms: between(80, 240), detail: "共 6 个文件夹" },
  ];

  // 决定在哪一步失败（如果要失败的话）。
  let failAt: ConnTestStepName | null = null;
  let failDetail = "";
  let failError = "";
  if (host.includes("timeout") || host.includes("bad")) {
    failAt = "connect";
    failDetail = "连接超时（10 秒内没有响应）";
    failError = `无法连接到 ${config.host}:${config.port}，请检查服务器地址、端口和网络`;
  } else if (config.password === "wrong") {
    failAt = "login";
    failDetail = "NO [AUTHENTICATIONFAILED] Invalid credentials";
    failError = "登录失败：密码或授权码不正确";
  } else if (chance(FAIL_RATE)) {
    const candidates: [ConnTestStepName, string, string][] = [
      ["connect", "连接被拒绝", `无法连接到 ${config.host}:${config.port}，服务器拒绝了连接`],
      ["tls", "证书校验失败：证书链不受信任", "服务器证书校验失败。如果是自建服务器，可以开启“接受自签名证书”后重试"],
      ["login", "NO [AUTHENTICATIONFAILED] Invalid credentials", "登录失败：密码或授权码不正确"],
    ];
    const usable = candidates.filter(
      ([name]) => plan.some((step) => step.name === name) && !(name === "tls" && config.acceptInvalidCerts),
    );
    const chosen = usable[Math.floor(Math.random() * usable.length)];
    [failAt, failDetail, failError] = chosen;
  }

  const steps: ConnTestStep[] = [];
  for (const step of plan) {
    const ms = Math.round(step.name === failAt && failAt === "connect" && failDetail.includes("超时") ? 1800 : step.ms);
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
    folders: ["INBOX", "Sent", "Drafts", "Junk", "Trash", "Archive"],
  };
}

function validateImapConfig(config: ImapConfigInput): void {
  if (!EMAIL_RE.test(config.email.trim())) throw appError("invalid", "邮箱地址格式不正确");
  if (config.password === "") throw appError("invalid", "密码不能为空");
  if (config.host.trim() === "") throw appError("invalid", "服务器地址不能为空");
  if (!Number.isInteger(config.port) || config.port < 1 || config.port > 65535) {
    throw appError("invalid", "端口必须是 1 到 65535 之间的整数");
  }
}

// ---------- Api ----------

export const mockApi: Api = {
  async accountList() {
    await sleep(between(180, 320));
    return accounts.map((account) => ({ ...account }));
  },

  async accountRemove(ids) {
    await sleep(between(160, 300));
    const doomed = new Set(ids);
    accounts = accounts.filter((account) => !doomed.has(account.id));
    emit("accounts://changed", null);
  },

  async accountReprobe(ids) {
    await sleep(120);
    const targets = accounts.filter((account) => ids.includes(account.id));
    if (targets.length === 0) throw appError("invalid", "没有可检测的账号");
    for (const account of targets) account.probing = true;
    emit("accounts://changed", null);
    return { jobId: startProbeJob(targets.map((account) => account.id)) };
  },

  async importPreview(text) {
    await sleep(between(80, 180));
    const parsed = parseImportText(text);
    const preview: ImportPreview = {
      total: parsed.total,
      valid: parsed.fresh.length,
      invalid: parsed.invalid,
      duplicates: parsed.duplicates,
      existing: parsed.existing,
      sample: parsed.fresh.slice(0, 5).map((entry) => entry.email),
    };
    return preview;
  },

  async importRun(text) {
    await sleep(between(300, 520));
    const parsed = parseImportText(text);
    const added: number[] = [];
    const now = Date.now();
    for (const entry of parsed.fresh) {
      const account: AccountDto = {
        id: nextId++,
        email: entry.email,
        displayName: null,
        provider: "microsoft",
        channel: null,
        state: "new",
        probing: true,
        lastError: null,
        imapHost: null,
        imapPort: null,
        imapSecurity: null,
        clientId: entry.clientId,
        unread: 0,
        createdAt: now,
      };
      accounts.push(account);
      added.push(account.id);
    }
    const result: ImportRunResult = {
      added,
      skippedExisting: parsed.existing,
      invalid: parsed.invalid.length,
      jobId: null,
    };
    if (added.length > 0) {
      emit("accounts://changed", null);
      result.jobId = startProbeJob(added);
    }
    return result;
  },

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

  async imapPreset(email) {
    await sleep(between(120, 260));
    const domain = email.trim().toLowerCase().split("@")[1];
    if (!domain) return null;
    return IMAP_PRESETS[domain] ?? null;
  },

  async imapTest(config) {
    validateImapConfig(config);
    return runConnTest(config);
  },

  async imapAdd(config) {
    validateImapConfig(config);
    const email = config.email.trim();
    if (findByEmail(email)) throw appError("invalid", `账号 ${email} 已经存在`);
    const report = await runConnTest(config);
    if (!report.ok) {
      const failedStep = report.steps.find((step) => !step.ok);
      throw appError(failedStep?.name === "login" ? "auth" : "network", report.error ?? "连接测试未通过");
    }
    const account: AccountDto = {
      id: nextId++,
      email,
      displayName: null,
      provider: "imap",
      channel: "imap",
      state: "ok",
      probing: false,
      lastError: null,
      imapHost: config.host.trim(),
      imapPort: config.port,
      imapSecurity: config.security,
      clientId: null,
      unread: 0,
      createdAt: Date.now(),
    };
    accounts.push(account);
    emit("accounts://changed", null);
    return { ...account };
  },

  async on(event, handler) {
    listeners[event].add(handler);
    return () => {
      listeners[event].delete(handler);
    };
  },
};
