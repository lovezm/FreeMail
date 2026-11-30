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
  imapHost: string | null;
  imapPort: number | null;
  imapSecurity: ImapSecurity | null;
  /** 微软账号使用的应用标识；null 表示使用 FreeMail 内置应用 */
  clientId: string | null;
  /** 未读数。收信功能完成前恒为 0 */
  unread: number;
  /** 毫秒时间戳 */
  createdAt: number;
}

/** 命令失败时抛出的错误。 */
export interface AppError {
  /** 机器可读的错误类别，如 auth、network、invalid、keyring、db */
  code: string;
  /** 可直接展示给用户的中文说明 */
  message: string;
}

// ---------- 四段式导入 ----------

export interface ImportInvalidLine {
  lineNo: number;
  reason: string;
  /** 该行开头的一小段，已隐去令牌 */
  preview: string;
}

export interface ImportPreview {
  /** 非空行总数 */
  total: number;
  /** 格式正确、可以导入的行数（已去掉文本内重复和库里已有的） */
  valid: number;
  invalid: ImportInvalidLine[];
  /** 文本内部重复的邮箱数 */
  duplicates: number;
  /** 库里已经存在的邮箱数 */
  existing: number;
  /** 前几个将被导入的邮箱，用于预览 */
  sample: string[];
}

export interface ImportRunResult {
  /** 新增的账号 */
  added: number[];
  skippedExisting: number;
  invalid: number;
  /** 随后自动启动的通道探测任务；没有新增账号时为 null */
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

// ---------- 自定义 IMAP ----------

export interface ImapPreset {
  host: string;
  port: number;
  security: ImapSecurity;
  /** 给用户的提示，例如"QQ 邮箱需要使用授权码而不是登录密码" */
  hint: string | null;
}

export interface ImapConfigInput {
  email: string;
  /** 登录名，留空则使用邮箱地址 */
  loginName: string | null;
  password: string;
  host: string;
  port: number;
  security: ImapSecurity;
  /** 接受自签名证书 */
  acceptInvalidCerts: boolean;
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
