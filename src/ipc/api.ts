// 前端访问后端的唯一入口。界面代码只依赖这里的 Api 接口，
// 不直接引用 @tauri-apps/*，这样在普通浏览器里可以换成模拟实现。

import type {
  AccountDto,
  AccountEdit,
  AccountSecrets,
  AccountUpdateResult,
  AliasInput,
  AttachmentList,
  AttachmentProgress,
  AttachmentSaveAllResult,
  AttachmentSaveResult,
  BackupEstimate,
  BackupInspect,
  BackupProgress,
  BackupSaveResult,
  ConnTestReport,
  LocalCopies,
  ExportCopyResult,
  ExportSaveResult,
  ExportText,
  DiscoverOptions,
  Discovery,
  ForwardResult,
  ForwardRule,
  ForwardRuleInput,
  GroupDto,
  ImapConfigInput,
  ImapPreset,
  ImportChoice,
  ImportOptions,
  ImportPreview,
  ImportRunResult,
  InlineMailImage,
  LocalApiSettings,
  LocalApiState,
  MailContent,
  MailAlias,
  MailFolder,
  MailPage,
  MailQuery,
  MailRow,
  MailScope,
  MsLoginFinishedEvent,
  MsLoginStartOptions,
  OutgoingMail,
  PickedBackup,
  ProxyEntry,
  ProxyImportReport,
  ProxyRoute,
  ProxyScheme,
  ProxyTestReport,
  ProbeFinishedEvent,
  ProbeProgressEvent,
  ReceiveFolders,
  ReceiveMode,
  ReceiveSettings,
  ReceiveStatus,
  SeenOutcome,
  StartupFailure,
  ReadAllOutcome,
  RestoreResult,
  ServerDto,
  ServerInput,
  ServerSaveResult,
  TokenStatus,
  UpdateCheckResult,
  VerificationWant,
  WatchEvent,
  WatchStatus,
  WatchWant,
} from "./types";

export type Unlisten = () => void;

export interface ApiEvents {
  /** 账号列表有增删改，收到后应重新拉取列表 */
  "accounts://changed": null;
  /** 分组有增删改 */
  "groups://changed": null;
  /** 邮局有增删改，或者各邮局的使用数量变了 */
  "servers://changed": null;
  "probe://progress": ProbeProgressEvent;
  "probe://finished": ProbeFinishedEvent;
  "auth://ms-finished": MsLoginFinishedEvent;
  /** 收取任务开始或结束了。后台自动收取起的任务界面事先不知道，靠它去读进度 */
  "receive://changed": null;
  /** 收发设置在界面之外被改了（托盘菜单里暂停或恢复自动收取） */
  "receive://settings": null;
  /** 点了新邮件通知。mail 是要打开的那封；通知里是好几封时为 null，只回到全部邮件 */
  "mail://open": { mail: MailRow | null };
  /** 转发规则有增删改，或者后台发了转发、规则的最近结果变了 */
  "forward://changed": null;
  /** 备份、校验或恢复的进度 */
  "backup://progress": BackupProgress;
  /** 保存附件的进度，按 jobId 分发 */
  "attachment://progress": AttachmentProgress;
  /** 等验证码的进度和结果 */
  "mail://watch": WatchEvent;
}

export interface Api {
  /** 只读取当前安装的版本，不联网。 */
  appVersion(): Promise<string>;
  checkAppUpdate(): Promise<UpdateCheckResult>;
  openAppReleases(): Promise<void>;

  // ---------- 启动失败 ----------
  /** 启动时数据目录、数据库或钥匙串打不开的情况；正常启动时为 null。界面挂载前先问一次 */
  startupFailure(): Promise<StartupFailure | null>;
  /** 重新启动程序再试一次。下面三个只在启动失败时可用，正常运行时报错 */
  startupRestart(): Promise<void>;
  /** 在访达（资源管理器）里显示数据目录 */
  startupRevealDataDir(): Promise<void>;
  /** 退出程序 */
  startupQuit(): Promise<void>;

