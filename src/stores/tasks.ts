// 后台任务的前端镜像：通道探测任务的进度，以及“批量导入”这一次会话的状态。
// 任务本身在后端运行，这里只是把 probe:// 事件累积起来，
// 所以关闭对话框不会丢进度，主界面和对话框也能看到同一份数据。

import { toast } from "sonner";
import { create } from "zustand";
import i18n from "@/i18n";
import { ACCOUNTS_KEY } from "@/hooks/useAccounts";
import { api, type AccountDto, type ImportRunResult, type ProbeFinishedEvent, type ProbeProgressEvent } from "@/ipc";
import { failedAccountIds } from "@/lib/account";
import { showError } from "@/lib/errors";
import { queryClient } from "@/lib/queryClient";
import type { ImportEncoding } from "@/features/add-account/importFile";
import { useUi } from "./ui";

export interface ProbeJob {
  jobId: string;
  total: number;
  done: number;
  ok: number;
  failed: number;
  /** 逐条结果，按到达顺序 */
  results: ProbeProgressEvent[];
  finished: boolean;
  /** 已经叫停，等正在测的测完 */
  stopping: boolean;
  /** 叫停后没有检测的账号数；它们状态不变，新导入的账号仍是新账号，下次启动会自动补测 */
  stopped: number;
}

/** 已结束的任务最多保留几个，避免长时间运行后无限增长 */
const MAX_FINISHED_JOBS = 6;

/** 带「选中失败的」按钮的检测结束提示留多久：检测在后台跑完，人不一定正看着，默认 4 秒容易错过 */
const ACTION_TOAST_MS = 20_000;

/** 失败的邮箱里现在还在账号清单中的（编号和地址都对得上）；清单还没读到时先当它们都在 */
function presentFailedIds(failed: readonly ProbeProgressEvent[]): number[] {
  return failedAccountIds(failed, queryClient.getQueryData<AccountDto[]>(ACCOUNTS_KEY));
}

interface TasksState {
  jobs: Record<string, ProbeJob>;

  /** 批量导入：文本框内容。放在这里是为了误关对话框后不丢失 */
  importText: string;
  /** 批量导入：最近一次导入的结果；null 表示还在编辑阶段 */
  importResult: ImportRunResult | null;
  /** 批量导入：导入请求已经发出、还没返回。这时不能换掉文本，否则返回后会被一并清空 */
  importRunning: boolean;
  /** 批量导入：用户改过的勾选，键是小写邮箱。没改过的行按默认勾选，改了文本也不会勾错行 */
  importChecks: Record<string, boolean>;
  /** 批量导入：导入到哪个分组、二段式用哪个邮局、已存在的账号要不要更新、导入后要不要测试 */
  importSettings: ImportSettings;
  /** 批量导入：最近读入的文件 */
  importFileInfo: ImportFileInfo | null;

  /** 命令返回任务号后先登记，这样第一条进度到达前就能显示“0/N” */
  registerJob(jobId: string, total: number): void;
  handleProgress(event: ProbeProgressEvent): void;
  handleFinished(event: ProbeFinishedEvent): void;
  /** 叫停一个检测任务：还没开始测的不再测，正在测的测完 */
  stopJob(jobId: string): void;
  /** 叫停所有进行中的检测任务 */
  stopAll(): void;

  setImportText(text: string): void;
  setImportResult(result: ImportRunResult | null): void;
  setImportRunning(running: boolean): void;
  setImportChecks(keys: string[], checked: boolean): void;
  resetImportChecks(): void;
  setImportSettings(patch: Partial<ImportSettings>): void;
  setImportFileInfo(info: ImportFileInfo | null): void;
}

export interface ImportSettings {
  groupId: number | null;
  /** 为 null 时按域名自动识别 */
  serverId: number | null;
  updateExisting: boolean;
  probe: boolean;
}

export interface ImportFileInfo {
  name: string;
  encoding: ImportEncoding;
}

const DEFAULT_IMPORT_SETTINGS: ImportSettings = { groupId: null, serverId: null, updateExisting: false, probe: true };

function emptyJob(jobId: string, total: number): ProbeJob {
  return { jobId, total, done: 0, ok: 0, failed: 0, results: [], finished: false, stopping: false, stopped: 0 };
}

function pruneFinished(jobs: Record<string, ProbeJob>, keepJobId: string | null): Record<string, ProbeJob> {
  const finished = Object.values(jobs).filter((job) => job.finished && job.jobId !== keepJobId);
  if (finished.length <= MAX_FINISHED_JOBS) return jobs;
  const next = { ...jobs };
  // 对象键按插入顺序排列，最前面的就是最早的任务
  for (const job of finished.slice(0, finished.length - MAX_FINISHED_JOBS)) delete next[job.jobId];
  return next;
}

