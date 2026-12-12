// 阅读窗格里的附件区域：列出文件名、类型、大小，单个保存、全部保存、取消、在访达中显示。
// 附件按需从邮箱服务器取回，不在程序里打开：保存下来的文件带着系统的下载来源标记，由系统把关。
import { useEffect, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import {
  Archive, CalendarDays, Download, File, FileImage, FileSpreadsheet, FileText, Film, Link2, Mail, Music, Paperclip,
  Presentation, ShieldAlert, X, type LucideIcon,
} from "lucide-react";
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription, AlertDialogFooter,
  AlertDialogHeader, AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { Progress } from "@/components/ui/progress";
import { useAccounts } from "@/hooks/useAccounts";
import { api, type AttachmentList, type AttachmentProgress, type AttachmentSaveAllResult, type MailAttachment, type MailPage, type MailRow } from "@/ipc";
import { errorMessage, showError, toAppError } from "@/lib/errors";
import {
  LARGE_ATTACHMENT, groupFailures, kindLabel, revealLabelKey, savableItems, sizeText, stageKey, summaryOf, totalSize, visibleItems,
  type KindKey,
} from "./attachments";
import { ALL_PARTS, beginJob, cancelJob, endJob, jobKey, listenProgress, rememberSaved, useAttachmentJobs } from "./attachmentJobs";
import { useDwell, useJobStatus, useStartReceive, type OpenedBy } from "./useMailbox";

const ICONS: Record<KindKey, LucideIcon> = {
  pdf: FileText, word: FileText, sheet: FileSpreadsheet, slides: Presentation, archive: Archive, image: FileImage,
  text: FileText, mail: Mail, calendar: CalendarDays, audio: Music, video: Film, file: File,
};
type Confirm = { kind: "one"; item: MailAttachment } | { kind: "all"; size: number; approx: boolean };

/** 附件区域。已知没有附件的邮件什么也不渲染、也不请求。`by` 是这封邮件的打开方式 */
export function MailAttachments({ row, by = "pointer" }: { row: MailRow; by?: OpenedBy }) {
  if (row.attachmentCount === 0) return null;
  return <AttachmentPanel row={row} by={by} />;
}

function AttachmentPanel({ row, by = "pointer" }: { row: MailRow; by?: OpenedBy }) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  // 升级前的邮件要联网取结构才知道有没有附件。邮箱已经需要重新登录或者连接出错时先不去取，等用户点
  const unknown = row.attachmentCount === null;
  const owner = useAccounts().data?.find((account) => account.id === row.accountId);
  const unhealthy = unknown && (owner?.state === "auth_required" || owner?.state === "error");
  const [asked, setAsked] = useState(false);
  // 还不知道附件的旧邮件要联网取结构：用 J、K 翻到的停留满 1 秒才去取，连按翻过的不发请求。
  // 附件个数已知的读的是本地缓存，不用等
  const settled = useDwell(by);
  const query = useQuery({ queryKey: ["mail-attachments", row.id], queryFn: () => api.mailAttachments(row.id), staleTime: 60_000, retry: false,
    enabled: asked || (!unhealthy && (!unknown || settled)) });
  const list = query.data;
  // 升级前收下来的邮件这时才知道附件：把列表里这一行的个数补上
  useEffect(() => {
    if (!list || list.state !== "known" || row.attachmentCount !== null) return;
    qc.setQueriesData<MailPage>({ queryKey: ["mail-list"] }, (page) => page && {
      ...page, items: page.items.map((r) => r.id === row.id ? { ...r, attachmentCount: list.count } : r),
    });
  }, [list, row.id, row.attachmentCount, qc]);

  const retry = <button type="button" className="ms-2 font-medium text-primary underline underline-offset-2" onClick={() => { setAsked(true); void query.refetch(); }}>{t("common.retry")}</button>;
  if (unhealthy && !asked) {
    return <section data-mail-attachments aria-label={t("mail.attachments.title")} className="text-[11.5px] text-muted-foreground">
      <p role="status"><Paperclip className="me-1 inline size-3.5" />{t("mail.attachments.unknownOffline")}
        <button type="button" className="ms-2 font-medium text-primary underline underline-offset-2" onClick={() => setAsked(true)}>{t("mail.attachments.check")}</button></p>
    </section>;
  }
  if (query.isPending) {
    return <section data-mail-attachments aria-label={t("mail.attachments.title")} className="text-[11.5px] text-muted-foreground">
      <p role="status" className="flex items-center gap-1.5"><Paperclip className="size-3.5" />{t("mail.attachments.loading")}</p>
    </section>;
  }
  if (query.isError) {
    // 清单还不知道时取不到很常见（离线、代理不通）：低调说明，不当成错误
    if (unknown) {
      return <section data-mail-attachments aria-label={t("mail.attachments.title")} className="text-[11.5px] text-muted-foreground">
        <p role="status"><Paperclip className="me-1 inline size-3.5" />{t("mail.attachments.unknown")}：{errorMessage(query.error)}{retry}</p>
      </section>;
    }
    return <section data-mail-attachments aria-label={t("mail.attachments.title")} role="alert" className="text-[11.5px] text-destructive">
      {t("mail.attachments.failed")}：{errorMessage(query.error)}{retry}
    </section>;
  }
  if (!list) return null;
  if (list.state === "legacy") return <LegacyNotice row={row} />;
  // 只有内嵌图片的邮件和已知没有附件的一样不显示（个数不算内嵌图片），免得刚打开时闪一下
  if (list.count === 0 && !list.truncated) return null;
  return <AttachmentItems row={row} list={list} />;
}