  // ---------- 整库备份与恢复 ----------
  /** 估算备份大小和上次备份的时间 */
  backupEstimate(): Promise<BackupEstimate>;
  /** 先查密码规则，再弹保存对话框并生成备份；选了取消时 saved 为 false。进度走 backup://progress */
  backupCreate(password: string, includeMail: boolean): Promise<BackupSaveResult>;
  /** 取消正在进行的备份、校验或恢复；恢复到了替换那一步就不能再取消 */
  backupCancel(): Promise<void>;
  /** 弹出选择对话框选一个备份文件；用户取消时返回 null */
  backupPick(): Promise<PickedBackup | null>;
  /** 核对密码并把整份备份解一遍校验（不落盘），返回概要 */
  backupInspect(id: string, password: string): Promise<BackupInspect>;
  /** 用选中的备份整库替换当前数据。expectedCreatedAt 是确认前看到的创建时间 */
  backupRestore(id: string, password: string, expectedCreatedAt: number): Promise<RestoreResult>;
  /** 数据目录里还留着几份升级前、恢复前的副本。只读；删除账号的确认框据此提醒副本里还有旧凭据 */
  localCopies(): Promise<LocalCopies>;
  /** 正常运行时在访达（资源管理器）里显示数据目录，有 freemail.db 时选中它。只打开，不改动任何东西 */
  dataDirReveal(): Promise<void>;
  /** 恢复完成后重启程序 */
  appRestart(): Promise<void>;

  // ---------- 别名簿（本机的对应关系，不在服务商那里创建或修改别名） ----------
  aliasList(): Promise<MailAlias[]>;
  /** 登记或修改一条别名。地址已登记到别的邮箱时，只有 allowMove（在别名簿里编辑）才改过去 */
  aliasSave(input: AliasInput, allowMove?: boolean): Promise<MailAlias>;
  aliasRemove(address: string): Promise<void>;
  /** 自动发现：邮件里出现过、还没登记的收件地址。accountId 为 null 表示所有邮箱；已被认出的、已忽略的按 show 决定列不列 */
  aliasDiscover(accountId: number | null, show: DiscoverOptions): Promise<Discovery>;
  /** 在自动发现里忽略这个地址（只对这个邮箱），或者恢复 */
  aliasDismiss(accountId: number, address: string, dismissed: boolean): Promise<void>;

  /** mode 不传时为全量。返回占位以后的整份状态：被换下来的手动任务可能刚并进上次手动收取 */
  receiveStart(scope: MailScope, folders: ReceiveFolders, mode?: ReceiveMode): Promise<ReceiveStatus>;
  receiveStatus(): Promise<ReceiveStatus | null>;
  /** 叫停编号对得上的那次收取：还没开始的邮箱不再收，正在收的收完。返回最新的状态 */
  receiveCancel(jobId: string): Promise<ReceiveStatus | null>;
  receiveSettings(): Promise<ReceiveSettings>;
  receiveSettingsSave(settings: ReceiveSettings): Promise<ReceiveSettings>;
  /**
   * 把访问密钥、令牌这类敏感的短文本写进剪贴板。内容要等后端算出来时传一个 Promise：
   * 有的网页视图只允许在点击的当下写剪贴板，实现会处理好这一点。
   */
  copySensitive(text: string | Promise<string>): Promise<void>;
  localApiState(): Promise<LocalApiState>;
  /** 保存后立即按新设置重新监听；监听失败不算保存失败，原因在返回的 status.error 里 */
  localApiSave(settings: LocalApiSettings): Promise<LocalApiState>;
  localApiNewKey(): Promise<string>;
  /** 某个邮箱的单独令牌：小写十六进制的 HMAC-SHA256(访问密钥, 小写邮箱) */
  localApiToken(key: string, email: string): Promise<string>;
  /** 给出 recipient 时只返回邮件头里有这个收件地址（连同它的加号变体；*@域名 是整个域名）的邮件 */
  mailList(scope: MailScope, folder: MailFolder, offset: number, limit: number, recipient?: string | null, query?: MailQuery | null): Promise<MailPage>;
  /**
   * 取码表：这些邮箱各自最新的一封验证码（或验证链接）邮件，从新到旧；没有的邮箱不返回。只查本机，不联网。
   * 只看收件箱和垃圾箱、邮件时间不早于 since 的；编号最多 5000 个，since 不能早于 7 天前
   */
  mailLatestVerifications(ids: number[], since: number, want: VerificationWant): Promise<MailRow[]>;
  mailSend(draft: OutgoingMail): Promise<void>;
  mailContent(id: number): Promise<MailContent>;
  /** mailId 是图片所在的邮件：它的邮箱走代理时不下载（图片是直连下载的） */
  mailImage(url: string, publicDns?: boolean, mailId?: number): Promise<string>;
  mailTranslate(id: number): Promise<string>;
  mailTranslateLocal(id: number): Promise<string>;
  mailTranslationSettings(): Promise<void>;
  mailCopyLink(url: string): Promise<void>;
  mailOpenLink(url: string): Promise<void>;
  /** 把一批邮件标为已读或未读：本机立即生效，随后写回各自的邮箱服务器 */
  mailSetSeen(ids: number[], seen: boolean): Promise<SeenOutcome>;
  /** 把范围和文件夹里的未读邮件全部标为已读，并写回服务器 */
  mailMarkAllRead(scope: MailScope, folder: MailFolder): Promise<ReadAllOutcome>;
  /** 点开了这些邮箱：到现在为止收下来的都不再算新邮件 */
  accountMarkViewed(ids: number[]): Promise<void>;
  mailDeleteLocal(id: number): Promise<void>;

