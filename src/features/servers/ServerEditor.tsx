import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { ArrowDownToLine, ArrowUpFromLine, Loader2, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { AlertDialog, AlertDialogCancel, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle } from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { SERVERS_KEY } from "@/hooks/useServers";
import { api, type ImapSecurity, type ServerDto, type ServerInput } from "@/ipc";
import { errorMessage, showError } from "@/lib/errors";
import { useTasks } from "@/stores/tasks";
import { usesMicrosoftMail } from "@/lib/microsoftMail";
import { EndpointTest } from "./ServerTest";

type Endpoint = { host: string; port: string; security: ImapSecurity };
type Protocol = "imap" | "smtp";
const ports = {
  imap: { tls: 993, starttls: 143, none: 143 },
  smtp: { tls: 465, starttls: 587, none: 25 },
} as const;
const initialEndpoint = (protocol: Protocol, input?: ServerDto["smtp"]): Endpoint => ({
  host: input?.host ?? "", port: String(input?.port ?? ports[protocol].tls), security: input?.security ?? "tls",
});
const validPort = (port: string) => /^\d{1,5}$/.test(port) && Number(port) > 0 && Number(port) <= 65535;
const isValid = (endpoint: Endpoint) => !!endpoint.host.trim() && !/[\s/]/.test(endpoint.host.trim()) && validPort(endpoint.port);
const pack = (e: Endpoint) => ({ host: e.host.trim(), port: validPort(e.port) ? Number(e.port) : 0, security: e.security });
const labelStyle = "grid min-w-0 gap-1 text-[12px] font-medium";
const hintStyle = "text-[11.5px] leading-relaxed text-muted-foreground";

interface EditorProps {
  initial: ServerDto | null;
  accountCount: number;
  busy: boolean;
  setBusy(value: boolean): void;
  onBack(): void;
}

export function ServerEditor({ initial, accountCount, busy, setBusy, onBack }: EditorProps) {
  const { t } = useTranslation();
  const cache = useQueryClient();
  const [name, setName] = useState(initial?.name ?? "");
  const [domains, setDomains] = useState(initial?.domains.join(", ") ?? "");
  const [imap, setImap] = useState(() => initialEndpoint("imap", initial));
  const [smtp, setSmtp] = useState(() => initialEndpoint("smtp", initial?.smtp));
  const [sendEnabled, setSendEnabled] = useState(!initial || !!initial.smtp);
  const [trust, setTrust] = useState(initial?.acceptInvalidCerts ?? false);
  const [error, setError] = useState("");
  const [confirmation, setConfirmation] = useState<"delete" | "recheck" | null>(null);
  const input: ServerInput = {
    id: initial?.id ?? null, name: name.trim(), domains: domains.split(/[\s,;，；、]+/).filter(Boolean),
    ...pack(imap), smtp: sendEnabled ? pack(smtp) : null, acceptInvalidCerts: trust,
  };
  const ready = !!input.name && isValid(imap) && (!sendEnabled || isValid(smtp));
  const needsRecheck = initial && accountCount > 0 && (
    input.host.toLowerCase() !== initial.host.toLowerCase() || input.port !== initial.port ||
    input.security !== initial.security || input.acceptInvalidCerts !== initial.acceptInvalidCerts
  );
  const clearError = () => setError("");
  const save = async () => {
    if (!ready || busy) return;
    setBusy(true);
    setError("");
    try {
      const { server, jobId } = await api.serverSave(input);
      if (jobId) useTasks.getState().registerJob(jobId, server.accountCount);
      cache.setQueryData<ServerDto[]>(SERVERS_KEY, (old = []) =>
        old.some((s) => s.id === server.id) ? old.map((s) => s.id === server.id ? server : s) : [...old, server]);
      toast.success(t("serverManager.saved", { name: server.name }));
      onBack();
    } catch (failure) {
      setError(errorMessage(failure));
      setConfirmation(null);
    } finally {
      setBusy(false);
    }
  };
  const remove = async () => {
    if (!initial || accountCount > 0 || busy) return;
    setBusy(true);
    try {
      await api.serverRemove(initial.id);
      cache.setQueryData<ServerDto[]>(SERVERS_KEY, (old) => old?.filter((s) => s.id !== initial.id));
      toast.success(t("serverManager.removed", { name: initial.name }));
      onBack();
    } catch (failure) {
      showError(failure, t("serverManager.removeFailed"));
      setConfirmation(null);
    } finally {
      setBusy(false);
    }
  };
  return (
    <>
      <form id="mail-server-editor" className="scroll-thin min-h-0 overflow-y-auto px-5 py-4"
        onSubmit={(e) => { e.preventDefault(); if (needsRecheck) setConfirmation("recheck"); else void save(); }}>
        <fieldset disabled={busy} className="grid min-w-0 gap-4">
          <div className="grid items-start gap-3 sm:grid-cols-[1fr_1.35fr]">
            <label className={labelStyle}>{t("serverManager.name")}
              <Input autoFocus autoComplete="off" maxLength={40} value={name} onChange={(e) => { setName(e.target.value); clearError(); }}
                placeholder={t("serverManager.nameExample")} />
            </label>
            <label className={labelStyle}>{t("serverManager.domains")}
              <Input spellCheck={false} value={domains} onChange={(e) => { setDomains(e.target.value); clearError(); }}
                placeholder="example.com, example.org" className="font-mono text-[12px]!" />
              <span className={hintStyle}>{t("serverManager.domainHint")}</span>
            </label>
          </div>
          {(usesMicrosoftMail("", input.host) || input.domains.some((domain) => usesMicrosoftMail(domain))) && (
            <p className="rounded-lg border bg-muted/30 px-3 py-2 text-xs">{t("imap.microsoftAuth")}</p>
          )}
          <div className="grid items-start gap-3 sm:grid-cols-2">
            {(["imap", "smtp"] as const).map((protocol) => {
              const isIncoming = protocol === "imap";
              const endpoint = isIncoming ? imap : smtp;
              const enabled = isIncoming || sendEnabled;
              const update = (next: Endpoint) => { (isIncoming ? setImap : setSmtp)(next); clearError(); };
              const Icon = isIncoming ? ArrowDownToLine : ArrowUpFromLine;
              return (
                <section key={protocol} aria-label={t(`serverManager.${protocol}`)}
                  className="min-w-0 rounded-lg border">
                  <header className="flex h-10 items-center gap-2 rounded-t-lg border-b bg-muted/35 px-3">
                    <Icon className="size-4 text-primary" />
                    <h3 className="flex-1 text-[13px] font-semibold">{t(`serverManager.${protocol}`)}</h3>
                    {!isIncoming && <Switch type="button" size="sm" aria-label={t("serverManager.enableSmtp")} checked={sendEnabled}
                      onCheckedChange={(checked) => { setSendEnabled(checked); clearError(); }} />}
                  </header>
                  {!enabled ? <p className={`px-3 py-5 ${hintStyle}`}>{t("serverManager.noSmtpHint")}</p> : (
                    <div className="grid gap-3 p-3">
                      <label className={labelStyle}>{t("serverManager.host")}
                        <Input autoCapitalize="none" autoCorrect="off" spellCheck={false} aria-label={t(`serverManager.${protocol}Host`)}
                          className="font-mono text-[12.5px]!" placeholder={isIncoming ? "imap.example.com" : "smtp.example.com"}
                          value={endpoint.host} onChange={(e) => update({ ...endpoint, host: e.target.value })} />
                      </label>
                      <div className="grid grid-cols-[minmax(66px,.7fr)_minmax(0,1.3fr)] gap-2.5">
                        <label className={labelStyle}>{t("imap.port")}
                          <Input inputMode="numeric" spellCheck={false} aria-label={t(`serverManager.${protocol}Port`)}
                            className="font-mono text-[12.5px]!" value={endpoint.port} maxLength={5} aria-invalid={!validPort(endpoint.port)}
                            onChange={(e) => update({ ...endpoint, port: e.target.value })} />
                        </label>
                        <label className={labelStyle}>{t("imap.security")}
                          <select aria-label={t(`serverManager.${protocol}Security`)}
                            className="h-8 rounded-lg border border-input bg-background px-2 text-[12.5px] focus-visible:outline-ring"
                            value={endpoint.security} onChange={(e) => {
                              const security = e.target.value as ImapSecurity;
                              const oldDefault = String(ports[protocol][endpoint.security]);
                              update({ ...endpoint, security, port: endpoint.port === oldDefault ? String(ports[protocol][security]) : endpoint.port });
                            }}>
                            {(["tls", "starttls", "none"] as const).map((v) => <option key={v} value={v}>{t(`security.${v}`)}</option>)}
                          </select>
                        </label>
                      </div>
                      {!validPort(endpoint.port) && <p className="text-[11.5px] text-danger">{t("imap.portInvalid")}</p>}
                      {endpoint.security === "none" && <p className="text-[11.5px] text-amber-700 dark:text-amber-300">{t("imap.plainWarning")}</p>}
                      <EndpointTest key={JSON.stringify([endpoint, trust])}
                        protocol={protocol} input={input} enabled={isValid(endpoint) && !busy} />
                    </div>
                  )}
                </section>
              );
            })}
          </div>
          {(imap.security !== "none" || (sendEnabled && smtp.security !== "none")) && (
            <label className="flex cursor-pointer items-center gap-3 rounded-lg border px-3 py-2">
              <span className="min-w-0 flex-1">
                <span className="block text-[12px] font-medium">{t("imap.acceptInvalidCerts")}</span>
                <span className={hintStyle}>{t("serverManager.certHint")}</span>
              </span>
              <Switch type="button" checked={trust} aria-label={t("imap.acceptInvalidCerts")}
                onCheckedChange={(value) => { setTrust(value); clearError(); }} />
            </label>
          )}
          {accountCount > 0 && <p className={hintStyle}>{t("serverManager.inUse", { count: accountCount })}</p>}
        </fieldset>
      </form>
      <footer className="shrink-0 border-t bg-muted/35 px-5 py-3">
        {error && <p role="alert" className="mb-2 break-words text-[12px] text-danger select-text">{error}</p>}
        <div className="flex items-center gap-2">
          {initial && <Button variant="ghost" type="button" className="text-destructive hover:text-destructive"
            disabled={busy || accountCount > 0} title={accountCount ? t("serverManager.inUse", { count: accountCount }) : undefined}
            onClick={() => setConfirmation("delete")}><Trash2 />{t("serverManager.remove")}</Button>}
          <div className="flex-1" />
          <Button variant="outline" type="button" disabled={busy} onClick={onBack}>{t("common.cancel")}</Button>
          <Button type="submit" form="mail-server-editor" disabled={busy || !ready}>{busy && <Loader2 className="animate-spin" />}{t("common.save")}</Button>
        </div>
      </footer>
      <AlertDialog open={confirmation !== null} onOpenChange={(open) => { if (!open && !busy) setConfirmation(null); }}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t(confirmation === "recheck" ? "serverManager.confirmRecheck" : "serverManager.confirmDelete", { name: initial?.name })}</AlertDialogTitle>
            <AlertDialogDescription className="break-words">
              {confirmation === "recheck"
                ? t("serverManager.recheckHint", { count: accountCount, address: `${input.host}:${input.port}`, security: t(`security.${input.security}`) })
                : t("serverManager.deleteHint")}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={busy}>{t("common.cancel")}</AlertDialogCancel>
            {confirmation === "recheck"
              ? <Button disabled={busy} onClick={() => void save()}>{t("serverManager.saveAndCheck")}</Button>
              : <Button variant="destructive" disabled={busy || accountCount > 0} onClick={() => void remove()}>{t("serverManager.remove")}</Button>}
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}
