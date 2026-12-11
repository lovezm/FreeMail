import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Send } from "lucide-react";
import { toast } from "sonner";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { useAccounts } from "@/hooks/useAccounts";
import { api, isTauri, type MailRow } from "@/ipc";
import { accountLabel } from "@/lib/account";
import { errorMessage } from "@/lib/errors";
import { visibleText } from "@/lib/mailAddress";
import { useMailScope } from "./useMailbox";

export interface ForwardDraft { row: MailRow; text: string }
export function ComposeDialog({ onClose, onReturnFocus, forward }: { onClose(): void; onReturnFocus(): void; forward?: ForwardDraft }) {
  const { t } = useTranslation();
  const accounts = useAccounts().data ?? [];
  const scope = useMailScope();
  const [sender, setSender] = useState<{ id: number; email: string } | null>(() => {
    if (forward) return { id: forward.row.accountId, email: forward.row.email };
    const a = scope.kind === "accounts" && scope.ids.length === 1
      ? accounts.find((a) => a.id === scope.ids[0]) : accounts.length === 1 ? accounts[0] : null;
    return a ? { id: a.id, email: a.email } : null;
  });
  const [to, setTo] = useState("");
  const [subject, setSubject] = useState(() => !forward ? "" :
    /^(?:fw[d]?|转发)[:：]/i.test(forward.row.subject) ? forward.row.subject : "转发：" + (forward.row.subject || t("mail.noSubject")));
  const [body, setBody] = useState(() => {
    if (!forward) return "";
    const { row, text } = forward;
    return ["", "", t("mail.forwardDivider"), t("mail.sender") + "：" + (visibleText(row.sender) || t("mail.noSender")),
      ...(row.receivedAt > 0 ? [t("mail.date") + "：" + new Date(row.receivedAt).toLocaleString("zh-CN")] : []),
      t("mail.subject") + "：" + (row.subject || t("mail.noSubject")), "", text].join("\n");
  });
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const submitting = useRef(false);
  const [error, setError] = useState("");
  const account = sender && accounts.find((a) => a.id === sender.id && a.email === sender.email);

  async function send() {
    if (!sender || !account || submitting.current) return;
    submitting.current = true; setBusy(true); setError("");
    try {
      await api.mailSend({ accountId: sender.id, expectedFrom: sender.email, to: to.trim(), subject, body });
      toast.success(t(isTauri ? "mail.sentSuccess" : "mail.mockSent"));
      onClose();
    } catch (e) {
      setError(errorMessage(e)); setConfirm(false);
    } finally { submitting.current = false; setBusy(false); }
  }
  return <Dialog open onOpenChange={(open) => { if (!open && !submitting.current) onClose(); }}>
    <DialogContent onCloseAutoFocus={(e) => { e.preventDefault(); onReturnFocus(); }} className="max-h-[92dvh] overflow-auto sm:max-w-lg">
      <DialogHeader><DialogTitle>{t(confirm ? "mail.confirmTitle" : forward ? "mail.forwardTitle" : "mail.compose")}</DialogTitle>
        <DialogDescription>{t(confirm ? "mail.confirmHint" : forward ? "mail.forwardHint" : "mail.composeHint")}</DialogDescription></DialogHeader>
      {confirm ? <>
        <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-2 rounded-lg border bg-muted/30 p-3 text-sm">
          <dt className="text-muted-foreground">{t("mail.fromAccount")}</dt><dd className="break-all">{sender?.email}</dd>
          <dt className="text-muted-foreground">{t("mail.to")}</dt><dd className="break-all">{to}</dd>
          <dt className="text-muted-foreground">{t("mail.subject")}</dt><dd className="break-all">{subject}</dd>
        </dl>
        {!account && <p role="alert" className="text-xs text-destructive">{t("mail.senderChanged")}</p>}
        <p className="max-h-[26dvh] overflow-auto text-sm whitespace-pre-wrap [overflow-wrap:anywhere]">{body}</p>
        <DialogFooter><Button variant="outline" disabled={busy} onClick={() => setConfirm(false)}>{t("mail.backToEdit")}</Button>
          <Button disabled={busy || !account} onClick={() => void send()}><Send />{t(busy ? "mail.sending" : "mail.sendConfirm")}</Button></DialogFooter>
      </> : <form className="grid gap-3" onSubmit={(e) => { e.preventDefault(); if (account && body.trim() && subject.trim()) { setError(""); setConfirm(true); } }}>
        <div className="grid gap-1.5"><Label htmlFor="compose-from">{t("mail.fromAccount")}</Label>
          <select id="compose-from" required value={account?.id ?? ""} onChange={(e) => {
            const a = accounts.find((a) => a.id === Number(e.target.value));
            setSender(a ? { id: a.id, email: a.email } : null);
          }}
            className="h-8 min-w-0 rounded-lg border border-input bg-background px-2 text-sm"><option value="" disabled>{t("mail.chooseSender")}</option>
            {accounts.map((a) => <option key={a.id} value={a.id}>{accountLabel(a)}</option>)}</select></div>
        <div className="grid gap-1.5"><Label htmlFor="compose-to">{t("mail.to")}</Label><Input id="compose-to" type="email" required value={to} onChange={(e) => setTo(e.target.value)} /></div>
        <div className="grid gap-1.5"><Label htmlFor="compose-subject">{t("mail.subject")}</Label><Input id="compose-subject" required value={subject} onChange={(e) => setSubject(e.target.value)} /></div>
        <div className="grid gap-1.5"><Label htmlFor="compose-body">{t("mail.textBody")}</Label><Textarea id="compose-body" required className="min-h-32" value={body} onChange={(e) => setBody(e.target.value)} /></div>
        {error && <p role="alert" className="text-xs text-destructive">{error}</p>}
        <DialogFooter><Button type="button" variant="outline" onClick={onClose}>{t("common.cancel")}</Button>
          <Button type="submit" disabled={!account || !to.trim() || !subject.trim() || !body.trim()}>{t("mail.reviewSend")}</Button></DialogFooter>
      </form>}
    </DialogContent>
  </Dialog>;
}
