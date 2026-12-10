import { useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { LoaderCircle, ShieldAlert, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle, AlertDialogCancel } from "@/components/ui/alert-dialog";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { api, type MailRow } from "@/ipc";
import { ACCOUNTS_KEY } from "@/hooks/useAccounts";
import { errorMessage } from "@/lib/errors";
import { ComposeDialog } from "./ComposeDialog";
import { useReader } from "./useMailbox";
import { trashBatch } from "./trashBatch";

type DeleteMode = "local" | "purge";
/** 删的是哪几封：右键的那封、勾选的那批、键盘选中的当前这封 */
type DeleteTarget = "clicked" | "selection" | "current";
const CONFIRM_TITLE: Record<DeleteTarget, string> = { clicked: "confirmClicked", selection: "confirmSelected", current: "confirmCurrent" };
export type MailAction = { kind: "forward"; row: MailRow }
  | { kind: DeleteMode; target: DeleteTarget; rows: MailRow[] };
type Props = { row: MailRow; onClose(): void; returnFocus(): void };

export function ForwardMail({ row, onClose, returnFocus }: Props) {
  const { t } = useTranslation();
  const dismissed = useRef(false);
  const dismiss = () => { dismissed.current = true; onClose(); };
  const content = useQuery({ queryKey: ["mail-content", row.id], queryFn: () => api.mailContent(row.id), gcTime: 0, retry: false });
  if (content.data?.complete && !content.data.legacy) return <ComposeDialog onClose={onClose} onReturnFocus={returnFocus}
    forward={{ row, text: content.data.text }} />;
  return <Dialog open onOpenChange={(open) => { if (!open) dismiss(); }}>
    <DialogContent onCloseAutoFocus={(e) => { e.preventDefault(); if (dismissed.current) returnFocus(); }}>
      <DialogHeader><DialogTitle>{t("mail.forwardTitle")}</DialogTitle><DialogDescription>{row.subject || t("mail.noSubject")}</DialogDescription></DialogHeader>
      {content.isError ? <p role="alert">{errorMessage(content.error)} <button className="underline" onClick={() => void content.refetch()}>{t("common.retry")}</button></p> :
        <p role="status" className="text-sm text-muted-foreground">{t(content.isPending ? "mail.loading" : content.data?.legacy ? "mail.forwardLegacy" : "mail.forwardPartial")}</p>}
      <Button variant="outline" onClick={dismiss}>{t("common.cancel")}</Button>
    </DialogContent>
  </Dialog>;
}

interface TrashProps {
  mode: DeleteMode;
  rows: MailRow[];
  target: DeleteTarget;
  onRemoved(ids: number[]): void;
  onClose(): void;
  returnFocus(): void;
}
export function TrashMail({ mode, rows, target, onRemoved, onClose, returnFocus }: TrashProps) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  // 后台收取、换页或勾选变化不应改变用户在此核对过的目标。
  const [snapshot] = useState(() => [...new Map(rows.map(row => [row.id, row])).values()]);
  const attempted = useRef(false);
  const executing = useRef(false);
  const cancel = useRef<HTMLButtonElement>(null);
  const [acknowledged, setAcknowledged] = useState(false);
  const permanent = mode === "purge";
  const Icon = permanent ? ShieldAlert : Trash2;
  const [busy, setBusy] = useState(false);
  const [finished, setFinished] = useState(0);
  const [failures, setFailures] = useState<Map<number, unknown> | null>(null);
  const count = snapshot.length;
  async function confirm() {
    if (!count || attempted.current || (permanent && !acknowledged)) return;
    attempted.current = true;
    executing.current = true;
    setBusy(true);
    try {
      const { moved, errors } = await trashBatch(snapshot, id => permanent ? api.mailPurge(id) : api.mailDeleteLocal(id), setFinished);
      if (moved.size) {
        const reader = useReader.getState();
        if (reader.selected && moved.has(reader.selected.row.id)) reader.select(reader.selected.scope, null);
        for (const id of moved) qc.removeQueries({ queryKey: ["mail-content", id], exact: true });
        onRemoved([...moved]);
        void qc.invalidateQueries({ queryKey: ["mail-list"] });
        void qc.invalidateQueries({ queryKey: ACCOUNTS_KEY });
      }
      if (errors.size) setFailures(errors);
      else { toast.success(t(`mail.deleteModes.${mode}.success`, { count: moved.size })); onClose(); }
    } finally { executing.current = false; setBusy(false); }
  }
  const shown = failures ? snapshot.filter(row => failures.has(row.id)) : snapshot;
  return <AlertDialog open onOpenChange={open => { if (!open && !executing.current) onClose(); }}>
    <AlertDialogContent className="max-h-[85dvh] overflow-y-auto sm:max-w-md"
      onOpenAutoFocus={e => { e.preventDefault(); cancel.current?.focus(); }}
      onEscapeKeyDown={e => { if (executing.current) e.preventDefault(); }}
      onCloseAutoFocus={e => { e.preventDefault(); returnFocus(); }}>
      <AlertDialogHeader>
        <AlertDialogTitle>{t(`mail.deleteModes.${mode}.${failures ? "result" : CONFIRM_TITLE[target]}`, { count })}</AlertDialogTitle>
        <AlertDialogDescription>{failures
          ? t(`mail.deleteModes.${mode}.partial`, { done: count - failures.size, failed: failures.size })
          : t(`mail.deleteModes.${mode}.hint`)}</AlertDialogDescription>
      </AlertDialogHeader>
      <ul aria-label={t(failures ? "mail.deleteFailedList" : "mail.deleteTargetList")} className="scroll-thin max-h-[32dvh] divide-y overflow-y-auto rounded-md border bg-muted/25 select-text">
        {shown.map(row => <li key={row.id} className="px-3 py-2"><p className="break-words text-sm font-semibold">{row.subject || t("mail.noSubject")}</p>
          <p className="mt-0.5 break-all text-xs text-muted-foreground">{row.email} · {t("mail.folder." + row.kind)}
            {row.receivedAt > 0 && <> · <time>{new Date(row.receivedAt).toLocaleString("zh-CN")}</time></>}</p>
          {failures && <p className="mt-1 text-xs text-destructive">{errorMessage(failures.get(row.id))}</p>}
        </li>)}
      </ul>
      {permanent && !failures && <label className="flex cursor-pointer items-start gap-2 rounded-md border border-destructive/30 bg-destructive/5 px-3 py-2 text-xs leading-5">
        <input type="checkbox" className="mt-1 size-3.5 shrink-0 accent-destructive" checked={acknowledged}
          disabled={busy} onChange={e => setAcknowledged(e.target.checked)} />
        {t("mail.purgeAcknowledgment")}
      </label>}
      {busy && <p role="status" className="flex items-center gap-2 text-xs text-muted-foreground"><LoaderCircle className="size-3.5 animate-spin" />{t("mail.trashProgress", { done: finished, count })}</p>}
      <AlertDialogFooter><AlertDialogCancel ref={cancel} disabled={busy}>{t(failures ? "common.close" : "common.cancel")}</AlertDialogCancel>
        {!failures && <Button variant={permanent ? "destructive" : "default"} disabled={busy || !count || (permanent && !acknowledged)} onClick={() => void confirm()}><Icon />
          {t(busy ? "mail.deleteProcessing" : `mail.deleteModes.${mode}.confirmButton`, { count })}</Button>}
      </AlertDialogFooter>
    </AlertDialogContent>
  </AlertDialog>;
}