  // ---------- 等验证码 ----------
  /**
   * 盯着 1 到 10 个邮箱等一封新的验证码或验证链接，等 60、180 或 300 秒。skip 是这次运行里复制过验证码、
   * 复制或打开过验证链接的邮件，开始前查到它们不算等到。want 不给时按 "any"（验证码或链接都行，同一批里验证码优先）。
   * 立即返回状态，进度和结果走 mail://watch 事件；已经在等时报 busy
   */
  mailWatchStart(ids: number[], seconds: number, recipient: string | null, skip: number[], want?: WatchWant): Promise<WatchStatus>;
  /** 取消；编号对不上（已经结束）时什么也不做 */
  mailWatchCancel(id: string): Promise<void>;
  /** 正在等的那一次；界面刷新后用它恢复等待条 */
  mailWatchStatus(): Promise<WatchStatus | null>;
  mailPurge(id: number): Promise<void>;
  mailBody(id: number): Promise<string>;

  // ---------- 附件（按需从邮箱服务器取，不进数据库） ----------
  /** 附件清单；还不知道时联网取一次结构补上 */
  mailAttachments(id: number): Promise<AttachmentList>;
  /** 弹系统保存对话框保存一个附件；取消时 saved 为 false。超过 100 MB 要先确认，否则报 confirm_large */
  attachmentSave(mailId: number, part: string, jobId: string, confirmLarge?: boolean): Promise<AttachmentSaveResult>;
  /** 选一个文件夹保存全部附件（不含内嵌图片和云端链接），重名加序号、不覆盖 */
  attachmentSaveAll(mailId: number, jobId: string, confirmLarge?: boolean): Promise<AttachmentSaveAllResult>;
  attachmentCancel(jobId: string): Promise<void>;
  /** 在访达（资源管理器）里显示保存下来的文件。只传保存结果的编号 */
  attachmentReveal(revealId: string): Promise<void>;
  /** 补上正文缓存里没有的内嵌图片 */
  mailInlineImages(id: number, cids: string[]): Promise<InlineMailImage[]>;

  // ---------- 账号 ----------
  accountList(): Promise<AccountDto[]>;
  accountRemove(ids: number[]): Promise<void>;
  /** 重新探测通道，返回任务号，进度走 probe:// 事件 */
  accountReprobe(ids: number[]): Promise<{ jobId: string }>;
  /** 叫停一个通道检测任务：还没开始测的不再测，正在测的测完；结果走 probe://finished 的 stopped */
  probeCancel(jobId: string): Promise<void>;
  /** 编辑账号。改动需要重新验证登录时，结果里带着随即启动的探测任务号 */
  accountUpdate(id: number, edit: AccountEdit): Promise<AccountUpdateResult>;
  /** 取账号凭据的明文。只在用户主动打开账号编辑器等明确的凭据查看操作中调用 */
  accountSecrets(id: number): Promise<AccountSecrets>;
  /** 读取本地时间记录，不联网。 */
  accountTokenStatus(id: number): Promise<TokenStatus>;
  /** 用户主动为单个微软账号向令牌端点验证，绕过访问令牌缓存。 */
  accountTokenRefresh(id: number): Promise<TokenStatus>;
  /** 把一批账号移到某个分组；groupId 为 null 表示移出分组 */
  accountSetGroup(ids: number[], groupId: number | null): Promise<void>;
  /** 仅修改备注，null 表示清空；任一账号不存在时整批不变。 */
  accountSetNote(ids: number[], note: string | null): Promise<number>;
  /** 给一批邮箱打开或关掉后台自动收取；任一账号不存在时整批不变。 */
  accountSetAutoReceive(ids: number[], on: boolean): Promise<number>;
  /** 把一批邮箱标为已用或取消已用。标为已用时保留第一次的时刻；任一账号不存在时整批不变。 */
  accountSetUsed(ids: number[], used: boolean): Promise<number>;
  /** 按 N 取号：只在这个邮箱仍未用时标上。返回 false 表示刚被别处（本地 API 的脚本）领走；邮箱不在了报 not_found */
  accountTake(id: number): Promise<boolean>;
  /** 给一批邮箱设置联网走哪条路；任一账号不存在时整批不变。 */
  accountSetProxy(ids: number[], route: ProxyRoute): Promise<number>;
  /** 导出账号文本，用于复制到剪贴板。ids 为 null 表示全部账号 */
  accountExport(ids: number[] | null): Promise<ExportText>;
  /** 仅复制显式选中的账号；结果不含明文。 */
  accountExportCopy(ids: number[]): Promise<ExportCopyResult>;
  /** 导出到文件：后端弹出系统的保存对话框并写入。ids 为 null 表示全部账号 */
  accountExportSave(ids: number[] | null): Promise<ExportSaveResult>;

