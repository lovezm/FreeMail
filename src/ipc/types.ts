// 前后端之间传递的数据结构。字段名与 Rust 侧序列化结果一一对应（camelCase）。

export type Provider = "microsoft" | "imap";

/** 微软账号实际使用的收信通道；自定义服务器固定为 imap。 */
export type Channel = "imap" | "graph";

/**
 * new：刚导入，还没探测过
 * ok：可用
 * auth_required：令牌失效或密码错误，需要用户重新授权
 * error：其他错误，见 lastError
 */
export type AccountState = "new" | "ok" | "auth_required" | "error";

export type ImapSecurity = "tls" | "starttls" | "none";

/**
 * 别名的种类。apple：苹果隐藏地址；plus：加号别名（name+tag@example.com）；
 * domain：整个域名（写成 *@域名，寄到这个域名下任何地址的邮件都在同一个邮箱里收）；other：其他（服务商的别名、转发来的地址等）。
 */
export type AliasKind = "apple" | "plus" | "domain" | "other";

/** 别名簿里的一条：寄到这个地址的邮件在哪个邮箱里收。只是本机的对应关系，不是登录账号，也不在服务商那里创建别名。 */
export interface MailAlias {
  /** 小写的地址；整个域名写成 *@域名 */
  address: string;
  /** 实际收信的邮箱 */
  accountId: number;
  kind: AliasKind;
  note: string | null;
  /** 毫秒时间戳 */
  createdAt: number;
}

/** 登记或修改一条别名时提交的内容 */
export interface AliasInput {
  address: string;
  accountId: number;
  kind: AliasKind;
  note: string | null;
}

/** 自动发现的一个收件地址：出现在某个邮箱的邮件里、既不是登录账号也还没登记的地址 */
export interface FoundAddress {
  address: string;
  /** 在哪个邮箱的邮件里出现 */
  accountId: number;
  /** 出现在几封邮件里 */
  hits: number;
  /** 最近一封的邮件时间（毫秒时间戳） */
  lastAt: number;
  /** 一键登记时预填的类型 */
  kind: AliasKind;
  /** 已有的规则能认出它时，写是哪条：*@域名、某个已登记的地址、邮箱本身，或者（见 belongsTo）别的邮箱名下的本体 */
  coveredBy: string | null;
  /** 加号地址的本体是别的邮箱或登记在别的邮箱下时，写那个邮箱的编号：它只能跟着本体，不能登记到这个邮箱 */
  belongsTo: number | null;
  /** 在这个邮箱里忽略过 */
  dismissed: boolean;
  /** 这个地址的域名能不能整域登记 */
  wholeDomain: boolean;
}

/** 自动发现时要不要连同已被认出的、已忽略的地址一起列出 */
export interface DiscoverOptions {
  covered: boolean;
  dismissed: boolean;
}

/** 自动发现的结果：先按开关挑出要列的地址，再取出现最多的若干个 */
export interface Discovery {
  /** 按出现次数从多到少、最近时间从新到旧排 */
  addresses: FoundAddress[];
  /** 按这次的开关没有列出的地址个数（已被认出或已忽略） */
  hidden: number;
  /** 已忽略的地址个数，不管这次列没列出；没有打开"已被认出"时，不含已被认出的 */
  dismissed: number;
  /** 符合开关的地址超过上限，只列出了出现最多的那些 */
  truncated: boolean;
}

export interface AccountDto {
  id: number;
  email: string;
  displayName: string | null;
  provider: Provider;
  /** 探测成功前为 null */
  channel: Channel | null;
  state: AccountState;
  /** 正在探测通道（进行中的后台任务），此时 state 还是旧值 */
  probing: boolean;
  lastError: string | null;
  /** 上次通道检测结束的时刻，毫秒时间戳；没检测过为 null */
  lastProbeAt: number | null;
  /** 上次收取结束的时刻，不论成败；手动、自动、等验证码、本地 API 的 refresh=1 都算 */
  lastReceiveAt: number | null;
  /** 上次收取成功的时刻 */
  lastReceiveOkAt: number | null;
  /** 上次收取失败的原因；成功时为 null */
  lastReceiveError: string | null;
  /** 所属分组；null 表示未分组 */
  groupId: number | null;
  /** 备注 */
  note: string | null;
  /** IMAP 登录名；null 表示用邮箱地址登录。仅自定义账号有意义 */
  loginName: string | null;
  /** 自定义账号所属的邮局；微软账号为 null */
  serverId: number | null;
  serverName: string | null;
  /** 下面三项取自所属邮局，只读 */
  imapHost: string | null;
  imapPort: number | null;
  imapSecurity: ImapSecurity | null;
  /** 微软账号使用的应用标识；null 表示使用 FreeMail 内置应用 */
  clientId: string | null;
  /** 已缓存收件箱与垃圾箱中的未读数，不含已发送 */
  unread: number;
  /** 新邮件：上次点开这个邮箱以后才收下来、还没读的。侧栏数字显示它 */
  fresh: number;
  /** 毫秒时间戳 */
  createdAt: number;
  /** 后台自动收取时要不要收这个邮箱 */
  autoReceive: boolean;
  /** 这个邮箱联网走哪条路 */
  proxy: ProxyRoute;
  /** 第一次标为已用的时刻，毫秒；没标过为 null */
  usedAt: number | null;
  /** 微软邮箱当前授权在本机上次成功刷新的时刻（毫秒）；没有记录、换过令牌或不是微软邮箱时为 null。只是本机记录，不是到期日 */
  tokenRefreshedAt: number | null;
}

