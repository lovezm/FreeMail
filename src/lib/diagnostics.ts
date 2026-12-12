// 「复制错误详情」用的打码和报告拼接。纯函数，不 import 任何运行时模块，也不碰 navigator、location、
// 版本常量和文案，Node 测试直接引用（tests/diagnostics.test.mjs）；版本、平台和程序页面的地址由调用方传进来。
// 启动失败的说明页也用这里的打码规则，它的「复制诊断信息」由 buildStartupReport 拼出来。
//
// 写法限制：
// · 正则不用后行断言。老版本 WebKit 解析不了，整个模块加载失败，等于白屏。
// · 只用 ES2020 的库函数（不用 replaceAll、Array.prototype.at），只用可擦除的类型写法。

export type ErrorSource = "error" | "rejection" | "render";

/** 错误记录里的一条；text 在记录时已经打过码 */
export interface LoggedError {
  id: number;
  at: number;
  source: ErrorSource;
  /** 界面渲染错误出在哪一块：sidebar、list、reader、dialogs、root */
  area?: string;
  text: string;
  /** 同一个错连续出现的次数 */
  repeat: number;
}

export interface ReportInput {
  /** 出错的区域：sidebar、list、reader、dialogs、root */
  area: string;
  error: unknown;
  componentStack?: string | null;
  /** 程序版本，调用方传 __APP_VERSION__ */
  version: string;
  /** 系统平台，调用方传 navigator.userAgent */
  platform: string;
  /** 程序页面的地址前缀（协议加主机），调用栈里这个前缀的地址只留路径和行列号 */
  origin: string;
  /** 最近的全局错误，已在记录时打过码 */
  recent: readonly LoggedError[];
  now: number;
}

/** 启动失败时「复制诊断信息」要用的内容，都来自后端的 StartupFailure */
export interface StartupReportInput {
  /** 程序版本 */
  version: string;
  /** 系统和芯片架构，例如 macos、aarch64 */
  os: string;
  arch: string;
  /** 说明页的类别 */
  kind: string;
  /** 后端的错误码 */
  code: string;
  /** 库里的结构版本，不知道时为 null */
  foundVersion: number | null;
  /** 程序支持到的结构版本 */
  supportedVersion: number;
  /** 升级没成功时刚留下的副本目录名 */
  keptCopy: string | null;
  /** 原始说明，外壳已把家目录换成 ~，这里再兜底打一遍码 */
  detail: string;
  now: number;
}

/** 错误记录最多留几条 */
export const RECENT_LIMIT = 20;

const UNREADABLE = "（无法读取的错误对象）";
const NONE = "（无）";
/** 打码前先截到这么长：正则的耗时和长度有关，报告里也用不了这么多 */
const MASK_INPUT_LIMIT = 4000;
const SUMMARY_LIMIT = 500;
const LINE_LIMIT = 300;
const STACK_LINES = 15;
const COMPONENT_LINES = 20;
/** 错误记录里每条带几行调用栈、整条最长多少字 */
const LOG_STACK_LINES = 5;
const LOG_TEXT_LIMIT = 1000;

const SOURCE_LABELS: Record<ErrorSource, string> = {
  error: "页面错误",
  rejection: "未处理的 Promise 拒绝",
  render: "界面渲染错误",
};

/**
 * 把抛出来的任何东西说成一行摘要和调用栈。带字符串 message 的对象写成「名字: 消息」，
 * 后端的 AppError（{ code, message }）写成「code: 消息」。只读 name、code、message、stack 这几项，
 * 不碰错误对象上的其他字段。绝不往外抛：取值时抛错的对象、Proxy、没有原型的对象都给一句固定的说明。
 */
export function describeThrown(value: unknown): { summary: string; stack: string } {
  try {
    if (typeof value === "string") return { summary: value, stack: "" };
    if ((typeof value === "object" && value !== null) || typeof value === "function") {
      const record = value as { name?: unknown; code?: unknown; message?: unknown; stack?: unknown };
      const message = record.message;
      if (typeof message === "string") {
        const name = record.name;
        const code = record.code;
        const head = typeof name === "string" && name ? name : typeof code === "string" && code ? code : "";
        const stack = record.stack;
        return { summary: head ? head + ": " + message : message, stack: typeof stack === "string" ? stack : "" };
      }
    }
    return { summary: String(value), stack: "" };
  } catch {
    return { summary: UNREADABLE, stack: "" };
  }
}

// ---------- 打码 ----------