export const useTasks = create<TasksState>()((set, get) => ({
  jobs: {},
  importText: "",
  importResult: null,
  importRunning: false,
  importChecks: {},
  importSettings: DEFAULT_IMPORT_SETTINGS,
  importFileInfo: null,

  registerJob: (jobId, total) => {
    if (get().jobs[jobId]) return;
    set((state) => ({ jobs: { ...state.jobs, [jobId]: emptyJob(jobId, total) } }));
  },

  handleProgress: (event) => {
    set((state) => {
      const job = state.jobs[event.jobId] ?? emptyJob(event.jobId, event.total);
      const next: ProbeJob = {
        ...job,
        total: event.total,
        done: Math.max(job.done, event.done),
        ok: job.ok + (event.ok ? 1 : 0),
        failed: job.failed + (event.ok ? 0 : 1),
        results: [...job.results, event],
      };
      return { jobs: { ...state.jobs, [event.jobId]: next } };
    });
  },

  handleFinished: (event) => {
    const { importResult } = get();
    // 失败的逐条结果在收尾之前取：已结束的任务太多时，这一个可能在下面就被清出去了
    const failed = (get().jobs[event.jobId]?.results ?? []).filter((result) => !result.ok);
    set((state) => {
      const job = state.jobs[event.jobId] ?? emptyJob(event.jobId, event.total);
      const stopped = event.stopped;
      const next: ProbeJob = {
        ...job,
        total: event.total,
        done: event.total - stopped,
        ok: event.ok,
        failed: event.failed,
        finished: true,
        stopped,
      };
      return { jobs: pruneFinished({ ...state.jobs, [event.jobId]: next }, importResult?.jobId ?? null) };
    });

    // 如果用户正盯着导入页里的这个任务，结果就地可见，不再重复弹提示
    const { addDialog } = useUi.getState();
    const watching = addDialog.open && addDialog.tab === "import" && importResult?.jobId === event.jobId;
    if (watching) return;
    // 有失败的给一个「选中失败的 N 个」：按收到的逐条结果算，进度事件丢了、一条都没有时不给；检测中被删掉的不算。
    // 提示留得久，点的时候再核对一次，这期间全删光了就只说一声，不去定位
    const count = presentFailedIds(failed).length;
    const action = count > 0
      ? {
          label: i18n.t("probe.selectFailed", { count }),
          onClick: () => {
            const ids = presentFailedIds(failed);
            if (ids.length) useUi.getState().revealAccounts(ids);
            else toast.info(i18n.t("probe.failedGone"));
          },
        }
      : undefined;
    if (event.stopped > 0) {
      toast.info(i18n.t("probe.toastStopped"), {
        description: i18n.t("probe.toastStoppedSummary", { ok: event.ok, failed: event.failed, stopped: event.stopped }) + i18n.t("probe.stoppedHint"),
        action,
        // 说明文字长，没有按钮时也多留一会儿
        duration: action ? ACTION_TOAST_MS : 10_000,
      });
      return;
    }
    const description = i18n.t("probe.toastSummary", { ok: event.ok, failed: event.failed });
    if (event.failed > 0) toast.warning(i18n.t("probe.toastDone"), { description, action, duration: action ? ACTION_TOAST_MS : undefined });
    else toast.success(i18n.t("probe.toastDone"), { description });
  },

  stopJob: (jobId) => {
    const job = get().jobs[jobId];
    if (!job || job.finished || job.stopping) return;
    const mark = (stopping: boolean) => set((state) => {
      const current = state.jobs[jobId];
      return current && !current.finished ? { jobs: { ...state.jobs, [jobId]: { ...current, stopping } } } : state;
    });
    mark(true);
    api.probeCancel(jobId).catch((error) => {
      mark(false);
      showError(error);
    });
  },

  stopAll: () => {
    for (const job of Object.values(get().jobs)) if (!job.finished) get().stopJob(job.jobId);
  },

  setImportText: (text) => set({ importText: text }),
  setImportResult: (result) => set({ importResult: result }),
  setImportRunning: (running) => set({ importRunning: running }),
  setImportChecks: (keys, checked) =>
    set((state) => {
      const next = { ...state.importChecks };
      for (const key of keys) next[key] = checked;
      return { importChecks: next };
    }),
  resetImportChecks: () => set({ importChecks: {} }),
  setImportSettings: (patch) => set((state) => ({ importSettings: { ...state.importSettings, ...patch } })),
  setImportFileInfo: (info) => set({ importFileInfo: info }),
}));

export interface ProbeActivity {
  /** 进行中的任务数 */
  running: number;
  done: number;
  total: number;
  /** 进行中的任务都已经叫停，在等正在测的测完 */
  stopping: boolean;
}

/** 把所有进行中的任务合并成一个“正在检测 N/M” */
export function selectProbeActivity(jobs: Record<string, ProbeJob>): ProbeActivity {
  let running = 0;
  let done = 0;
  let total = 0;
  let stopping = 0;
  for (const job of Object.values(jobs)) {
    if (job.finished) continue;
    running += 1;
    done += job.done;
    total += job.total;
    if (job.stopping) stopping += 1;
  }
  return { running, done, total, stopping: running > 0 && stopping === running };
}