/** 只返回公开版本元数据；发布页固定在原生端，网页不传下载地址。 */
export type UpdateCheckResult =
  | { status: "available" | "upToDate"; latestVersion: string }
  | { status: "noRelease"; latestVersion: null };

/** 命令失败时抛出的错误。 */
export interface AppError {
  /** 机器可读的错误类别，如 auth、network、invalid、keyring、db */
  code: string;
  /** 可直接展示给用户的中文说明 */
  message: string;
}

// ---------- 编辑账号、查看凭据、导出 ----------

/**
 * 编辑账号时提交的内容。分组、备注、登录名、邮局、应用标识是整体替换：传 null 就是清空。
 * password 和 refreshToken 不传（undefined）表示不改动。
 */
export interface AccountEdit {
  groupId: number | null;
  note: string | null;
  /** 仅自定义账号 */
  loginName: string | null;
  /** 仅自定义账号，必填 */
  serverId: number | null;
  /** 仅微软账号；null 或空串表示使用内置应用 */
  clientId: string | null;
  /** 微软账号传空串表示清除保存的密码；自定义账号不能为空 */
  password?: string;
  /** 仅微软账号 */
  refreshToken?: string;
}

export interface AccountUpdateResult {
  account: AccountDto;
  /** 改了凭据、应用标识、登录名或邮局时，后端随即启动的探测任务；否则为 null */
  jobId: string | null;
}

/** 账号凭据的明文。仅在用户打开编辑器时读取，用完随弹窗卸载，不进入账号列表或持久缓存。 */
export interface AccountSecrets {
  password: string | null;
  refreshToken: string | null;
  /** 微软账号实际使用的应用标识（用内置应用时给出内置应用的标识）；自定义账号为 null */
  clientId: string | null;
}

/** 单账号授权元数据（Unix 毫秒），不含令牌文本。null 表示没有可证实的记录。 */
export interface TokenStatus {
  lastRefreshedAt: number | null;
  lastRotatedAt: number | null;
  /** 当前收信资源在本次进程中的访问令牌期限，并非刷新令牌期限。 */
  accessExpiresAt: number | null;
}

export interface ExportSkipped {
  email: string;
  reason: string;
}

/** 导出的文本，用于复制到剪贴板。内容是明文密码和令牌。 */
export interface ExportText {
  /** 每行一个账号：微软账号是四段式，自定义账号是二段式 */
  text: string;
  exported: number;
  skipped: ExportSkipped[];
}

export type ExportCopyResult = Pick<ExportText, "exported" | "skipped">;

export interface ExportSaveResult {
  /** 取消或没有可导出的凭据时为 false，取消时 skipped 为空。 */
  saved: boolean;
  path: string | null;
  exported: number;
  skipped: ExportSkipped[];
}

// ---------- 分组 ----------

export interface GroupDto {
  id: number;
  name: string;
  /** 组里跟随分组的邮箱走哪条路 */
  proxy: ProxyRoute;
}

// ---------- 代理 ----------

/**
 * 一个邮箱或分组联网走哪条路。
 * inherit：邮箱跟随所在分组，分组跟随收发设置里的全局选项；direct：直连；
 * pool：从代理池分一个固定下来；fixed：指定清单里的某个代理。
 */
export type ProxyRoute =
  | { mode: "inherit" }
  | { mode: "direct" }
  | { mode: "pool" }
  | { mode: "fixed"; proxyId: number };

