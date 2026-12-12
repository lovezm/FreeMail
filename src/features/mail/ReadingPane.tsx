import { lazy, Suspense, useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { LockKeyhole, PenLine } from "lucide-react";
import { comboText, shortcutDef } from "@/features/commands/shortcuts";
import { isMac } from "@/lib/platform";
import { useTranslation } from "react-i18next";
import { PaneHeader } from "@/components/app/PaneHeader";
import { Postmark } from "@/components/brand/Postmark";
import { Button } from "@/components/ui/button";
import { useAccounts } from "@/hooks/useAccounts";
import { errorMessage } from "@/lib/errors";
import { visibleText } from "@/lib/mailAddress";
import { api, type MailRecipient, type MailRow } from "@/ipc";
import { PlainLetter } from "./MailLinks";
import { MailTranslation } from "./MailTranslation";
import { VerificationPanel } from "./MailVerification";
import { MailAttachments } from "./MailAttachments";
import { ComposeDialog } from "./ComposeDialog";
import { SenderActions } from "./senderActions";
import { useDwell, useJobStatus, useMarkSeen, useReceiveSettings, useStartReceive, useVisibleMail, type OpenedBy } from "./useMailbox";

// 只有实际阅读 HTML 正文才加载净化器。
const HtmlLetter = lazy(() => import("./HtmlLetter"));
const dateFormat = new Intl.DateTimeFormat("zh-CN", { dateStyle: "medium", timeStyle: "short" });

type Mode = "html" | "text" | "source";

/** 收件人或抄送的显示文字；实际投递地址只用于筛选，不在这里列出。 */
function addressList(recipients: MailRecipient[], kind: "to" | "cc") {
  return recipients.filter((r) => r.kind === kind).map((r) => r.name ? `${r.name} <${r.address}>` : r.address).join("，");
}

export function ReadingPane() {
  const { t } = useTranslation();
  const { row, by } = useVisibleMail();
  const composeButton = useRef<HTMLButtonElement>(null);
  const [compose, setCompose] = useState(false);
  const accounts = useAccounts().data;
  const [mode, setMode] = useState<Mode>("html");
  return <div className="flex h-full min-h-0 flex-col">
    <PaneHeader className="justify-between border-b px-4">
      <span data-tauri-drag-region className="text-[11.5px] font-medium text-muted-foreground">{t("mail.reader")}</span>
      <div className="flex shrink-0 items-center gap-1">{row && <MailTranslation key={row.id} row={row} />}
      <Button ref={composeButton} size="sm" variant="outline" disabled={!accounts?.length} onClick={() => setCompose(true)}><PenLine />{t("mail.compose")}</Button></div>
    </PaneHeader>
    {row ? <MessageBody key={row.id} row={row} by={by} preferred={mode} setMode={setMode} /> :
      <div className="relative flex min-h-0 flex-1 items-center justify-center overflow-hidden">
        <div className="paper-rules pointer-events-none absolute inset-0" aria-hidden="true" />
        <div className="relative -mt-6 flex flex-col items-center px-8 text-center">
          <Postmark caption={t("reading.postmarkCaption")} className="animate-rise" />
          <h2 className="mt-7 text-[14px] font-semibold">{t("reading.emptyTitle")}</h2>
          <p className="mt-1.5 max-w-[300px] text-[12.5px] leading-relaxed text-muted-foreground">{t("reading.emptyDescription")}</p>
          <p data-shortcut-hint className="mt-3 max-w-[300px] text-[11.5px] leading-relaxed text-faint">{t("reading.shortcutHint", { palette: comboText(shortcutDef("palette").combos[0], isMac) })}</p>
        </div>
      </div>}
    {row && <footer className="flex h-8 shrink-0 items-center justify-center gap-1.5 border-t text-[11px] text-faint"><LockKeyhole className="size-3" />{t("mail.readerPrivacy")}</footer>}
    {compose && <ComposeDialog onClose={() => setCompose(false)} onReturnFocus={() => composeButton.current?.focus()} />}
  </div>;
}

function MessageBody({ row, by, preferred, setMode }: { row: MailRow; by: OpenedBy; preferred: Mode; setMode(mode: Mode): void }) {
  const { t } = useTranslation();
  const body = useQuery({ queryKey: ["mail-content", row.id], queryFn: () => api.mailContent(row.id), gcTime: 0, staleTime: 0 });
  const job = useJobStatus();
  const receive = useStartReceive();
  const data = body.data;
  const mode = data?.html == null ? "text" : preferred;
  // 正文确实显示出来之后才标为已读；每封邮件只自动标一次，之后手动标回未读不会被再次覆盖。
  // 正文第一次显示出来时就定下来：那时已经是已读、或者没开自动标记的，也算标过，之后按 U 标回未读不会又被标成已读。
  // 用 J、K 翻到的要在正文显示出来以后停留满 1 秒才定；不到 1 秒就翻走，这封卸载、计时取消，不标已读
  const markSeen = useMarkSeen();
  const autoMark = useReceiveSettings().data?.markReadOnOpen;
  const marked = useRef(false);
  const shown = !!data;
  const settled = useDwell(by, shown);
  useEffect(() => {
    if (marked.current || !shown || autoMark === undefined) return;
    // 键盘翻到的还没停留够：先不定。停留期间已读状态被手动改过（按 U、右键），算已经定下来
    if (!settled && !row.seen) return;
    marked.current = true;
    if (autoMark && !row.seen) markSeen({ ids: [row.id], seen: true });
  }, [shown, settled, row.id, row.seen, autoMark, markSeen]);
  const cc = row.recipients && addressList(row.recipients, "cc");
  return <article className="flex min-h-0 flex-1 flex-col select-text">
    <header className="scroll-thin max-h-[37%] shrink-0 space-y-2 overflow-auto px-5 pt-4 pb-3 md:px-7">
      <p className="flex flex-wrap items-center gap-2 text-[11px] text-muted-foreground"><span className="rounded border px-1.5 py-0.5 font-medium">{t("mail.folder." + row.kind)}</span>
        <time>{row.receivedAt > 0 ? dateFormat.format(row.receivedAt) : "—"}</time></p>
      <h2 className="text-[19px] leading-snug font-semibold tracking-tight [overflow-wrap:anywhere]">{row.subject || t("mail.noSubject")}</h2>
      <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 text-[12px]">
        <dt className="text-faint">{t("mail.sender")}</dt>
        <dd className="flex min-w-0 items-start gap-1"><span className="min-w-0 break-all">{visibleText(row.sender) || t("mail.noSender")}</span><SenderActions row={row} /></dd>
        <dt className="text-faint">{t("mail.recipients")}</dt>
        <dd data-mail-recipients className="break-all">{!row.recipients ? <span className="text-faint">{t("mail.recipientsUnknown")}</span>
          : addressList(row.recipients, "to") || <span className="text-faint">{t("mail.recipientsNone")}</span>}</dd>
        {cc && <><dt className="text-faint">{t("mail.cc")}</dt><dd className="break-all">{cc}</dd></>}
        <dt className="text-faint">{t("mail.owner")}</dt><dd className="break-all">{row.email}</dd>
      </dl>
      <VerificationPanel row={row} />
      <MailAttachments row={row} by={by} />
    </header>
    <div role="group" aria-label={t("mail.readMode")} className="flex shrink-0 items-center gap-1 border-y bg-muted/25 px-4 py-1.5 md:px-6">
      {(["html", "text", "source"] as const).map((m) => <button type="button" key={m} aria-pressed={!!data && m === mode}
        disabled={!data || (m !== "text" && data.html == null)} onClick={() => setMode(m)}
        className="rounded-md px-2 py-1 text-[11.5px] font-medium text-muted-foreground hover:bg-foreground/5 disabled:opacity-45 aria-pressed:bg-primary/10 aria-pressed:text-primary">{t("mail.mode." + m)}</button>)}
    </div>
    {body.isError ? <div role="alert" className="m-5 text-sm text-destructive">{errorMessage(body.error)} <button className="underline" onClick={() => void body.refetch()}>{t("common.retry")}</button></div> :
      !data ? <p role="status" className="m-5 text-xs text-muted-foreground">{t("mail.loading")}</p> : <>
        {(data.legacy || !data.complete || data.html == null) &&
          <p role="status" className="shrink-0 border-b bg-muted/20 px-5 py-1.5 text-[11.5px] text-muted-foreground md:px-7">
            {t(data.legacy ? "mail.legacyBody" : !data.complete ? "mail.partialBody" : "mail.noHtml")}
            {data.legacy && <button type="button" disabled={receive.pending || job.isPending || !!job.data?.running}
              className="ms-2 font-medium text-primary underline underline-offset-2 disabled:opacity-50"
              onClick={() => receive.start({ scope: { kind: "accounts", ids: [row.accountId] }, folders: row.kind === "sent" ? "sent" : "incoming", mode: "full" })}>{t("mail.refetchOwner")}</button>}
          </p>}
        {mode === "html" && data.html != null ?
          <Suspense fallback={<p role="status" className="m-5 text-xs text-muted-foreground">{t("mail.loading")}</p>}>
            <HtmlLetter raw={data.html} text={data.text} inlineImages={data.inlineImages} mailId={row.id} />
          </Suspense> : mode === "source" ? <pre dir="auto" className="scroll-thin m-0 min-h-0 flex-1 overflow-auto bg-muted/20 px-5 py-4 font-mono text-[12px] leading-5 whitespace-pre-wrap [overflow-wrap:anywhere]">{data.html}</pre>
          : <PlainLetter text={data.text || t("mail.noBody")} />}
      </>}
  </article>;
}
