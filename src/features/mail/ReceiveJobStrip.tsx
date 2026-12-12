// 邮件列表上方的收取进度条：进度、停止、收取失败的邮箱名单（分组、只重收这些、在侧栏选中、复制），
// 以及上次手动收取的失败名单（被之后的收取换下来、还没重收的邮箱）。
import { useId, useMemo, type ComponentProps } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { ClipboardCopy, ListChecks, RotateCcw, TriangleAlert, X } from "lucide-react";
import { create } from "zustand";
import { useAccounts } from "@/hooks/useAccounts";
import type { ReceiveFailure, ReceiveJob, ReceiveStatus } from "@/ipc";
import { autoRoundsAhead } from "@/lib/account";
import { showError } from "@/lib/errors";
import { cn } from "@/lib/utils";
import { useUi } from "@/stores/ui";
import { accountIndex, failureIds, failuresText, groupFailures, presentFailures, stillThere } from "./receiveFailures";
import { stopReceive, useJobStatus, useReceiveSettings, useStartReceive } from "./useMailbox";

const timeFormat = new Intl.DateTimeFormat("zh-CN", { hour: "2-digit", minute: "2-digit" });

/**
 * 收取条的界面状态，按任务编号记，只在这次打开的窗口里有效：关掉了的收取条不再出现，
 * 展开了的失败名单搬进「上次手动收取」以后照样展开。
 */
const useStripState = create<{ dismissed: string[]; open: string[]; dismiss(id: string): void; toggle(id: string): void }>((set) => ({
  dismissed: [],
  open: [],
  dismiss: (id) => set((s) => (s.dismissed.includes(id) ? s : { dismissed: [...s.dismissed, id] })),
  toggle: (id) => set((s) => ({ open: s.open.includes(id) ? s.open.filter((x) => x !== id) : [...s.open, id] })),
}));

/** 当前收取任务的进度条；上次手动收取还有没重收的失败邮箱时，先列出它的失败名单。 */
export function ReceiveStrips({ status }: { status: ReceiveStatus }) {
  const dismissed = useStripState((s) => s.dismissed);
  const { lastManual, ...job } = status;
  const strips = [
    ...(lastManual && lastManual.id !== job.id ? [{ job: lastManual, last: true }] : []),
    { job, last: false },
  ].filter((strip) => !dismissed.includes(strip.job.id));
  // 两条用同一个组件、按任务编号作键：手动收取被换下来、搬进「上次手动收取」时还是原来那个节点，
  // 失败名单不会收起，名单里按钮上的焦点也不丢
  return <>{strips.map(({ job, last }) => <ReceiveStrip key={job.id} job={job} last={last} />)}</>;
}

/** 一条收取条。`last` 为真时是上次手动收取的失败名单：只列名单，不当成进度条（不读屏播报，也不带 data-job）。 */
function ReceiveStrip({ job, last }: { job: ReceiveJob; last: boolean }) {
  const { t } = useTranslation();
  // 失败名单要一直在同一个位置：换成上次手动收取时只换标题那一行，名单的节点不动
  return <div data-manual-failures={last ? job.id : undefined}
    className={cn("shrink-0 border-b px-3 py-2 text-[11px]", last ? "bg-destructive/[0.025]" : "bg-primary/[0.035]")}>
    {last ? <LastManualHeader job={job} /> : <JobHeader job={job} />}
    {!last && job.running && <progress aria-label={t("mail.globalRunning")} value={job.done + job.stopped} max={Math.max(1, job.total)} className="mt-1 h-1 w-full accent-primary" />}
    {job.failed > 0 && <FailurePanel job={job} />}
  </div>;
}

function DismissButton({ id }: { id: string }) {
  const { t } = useTranslation();
  return <button type="button" data-job-dismiss aria-label={t("mail.dismiss")} title={t("mail.dismiss")}
    onClick={() => useStripState.getState().dismiss(id)}
    className="-mr-1 grid size-5 shrink-0 place-items-center rounded text-muted-foreground outline-none hover:bg-foreground/5 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50">
    <X className="size-3" />
  </button>;
}