/** 清单里的一个代理。密码不出后端，这里只有能显示的部分 */
export interface ProxyEntry {
  id: number;
  scheme: ProxyScheme;
  host: string;
  port: number;
  /** 需要认证时的用户名 */
  username: string | null;
  note: string | null;
  /** 参不参与从代理池自动分配 */
  inPool: boolean;
  /** 现在走它的邮箱数：自己指定的、跟随分组指定的、代理池分给它的 */
  accounts: number;
  /** 指定用它的分组数 */
  groups: number;
}

export type ProxyScheme = "http" | "socks5";

export interface ProxyImportReport {
  added: number;
  /** 清单里已经有的，或者这次粘贴里重复的 */
  duplicates: number;
  /** 看不懂的行，从 1 数起 */
  invalidLines: number[];
}

export interface ProxyTestReport {
  ok: boolean;
  millis: number;
  error: string | null;
}

// ---------- 新邮件转发 ----------

/** json：通用 JSON；telegram：Telegram 机器人；wecom：企业微信群机器人；feishu：飞书群机器人 */
export type ForwardFormat = "json" | "telegram" | "wecom" | "feishu";
/** 规则管哪些邮箱 */
export type ForwardScope = { kind: "all" } | { kind: "accounts"; ids: number[] } | { kind: "groups"; ids: number[] };
/** 空的框表示不限；一个框里多个词用逗号、顿号或换行分开，命中任一即可；不同的框要同时满足 */
export interface ForwardConditions {
  sender: string;
  subject: string;
  /** 邮件头里的收件地址，以及收下这封邮件的邮箱本身 */
  recipient: string;
  /** 只转发认出了验证码或验证链接的 */
  verificationOnly: boolean;
}
export interface ForwardRuleInput {
  name: string;
  enabled: boolean;
  scope: ForwardScope;
  conditions: ForwardConditions;
  format: ForwardFormat;
  /** 目标地址。编辑时 null 表示保留已保存的地址；新建时必填 */
  target: string | null;
  /** 经哪个代理发；null 是直连 */
  proxyId: number | null;
}
/** 一次发送的结果 */
export interface ForwardResult {
  ok: boolean;
  /** 对方返回的状态码；没连上时为 null */
  http: number | null;
  /** 失败原因，已去掉密钥；成功时为 null */
  detail: string | null;
  /** 是"发送测试消息"的结果 */
  test: boolean;
  at: number;
  /** 实际发了几次：重试过一次是 2，没发出去（比如代理已删）是 0 */
  attempts: number;
}
/** 一条规则。只有遮过的地址，没有明文 */
export interface ForwardRule {
  id: number;
  name: string;
  enabled: boolean;
  scope: ForwardScope;
  conditions: ForwardConditions;
  format: ForwardFormat;
  /** 遮住密钥部分的地址；保存的地址解不开时是一句提示 */
  targetMasked: string;
  /** 目标主机；地址解不开（换了本机主密钥）时为空字符串 */
  targetHost: string;
  proxyId: number | null;
  last: ForwardResult | null;
  /** 近一天里因为超过每轮上限没有转发的封数 */
  skippedRecent: number;
  /** 近一天里等了一小时以上还没发出去、不再发的封数 */
  expiredRecent: number;
  createdAt: number;
}

// ---------- 邮局 ----------

export interface SmtpEndpoint {
  host: string;
  port: number;
  security: ImapSecurity;
}

/** 邮局：一份保存下来的服务器配置，外加归它管的域名。 */
export interface ServerDto {
  id: number;
  name: string;
  host: string;
  port: number;
  security: ImapSecurity;
  /** 接受自签名证书 */
  acceptInvalidCerts: boolean;
  /** 归属这个邮局的域名（小写）。导入时按域名自动匹配邮局 */
  domains: string[];
  /** 有多少个账号在使用这个邮局；大于 0 时不能删除 */
  accountCount: number;
  /** 未设置时是仅收信邮局；不从收信地址猜测发信地址。 */
  smtp: SmtpEndpoint | null;
}

export interface ServerInput {
  smtp?: SmtpEndpoint | null;
  /** 不传或为 null 表示新建 */
  id?: number | null;
  name: string;
  host: string;
  port: number;
  security: ImapSecurity;
  acceptInvalidCerts: boolean;
  /** 整体替换。某个域名已归属别的邮局时保存会失败并说明原因 */
  domains: string[];
}

export interface ServerSaveResult {
  server: ServerDto;
  /** 改了连接参数、需要重新验证使用它的账号时，后端随即启动的探测任务；否则为 null */
  jobId: string | null;
}

