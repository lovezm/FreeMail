import { useEffect, useId, useMemo, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Copy, Eye, EyeOff, Plug, RefreshCw, TriangleAlert, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { useAliases } from "@/features/aliases/useAliases";
import { useAccounts } from "@/hooks/useAccounts";
import { useReturnFocus } from "@/hooks/useReturnFocus";
import { api, type LocalApiSettings } from "@/ipc";
import { errorMessage } from "@/lib/errors";
import { cn } from "@/lib/utils";
import { LOCAL_API_KEY, localApiBase, localApiUrl } from "./localApi";

const KEY_PATTERN = /^[A-Za-z0-9._~-]{16,128}$/;

/** 本地 API 服务的设置。保存后立即按新设置重启监听，窗口留着，方便接着复制地址。 */
export function LocalApiDialog({ onClose, onReturnFocus }: { onClose(): void; onReturnFocus(): void }) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const query = useQuery({ queryKey: LOCAL_API_KEY, queryFn: () => api.localApiState(), staleTime: 0 });
  const accounts = useAccounts().data;
  // 别名簿里的地址（含 *@域名）也能直接拿来读邮件
  const aliases = useAliases().data;
  // 关掉以后焦点回到打开前的位置；那里已经不在了，再回到 onReturnFocus 指定的按钮
  const returnFocus = useReturnFocus(true, onReturnFocus);
  const [form, setForm] = useState<(Omit<LocalApiSettings, "port"> & { port: string }) | null>(null);
  const [showKey, setShowKey] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [picked, setPicked] = useState("");
  const [token, setToken] = useState("");
  const ids = useId();
  const saved = query.data?.settings;
  const status = query.data?.status;

  // 第一次拿到设置时填进表单；之后的刷新不覆盖用户正在改的内容
  useEffect(() => {
    if (saved) setForm((current) => current ?? { ...saved, port: String(saved.port) });
  }, [saved]);
  const mailboxes = useMemo(() => [...(accounts ?? []).map((a) => a.email), ...(aliases ?? []).map((a) => a.address)], [accounts, aliases]);
  useEffect(() => { setPicked((current) => current || mailboxes[0] || ""); }, [mailboxes]);

  const email = picked.trim().toLowerCase();
  const key = form?.key.trim() ?? "";
  const keyOk = KEY_PATTERN.test(key);
  const needsToken = form?.auth === "token";
  // 单独令牌由后端按同一套算法算，界面不自己实现
  useEffect(() => {
    let live = true;
    setToken("");
    if (!needsToken || !keyOk || !email.includes("@")) return;
    api.localApiToken(key, email).then((value) => { if (live) setToken(value); }).catch(() => undefined);
    return () => { live = false; };
  }, [key, needsToken, keyOk, email]);

  const port = Number(form?.port);
  const dirty = !!form && !!saved && (form.enabled !== saved.enabled || form.host.trim() !== saved.host || port !== saved.port || form.auth !== saved.auth
    || key !== saved.key || form.allowClaim !== saved.allowClaim);
  const base = form ? localApiBase({ host: form.host.trim() || "127.0.0.1", port: Number.isInteger(port) ? port : 0 }) : "";
  const sample = email.includes("@") ? email : "user@example.com";
  const shownToken = needsToken ? (token || t("localApi.tokenPlaceholder")) : null;
  // copied 是点复制时真正复制的地址，不写就是显示的那个；copyLabel 是复制按钮的叫法，不写是「复制…的地址」
  const ready = !needsToken || !!token;
  const examples: { label: string; url: string; copied?: string; ready: boolean; hint?: string; copyLabel?: string }[] = [
    { label: t("localApi.exampleLatest"), url: localApiUrl(base, "/api/mails/latest", sample, shownToken), ready },
    { label: t("localApi.exampleRefresh"), url: localApiUrl(base, "/api/mails/latest", sample, shownToken, "&refresh=1"), ready },
    { label: t("localApi.exampleList"), url: localApiUrl(base, "/api/mails", sample, shownToken, "&limit=20"), ready },
  ];
  // 邮箱清单只认访问密钥本身，不验证时不开放，就不列。访问密钥没点「显示」时，地址里也只写个占位
  if (needsToken) examples.push({
    label: t("localApi.exampleAccounts"),
    url: `${base}/api/accounts?token=${showKey && key ? key : t("localApi.keyPlaceholder")}`,
    copied: `${base}/api/accounts?token=${key}`,
    ready: keyOk,
    hint: t("localApi.exampleAccountsHint"),
  });
  // 领取一个未用邮箱：只在打开了开关时列出。和邮箱清单一样，没点「显示」时只写占位，复制时带真实的访问密钥
  const claimCommand = (secret: string) => `curl -X POST -H "Authorization: Bearer ${secret}" ${base}/api/accounts/claim`;
  if (needsToken && form?.allowClaim) {
    const label = t("localApi.exampleClaim");
    examples.push({
      label,
      url: claimCommand(showKey && key ? key : t("localApi.keyPlaceholder")),
      copied: claimCommand(key),
      ready: keyOk,
      hint: t("localApi.exampleClaimHint"),
      copyLabel: t("localApi.copyCommand", { name: label }),
    });
  }

  async function copy(text: string) {
    try { await api.copySensitive(text); toast.success(t("localApi.copied")); }
    catch (e) { toast.error(errorMessage(e)); }
  }
  async function regenerate() {
    try { const key = await api.localApiNewKey(); setForm((f) => f && { ...f, key }); setShowKey(true); }
    catch (e) { setError(errorMessage(e)); }
  }
  async function save() {
    if (!form || busy) return;
    if (!Number.isInteger(port) || port < 1 || port > 65535) { setError(t("localApi.badPort")); return; }
    if (!keyOk) { setError(t("localApi.badKey")); return; }
    setBusy(true); setError("");
    try {
      const next = await api.localApiSave({ ...form, host: form.host.trim(), key, port });
      qc.setQueryData(LOCAL_API_KEY, next);
      setForm({ ...next.settings, port: String(next.settings.port) });
      if (next.status.error) setError(next.status.error);
      else toast.success(t(next.status.running ? "localApi.savedRunning" : "localApi.savedStopped"));
    } catch (e) { setError(errorMessage(e)); }
    finally { setBusy(false); }
  }

  const set = <K extends keyof NonNullable<typeof form>>(key: K, value: NonNullable<typeof form>[K]) => { setError(""); setForm((f) => f && { ...f, [key]: value }); };
  const running = !!status?.running;

  return <Dialog open onOpenChange={(open) => { if (!open && !busy) onClose(); }}>
    <DialogContent showCloseButton={false} className="flex max-h-[min(92dvh,760px)] flex-col gap-0 overflow-hidden p-0 sm:max-w-[620px]"
      onCloseAutoFocus={returnFocus}>
      <header className="flex shrink-0 items-start gap-3 border-b px-5 py-4">
        <div className="grid size-9 shrink-0 place-items-center rounded-lg border border-primary/20 bg-primary/8 text-primary"><Plug className="size-[18px]" /></div>
        <div className="min-w-0 flex-1">
          <DialogTitle className="text-[16px] font-semibold leading-5">{t("localApi.title")}</DialogTitle>
          <DialogDescription className="mt-1 text-xs leading-snug">{t("localApi.intro")}</DialogDescription>
        </div>
        <Button variant="ghost" size="icon-sm" aria-label={t("common.close")} disabled={busy} onClick={onClose}><X /></Button>
      </header>

      {query.isError ? <p role="alert" className="px-5 py-6 text-xs text-destructive">{errorMessage(query.error)} <button type="button" className="underline" onClick={() => void query.refetch()}>{t("common.retry")}</button></p>
      : !form ? <p role="status" className="px-5 py-6 text-xs text-muted-foreground">{t("localApi.loading")}</p>
      : <form className="flex min-h-0 flex-1 flex-col" onSubmit={(e) => { e.preventDefault(); void save(); }}>
        <div className="scroll-thin grid min-h-0 flex-1 gap-4 overflow-y-auto px-5 py-4">
          <p role="status" data-local-api-status={running ? "running" : status?.error ? "error" : "stopped"}
            className={cn("flex items-start gap-2 rounded-lg border px-3 py-2 text-xs leading-relaxed", status?.error ? "border-destructive/30 bg-destructive/5 text-destructive" : "bg-muted/30")}>
            <span aria-hidden className={cn("mt-1.5 size-1.5 shrink-0 rounded-full", running ? "bg-emerald-500" : status?.error ? "bg-destructive" : "bg-muted-foreground/50")} />
            <span className="min-w-0 break-all select-text">{running ? t("localApi.running", { address: status?.address ?? "" }) : status?.error ? t("localApi.failed", { reason: status.error }) : t("localApi.stopped")}</span>
          </p>

          <fieldset disabled={busy} className="grid min-w-0 gap-4">
            <div className="flex items-center justify-between gap-3">
              <div><Label htmlFor={ids + "on"}>{t("localApi.enable")}</Label>
                <p className="mt-1 text-xs leading-relaxed text-muted-foreground">{t("localApi.enableHint")}</p></div>
              <Switch id={ids + "on"} checked={form.enabled} onCheckedChange={(on) => set("enabled", on)} />
            </div>

            <div className="grid grid-cols-[minmax(0,1fr)_7rem] gap-3 border-t pt-4">
              <div className="space-y-1.5">
                <Label htmlFor={ids + "host"}>{t("localApi.host")}</Label>
                <Input id={ids + "host"} value={form.host} spellCheck={false} autoComplete="off" required placeholder="0.0.0.0" onChange={(e) => set("host", e.target.value)} />
              </div>
              <div className="space-y-1.5">
                <Label htmlFor={ids + "port"}>{t("localApi.port")}</Label>
                <Input id={ids + "port"} type="number" min="1" max="65535" step="1" required value={form.port} onChange={(e) => set("port", e.target.value)} />
              </div>
              <p className="col-span-2 text-xs leading-relaxed text-muted-foreground">{t("localApi.hostHint")}</p>
            </div>

            <div role="radiogroup" aria-label={t("localApi.auth")} className="grid gap-2 border-t pt-4">
              <span className="text-sm font-medium">{t("localApi.auth")}</span>
              {(["token", "none"] as const).map((mode) => <label key={mode} className="flex cursor-pointer items-start gap-2 text-[13px]">
                <input type="radio" name={ids + "auth"} className="mt-1 accent-primary" checked={form.auth === mode}
                  onChange={() => { setError(""); setForm((f) => f && { ...f, auth: mode, allowClaim: mode === "none" ? false : f.allowClaim }); }} />
                <span><span className="font-medium">{t("localApi.authMode." + mode)}</span>
                  <span className="block text-xs leading-relaxed text-muted-foreground">{t("localApi.authHint." + mode)}</span></span>
              </label>)}
              {form.auth === "none" && <p role="alert" className="flex items-start gap-2 rounded-lg border border-destructive/30 bg-destructive/5 px-3 py-2 text-xs leading-relaxed text-destructive">
                <TriangleAlert className="mt-px size-4 shrink-0" />{t("localApi.openWarning")}</p>}
            </div>

            {/* 打破只读要用户自己打开：只认访问密钥本身，不验证时置灰 */}
            <div className="flex items-center justify-between gap-3 border-t pt-4">
              <div><Label htmlFor={ids + "claim"} className={cn(!needsToken && "text-muted-foreground")}>{t("localApi.allowClaim")}</Label>
                <p data-local-api-claim-hint className="mt-1 text-xs leading-relaxed text-muted-foreground">{t(needsToken ? "localApi.allowClaimHint" : "localApi.allowClaimOff")}</p></div>
              <Switch id={ids + "claim"} checked={form.allowClaim} disabled={!needsToken} onCheckedChange={(on) => set("allowClaim", on)} />
            </div>

            <div className="space-y-1.5 border-t pt-4">
              <Label htmlFor={ids + "key"}>{t("localApi.key")}</Label>
              <div className="flex items-center gap-1.5">
                <Input id={ids + "key"} type={showKey ? "text" : "password"} value={form.key} spellCheck={false} autoComplete="off" required
                  className="min-w-0 flex-1 font-mono text-[12px]" onChange={(e) => set("key", e.target.value)} />
                <Button type="button" variant="outline" size="icon-sm" aria-label={t(showKey ? "localApi.hideKey" : "localApi.showKey")} title={t(showKey ? "localApi.hideKey" : "localApi.showKey")} onClick={() => setShowKey(!showKey)}>{showKey ? <EyeOff /> : <Eye />}</Button>
                <Button type="button" variant="outline" size="icon-sm" aria-label={t("localApi.copyKey")} title={t("localApi.copyKey")} onClick={() => void copy(key)}><Copy /></Button>
                <Button type="button" variant="outline" size="sm" onClick={() => void regenerate()}><RefreshCw />{t("localApi.newKey")}</Button>
              </div>
              <p className="text-xs leading-relaxed text-muted-foreground">{t("localApi.keyHint")}</p>
            </div>
          </fieldset>

          <section className="grid min-w-0 gap-2 border-t pt-4">
            <h3 className="text-sm font-medium">{t("localApi.usage")}</h3>
            <div className="space-y-1.5">
              <Label htmlFor={ids + "mailbox"}>{t("localApi.mailbox")}</Label>
              <Input id={ids + "mailbox"} list={ids + "mailboxes"} value={picked} spellCheck={false} autoComplete="off" placeholder="user@example.com" onChange={(e) => setPicked(e.target.value)} />
              <datalist id={ids + "mailboxes"}>{mailboxes.map((address) => <option key={address} value={address} />)}</datalist>
            </div>
            {needsToken && <div className="space-y-1">
              <span className="text-xs text-muted-foreground">{t("localApi.mailboxToken")}</span>
              <div className="flex items-center gap-1.5">
                <code data-local-api-token className="min-w-0 flex-1 break-all rounded-md border bg-muted/30 px-2 py-1.5 font-mono text-[11px] select-text">{token || "—"}</code>
                <Button type="button" variant="outline" size="icon-sm" disabled={!token} aria-label={t("localApi.copyToken")} title={t("localApi.copyToken")} onClick={() => void copy(token)}><Copy /></Button>
              </div>
              <p className="text-xs leading-relaxed text-muted-foreground">{t("localApi.tokenHint")}</p>
            </div>}
            <ul className="grid gap-1.5">{examples.map((example) => <li key={example.label} className="grid gap-1">
              <span className="text-xs text-muted-foreground">{example.label}</span>
              <div className="flex items-center gap-1.5">
                <code data-local-api-example className="min-w-0 flex-1 break-all rounded-md border bg-muted/30 px-2 py-1.5 font-mono text-[11px] select-text">{example.url}</code>
                <Button type="button" variant="outline" size="icon-sm" disabled={!example.ready} aria-label={example.copyLabel ?? t("localApi.copyUrl", { name: example.label })}
                  title={example.copyLabel ?? t("localApi.copyUrl", { name: example.label })} onClick={() => void copy(example.copied ?? example.url)}><Copy /></Button>
              </div>
              {example.hint && <p className="text-xs leading-relaxed text-muted-foreground">{example.hint}</p>}
            </li>)}</ul>
            <p className="text-xs leading-relaxed text-muted-foreground">{t(dirty ? "localApi.usageDirty" : "localApi.usageHint")}</p>
          </section>
        </div>
        <footer className="flex shrink-0 items-center justify-between gap-3 border-t bg-muted/30 px-5 py-2.5">
          <p role="alert" className="min-w-0 flex-1 text-xs text-destructive">{error}</p>
          <Button type="button" variant="outline" size="sm" disabled={busy} onClick={onClose}>{t("common.close")}</Button>
          <Button type="submit" size="sm" disabled={busy}>{t(busy ? "imap.saving" : "localApi.save")}</Button>
        </footer>
      </form>}
    </DialogContent>
  </Dialog>;
}
