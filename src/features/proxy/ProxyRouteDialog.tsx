import { useId, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { api } from "@/ipc";
import type { ProxyRoute } from "@/ipc";
import { errorMessage } from "@/lib/errors";
import { useUi, type ProxyRouteTarget } from "@/stores/ui";
import { PROXIES_KEY, proxyLabel, sameRoute, useProxies } from "./proxy";

const MODES = ["inherit", "direct", "pool", "fixed"] as const;
type Mode = (typeof MODES)[number];

/** 给一批邮箱或一个分组选联网走哪条路。 */
export function ProxyRouteDialog() {
  const target = useUi((s) => s.proxyRoute);
  return target ? <Editor target={target} /> : null;
}

function Editor({ target }: { target: ProxyRouteTarget }) {
  const { t } = useTranslation();
  const name = useId();
  const qc = useQueryClient();
  const close = useUi((s) => s.closeProxyRoute);
  const proxies = useProxies();
  const routes = target.kind === "group" ? [target.group.proxy] : target.accounts.map((account) => account.proxy);
  // 选中的邮箱设置不一样时不预选，要用户自己挑一个
  const current = routes.every((route) => sameRoute(route, routes[0])) ? routes[0] : null;
  const [mode, setMode] = useState<Mode | null>(current?.mode ?? null);
  const [picked, setPicked] = useState<number | null>(current?.mode === "fixed" ? current.proxyId : null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const pending = useRef(false);

  const list = proxies.data ?? [];
  const poolSize = list.filter((proxy) => proxy.inPool).length;
  const chosen: ProxyRoute | null = mode === null ? null
    : mode === "fixed" ? (picked !== null && list.some((proxy) => proxy.id === picked) ? { mode, proxyId: picked } : null)
    : { mode };
  const canSave = chosen !== null && !(current && sameRoute(chosen, current));
  const scope = target.kind;

  async function submit() {
    if (pending.current || !chosen || !canSave) return;
    pending.current = true;
    setBusy(true);
    setError("");
    try {
      if (target.kind === "group") {
        await api.groupSetProxy(target.group.id, chosen);
        toast.success(t("proxy.route.savedGroup", { name: target.group.name }));
      } else {
        const count = await api.accountSetProxy(target.accounts.map((account) => account.id), chosen);
        toast.success(t("proxy.route.saved", { count }));
      }
      // 各代理"在用"的数字跟着变了
      void qc.invalidateQueries({ queryKey: PROXIES_KEY });
      close();
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      pending.current = false;
      setBusy(false);
    }
  }

  return <Dialog open onOpenChange={(open) => { if (!open && !pending.current) close(); }}>
    <DialogContent showCloseButton={false} className="sm:max-w-[440px]" data-proxy-route={scope}>
      <form className="grid gap-4" onSubmit={(e) => { e.preventDefault(); void submit(); }}>
        <DialogHeader>
          <DialogTitle>{t("proxy.route.title")}</DialogTitle>
          <DialogDescription>{target.kind === "group" ? t("proxy.route.groupHint", { name: target.group.name })
            : t(target.accounts.length === 1 ? "proxy.route.accountHint" : "proxy.route.accountsHint", { count: target.accounts.length })}</DialogDescription>
        </DialogHeader>
        {target.kind === "accounts" && <div className="rounded-md border-l-2 border-primary/45 bg-muted/50 px-3 py-2 text-[12px] text-muted-foreground">
          {target.accounts.slice(0, 3).map((account) => <div key={account.id} className="break-all font-mono">{account.email}</div>)}
          {target.accounts.length > 3 && <span>{t("notes.more", { count: target.accounts.length })}</span>}
        </div>}
        <fieldset disabled={busy} role="radiogroup" aria-label={t("proxy.route.title")} className="grid min-w-0 gap-2.5">
          {MODES.map((item) => <label key={item} className="flex cursor-pointer items-start gap-2 text-[13px]">
            <input type="radio" name={name} value={item} className="mt-1 accent-primary" checked={mode === item}
              onChange={() => { setMode(item); setError(""); }} />
            <span className="min-w-0 flex-1"><span className="font-medium">{t(`proxy.mode.${item === "inherit" ? scope + "Inherit" : item}`)}</span>
              <span className="block text-xs leading-relaxed text-muted-foreground">
                {item === "pool" ? t(poolSize ? "proxy.modeHint.pool" : "proxy.modeHint.poolEmpty", { count: poolSize })
                  : t(`proxy.modeHint.${item === "inherit" ? scope + "Inherit" : item}`)}</span>
              {item === "fixed" && mode === "fixed" && (list.length
                ? <select aria-label={t("proxy.route.pick")} required value={picked ?? ""} onChange={(e) => { setPicked(Number(e.target.value) || null); setError(""); }}
                    className="mt-1.5 h-8 w-full min-w-0 rounded-md border bg-background px-2 font-mono text-[12px] outline-none focus-visible:ring-2 focus-visible:ring-ring/50">
                    <option value="" disabled>{t("proxy.route.pick")}</option>
                    {list.map((proxy) => <option key={proxy.id} value={proxy.id}>{proxyLabel(proxy)}{proxy.note ? `  ${proxy.note}` : ""}</option>)}
                  </select>
                : <span className="mt-1 block text-xs text-destructive">{proxies.isError ? errorMessage(proxies.error)
                    : t(proxies.isLoading ? "proxy.loading" : "proxy.route.noProxies")}</span>)}
            </span>
          </label>)}
        </fieldset>
        {error && <p role="alert" className="text-xs text-destructive select-text">{error}</p>}
        <DialogFooter>
          <Button className="mr-auto" type="button" variant="ghost" disabled={busy} onClick={() => useUi.getState().openProxyPool()}>{t("proxy.manage")}</Button>
          <Button type="button" variant="outline" disabled={busy} onClick={close}>{t("common.cancel")}</Button>
          <Button type="submit" disabled={busy || !canSave}>{t("common.save")}</Button>
        </DialogFooter>
      </form>
    </DialogContent>
  </Dialog>;
}