// ---------- 导入 ----------
// 每行一个账号，几种写法可以混在同一段文本里：
//   四段式  邮箱----密码----client_id----refresh_token   微软账号（密码可以留空）
//   二段式  邮箱----密码                                 自定义邮局的账号
// 两种都可以在最后再加一段备注（明文保存，不能放密码或令牌）。
// 行里有 ---- 时只按它拆；否则看邮箱后面紧跟的符号：制表符、竖线、英文逗号、中文逗号、
// 两个以上空格；冒号只用于两段或四段，单个空格只用于两段。第一行可以是表头，列的顺序随意。
// 分不清的行报错，不会猜。规则见 crates/core/src/import.rs，模拟实现见 src/ipc/importParse.ts。

export interface ImportOptions {
  /**
   * 手动指定邮局：所有二段式的行都用它。
   * 不传或为 null 时按邮箱域名自动匹配已保存的邮局，其次匹配内置预设。
   */
  serverId?: number | null;
  /** 导入到哪个分组；不传或为 null 表示不分组 */
  groupId?: number | null;
}

/** 一行用什么分隔 */
export type ImportDelimiter = "dashes" | "tab" | "pipe" | "comma" | "fullComma" | "spaces" | "colon" | "space";

/** 表头里一列的含义；ignored 是不认识的列，导入时不读 */
export type ImportColumn = "email" | "password" | "clientId" | "refreshToken" | "note" | "ignored";

export interface ImportHeader {
  /** 表头在第几行（已跳过，不计入总行数） */
  lineNo: number;
  delimiter: ImportDelimiter;
  columns: ImportColumn[];
}

/**
 * 预检里一行的状态：
 * new 新账号；changed 已存在、凭据不同；same 已存在、凭据相同；
 * rotated 已存在、本机换过新令牌（文件里的多半是旧令牌）；conflict 已存在但类型不同；
 * duplicate 文本里重复；invalid 格式错误；unmatched 找不到邮局
 */
export type ImportRowStatus = "new" | "changed" | "same" | "rotated" | "conflict" | "duplicate" | "invalid" | "unmatched";

/** 预检表里的一行。没有密码和令牌。 */
export interface ImportRow {
  lineNo: number;
  /** 这一行的邮箱；格式错误的行只在第一段像邮箱时才有 */
  email: string | null;
  kind: "password" | "microsoft" | null;
  delimiter: ImportDelimiter | null;
  /** 二段式新账号的邮局；serverId 为 null 而 serverName 有值时，是导入时才保存的内置预设 */
  serverId: number | null;
  serverName: string | null;
  status: ImportRowStatus;
  /** 库里已有的那个账号 */
  accountId: number | null;
  /** 重复的行：第一次出现在第几行 */
  firstLine: number | null;
  /** 固定的说明文字，只含行号、域名、邮局名 */
  reason: string | null;
  note: string | null;
}

/** 勾选的一行：行号加邮箱，后端导入前逐条核对 */
export interface ImportPick {
  lineNo: number;
  email: string;
}

export interface ImportChoice {
  /** 勾选的行；不传或为 null 时按默认勾选（新账号全部导入） */
  picks?: ImportPick[] | null;
  /** 已存在的账号是否更新密码、令牌和 client_id；默认跳过 */
  updateExisting?: boolean;
  /** 导入后是否立即测试连接；默认是 */
  probe?: boolean;
}

export interface ImportInvalidLine {
  lineNo: number;
  reason: string;
  /** 该行的邮箱部分，只在它像邮箱地址时才有，不会带出密码和令牌 */
  preview: string;
  delimiter?: ImportDelimiter | null;
}

export interface ImportServerCount {
  /** null 表示这是内置预设（如 imap.qq.com），还没保存成邮局，导入时会自动保存 */
  serverId: number | null;
  name: string;
  count: number;
}

export interface ImportDomainCount {
  domain: string;
  count: number;
}

export interface ImportPreview {
  /** 非空行总数，不含表头 */
  total: number;
  /** 将被导入的新账号数：微软账号加上匹配到邮局的二段式账号 */
  valid: number;
  /** 其中微软账号的数量 */
  microsoft: number;
  /** 二段式账号将分别使用哪些邮局 */
  servers: ImportServerCount[];
  /** 找不到邮局的域名。这些行不会被导入，除非手动指定邮局或先去添加邮局 */
  unmatched: ImportDomainCount[];
  invalid: ImportInvalidLine[];
  /** 文本内部重复的邮箱数 */
  duplicates: number;
  /** 库里已经存在的邮箱数 */
  existing: number;
  /** 前几个将被导入的邮箱，用于预览 */
  sample: string[];
  /** 每一行的处理结果，按行号排 */
  rows: ImportRow[];
  /** 认出的表头；没有表头时为 null */
  header: ImportHeader | null;
  /** 已存在而凭据有变化、可以选择更新的行数 */
  updatable: number;
}