  // ---------- 分组 ----------
  groupList(): Promise<GroupDto[]>;
  groupCreate(name: string): Promise<GroupDto>;
  groupRename(id: number, name: string): Promise<GroupDto>;
  /** 删除分组。组里的账号不会被删除，只是回到未分组 */
  groupRemove(id: number): Promise<void>;
  /** 给分组设置联网走哪条路：组里跟随分组的邮箱都用它 */
  groupSetProxy(id: number, route: ProxyRoute): Promise<void>;

  // ---------- 代理池 ----------
  proxyList(): Promise<ProxyEntry[]>;
  /** 批量添加，一行一个。scheme 是没写协议的那些行按哪种协议算 */
  proxyImport(text: string, scheme: ProxyScheme, inPool: boolean): Promise<ProxyImportReport>;
  proxyUpdate(id: number, note: string | null, inPool: boolean): Promise<void>;
  /** 删除一批代理，返回删掉的个数。还被邮箱或分组指定着的不能删 */
  proxyRemove(ids: number[]): Promise<number>;
  /** 让代理池把所有邮箱重新分一遍，各邮箱下次联网时生效。返回清掉了多少个邮箱的分配 */
  proxyPoolReset(): Promise<number>;
  /** 经这个代理连一次微软邮箱的收信端口，看通不通 */
  proxyTest(id: number): Promise<ProxyTestReport>;

  // ---------- 新邮件转发 ----------
  forwardRuleList(): Promise<ForwardRule[]>;
  /** 新建（id 为 null）或修改一条规则。input.target 为 null 表示保留已保存的地址 */
  forwardRuleSave(id: number | null, input: ForwardRuleInput): Promise<ForwardRule>;
  forwardRuleRemove(ids: number[]): Promise<number>;
  forwardRuleSetEnabled(id: number, enabled: boolean): Promise<void>;
  /**
   * 用表单里（可能还没保存）的设置发一条测试消息。发送失败不算出错，看结果里的 ok。
   * 给了 id、而且地址（留空或与已保存的相同）、格式、代理都和已保存的一样时，结果才记到规则上
   */
  forwardRuleTest(id: number | null, input: ForwardRuleInput): Promise<ForwardResult>;

  // ---------- 邮局 ----------
  serverList(): Promise<ServerDto[]>;
  /** 新建或修改邮局 */
  serverSave(input: ServerInput): Promise<ServerSaveResult>;
  /** 删除邮局。还有账号在用时会失败并说明原因 */
  serverRemove(id: number): Promise<void>;
  /** 检查一份邮局配置能否连通：只测连接、加密、问候三步，不需要账号 */
  serverTest(input: ServerInput, protocol?: "imap" | "smtp"): Promise<ConnTestReport>;

  // ---------- 导入 ----------
  importPreview(text: string, options?: ImportOptions): Promise<ImportPreview>;
  importRun(text: string, options?: ImportOptions, choice?: ImportChoice): Promise<ImportRunResult>;

  // ---------- 微软登录 ----------
  /** 打开系统浏览器开始登录，结果走 auth://ms-finished 事件 */
  msLoginStart(options?: MsLoginStartOptions): Promise<{ flowId: string }>;
  msLoginCancel(flowId: string): Promise<void>;

  // ---------- 单个自定义账号 ----------
  /** 按邮箱域名给出内置的服务器预设（不查已保存的邮局，那个由界面用 serverList 的结果自己匹配） */
  imapPreset(email: string): Promise<ImapPreset | null>;
  imapTest(config: ImapConfigInput): Promise<ConnTestReport>;
  imapAdd(config: ImapConfigInput): Promise<AccountDto>;

  on<K extends keyof ApiEvents>(
    event: K,
    handler: (payload: ApiEvents[K]) => void,
  ): Promise<Unlisten>;
}