/** 很早版本的缓存：没有服务器身份，重新收取后才能看附件。 */
function LegacyNotice({ row }: { row: MailRow }) {
  const { t } = useTranslation();
  const receive = useStartReceive();
  const job = useJobStatus();
  return <section data-mail-attachments aria-label={t("mail.attachments.title")} className="text-[11.5px] text-muted-foreground">
    <Paperclip className="me-1 inline size-3.5" />{t("mail.attachments.legacy")}
    <button type="button" disabled={receive.pending || job.isPending || !!job.data?.running}
      className="ms-2 font-medium text-primary underline underline-offset-2 disabled:opacity-50"
      onClick={() => receive.start({ scope: { kind: "accounts", ids: [row.accountId] }, folders: row.kind === "sent" ? "sent" : "incoming", mode: "full" })}>{t("mail.refetchOwner")}</button>
  </section>;
}

function AttachmentItems({ row, list }: { row: MailRow; list: AttachmentList }) {
  const { t } = useTranslation();
  const [showInline, setShowInline] = useState(false);
  // 进行中的保存和保存结果在全局：换邮件再回来还在
  const jobs = useAttachmentJobs((s) => s.jobs);
  const savedAll = useAttachmentJobs((s) => s.saved);
  const [confirm, setConfirmState] = useState<Confirm | null>(null);
  // 确认框不是由按钮直接打开的（没有 Trigger）：关掉以后要自己把焦点还给打开它的那一行
  const section = useRef<HTMLElement>(null);
  const confirmedFor = useRef<Confirm | null>(null);
  const setConfirm = (next: Confirm | null) => { if (next) confirmedFor.current = next; setConfirmState(next); };
  const returnFocus = (event: Event) => {
    event.preventDefault();
    const target = confirmedFor.current;
    const selector = target?.kind === "one" ? `li[data-attachment-part="${CSS.escape(target.item.part)}"] [data-attachment-action]` : "[data-attachment-save-all]";
    section.current?.querySelector<HTMLElement>(selector)?.focus();
  };
  const key = (part: string) => jobKey(row.id, part);

  const revealLabel = t(revealLabelKey(navigator.userAgent));
  const reveal = (revealId: string) => { api.attachmentReveal(revealId).catch((e) => showError(e)); };

  async function saveOne(item: MailAttachment, confirmed = false) {
    if (item.size > LARGE_ATTACHMENT && !confirmed) { setConfirm({ kind: "one", item }); return; }
    const jobId = beginJob(key(item.part));
    if (!jobId) return;
    try {
      await listenProgress();
      const result = await api.attachmentSave(row.id, item.part, jobId, confirmed);
      if (!result.saved) return;
      const revealId = result.revealId;
      if (revealId) rememberSaved(key(item.part), revealId);
      toast.success(t("mail.attachments.saved", { name: result.fileName ?? item.fileName }),
        revealId ? { action: { label: revealLabel, onClick: () => reveal(revealId) } } : undefined);
    } catch (e) {
      const error = toAppError(e);
      if (error.code === "confirm_large") setConfirm({ kind: "one", item });
      else if (error.code !== "cancelled") showError(e, t("mail.attachments.saveFailed", { name: item.fileName }));
    } finally {
      endJob(key(item.part), jobId);
    }
  }

  async function saveAll(confirmed = false) {
    const total = totalSize(savableItems(list));
    if (total.size > LARGE_ATTACHMENT && !confirmed) { setConfirm({ kind: "all", ...total }); return; }
    const jobId = beginJob(key(ALL_PARTS));
    if (!jobId) return;
    try {
      await listenProgress();
      const result = await api.attachmentSaveAll(row.id, jobId, confirmed);
      if (!result.picked) return;
      const revealId = result.revealId;
      const action = revealId ? { action: { label: revealLabel, onClick: () => reveal(revealId) } } : {};
      if (result.cancelled) toast.info(t("mail.attachments.cancelledSome", { count: result.saved.length }), action);
      else if (result.failed.length) {
        // 有没存成的：一直留着，等用户看完自己关
        toast.warning(t("mail.attachments.savedSome", { saved: result.saved.length, failed: result.failed.length }), {
          ...action, duration: Infinity, closeButton: true, description: <FailureList failed={result.failed} items={list.items} />,
        });
      } else toast.success(t("mail.attachments.savedAll", { count: result.saved.length }), action);
    } catch (e) {
      const error = toAppError(e);
      if (error.code === "confirm_large") setConfirm({ kind: "all", ...total });
      else if (error.code !== "cancelled") showError(e, t("mail.attachments.saveAllFailed"));
    } finally {
      endJob(key(ALL_PARTS), jobId);
    }
  }

  const items = visibleItems(list, showInline);
  const inlineCount = list.items.filter((item) => item.inline).length;
  const savable = savableItems(list);
  const summary = summaryOf(list);
  const allJob = jobs[key(ALL_PARTS)];
  const allStage = allJob ? stageKey(allJob.progress, allJob.cancelling) : null;
  return <section ref={section} data-mail-attachments aria-label={t("mail.attachments.title")} className="space-y-1.5 rounded-md border bg-foreground/[0.015] px-2.5 py-2">
    <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-[11.5px]">
      <Paperclip aria-hidden className="size-3.5 text-muted-foreground" />
      <span className="font-medium">{list.count > 0 ? t(`mail.attachments.${summary.key}`, { count: summary.count, size: summary.size }) : t("mail.attachments.title")}</span>
      {savable.length > 1 && <span className="ms-auto flex items-center gap-1">
        {allJob && <button type="button" aria-label={t("mail.attachments.cancelAll")} title={t(allJob.cancelling ? "mail.attachments.cancelling" : "mail.attachments.cancel")}
          disabled={allJob.cancelling} onClick={() => cancelJob(key(ALL_PARTS))}
          className="grid size-5 place-items-center rounded text-muted-foreground hover:bg-foreground/10 disabled:opacity-50"><X className="size-3.5" /></button>}
        <Button type="button" size="xs" variant="outline" data-attachment-save-all disabled={!!allJob} onClick={() => void saveAll()}>
          <Download />{allJob ? t(allJob.cancelling ? "mail.attachments.cancelling" : "mail.attachments.savingAll") : t("mail.attachments.saveAll")}</Button>
      </span>}
    </div>
    {allStage && allStage !== "cancelling" && <p role="status" className="text-[11px] text-muted-foreground">{t(`mail.attachments.${allStage}`)}</p>}
    {allJob?.progress?.stage === "receiving" && <Progress aria-label={t("mail.attachments.savingAll")} value={allProgressValue(allJob.progress)} />}
    <ul role="list" className="grid gap-1">
      {items.map((item) => {
        const job = jobs[key(item.part)];
        const stage = job ? stageKey(job.progress, job.cancelling) : null;
        const receiving = job?.progress?.stage === "receiving" ? job.progress : undefined;
        const revealId = savedAll[key(item.part)];
        const kind = kindLabel(item.mime, item.fileName);
        const Icon = item.kind === "link" ? Link2 : ICONS[kind];
        const shown = item.name || item.fileName;
        return <li key={item.part} data-attachment-part={item.part} className="flex min-w-0 items-center gap-2 rounded px-1 py-0.5 hover:bg-foreground/[0.03]">
          <Icon aria-hidden className="size-4 shrink-0 text-muted-foreground" />
          <span className="min-w-0 flex-1">
            <span title={shown} className="block truncate text-[12px]"><bdi>{shown}</bdi></span>
            <span className="block truncate text-[11px] text-faint">
              {item.kind === "link" ? t("mail.attachments.link")
                : `${t(item.inline ? "mail.attachments.inlineKind" : `mail.attachments.kinds.${item.kind === "message" ? "mail" : kind}`)} · ${sizeText(item)}`}
            </span>
            {item.risky && <span data-attachment-risky className="flex items-center gap-1 text-[11px] text-amber-700 dark:text-amber-400">
              <ShieldAlert aria-hidden className="size-3" />{t("mail.attachments.risky")}</span>}
            {stage && <span role="status" data-attachment-stage={stage} className="block text-[11px] text-muted-foreground">{t(`mail.attachments.${stage}`)}</span>}
            {receiving && !job?.cancelling && <Progress className="mt-1" aria-label={t("mail.attachments.saving", { name: shown })} value={receiving.total ? (receiving.done / receiving.total) * 100 : 0} />}
          </span>
          {item.kind !== "link" && <span className="flex shrink-0 items-center gap-1">
            {revealId && !job && <button type="button" onClick={() => reveal(revealId)}
              className="rounded px-1 text-[11px] text-primary underline-offset-2 hover:underline">{revealLabel}</button>}
            {job ? <Button type="button" size="xs" variant="ghost" data-attachment-action disabled={job.cancelling} aria-label={t("mail.attachments.cancelLabel", { name: shown })}
              onClick={() => cancelJob(key(item.part))}><X />{t(job.cancelling ? "mail.attachments.cancelling" : "mail.attachments.cancel")}</Button>
              : <Button type="button" size="xs" variant="outline" data-attachment-action disabled={!!allJob} aria-label={t("mail.attachments.saveLabel", { name: shown })}
                onClick={() => void saveOne(item)}><Download />{t("mail.attachments.save")}</Button>}
          </span>}
        </li>;
      })}
    </ul>
    {inlineCount > 0 && <button type="button" aria-expanded={showInline} onClick={() => setShowInline((v) => !v)}
      className="text-[11px] text-muted-foreground underline-offset-2 hover:text-foreground hover:underline">
      {t(showInline ? "mail.attachments.inlineHide" : "mail.attachments.inlineToggle", { count: inlineCount })}</button>}
    {list.truncated && <p className="text-[11px] text-muted-foreground">{t("mail.attachments.more", { count: Math.max(0, list.count - list.items.filter((i) => !i.inline).length) })}</p>}
    <AlertDialog open={!!confirm} onOpenChange={(open) => { if (!open) setConfirm(null); }}>
      {confirm && <AlertDialogContent className="data-[size=default]:sm:max-w-[420px]" onCloseAutoFocus={returnFocus}>
        <AlertDialogHeader>
          <AlertDialogTitle>{t("mail.attachments.largeTitle")}</AlertDialogTitle>
          <AlertDialogDescription>{confirm.kind === "one"
            ? t("mail.attachments.largeBody", { name: confirm.item.name || confirm.item.fileName, size: sizeText(confirm.item) })
            : t("mail.attachments.largeAllBody", { count: savable.length, size: sizeText(confirm) })}</AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
          <AlertDialogAction onClick={() => {
            const chosen = confirm;
            setConfirm(null);
            if (chosen.kind === "one") void saveOne(chosen.item, true); else void saveAll(true);
          }}>{t("mail.attachments.largeConfirm")}</AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>}
    </AlertDialog>
  </section>;
}

/** 全部保存部分失败时提示条里的说明：同一个原因只写一次，最多列三种。 */
function FailureList({ failed, items }: { failed: AttachmentSaveAllResult["failed"]; items: readonly MailAttachment[] }) {
  const { t } = useTranslation();
  const { groups, more } = groupFailures(failed, items);
  return <ul data-attachment-failures className="mt-0.5 list-none space-y-0.5 whitespace-pre-line">
    {groups.map((group) => <li key={group.message}>{group.names.length === 1
      ? t("mail.attachments.failedItem", { name: group.names[0], message: group.message })
      : t("mail.attachments.failedGroup", { count: group.names.length, message: group.message })}</li>)}
    {more > 0 && <li>{t("mail.attachments.failedMore", { count: more })}</li>}
  </ul>;
}

/** 全部保存的进度：前面几个算做完，加上当前这个的比例。 */
function allProgressValue(p: AttachmentProgress): number {
  if (!p.count) return 0;
  const current = p.total ? p.done / p.total : 0;
  return Math.min(100, ((p.index + current) / p.count) * 100);
}