export interface ImportRunResult {
  /** 新增的账号 */
  added: number[];
  /** 更新了登录凭据的已有账号：状态改回未检测，要重新测试 */
  updated: number[];
  /** 只更新了存档密码的微软账号：密码不参与登录，状态不变，不用重新测试 */
  archived: number[];
  /** 已存在而没有写的行：凭据相同、类型不同，或者没有选择更新 */
  skippedExisting: number;
  /** 其中凭据相同的行数 */
  skippedSame: number;
  /** 能导入但没有勾选的行数 */
  unselected: number;
  invalid: number;
  /** 因为找不到邮局而没有导入的账号数 */
  unmatched: number;
  /** 随后自动启动的通道探测任务；没有写入账号、或者选择了不测试时为 null */
  jobId: string | null;
}

// ---------- 通道探测任务 ----------

export interface ProbeProgressEvent {
  jobId: string;
  done: number;
  total: number;
  accountId: number;
  email: string;
  ok: boolean;
  channel: Channel | null;
  error: string | null;
}

export interface ProbeFinishedEvent {
  jobId: string;
  total: number;
  ok: number;
  failed: number;
  /** 叫停后没有检测的账号数；它们状态不变，新导入的账号仍是新账号，下次启动会自动补测 */
  stopped: number;
}

// ---------- 微软登录 ----------

/** imap：申请 IMAP 与 SMTP 权限（默认）；graph：申请 Graph 权限 */
export type MsLoginMode = "imap" | "graph";

export interface MsLoginStartOptions {
  mode?: MsLoginMode;
  /** 预填的邮箱地址，用于给已有账号补授权 */
  loginHint?: string;
}

export interface MsLoginFinishedEvent {
  flowId: string;
  ok: boolean;
  /** 用户主动取消时为 true */
  cancelled: boolean;
  account: AccountDto | null;
  error: string | null;
}

// ---------- 单个自定义账号 ----------

export interface ImapPreset {
  host: string;
  port: number;
  security: ImapSecurity;
  /** 给用户的提示，例如"QQ 邮箱需要使用授权码而不是登录密码" */
  hint: string | null;
}

export interface ImapConfigInput {
  email: string;
  password: string;
  /** 登录名默认用邮箱地址。 */
  loginName?: string | null;
  /** 手动指定或界面已匹配的邮局；优先于域名与手填配置，跨域也可复用。 */
  serverId?: number | null;
  groupId?: number | null;
  /** 无 serverId 和 host 时，只在已保存的邮局中匹配域名，不猜测服务器。 */
  host?: string;
  port?: number;
  security?: ImapSecurity;
  acceptInvalidCerts?: boolean;
}

export type ConnTestStepName = "connect" | "tls" | "greeting" | "login" | "list";

export interface ConnTestStep {
  name: ConnTestStepName;
  ok: boolean;
  /** 耗时毫秒 */
  ms: number;
  detail: string | null;
}

export interface ConnTestReport {
  ok: boolean;
  steps: ConnTestStep[];
  /** 失败时给用户的说明 */
  error: string | null;
  /** 成功时服务器上的文件夹名 */
  folders: string[];
}