// 网址：协议://，到空白、引号、括号或中文标点为止
const URL_PATTERN = /[a-z][a-z0-9+.-]*:\/\/[^\s"'<>()\[\]{}，。；！？、“”‘’（）《》【】「」]+/gi;
// 用户目录名：/Users/某人、/home/某人、C:\Users\某人（JSON 里转义成两个反斜杠的也算）
const HOME_PATTERN = /(\/Users\/|\/home\/|[A-Za-z]:(?:\\{1,2}|\/)Users(?:\\{1,2}|\/))[^/\\\s"'<>]+/g;
// 不带协议的「用户名:密码@主机」。用户名只认 ASCII，免得把前面紧挨着的中文吞进去；必须在邮箱规则之前
const CREDENTIAL_PATTERN = /[^\s:@/\\'"<>()\u0080-\uffff]+:[^\s:@/\\'"<>()：，。]+@(?=[A-Za-z0-9[])/g;
// 批量导入的「邮箱----密码----client_id----refresh_token」：四个连字符后面整段都是凭据
const IMPORT_LINE_PATTERN = /----\S+/g;
// 代理的「主机:端口:用户:密码」「主机:端口@用户:密码」。主机必须带点、在方括号里或者是 localhost，
// 免得把「用户:数字密码@主机」里的用户名当成主机；@ 后面像主机时归 CREDENTIAL_PATTERN 管，见 maskBareProxy。
// 主机前面必须是开头或者主机里不会有的字符：只从词头开始试，一长串字母时不用逐个起点回溯
const BARE_PROXY_PATTERN = /(^|[^A-Za-z0-9.-])((?:\[[0-9A-Fa-f:.]+\]|[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+|localhost):\d{1,5})([:@])([^\s:@'"<>()]+:[^\s'"<>()，。]+)/gi;
// 整段是「主机」或「主机:端口」。主机的写法同上，另认打过码的 *.*.*.*，这样打过码的文字再打一遍不变
const HOST_PORT_PATTERN = /^(?:\[[0-9A-Fa-f:.]+\]|[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+|localhost|\*\.\*\.\*\.\*)(?::\d{1,5})?$/i;
// 网址主机部分的「主机:端口:用户:密码」（带了协议的代理写法）：端口后面的都是凭据
const URL_COLON_PROXY_PATTERN = /^((?:\[[0-9A-Fa-f:.]+\]|[^:@\[\]]+):\d{1,5}):[\s\S]+$/;
// 邮箱：本地部分只认 ASCII。后面紧跟 - 时只有「-字母数字」才算没完（a@b.co-op.example），「----」这样的分隔符照样算邮箱结束
const EMAIL_PATTERN = /([A-Za-z0-9])[A-Za-z0-9._%+-]*@([A-Za-z0-9])[A-Za-z0-9-]*(?:\.[A-Za-z0-9-]+)*\.([A-Za-z]{2,})(?![A-Za-z0-9]|-[A-Za-z0-9])/g;
const IPV4_PATTERN = /(^|[^\d.])((?:\d{1,3}\.){3}\d{1,3})(?!\d|\.\d)/g;
const LONG_PATTERN = /[A-Za-z0-9+\/=_-]{20,}/g;
const LONG_SEGMENT_PATTERN = /[A-Za-z0-9+=_-]{20,}/g;
// JSON 报错带出来的原文：V8（Chrome、Windows 的 WebView2）和 WebKit 两种写法
const V8_JSON_PATTERN = /"[\s\S]*?"(?:\.\.\.)? is not valid JSON/g;
const WEBKIT_JSON_PATTERN = /(JSON Parse error: [^"\n]*)"[^"\n]*"/g;
// V8 报错原样带出的字符串值：给字符串加属性（on string '…'）、对字符串用 in（search for '…' in …）。
// 值可能跨行，一直遮到这一段文字的末尾（打码按摘要、调用栈逐行分开做，不会吞掉后面的调用栈）。
// 「(reading '…')」里多半是属性名，留着方便排查
const V8_STRING_PATTERN = /( on string ')[\s\S]*'/g;
const V8_IN_PATTERN = /(to search for '[^'\n]*' in )[\s\S]+/g;

/**
 * 长串：20 个以上字母、数字和 -_+/= 连成一串。含数字或 -_+= 之一的遮掉；纯字母（或只多了 /）的
 * 多半是组件名、函数名、路径，48 个字以上才遮。
 */
function maskLong(run: string): string {
  return /[\d+=_-]/.test(run) || run.length >= 48 ? "***" : run;
}

function maskIpv4(text: string): string {
  return text.replace(IPV4_PATTERN, (all: string, lead: string, ip: string) => {
    const parts = ip.split(".").map(Number);
    if (parts.some((part) => part > 255)) return all;
    // 本机地址和监听地址认不出人，留着方便看是不是本机代理
    if (parts[0] === 127 || ip === "0.0.0.0") return all;
    return lead + "*.*.*.*";
  });
}

function maskHome(text: string): string {
  return text.replace(HOME_PATTERN, "$1***");
}

function maskEmail(text: string): string {
  return text.replace(EMAIL_PATTERN, "$1***@$2***.$3");
}

/** 不带协议的「主机:端口:用户:密码」「主机:端口@用户:密码」：端口后面的换成 ***。@ 后面像主机的是「用户:密码@主机」，不归这里 */
function maskBareProxy(text: string): string {
  return text.replace(BARE_PROXY_PATTERN, (all: string, lead: string, hostPort: string, sep: string, rest: string) =>
    sep === "@" && HOST_PORT_PATTERN.test(rest) ? all : lead + hostPort + sep + "***");
}

/** 网址以外的文字 */
function maskPlain(text: string): string {
  const masked = maskEmail(maskBareProxy(maskHome(text).replace(IMPORT_LINE_PATTERN, "----***")).replace(CREDENTIAL_PATTERN, "***@"));
  return maskIpv4(masked).replace(LONG_PATTERN, maskLong);
}

/**
 * 一个网址：去掉查询参数和井号后面的部分，用户名密码换成 ***，主机里的 IPv4 遮掉，路径逐段打码。
 * 末尾的「:行:列」（或端口）原样留着；程序自己页面的地址只留路径和行列号。
 */
function maskUrl(raw: string, origin: string): string {
  const punctuation = /[.,;!?]+$/.exec(raw);
  const tail = punctuation ? punctuation[0] : "";
  let url = raw.slice(0, raw.length - tail.length);
  // 行列号在查询参数后面（开发时的 ?t=…:75:43），要先剥下来
  const located = /(?::\d+){1,2}$/.exec(url);
  let position = located ? located[0] : "";
  url = url.slice(0, url.length - position.length);
  const cut = url.search(/[?#]/);
  if (cut >= 0) url = url.slice(0, cut);
  const parts = /^([a-z][a-z0-9+.-]*:\/\/)([^/]*)([\s\S]*)$/i.exec(url);
  if (!parts) return "***" + tail;
  const scheme = parts[1];
  let host = parts[2];
  let path = parts[3];
  // 没有路径时，末尾的「:数字」是端口，归回主机
  if (!path && /^:\d+$/.test(position)) {
    host += position;
    position = "";
  }
  if (origin && (scheme + host).toLowerCase() === origin.toLowerCase()) return maskHome(path || "/") + position + tail;
  const at = host.lastIndexOf("@");
  if (at >= 0) {
    // 一般是「用户:密码@主机」；@ 后面不像主机、前面像「主机:端口」时是反过来的「主机:端口@用户:密码」
    const swapped = !HOST_PORT_PATTERN.test(host.slice(at + 1)) && HOST_PORT_PATTERN.test(host.slice(0, at));
    host = swapped ? host.slice(0, at) + "@***" : "***" + host.slice(at);
  } else {
    host = host.replace(URL_COLON_PROXY_PATTERN, "$1:***");
  }
  host = maskIpv4(host);
  path = maskHome(path).split("/").map((segment) => maskEmail(segment).replace(LONG_SEGMENT_PATTERN, maskLong)).join("/");
  return scheme + host + path + position + tail;
}

/**
 * 遮掉出错文字里可能认出人或泄露凭据的内容：邮箱写成「首字母***@首字母***.顶级域」；网址去掉查询参数和井号后面的部分，
 * 用户名密码换成 ***；不带协议的「用户名:密码@」；代理的「主机:端口:用户:密码」「主机:端口@用户:密码」（带不带协议都算）；
 * 批量导入那种「邮箱----密码----…」；IPv4（本机和 0.0.0.0 除外）；20 个字以上的长串令牌；用户目录名；
 * JSON 报错里带出来的原文，V8 给字符串加属性、对字符串用 in 时带出来的值。
 * 调用栈的行号列号原样保留；`origin` 是程序自己页面的地址前缀，这样的地址只留路径和行列号。
 * 不遮 IPv6，也不认一般文字：错误消息原文里带出的别的内容（比如引擎把某个字符串的值写进了报错）原样留着。
 * 耗时随长度平方增长，调用方要先截短，见 maskLine、maskSummary。
 */
export function maskSensitive(text: string, origin = ""): string {
  try {
    const source = String(text).replace(V8_JSON_PATTERN, '"***" is not valid JSON').replace(WEBKIT_JSON_PATTERN, '$1"***"')
      .replace(V8_STRING_PATTERN, "$1***'").replace(V8_IN_PATTERN, "$1***");
    let out = "";
    let last = 0;
    for (const match of source.matchAll(URL_PATTERN)) {
      const index = match.index ?? 0;
      out += maskPlain(source.slice(last, index)) + maskUrl(match[0], origin);
      last = index + match[0].length;
    }
    return out + maskPlain(source.slice(last));
  } catch {
    return "（打码失败，内容已略去）";
  }
}

// ---------- 报告 ----------

function clip(text: string, limit: number): string {
  return text.length > limit ? text.slice(0, limit) + "…" : text;
}

// 令牌、邮箱、网址里会出现的字符
const TOKEN_CHAR = /[A-Za-z0-9._%+\/=@:-]/;

/**
 * 截到打码能处理的长度。截断处正好落在令牌、邮箱或网址中间时，剩下的半截认不出来、会原样漏出
 * （前面的长网址、长串打码后缩短，半截就挪进了最终显示的那几百字里），所以把截断处那段连续字符换成 ***。
 * 只认 ASCII 的这些字符：4000 字以上、没有空格的中文消息不会被整段换掉
 */
function head(text: string): string {
  if (text.length <= MASK_INPUT_LIMIT) return text;
  let end = MASK_INPUT_LIMIT;
  // 截断处两边都是这些字符，才是切在了一段中间
  if (TOKEN_CHAR.test(text.charAt(end))) while (end > 0 && TOKEN_CHAR.test(text.charAt(end - 1))) end -= 1;
  return text.slice(0, end) + (end < MASK_INPUT_LIMIT ? "***" : "");
}

/** 先截到打码能处理的长度、打码，再截到要显示的长度 */
function maskLine(text: string, origin: string, limit: number): string {
  return clip(maskSensitive(head(text), origin), limit);
}

/** 出错提示上那一行原因：和报告里的错误摘要同一套截断和打码，最长 300 字。绝不往外抛 */
export function maskSummary(value: unknown, origin: string): string {
  return attempt(() => maskLine(describeThrown(value).summary, origin, LINE_LIMIT), UNREADABLE);
}

/** 调用栈里摘要以外的各行：Chrome 的调用栈开头就是「名字: 消息」，和摘要重复，去掉；空行去掉 */
function stackLines(summary: string, stack: string): string[] {
  const body = summary && stack.startsWith(summary) ? stack.slice(summary.length) : stack;
  return body.split("\n").filter((line) => line.trim() !== "");
}

function isoTime(ms: number): string {
  try {
    return new Date(ms).toISOString();
  } catch {
    return "（时间未知）";
  }
}

function attempt<T>(run: () => T, fallback: T): T {
  try {
    return run();
  } catch {
    return fallback;
  }
}

// 升级前副本的目录名，和 crates/core/src/store/upgrade.rs 的 parse_copy_name 同样严格
const UPGRADE_COPY_NAME = /^pre-upgrade-v[1-9]\d{0,8}-\d{8}-\d{6}(?:-(?:[2-9]|[1-9]\d))?$/;

/** 是不是严格合格的升级前副本目录名。说明页和诊断信息只显示合格的名字 */
export function isUpgradeCopyName(name: unknown): name is string {
  return typeof name === "string" && UPGRADE_COPY_NAME.test(name);
}

/** 结构版本：只认有限的非负整数 */
function versionText(value: unknown): string {
  return typeof value === "number" && Number.isInteger(value) && value >= 0 ? String(value) : "";
}

/**
 * 拼出启动失败说明页「复制诊断信息」的文字：版本、系统、类别、错误码、结构版本、升级前副本、时间和打过码的原始说明。
 * 不写数据目录。副本名单独列一行、只在名字严格合格时写：原始说明里的副本名会被长串规则遮成 ***。
 * 原始说明用 maskLine 截短打码，最长 500 字。输入是什么都照样出报告，绝不往外抛。
 */
export function buildStartupReport(input: StartupReportInput): string {
  return attempt(() => {
    const field = (read: () => unknown) => attempt(() => clip(String(read() ?? ""), LINE_LIMIT), "");
    const found = attempt(() => versionText(input.foundVersion), "");
    const supported = attempt(() => versionText(input.supportedVersion), "");
    const schema = [found && "库第 " + found + " 版", supported && "程序支持到第 " + supported + " 版"].filter(Boolean).join("，");
    const kept = attempt(() => {
      const name = input.keptCopy;
      return isUpgradeCopyName(name) ? name : "";
    }, "");
    const detail = attempt(() => {
      const text = input.detail;
      return maskLine(typeof text === "string" ? text : String(text ?? ""), "", SUMMARY_LIMIT);
    }, UNREADABLE);
    return [
      "FreeMail 启动失败详情",
      "版本：" + field(() => input.version),
      "系统：" + [field(() => input.os), field(() => input.arch)].filter(Boolean).join(" "),
      "类别：" + field(() => input.kind),
      "错误码：" + field(() => input.code),
      "结构版本：" + (schema || "（未知）"),
      ...(kept ? ["升级前副本：" + kept] : []),
      "时间：" + isoTime(attempt(() => input.now, NaN)),
      "原始说明：" + detail,
    ].join("\n");
  }, "FreeMail 启动失败详情\n（没能生成详情）");
}

/** 记进错误记录的文字：摘要和前 5 行调用栈，打过码，最长 1000 字 */
export function logText(value: unknown, origin: string): string {
  const { summary, stack } = describeThrown(value);
  return attempt(() => {
    const lines = stackLines(summary, stack).slice(0, LOG_STACK_LINES).map((line) => maskSensitive(head(line), origin));
    return clip([maskSensitive(head(summary), origin), ...lines].join("\n"), LOG_TEXT_LIMIT);
  }, UNREADABLE);
}

function formatRecent(entry: LoggedError): string {
  const label = (SOURCE_LABELS[entry.source] ?? String(entry.source))
    + (entry.area ? "·" + entry.area : "") + (entry.repeat > 1 ? "（×" + entry.repeat + "）" : "");
  const [first, ...rest] = String(entry.text).split("\n");
  return ["[" + isoTime(entry.at) + " " + label + "] " + first, ...rest.map((line) => "  " + line)].join("\n");
}

/**
 * 拼出「复制错误详情」的文字。错误摘要、调用栈和组件栈在这里打码；`recent` 在记录时已经打过码，不再重复打
 * （程序自己页面的地址剥掉前缀以后成了普通文字，再过一遍长串规则会把块名遮掉）。
 * 只读错误对象的名字、消息和调用栈，不对它做 JSON 序列化，不会主动带出邮件主题、正文或所属邮箱；
 * 但消息原文里要是带出了这些内容（比如引擎把某个字符串的值写进了报错），只按 maskSensitive 的规则打码。绝不往外抛。
 */
export function buildReport(input: ReportInput): string {
  const origin = attempt(() => String(input.origin ?? ""), "");
  const thrown = describeThrown(attempt(() => input.error, undefined));
  const summary = attempt(() => maskLine(thrown.summary, origin, SUMMARY_LIMIT), UNREADABLE);
  const stack = attempt(() => stackLines(thrown.summary, thrown.stack).slice(0, STACK_LINES)
    .map((line) => maskLine(line, origin, LINE_LIMIT)), [] as string[]);
  const components = attempt(() => String(input.componentStack ?? "").split("\n").filter((line) => line.trim() !== "")
    .slice(0, COMPONENT_LINES).map((line) => maskLine(line, origin, LINE_LIMIT)), [] as string[]);
  const recent = attempt(() => Array.from(input.recent).slice(-RECENT_LIMIT).map(formatRecent), [] as string[]);
  const field = (read: () => unknown) => attempt(() => clip(String(read() ?? ""), LINE_LIMIT), "");
  return [
    "FreeMail 错误详情",
    "版本：" + field(() => input.version),
    "平台：" + field(() => input.platform),
    "出错的区域：" + field(() => input.area),
    "时间：" + isoTime(attempt(() => input.now, NaN)),
    "",
    "错误：" + summary,
    "",
    "调用栈：",
    ...(stack.length ? stack : [NONE]),
    "",
    "组件栈：",
    ...(components.length ? components : [NONE]),
    "",
    "最近的全局错误（" + recent.length + " 条）：",
    ...(recent.length ? recent : [NONE]),
  ].join("\n");
}
