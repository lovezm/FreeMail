import { useId, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { CornerDownRight, ShieldCheck, Trash2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { api } from "@/ipc";
import { useAccounts } from "@/hooks/useAccounts";
import { errorMessage } from "@/lib/errors";
import { isApplePrivateDomain, normalizeHiddenAddress } from "@/lib/applePrivateMail";
import { useUi } from "@/stores/ui";
import { useReader } from "@/features/mail/useMailbox";

export const APPLE_ALIASES_KEY = ["apple-aliases"] as const;
export function useAppleAliases(enabled = true) {
  return useQuery({ queryKey: APPLE_ALIASES_KEY, queryFn: () => api.appleAliasList(), enabled });
}
/** 打开收件邮箱，并只显示寄给这个隐藏地址的邮件；筛选可以在邮件列表上方改回"全部"。 */
function openReceivingAccount(id: number, address: string, close: () => void) {
  useReader.getState().setFolder("all");
  useReader.getState().setRecipient({ accountId: id, address: address.trim().toLowerCase() });
  useUi.getState().reveal(id);
  close();
}

/** 关联只是本机通讯录记录，不创建 Apple 地址，也不改动 Apple 的转发设置。 */
export function AppleAliasLink({ address, onOpen, onSaved, onAddMailbox }: {
  address: string; onOpen: () => void; onSaved?: () => void; onAddMailbox?: () => void;
}) {
  const { t } = useTranslation();
  const accounts = useAccounts();
  const aliases = useAppleAliases();
  const qc = useQueryClient();
  const id = useId();
  const [accountId, setAccountId] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const normalized = address.trim().toLowerCase();
  const existing = aliases.data?.find((a) => a.address.toLowerCase() === normalized);
  const mailbox = accounts.data?.find((a) => a.id === existing?.accountId);
  const choices = (accounts.data ?? []).filter((a) => a.email.toLowerCase() !== normalized && !isApplePrivateDomain(a.email.split("@")[1] ?? ""));
  const save = async () => {
    if (!normalizeHiddenAddress(address) || !choices.some((a) => a.id === Number(accountId)) || busy) return;
    setBusy(true); setError("");
    try {
      await api.appleAliasSave(address.trim(), Number(accountId));
      await qc.invalidateQueries({ queryKey: APPLE_ALIASES_KEY });
      if (onSaved) onSaved();
      else openReceivingAccount(Number(accountId), address, onOpen);
    } catch (e) { setError(errorMessage(e)); } finally { setBusy(false); }
  };
  if (aliases.isError || accounts.isError) return <div role="alert" className="text-xs text-destructive">{t("appleMail.readError")} <button type="button" className="underline" onClick={() => { void aliases.refetch(); void accounts.refetch(); }}>{t("common.retry")}</button></div>;
  if (aliases.isPending || accounts.isPending) return <p role="status" className="text-xs text-muted-foreground">{t("appleMail.loading")}</p>;
  if (existing && mailbox) return <div className="flex flex-wrap items-center gap-2 text-xs">
    <span className="break-all">{t("appleMail.alreadyLinked", { email: mailbox.email })}</span>
    <Button type="button" size="sm" variant="outline" onClick={() => openReceivingAccount(existing.accountId, existing.address, onOpen)}>{t("appleMail.open")}</Button>
  </div>;
  return <div className="grid gap-2">
    {choices.length ? <>
      <label htmlFor={id} className="text-[12px] font-medium">{t("appleMail.destination")}</label>
      <select id={id} value={accountId} disabled={busy} onChange={(e) => { setAccountId(e.target.value); setError(""); }}
        className="h-8 w-full rounded-lg border border-input bg-background px-2 text-[13px]">
        <option value="">{t("appleMail.pick")}</option>
        {choices.map((a) => <option key={a.id} value={a.id}>{a.note ? a.note + " · " : ""}{a.email}</option>)}
      </select>
      <Button type="button" size="sm" className="justify-self-start" disabled={busy || !normalizeHiddenAddress(address) || !accountId} onClick={() => void save()}>
        {t(busy ? "imap.saving" : onSaved ? "appleMail.save" : "appleMail.saveOpen")}</Button>
    </> : <p className="text-xs text-muted-foreground">{t("appleMail.noDestinations")}</p>}
    {onAddMailbox && <button type="button" disabled={busy} className="justify-self-start text-xs text-primary underline underline-offset-2" onClick={onAddMailbox}>{t("appleMail.addDestination")}</button>}
    {error && <p role="alert" className="text-xs text-destructive">{error}</p>}
  </div>;
}

export function AppleAliasDirectory({ onBack, onOpen }: { onBack(): void; onOpen(): void }) {
  const { t } = useTranslation();
  const aliases = useAppleAliases();
  const accounts = useAccounts();
  const qc = useQueryClient();
  const [address, setAddress] = useState("");
  const [pending, setPending] = useState("");
  const [deleting, setDeleting] = useState(false);
  const [error, setError] = useState("");
  const id = useId();
  const remove = async (alias: string) => {
    setDeleting(true); setError("");
    try { await api.appleAliasRemove(alias); await qc.invalidateQueries({ queryKey: APPLE_ALIASES_KEY }); setPending(""); }
    catch (e) { setError(errorMessage(e)); }
    finally { setDeleting(false); }
  };
  return <>
    <div className="scroll-thin grid gap-4 overflow-y-auto px-5 py-4">
      <p className="flex items-start gap-2 rounded-lg border bg-muted/30 px-3 py-2.5 text-xs leading-relaxed"><ShieldCheck className="mt-px size-4 shrink-0 text-primary" />{t("appleMail.explain")}</p>
      <section className="grid gap-2">
        <label htmlFor={id} className="text-[12px] font-medium">{t("appleMail.address")}</label>
        <Input id={id} type="email" value={address} placeholder="alias@icloud.com" autoComplete="off" spellCheck={false} onChange={(e) => setAddress(e.target.value)} />
        {address.trim() && !normalizeHiddenAddress(address) && <p className="text-xs text-muted-foreground">{t("appleMail.accepted")}</p>}
        <AppleAliasLink address={address} onOpen={onOpen} onSaved={() => setAddress("")} />
      </section>
      <section className="grid gap-1 border-t pt-3">
        <h3 className="text-[13px] font-medium">{t("appleMail.savedLinks", { count: aliases.data?.length ?? 0 })}</h3>
        {aliases.data?.length === 0 && <p className="text-xs text-muted-foreground">{t("appleMail.noLinks")}</p>}
        <ul className="divide-y">{(aliases.data ?? []).map((alias) => {
          const account = accounts.data?.find((a) => a.id === alias.accountId);
          return <li key={alias.address} className="flex min-w-0 flex-wrap items-center gap-2 py-2">
            <div className="min-w-0 flex-1"><p className="break-all text-[13px] font-medium">{alias.address}</p>
              <p className="flex items-center gap-1 break-all text-xs text-muted-foreground"><CornerDownRight className="size-3 shrink-0" />{account?.email ?? "…"}</p></div>
            {pending === alias.address ? <><Button size="xs" variant="ghost" disabled={deleting} onClick={() => setPending("")}>{t("common.cancel")}</Button>
              <Button size="xs" variant="destructive" disabled={deleting} onClick={() => void remove(alias.address)}>{t("appleMail.confirmUnlink")}</Button></> :
              <><Button size="xs" variant="outline" disabled={!account} onClick={() => openReceivingAccount(alias.accountId, alias.address, onOpen)}>{t("appleMail.open")}</Button>
                <Button size="icon-xs" variant="ghost" disabled={deleting} aria-label={t("appleMail.unlink", { address: alias.address })} onClick={() => { setError(""); setPending(alias.address); }}><Trash2 /></Button></>}
          </li>;
        })}</ul>
        {error && <p role="alert" className="text-xs text-destructive">{error}</p>}
      </section>
    </div>
    <footer className="flex justify-end border-t bg-muted/30 px-5 py-2.5"><Button variant="outline" size="sm" onClick={onBack}>{t("common.back")}</Button></footer>
  </>;
}