/** 由后端按当前分组成员解析范围；未分组与全部账号是两个独立范围。 */
export type MailScope = { kind: "all" } | { kind: "accounts"; ids: number[] } | { kind: "group"; groupId: number | null };
export type MailKind = "inbox" | "junk" | "sent";
export type MailFolder = "all" | MailKind;
export type ReceiveFolders = "incoming" | "sent";
export interface OutgoingMail { accountId: number; expectedFrom: string; to: string; subject: string; body: string }
/** sync：增量，只下载新邮件并同步已读与删除；full：全量，把范围内的邮件重新下载一遍 */
export type ReceiveMode = "sync" | "full";
export interface ReceiveSettings {
  concurrency: number;
  /** 没有单独设置的邮箱用的固定代理；null 是直连 */
  proxyUrl: string | null;
  /** 没有单独设置的邮箱从代理池里分配。开着时上面的固定代理不用 */
  proxyPool: boolean;
  /** 打开未读邮件时标为已读并写回服务器 */
  markReadOnOpen: boolean;
  /** 后台自动收取的总开关。开着也只收各自打开了自动收取的邮箱 */
  autoReceive: boolean;
  /** 隔多少分钟自动收取一次，1 到 1440 */
  autoIntervalMinutes: number;
  /** 自动收取到新邮件时发系统通知 */
  notifyNewMail: boolean;
  /** 通知里直接写出认出来的验证码 */
  notifyShowCode: boolean;
  /** 关掉主窗口后留在托盘里继续收取 */
  keepInTray: boolean;
  /** 只收最近多少天的邮件，0 是不限。已经收下来的更早的邮件不动 */
  historyDays: number;
}
/** token：要求令牌；none：不验证，能连上端口的都能读 */
export type LocalApiAuth = "token" | "none";
export interface LocalApiSettings {
  enabled: boolean;
  /** 监听地址，只能是 IP；0.0.0.0 表示所有网卡 */
  host: string;
  port: number;
  auth: LocalApiAuth;
  /** 访问密钥：本身能读所有邮箱，也用来算每个邮箱的单独令牌 */
  key: string;
  /** 允许带访问密钥的脚本领取和标记邮箱（POST）。默认关闭；不验证时保存会被关掉 */
  allowClaim: boolean;
}
export interface LocalApiStatus {
  running: boolean;
  /** 实际监听的地址，例如 0.0.0.0:18765 */
  address: string | null;
  /** 没能开始监听的原因 */
  error: string | null;
}
export interface LocalApiState { settings: LocalApiSettings; status: LocalApiStatus }
/** 标记已读或未读之后写回服务器的情况。本机的状态无论如何都已经改好。 */
export interface SeenOutcome {
  /** 这次已经写到服务器的邮件数 */
  synced: number;
  /** 本机已改、服务器还没同步的邮件数；下次收取时会再试 */
  pending: number;
  /** 没写成的原因，相同的只列一次 */
  errors: string[];
}
/** 全部标为已读：标了几封，以及写回服务器的情况 */
export interface ReadAllOutcome extends SeenOutcome {
  marked: number;
}
/** 收取失败的一个邮箱。code 是错误类别（auth、network、invalid、protocol 等），界面据此分组 */
export interface ReceiveFailure { accountId: number; email: string; code: string; message: string }
export interface ReceiveJob {
  id: string;
  mode: ReceiveMode;
  /** 收的是来信还是已发送；只重收失败的邮箱时照这一次的来 */
  folders: ReceiveFolders;
  /** 是后台自动收取发起的，不是在界面上点的 */
  auto: boolean;
  total: number;
  /** 收完的邮箱数（含失败的），不含叫停后没收的 */
  done: number;
  failed: number;
  /** 正在收的邮箱数 */
  active: number;
  /** 叫停时还没开始、这一轮不再收的邮箱数 */
  stopped: number;
  /** 已经叫停；还在跑时表示在等正在收的收完 */
  stopping: boolean;
  messages: number;
  running: boolean;
  /** 结束的时刻（毫秒时间戳）；还在跑时为 null */
  finishedAt: number | null;
  errors: ReceiveFailure[];
}
/**
 * 收取状态：当前任务，另带上次手动收取的失败名单。结束了、有失败的手动任务被下一次收取换下来时并进名单；
 * 之后手动收取真正收过的邮箱和删掉的账号从名单里去掉，去空了为 null。只在本次运行内保留
 */
export type ReceiveStatus = ReceiveJob & { lastManual: ReceiveJob | null };
/** 邮件头里的一个收件地址。delivered 是邮件头记录的实际投递地址，只用于匹配，不在界面显示。 */
export interface MailRecipient { name: string; address: string; kind: "to" | "cc" | "delivered" }
export interface MailRow {
  id: number;
  accountId: number;
  email: string;
  folder: string;
  kind: MailKind;
  subject: string;
  sender: string;
  /** null 表示旧缓存，还不知道收件人；下次收取这个邮箱时补上 */
  recipients: MailRecipient[] | null;
  receivedAt: number;
  seen: boolean;
  /** 从主题和正文里认出的验证码；没认出是 null */
  code: string | null;
  /** 从正文里认出的验证链接 */
  link: string | null;
  /** 附件个数（不含内嵌图片）；null 表示还不知道（升级前收下来的邮件），打开一次或全量收取后补上 */
  attachmentCount: number | null;
}
export interface InlineMailImage { cid: string; dataUrl: string }
/** 取码表要哪一种：code 认出了验证码的；link 认出了验证链接的；any 有一样就算。两样都有的邮件哪一种都算 */
export type VerificationWant = "code" | "link" | "any";

// ---------- 等验证码 ----------

