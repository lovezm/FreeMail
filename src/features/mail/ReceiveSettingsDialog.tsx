import { useEffect, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { api } from "@/ipc";
import { errorMessage } from "@/lib/errors";
import { RECEIVE_SETTINGS_KEY } from "./useMailbox";

export function ReceiveSettingsDialog({ onClose, onReturnFocus }: { onClose(): void; onReturnFocus(): void }) {
  const { t } = useTranslation();
  const [concurrency, setConcurrency] = useState("");
  const [proxy, setProxy] = useState("");
  const [enabled, setEnabled] = useState(false);
  const [markRead, setMarkRead] = useState(true);
  const qc = useQueryClient();
  const [loaded, setLoaded] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    let live = true;
    setError("");
    api.receiveSettings().then((s) => {
      if (!live) return;
      setConcurrency(String(s.concurrency)); setEnabled(s.proxyUrl !== null);
      setProxy(s.proxyUrl ?? ""); setMarkRead(s.markReadOnOpen); setLoaded(true);
    }).catch((e: unknown) => { if (live) setError(errorMessage(e)); });
    return () => { live = false; };
  }, [attempt]);
  async function save() {
    if (!loaded || busy) return;
    const n = Number(concurrency);
    if (!Number.isInteger(n) || n < 1 || n > 128) { setError(t("mail.badThreads")); return; }
    if (enabled) {
      try {
        const u = new URL(proxy.trim());
        if (!["http:", "socks5:", "socks5h:"].includes(u.protocol) || !u.hostname || u.port === "0" ||
            (!!u.username !== !!u.password) || (u.pathname && u.pathname !== "/") || u.search || u.hash) throw new Error();
      } catch { setError(t("mail.badProxy")); return; }
    }
    setBusy(true); setError("");
    try {
      await api.receiveSettingsSave({ concurrency: n, proxyUrl: enabled ? proxy.trim() : null, markReadOnOpen: markRead });
      void qc.invalidateQueries({ queryKey: RECEIVE_SETTINGS_KEY });
      onClose();
    }
    catch { setError(t("mail.saveFailed")); setBusy(false); }
  }
  return <Dialog open onOpenChange={(open) => { if (!open && !busy) onClose(); }}>
    <DialogContent onCloseAutoFocus={(e) => { e.preventDefault(); onReturnFocus(); }}>
      <DialogHeader><DialogTitle>{t("mail.settings")}</DialogTitle><DialogDescription>{t("mail.settingsHint")}</DialogDescription></DialogHeader>
      <form className="grid gap-5" onSubmit={(e) => { e.preventDefault(); void save(); }}>
        <fieldset disabled={!loaded || busy} className="grid min-w-0 gap-4">
          <div className="space-y-1.5">
            <Label htmlFor="receive-threads">{t("mail.threads")}</Label>
            <Input id="receive-threads" type="number" min="1" max="128" required step="1" value={concurrency} onChange={(e) => setConcurrency(e.target.value)} />
            <p className="text-xs text-muted-foreground">{t("mail.threadsHint")}</p>
          </div>
          <div className="flex items-center justify-between gap-3 border-t pt-4">
            <div><Label htmlFor="receive-proxy">{t("mail.useProxy")}</Label>
            <p className="mt-1 text-xs text-muted-foreground">{t("mail.proxyDirect")}</p></div>
            <Switch id="receive-proxy" checked={enabled} onCheckedChange={setEnabled} />
          </div>
          {enabled && <div className="space-y-1.5">
            <Label htmlFor="receive-proxy-url">{t("mail.proxyUrl")}</Label>
            <Input id="receive-proxy-url" type="password" autoComplete="off" spellCheck={false} required
              value={proxy} onChange={(e) => setProxy(e.target.value)} placeholder="socks5://127.0.0.1:1080" />
            <p className="text-xs leading-relaxed text-muted-foreground">{t("mail.proxyHint")}</p>
          </div>}
          <div className="flex items-center justify-between gap-3 border-t pt-4">
            <div><Label htmlFor="mark-read-on-open">{t("mail.markReadOnOpen")}</Label>
            <p className="mt-1 text-xs leading-relaxed text-muted-foreground">{t("mail.markReadOnOpenHint")}</p></div>
            <Switch id="mark-read-on-open" checked={markRead} onCheckedChange={setMarkRead} />
          </div>
        </fieldset>
        {error && <p role="alert" className="text-xs text-destructive">{error} {!loaded && <button type="button" className="underline" onClick={() => setAttempt(attempt + 1)}>{t("common.retry")}</button>}</p>}
        <DialogFooter><Button type="button" variant="outline" disabled={busy} onClick={onClose}>{t("common.cancel")}</Button>
          <Button type="submit" disabled={!loaded || busy}>{t("common.save")}</Button></DialogFooter>
      </form>
    </DialogContent>
  </Dialog>;
}