function JobHeader({ job }: { job: ReceiveJob }) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  // 自动收取关着（托盘里「收取全部邮箱」那一轮，或者收到一半关掉了）或者没有邮箱开着自动收取时，
  // 不会再有下一轮，不写下一轮照常。开着的只剩凭据失效、被放慢的邮箱时也不写：它们要隔 6 小时才试
  const autoSetting = useReceiveSettings().data?.autoReceive === true;
  const accounts = useAccounts().data;
  const autoOn = autoSetting && !!accounts && autoRoundsAhead(accounts);
  // 叫停以后有没收的邮箱才算「已停止」；点停止时都已经开工了的，照常是「收信结束」
  const halted = !job.running && job.stopped > 0;
  const title = job.auto
    ? (job.running ? "mail.autoRunning" : halted ? "mail.stop.autoStoppedTitle" : "mail.autoCompleted")
    : (job.running ? "mail.globalRunning" : halted ? "mail.stop.stoppedTitle" : "mail.completed");
  const stopLine = job.running && job.stopping ? t("mail.stop.waiting", { count: job.active })
    : halted ? [t("mail.stop.left", { count: job.stopped }), ...(job.auto && autoOn ? [t("mail.stop.autoNext")] : [])].join(t("common.comma"))
    : null;
  return <div className="flex items-start gap-2">
    <div className="min-w-0 flex-1" role="status">
      <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-0.5">
        {/* 状态文字单独成一个元素：现有的验收脚本按"收信结束"整段匹配 */}
        <span className="flex items-center gap-1.5 font-medium" data-job={job.auto ? "auto" : "manual"}>
          <span>{t(title)}</span>
          <span className="rounded border px-1 py-px text-[10px] font-normal text-muted-foreground">{t("mail.modeLabel." + job.mode)}</span>
          {/* 自动收取是在背后跑的，结束以后写上时间，一眼看得出上次是什么时候收的 */}
          {job.auto && job.finishedAt !== null && <time className="text-[10px] font-normal text-muted-foreground tabular-nums">{t("mail.finishedAt", { time: timeFormat.format(job.finishedAt) })}</time>}</span>
        <span className="text-muted-foreground tabular-nums">{t("mail.progress", { done: job.done, total: job.total, messages: job.messages })}</span>
      </div>
      {stopLine && <p data-job-stop className="mt-0.5 text-muted-foreground">{stopLine}</p>}
    </div>
    {/* 只停还没开始的邮箱；正在收的收完再停，不会收一半 */}
    {job.running && <button type="button" data-receive-stop disabled={job.stopping} title={t("mail.stop.title")}
      onClick={() => stopReceive(qc, job.id)}
      className="-my-0.5 shrink-0 rounded px-1.5 py-0.5 font-medium text-primary outline-none hover:bg-primary/10 focus-visible:ring-2 focus-visible:ring-ring/50 disabled:pointer-events-none disabled:text-muted-foreground">
      {t(job.stopping ? "mail.stop.stopping" : "mail.stop.button")}</button>}
    {!job.running && !job.auto && <DismissButton id={job.id} />}
  </div>;
}

function LastManualHeader({ job }: { job: ReceiveJob }) {
  const { t } = useTranslation();
  return <div className="flex items-start gap-2">
    <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1.5 font-medium">
      <span>{t("mail.lastManual")}</span>
      <span className="rounded border px-1 py-px text-[10px] font-normal text-muted-foreground">{t("mail.modeLabel." + job.mode)}</span>
      {job.finishedAt !== null && <time className="text-[10px] font-normal text-muted-foreground tabular-nums">{t("mail.finishedAt", { time: timeFormat.format(job.finishedAt) })}</time>}
    </div>
    <DismissButton id={job.id} />
  </div>;
}

function PanelButton({ children, className, ...props }: ComponentProps<"button">) {
  return <button type="button" {...props}
    className={cn("inline-flex items-center gap-1 rounded border bg-background px-1.5 py-0.5 text-foreground outline-none hover:bg-foreground/5 focus-visible:ring-2 focus-visible:ring-ring/50 disabled:pointer-events-none disabled:opacity-50 [&_svg]:size-3", className)}>
    {children}</button>;
}