/** 收不了、已经不再等的一个邮箱 */
export interface WatchFailure { accountId: number; email: string; message: string }
/** 等什么：code 只要验证码；any 验证码或验证链接都行（同一批里验证码优先） */
export type WatchWant = "code" | "any";
/** 正在等的那一次 */
export interface WatchStatus {
  id: string;
  /** 盯着的邮箱 */
  ids: number[];
  /** 只等寄给这个地址的 */
  recipient: string | null;
  /** 一共等多少秒 */
  seconds: number;
  /** 还剩多少秒 */
  left: number;
  /** 等什么 */
  want: WatchWant;
  dropped: WatchFailure[];
}
/**
 * mail://watch 事件：进行中每秒一次；结束时一次。found 的 code 只等到验证链接时为空，链接从 mail.link 读；
 * copied 表示后台已经复制好（只有 macOS 会；有验证码复制验证码，没有就复制链接），
 * earlier 表示这封是开始等待前就收下来的；timeout 的 skipped 是符合条件、但邮件时间太早没算进来的封数
 */
export type WatchEvent =
  | ({ state: "running" } & WatchStatus)
  | { id: string; state: "found"; mail: MailRow; code: string | null; copied: boolean; earlier: boolean }
  | { id: string; state: "timeout"; skipped: number }
  | { id: string; state: "cancelled" }
  | { id: string; state: "failed"; reason: string; errors: WatchFailure[] };

// ---------- 附件 ----------

/** file 普通文件；message 被转发的整封邮件（存成 .eml）；link 云端链接附件，不能下载 */
export type AttachmentKind = "file" | "message" | "link";
export interface MailAttachment {
  /** 部件号或附件编号，保存时原样传回去 */
  part: string;
  /** 显示用的名字，可以为空 */
  name: string;
  /** 保存时用的文件名（清洗过） */
  fileName: string;
  mime: string;
  size: number;
  /** 大小是估算的 */
  approx: boolean;
  /** 被正文引用的内嵌图片 */
  inline: boolean;
  kind: AttachmentKind;
  /** 打开时能执行代码的文件 */
  risky: boolean;
}
export interface AttachmentList {
  /** legacy：很早版本的缓存，重新收取后才能看附件 */
  state: "known" | "legacy";
  items: MailAttachment[];
  /** 附件总数（不含内嵌图片），清单截断时比列出来的多 */
  count: number;
  truncated: boolean;
  /** 这次是联网补上的 */
  filled: boolean;
}
export interface AttachmentSaveResult { saved: boolean; fileName: string | null; bytes: number; revealId: string | null }
export interface AttachmentSaveAllResult {
  saved: { part: string; fileName: string }[];
  /** `name` 和清单里显示的一样：没有名字的附件是生成的"附件-N.ext" */
  failed: { part: string; name: string; message: string }[];
  revealId: string | null;
  cancelled: boolean;
  /** 选了文件夹；在对话框里取消时为 false */
  picked: boolean;
}
/** queued 在等下载名额（同一邮箱已有别的附件在下载）；connecting 正在连接邮箱服务器；receiving 正在接收内容 */
export type AttachmentStage = "queued" | "connecting" | "receiving";
export interface AttachmentProgress { jobId: string; index: number; count: number; done: number; total: number; stage: AttachmentStage }
export interface MailContent { inlineImages?: InlineMailImage[]; text: string; html: string | null; complete: boolean; legacy: boolean }
export interface MailPage { items: MailRow[]; total: number }
/** 邮件列表的搜索与筛选条件，几项同时生效。 */
export interface MailQuery {
  /** 用空白分开的搜索词，每个词都要出现在发件人、主题、收件地址或所属邮箱里 */
  text: string;
  /** 只看寄给这些地址之一的邮件；写的是已添加的邮箱时，这个邮箱里的邮件都算。空数组表示不限 */
  addresses: string[];
  unread: boolean;
  /** 只看邮件时间不早于它的（毫秒时间戳） */
  since: number | null;
  /** 只看认出了验证码或验证链接的 */
  verification: boolean;
  /** 只看有附件的（不含只有内嵌图片的） */
  attachments: boolean;
  /** 只看发件地址正好是它的（已校验、英文字母小写）；不按发件人筛选时是 null */
  from: string | null;
}

// ---------- 整库备份与恢复 ----------

