import { useEffect, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { useAccounts } from "@/hooks/useAccounts";
import { useReturnFocus } from "@/hooks/useReturnFocus";
import { api, type ReceiveSettings } from "@/ipc";
import { autoSlowed } from "@/lib/account";
import { errorMessage } from "@/lib/errors";
import { PROXIES_KEY } from "@/features/proxy/proxy";
import { useUi } from "@/stores/ui";
import { RECEIVE_SETTINGS_KEY } from "./useMailbox";

export function ReceiveSettingsDialog({ onClose, onReturnFocus }: { onClose(): void; onReturnFocus(): void }) {
  const { t } = useTranslation();
  // 关掉以后焦点回到打开前的位置；那里已经不在了，再回到 onReturnFocus 指定的按钮
  const returnFocus = useReturnFocus(true, onReturnFocus);
  const [concurrency, setConcurrency] = useState("");
  const [proxy, setProxy] = useState("");
  // 没有单独设置的邮箱走哪条路：直连、下面填的固定代理、从代理池分配
  const [route, setRoute] = useState<"direct" | "url" | "pool">("direct");
  const enabled = route === "url";
  const [markRead, setMarkRead] = useState(true);
  // 自动收取那几项整个放在一起，保存时原样带回去
  const [auto, setAuto] = useState<Pick<ReceiveSettings, "autoReceive" | "notifyNewMail" | "notifyShowCode" | "keepInTray">>(
    { autoReceive: true, notifyNewMail: true, notifyShowCode: true, keepInTray: false });
  const [every, setEvery] = useState("5");
  const [historyDays, setHistoryDays] = useState(365);
  // 开着自动收取的邮箱都算上；凭据失效、被放慢的另外说一句，它们确实开着
  const accounts = useAccounts().data;
  const watched = accounts?.filter((a) => a.autoReceive).length ?? 0;
  const slowed = accounts?.filter(autoSlowed).length ?? 0;
  const qc = useQueryClient();
  const [loaded, setLoaded] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [attempt, setAttempt] = useState(0);
  // 库里原来存的固定代理：选了代理池时，框里没填对就还用它
  const [savedProxy, setSavedProxy] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    setError("");
    api.receiveSettings().then((s) => {
      if (!live) return;
      setConcurrency(String(s.concurrency)); setRoute(s.proxyPool ? "pool" : s.proxyUrl !== null ? "url" : "direct");
      setProxy(s.proxyUrl ?? ""); setSavedProxy(s.proxyUrl); setMarkRead(s.markReadOnOpen);
      setAuto({ autoReceive: s.autoReceive, notifyNewMail: s.notifyNewMail, notifyShowCode: s.notifyShowCode, keepInTray: s.keepInTray });
      setEvery(String(s.autoIntervalMinutes)); setHistoryDays(s.historyDays); setLoaded(true);
    }).catch((e: unknown) => { if (live) setError(errorMessage(e)); });
    return () => { live = false; };
  }, [attempt]);
  async function save() {
    if (!loaded || busy) return;
    const n = Number(concurrency);
    if (!Number.isInteger(n) || n < 1 || n > 128) { setError(t("mail.badThreads")); return; }
    const minutes = Number(every);
    if (!Number.isInteger(minutes) || minutes < 1 || minutes > 1440) { setError(t("mail.auto.badInterval")); return; }
    if (enabled && !proxyLooksValid(proxy)) { setError(t("mail.badProxy")); return; }
    setBusy(true); setError("");
    try {
      // 选了代理池时固定代理留着不删，改回"固定代理"还在。框是藏起来的，
      // 里面没填对就留原来存的那个，免得因为看不见的内容存不上
      const kept = route === "pool" ? (proxyLooksValid(proxy) ? proxy.trim() : savedProxy) : null;
      await api.receiveSettingsSave({ concurrency: n, proxyUrl: enabled ? proxy.trim() : kept, proxyPool: route === "pool", markReadOnOpen: markRead, ...auto, autoIntervalMinutes: minutes, historyDays });
      void qc.invalidateQueries({ queryKey: RECEIVE_SETTINGS_KEY });
      // 默认走不走代理池变了，各代理"在用"的数字跟着变
      void qc.invalidateQueries({ queryKey: PROXIES_KEY });
      onClose();
    }
    catch { setError(t("mail.saveFailed")); setBusy(false); }
  }
  return <Dialog open onOpenChange={(open) => { if (!open && !busy) onClose(); }}>
    <DialogContent className="flex max-h-[calc(100vh-3rem)] flex-col" onCloseAutoFocus={returnFocus}>
      <DialogHeader><DialogTitle>{t("mail.settings")}</DialogTitle><DialogDescription>{t("mail.settingsHint")}</DialogDescription></DialogHeader>
      <form className="flex min-h-0 flex-col gap-5" onSubmit={(e) => { e.preventDefault(); void save(); }}>
        <div className="scroll-thin -mr-2 min-h-0 overflow-y-auto pr-2">
        <fieldset disabled={!loaded || busy} className="grid min-w-0 gap-4">
          <div className="space-y-1.5">
            <Label htmlFor="receive-threads">{t("mail.threads")}</Label>
            <Input id="receive-threads" type="number" min="1" max="128" required step="1" value={concurrency} onChange={(e) => setConcurrency(e.target.value)} />
            <p className="text-xs text-muted-foreground">{t("mail.threadsHint")}</p>
          </div>
          <div className="space-y-1.5">
            <Label htmlFor="receive-history">{t("mail.history")}</Label>
            <select id="receive-history" value={historyDays} onChange={(e) => setHistoryDays(Number(e.target.value))}
              className="h-9 w-full rounded-md border bg-background px-2 text-sm outline-none focus-visible:ring-2 focus-visible:ring-ring/50">
              {(HISTORY_CHOICES.includes(historyDays) ? HISTORY_CHOICES : [...HISTORY_CHOICES, historyDays]).map((days) =>
                <option key={days} value={days}>{HISTORY_CHOICES.includes(days) ? t(`mail.historyChoice.${days}`) : t("mail.historyDays", { count: days })}</option>)}
            </select>
            <p className="text-xs leading-relaxed text-muted-foreground">{t("mail.historyHint")}</p>
          </div>
          <div role="radiogroup" aria-label={t("mail.proxyDefault")} className="grid gap-2 border-t pt-4">
            <div className="flex items-start justify-between gap-3">
              <div><span className="text-sm font-medium">{t("mail.proxyDefault")}</span>
              <p className="mt-1 text-xs leading-relaxed text-muted-foreground">{t("mail.proxyDefaultHint")}</p></div>
              <Button type="button" variant="outline" size="sm" className="shrink-0" onClick={() => useUi.getState().openProxyPool()}>{t("proxy.manage")}</Button>
            </div>
            {(["direct", "url", "pool"] as const).map((choice) => <label key={choice} className="flex cursor-pointer items-start gap-2 text-[13px]">
              <input type="radio" name="receive-proxy" value={choice} className="mt-1 accent-primary" checked={route === choice} onChange={() => setRoute(choice)} />
              <span><span className="font-medium">{t("mail.proxyChoice." + choice)}</span>
                <span className="block text-xs leading-relaxed text-muted-foreground">{t("mail.proxyChoiceHint." + choice)}</span></span>
            </label>)}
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
          <div className="flex items-center justify-between gap-3 border-t pt-4">
            <div><Label htmlFor="auto-receive">{t("mail.auto.enable")}</Label>
            <p className="mt-1 text-xs leading-relaxed text-muted-foreground">{t("mail.auto.enableHint")} <span data-auto-count>{t(watched ? "mail.auto.watched" : "mail.auto.watchedNone", { count: watched })}</span>{slowed > 0 && <> <span data-auto-slowed-count>{t("mail.auto.slowedCount", { count: slowed })}</span></>}</p></div>
            <Switch id="auto-receive" checked={auto.autoReceive} onCheckedChange={(on) => setAuto({ ...auto, autoReceive: on })} />
          </div>
          {auto.autoReceive && <div className="space-y-1.5">
            <Label htmlFor="auto-interval">{t("mail.auto.interval")}</Label>
            <Input id="auto-interval" type="number" min="1" max="1440" required step="1" value={every} onChange={(e) => setEvery(e.target.value)} />
            <p className="text-xs text-muted-foreground">{t("mail.auto.intervalHint")}</p>
          </div>}
          <div className="flex items-center justify-between gap-3">
            <div><Label htmlFor="notify-new-mail">{t("mail.auto.notify")}</Label>
            <p className="mt-1 text-xs leading-relaxed text-muted-foreground">{t("mail.auto.notifyHint")}</p></div>
            <Switch id="notify-new-mail" checked={auto.notifyNewMail} onCheckedChange={(on) => setAuto({ ...auto, notifyNewMail: on })} />
          </div>
          {auto.notifyNewMail && <div className="flex items-center justify-between gap-3">
            <div><Label htmlFor="notify-show-code">{t("mail.auto.showCode")}</Label>
            <p className="mt-1 text-xs leading-relaxed text-muted-foreground">{t("mail.auto.showCodeHint")}</p></div>
            <Switch id="notify-show-code" checked={auto.notifyShowCode} onCheckedChange={(on) => setAuto({ ...auto, notifyShowCode: on })} />
          </div>}
          <div className="flex items-center justify-between gap-3">
            <div><Label htmlFor="keep-in-tray">{t("mail.auto.tray")}</Label>
            <p className="mt-1 text-xs leading-relaxed text-muted-foreground">{t("mail.auto.trayHint")}</p></div>
            <Switch id="keep-in-tray" checked={auto.keepInTray} onCheckedChange={(on) => setAuto({ ...auto, keepInTray: on })} />
          </div>
        </fieldset>
        </div>
        {error && <p role="alert" className="text-xs text-destructive">{error} {!loaded && <button type="button" className="underline" onClick={() => setAttempt(attempt + 1)}>{t("common.retry")}</button>}</p>}
        <DialogFooter><Button type="button" variant="outline" disabled={busy} onClick={onClose}>{t("common.cancel")}</Button>
          <Button type="submit" disabled={!loaded || busy}>{t("common.save")}</Button></DialogFooter>
      </form>
    </DialogContent>
  </Dialog>;
}

/** 只收最近多少天的几个选项，0 是不限 */
const HISTORY_CHOICES = [30, 90, 180, 365, 730, 0];

/** 和核心库的核对大致一样：http、socks5、socks5h，有主机，用户名和密码要么都有要么都没有。 */
function proxyLooksValid(raw: string): boolean {
  try {
    const u = new URL(raw.trim());
    return ["http:", "socks5:", "socks5h:"].includes(u.protocol) && !!u.hostname && u.port !== "0" &&
      !!u.username === !!u.password && (!u.pathname || u.pathname === "/") && !u.search && !u.hash;
  } catch { return false; }
}