/** 失败的邮箱：按类别分组，可以只重收这些、在侧栏选中、复制名单。已删的账号标出来，不进重收和选中。 */
function FailurePanel({ job }: { job: ReceiveJob }) {
  const { t } = useTranslation();
  const open = useStripState((s) => s.open.includes(job.id));
  const accounts = useAccounts().data;
  const status = useJobStatus();
  const receive = useStartReceive();
  const reasonId = useId();
  // 账号清单还没读到时先当它们都在
  const known = useMemo(() => accounts ? accountIndex(accounts) : null, [accounts]);
  const present = useMemo(() => known ? presentFailures(job.errors, known) : job.errors, [job.errors, known]);
  const ids = useMemo(() => failureIds(present), [present]);
  const groups = useMemo(() => groupFailures(job.errors), [job.errors]);
  const gone = (item: ReceiveFailure) => !!known && !stillThere(item, known);
  const retryBlocked = receive.pending || status.data?.running ? t("mail.failures.retryBusy") : !ids.length ? t("mail.failures.allGone") : null;

  // 在点击的当下同步写剪贴板，前面不能有 await：Linux 的 WebKitGTK 只在处理用户操作时允许写
  const copy = (items: readonly ReceiveFailure[]) => {
    navigator.clipboard.writeText(failuresText(items)).then(
      () => toast.success(t("mail.failures.copied", { count: items.length })),
      (error) => showError(error, t("mail.failures.copyFailed")));
  };
  const reveal = (items: readonly ReceiveFailure[]) => useUi.getState().revealAccounts(failureIds(items));

  return <div className="mt-1" data-failures={job.id}>
    <button type="button" data-failures-toggle aria-expanded={open} onClick={() => useStripState.getState().toggle(job.id)}
      className="flex items-center gap-1 text-destructive underline underline-offset-2"><TriangleAlert className="size-3" />{t("mail.failed", { count: job.failed })}</button>
    {open && <div className="mt-1.5 space-y-1.5">
      <div className="flex flex-wrap gap-1">
        <PanelButton data-failures-retry disabled={!!retryBlocked} aria-describedby={retryBlocked ? reasonId : undefined}
          onClick={() => receive.start({ scope: { kind: "accounts", ids }, folders: job.folders, mode: job.mode })}>
          <RotateCcw />{t("mail.failures.retry", { count: ids.length })}</PanelButton>
        <PanelButton data-failures-reveal disabled={!ids.length} onClick={() => reveal(present)}><ListChecks />{t("mail.failures.reveal")}</PanelButton>
        <PanelButton data-failures-copy onClick={() => copy(job.errors)}><ClipboardCopy />{t("mail.failures.copy")}</PanelButton>
      </div>
      {/* 不能重收的原因直接写出来：按钮不能点时既不出悬停提示，键盘也停不到它上面 */}
      {retryBlocked && <p id={reasonId} data-failures-retry-reason className="leading-snug text-muted-foreground">{retryBlocked}</p>}
      <div className="scroll-thin max-h-48 space-y-2 overflow-auto pr-1">
        {groups.map(({ kind, items }) => {
          const name = t("mail.failures.kind." + kind);
          const alive = items.filter((item) => !gone(item));
          return <section key={kind} data-failure-group={kind} aria-label={name}>
            <div className="flex flex-wrap items-center gap-x-1.5 gap-y-0.5">
              <span className="font-medium">{name}</span>
              <span className="text-muted-foreground tabular-nums">{items.length}</span>
              <span className="ml-auto flex gap-1">
                <PanelButton className="px-1 py-0" disabled={!alive.length} aria-label={t("mail.failures.revealGroup", { kind: name })}
                  onClick={() => reveal(alive)}>{t("mail.failures.groupReveal")}</PanelButton>
                <PanelButton className="px-1 py-0" aria-label={t("mail.failures.copyGroup", { kind: name })}
                  onClick={() => copy(items)}>{t("mail.failures.groupCopy")}</PanelButton>
              </span>
            </div>
            {kind !== "other" && <p className="mt-0.5 leading-snug text-muted-foreground">{t("mail.failures.hint." + kind)}</p>}
            <ul className="mt-0.5 space-y-0.5 select-text">
              {items.map((item, index) => <li key={`${item.accountId}-${index}`} data-failure-account={item.accountId} data-gone={gone(item) || undefined}
                className={cn("break-words", gone(item) && "opacity-55")}>
                <bdi>{item.email}</bdi>{gone(item) && <span className="text-muted-foreground">{t("mail.failures.gone")}</span>}
                <span className="text-muted-foreground"> · </span><span className="text-destructive">{item.message}</span></li>)}
            </ul>
          </section>;
        })}
      </div>
    </div>}
  </div>;
}