/** 备份、校验、恢复的阶段：拍快照、换钥、压实、写文件、校验、解密、升级、检查、替换 */
export type BackupPhase = "snapshot" | "prepare" | "compact" | "write" | "verify" | "drain" | "decrypt" | "upgrade" | "check" | "replace";
export interface BackupProgress { phase: BackupPhase; done: number; total: number }
/** 生成备份前的估算 */
export interface BackupEstimate {
  accounts: number;
  mails: number;
  /** 整个数据库实际占用的字节数 */
  totalBytes: number;
  /** 其中邮件缓存占的字节数；不含邮件时约为 totalBytes - mailBytes */
  mailBytes: number;
  /** 上次生成备份的时间；恢复过的库里是所恢复那份备份的生成时间 */
  lastBackupAt: number | null;
}
/** 数据目录里还留着几份副本：升级前副本（升级时会自动清掉较旧的，用户动过的不清，可能不止两份）和恢复前副本（不会自动清理） */
export interface LocalCopies {
  upgrade: number;
  restore: number;
}
/** 备份文件头里的概要，没有密码看不到 */
export interface BackupSummary {
  format: number;
  appVersion: string;
  dbVersion: number;
  createdAt: number;
  includesMail: boolean;
  accounts: number;
  groups: number;
  servers: number;
  proxies: number;
  aliases: number;
  forwardRules: number;
  mails: number;
  payloadLen: number;
}
export interface BackupSaveResult {
  /** 保存对话框里选了取消时为 false，其余字段为空 */
  saved: boolean;
  path: string | null;
  bytes: number;
  summary: BackupSummary | null;
  /** 本机已经解不开、原样放进备份的值的个数 */
  unreadable: number;
}
/** 选中的备份文件。界面只拿到编号，恢复时凭编号找回文件 */
export interface PickedBackup { id: string; name: string; bytes: number }
export interface BackupInspect {
  summary: BackupSummary;
  /** 当前程序的数据库版本：备份比它旧时恢复会自动升级 */
  currentDbVersion: number;
  /** 当前库里的账号数，恢复后都会被备份里的内容取代 */
  currentAccounts: number;
}
export interface RestoreResult {
  summary: BackupSummary;
  /** 恢复前的数据另存在这个目录里 */
  preRestoreDir: string;
  /** 备份里就已经解不开的值的个数 */
  unreadable: number;
  /** 备份里本地 API 是开着的，恢复时关掉了 */
  localApiDisabled: boolean;
}

// ---------- 启动失败 ----------

/**
 * 启动失败的类别，说明页按它写原因和处理办法：
 * keyring 钥匙串或密钥服务；key_file 主密钥放在数据目录的 master.key 里，这个文件读不出或内容不对；
 * key_missing 系统的密钥存储里没有主密钥，而库里已有加密数据（程序没有生成新密钥）；
 * key_file_missing 同上，但主密钥本该在数据目录的 master.key 里，这个文件不在了；
 * key_mismatch 取到的主密钥解不开这份库（多半是别处的数据目录拷了过来）；
 * schema_newer 数据由更新版本的程序建的；upgrade_copy 升级前没能留下副本，没有升级；
 * upgrade_failed 升级没成功、已整体撤回；db_busy 数据库被别的程序占着；db_corrupt 数据库损坏或不是数据库；
 * storage 磁盘满、只读、没有权限、打不开；other 其他
 */
export type StartupKind =
  | "keyring" | "key_file" | "key_missing" | "key_file_missing" | "key_mismatch"
  | "schema_newer" | "upgrade_copy" | "upgrade_failed" | "db_busy" | "db_corrupt" | "storage" | "other";

/** 数据目录里一份升级前留下的副本 */
export interface UpgradeCopy {
  /** 副本目录名，形如 pre-upgrade-v20-20261213-101500 */
  name: string;
  /** 副本里数据库的结构版本 */
  version: number;
  /** 创建时间（本机时间），形如 2026-12-13 10:15:00 */
  createdAt: string;
  /** 和当前程序的结构版本一样：退回后当前程序直接能打开 */
  sameVersion: boolean;
}

/** 启动失败的情况。字段与 src-tauri/src/startup.rs 的 StartupFailure 一一对应 */
export interface StartupFailure {
  /** 后端给的类别；界面不认识的按 other 处理 */
  kind: StartupKind | (string & {});
  /** 后端的错误码；拿不到数据目录时为 data_dir */
  code: string;
  /** 原始说明，数据目录已换成「[数据目录]」，家目录已换成 ~ */
  detail: string;
  /** 数据目录，家目录已换成 ~；拿不到数据目录时为 null */
  dataDir: string | null;
  /** 库里的结构版本：库比程序新时是库的版本，升级没成功时是升级前的版本 */
  foundVersion: number | null;
  /** 当前程序支持到的结构版本 */
  supportedVersion: number;
  /** 升级没成功时刚留下的副本目录名 */
  keptCopy: string | null;
  /** 库比程序新时，数据目录里可以退回的升级前副本，从新到旧 */
  copies: UpgradeCopy[];
  appVersion: string;
  /** 系统：macos、windows、linux 等 */
  os: string;
  arch: string;
}
