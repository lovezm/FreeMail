import { useId, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { api, type AliasKind } from "@/ipc";
import { useAccounts } from "@/hooks/useAccounts";
import { errorMessage } from "@/lib/errors";
import { isApplePrivateDomain } from "@/lib/applePrivateMail";
import relay from "../../../shared/apple-private-mail.json";
import { normalizeAlias } from "./aliasMatch";
import { ALIASES_KEY, FOUND_KEY, openReceivingAccount, useAliases } from "./useAliases";

/**
 * 把一个地址登记到实际收信的邮箱。只是本机的对应关系，不在服务商那里创建别名，也不改动转发设置。
 * 已经登记过时给出收信邮箱和「打开收件邮箱」。苹果隐藏地址沿用苹果的说法。
 */
export function AliasLink({ address, kind, onOpen, onSaved, onAddMailbox }: {
  address: string; kind: AliasKind; onOpen: () => void; onSaved?: () => void; onAddMailbox?: () => void;
}) {
  const { t } = useTranslation();
  const accounts = useAccounts();
  const aliases = useAliases();
  const qc = useQueryClient();
  const id = useId();
  const [accountId, setAccountId] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const normalized = address.trim().toLowerCase();
  const valid = !!normalizeAlias(address, kind, relay.domains);
  const existing = aliases.data?.find((a) => a.address === normalized);
  const mailbox = accounts.data?.find((a) => a.id === existing?.accountId);
  const choices = (accounts.data ?? []).filter((a) => a.email.toLowerCase() !== normalized && !isApplePrivateDomain(a.email.split("@")[1] ?? ""));
  const apple = kind === "apple";
  const save = async () => {
    if (!valid || !choices.some((a) => a.id === Number(accountId)) || busy) return;
    setBusy(true); setError("");
    try {
      await api.aliasSave({ address: normalized, accountId: Number(accountId), kind, note: null });
      await qc.invalidateQueries({ queryKey: ALIASES_KEY });
      void qc.invalidateQueries({ queryKey: FOUND_KEY });
      if (onSaved) onSaved();
      else openReceivingAccount(Number(accountId), normalized, onOpen);
    } catch (e) { setError(errorMessage(e)); } finally { setBusy(false); }
  };
  if (aliases.isError || accounts.isError) return <div role="alert" className="text-xs text-destructive">{t("aliases.readError")} <button type="button" className="underline" onClick={() => { void aliases.refetch(); void accounts.refetch(); }}>{t("common.retry")}</button></div>;
  if (aliases.isPending || accounts.isPending) return <p role="status" className="text-xs text-muted-foreground">{t("aliases.loading")}</p>;
  if (existing && mailbox) return <div className="flex flex-wrap items-center gap-2 text-xs">
    <span className="break-all">{t("aliases.link.linkedTo", { email: mailbox.email })}</span>
    <Button type="button" size="sm" variant="outline" onClick={() => openReceivingAccount(existing.accountId, existing.address, onOpen)}>{t("aliases.open")}</Button>
  </div>;
  return <div className="grid gap-2">
    {choices.length ? <>
      <label htmlFor={id} className="text-[12px] font-medium">{t(apple ? "appleMail.destination" : "aliases.form.mailbox")}</label>
      <select id={id} value={accountId} disabled={busy} onChange={(e) => { setAccountId(e.target.value); setError(""); }}
        className="h-8 w-full rounded-lg border border-input bg-background px-2 text-[13px]">
        <option value="">{t(apple ? "appleMail.pick" : "aliases.form.pickMailbox")}</option>
        {choices.map((a) => <option key={a.id} value={a.id}>{a.note ? a.note + " · " : ""}{a.email}</option>)}
      </select>
      <Button type="button" size="sm" className="justify-self-start" disabled={busy || !valid || !accountId} onClick={() => void save()}>
        {t(busy ? "imap.saving" : onSaved ? "aliases.link.save" : "aliases.link.saveOpen")}</Button>
    </> : <p className="text-xs text-muted-foreground">{t("aliases.link.noDestinations")}</p>}
    {onAddMailbox && <button type="button" disabled={busy} className="justify-self-start text-xs text-primary underline underline-offset-2" onClick={onAddMailbox}>{t("appleMail.addDestination")}</button>}
    {error && <p role="alert" className="text-xs text-destructive">{error}</p>}
  </div>;
}
