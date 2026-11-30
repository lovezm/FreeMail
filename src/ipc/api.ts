// 前端访问后端的唯一入口。界面代码只依赖这里的 Api 接口，
// 不直接引用 @tauri-apps/*，这样在普通浏览器里可以换成模拟实现。

import type {
  AccountDto,
  ConnTestReport,
  ImapConfigInput,
  ImapPreset,
  ImportPreview,
  ImportRunResult,
  MsLoginFinishedEvent,
  MsLoginStartOptions,
  ProbeFinishedEvent,
  ProbeProgressEvent,
} from "./types";

export type Unlisten = () => void;

export interface ApiEvents {
  /** 账号列表有增删改，收到后应重新拉取列表 */
  "accounts://changed": null;
  "probe://progress": ProbeProgressEvent;
  "probe://finished": ProbeFinishedEvent;
  "auth://ms-finished": MsLoginFinishedEvent;
}

export interface Api {
  accountList(): Promise<AccountDto[]>;
  accountRemove(ids: number[]): Promise<void>;
  /** 重新探测通道，返回任务号，进度走 probe:// 事件 */
  accountReprobe(ids: number[]): Promise<{ jobId: string }>;

  importPreview(text: string): Promise<ImportPreview>;
  importRun(text: string): Promise<ImportRunResult>;

  /** 打开系统浏览器开始登录，结果走 auth://ms-finished 事件 */
  msLoginStart(options?: MsLoginStartOptions): Promise<{ flowId: string }>;
  msLoginCancel(flowId: string): Promise<void>;

  imapPreset(email: string): Promise<ImapPreset | null>;
  imapTest(config: ImapConfigInput): Promise<ConnTestReport>;
  imapAdd(config: ImapConfigInput): Promise<AccountDto>;

  on<K extends keyof ApiEvents>(
    event: K,
    handler: (payload: ApiEvents[K]) => void,
  ): Promise<Unlisten>;
}
