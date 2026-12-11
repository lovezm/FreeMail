// 进行中的附件保存放在全局：阅读窗格换邮件时附件区域整个卸载，切回来时进度条和「取消」还在，
// 「保存」也照样禁用，不会对同一个附件再发起一次下载。进度事件的监听整个程序只挂一次。
import { create } from "zustand";
import { api, type AttachmentProgress } from "@/ipc";

export interface AttachmentJob {
  jobId: string;
  /** 最近一次进度；还没收到时为空 */
  progress?: AttachmentProgress;
  /** 点了取消、后端还没停下 */
  cancelling: boolean;
}

interface JobsState {
  /** 键见 `jobKey`：`邮件编号:附件编号`，全部保存的附件编号是 `*all` */
  jobs: Record<string, AttachmentJob>;
  /** 保存好的：同样的键 → 保存结果编号，"在访达中显示"用 */
  saved: Record<string, string>;
}

export const useAttachmentJobs = create<JobsState>(() => ({ jobs: {}, saved: {} }));

/** 全部保存在表里占的附件编号 */
export const ALL_PARTS = "*all";

export const jobKey = (mailId: number, part: string) => `${mailId}:${part}`;

let listening: Promise<unknown> | null = null;
/** 挂上进度事件的监听（只挂一次）。开始保存前等它挂好，免得漏掉开头的进度。 */
export function listenProgress(): Promise<unknown> {
  listening ??= api.on("attachment://progress", (p) => {
    useAttachmentJobs.setState((s) => {
      const found = Object.entries(s.jobs).find(([, job]) => job.jobId === p.jobId);
      return found ? { jobs: { ...s.jobs, [found[0]]: { ...found[1], progress: p } } } : s;
    });
  });
  return listening;
}

/** 开始一项保存，返回任务编号；这一项已经在保存时返回 null。 */
export function beginJob(key: string): string | null {
  if (useAttachmentJobs.getState().jobs[key]) return null;
  const jobId = crypto.randomUUID();
  useAttachmentJobs.setState((s) => ({ jobs: { ...s.jobs, [key]: { jobId, cancelling: false } } }));
  return jobId;
}

/** 保存结束（成功、失败或取消）。 */
export function endJob(key: string, jobId: string) {
  useAttachmentJobs.setState((s) => {
    if (s.jobs[key]?.jobId !== jobId) return s;
    const { [key]: _done, ...rest } = s.jobs;
    return { jobs: rest };
  });
}

/** 取消一项保存：先标成正在取消，界面禁用按钮，等后端停下。 */
export function cancelJob(key: string) {
  const job = useAttachmentJobs.getState().jobs[key];
  if (!job || job.cancelling) return;
  useAttachmentJobs.setState((s) => ({ jobs: { ...s.jobs, [key]: { ...job, cancelling: true } } }));
  void api.attachmentCancel(job.jobId);
}

export function rememberSaved(key: string, revealId: string) {
  useAttachmentJobs.setState((s) => ({ saved: { ...s.saved, [key]: revealId } }));
}
