import { useEffect, useId, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Check, CircleAlert, LoaderCircle, Network, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { Textarea } from "@/components/ui/textarea";
import { useReturnFocus } from "@/hooks/useReturnFocus";
import { api } from "@/ipc";
import type { ProxyEntry, ProxyImportReport, ProxyScheme, ProxyTestReport } from "@/ipc";
import { errorMessage, showError } from "@/lib/errors";
import { cn } from "@/lib/utils";
import { useUi } from "@/stores/ui";
import { PROXIES_KEY, proxyLabel, useProxies } from "./proxy";

/** 同时测试的代理数 */
const TEST_CONCURRENCY = 8;

/** 代理池：批量添加、测试、删除代理，决定哪些参与自动分配。 */
export function ProxyPoolDialog() {
  const open = useUi((s) => s.proxyPoolOpen);
  return open ? <Pool /> : null;
}

function Pool() {
  const { t } = useTranslation();
  const ids = useId();
  const qc = useQueryClient();
  const close = useUi((s) => s.closeProxyPool);
  // 关掉以后焦点回到打开前的位置（「更多」菜单、命令面板、收发设置里的按钮）
  const returnFocus = useReturnFocus(true);
  const query = useProxies();
  const list = query.data ?? [];

  const [text, setText] = useState("");
  const [scheme, setScheme] = useState<ProxyScheme>("socks5");
  const [inPool, setInPool] = useState(true);
  const [adding, setAdding] = useState(false);
  const [report, setReport] = useState<ProxyImportReport | null>(null);
  const [error, setError] = useState("");
  const [selected, setSelected] = useState<ReadonlySet<number>>(new Set());
  // 删除和重新分配都要再点一次确认
  const [confirming, setConfirming] = useState<"remove" | "reassign" | null>(null);
  const [working, setWorking] = useState(false);
  // 测试结果只留在这个窗口里：null 是正在测
  const [tests, setTests] = useState<ReadonlyMap<number, ProxyTestReport | null>>(new Map());

  // 关掉窗口后还没开始的测试不再发出去
  const alive = useRef(true);
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);
  // 改备注和改开关按先后一个个存，后发的不会被先发的盖掉
  const saving = useRef<Promise<unknown>>(Promise.resolve());

  const refresh = () => qc.invalidateQueries({ queryKey: PROXIES_KEY });
  const chosen = list.filter((proxy) => selected.has(proxy.id));
  const testing = [...tests.values()].some((result) => result === null);
  const failed = list.filter((proxy) => tests.get(proxy.id)?.ok === false);

  async function add() {
    if (adding || !text.trim()) return;
    setAdding(true); setError(""); setReport(null);
    try {
      const result = await api.proxyImport(text, scheme, inPool);
      setReport(result);
      // 只把看不懂的行留在框里，方便改了再加
      const bad = new Set(result.invalidLines);
      setText(text.split(/\r?\n/).filter((_, index) => bad.has(index + 1)).join("\n"));
      await refresh();
    } catch (e) { setError(errorMessage(e)); }
    finally { setAdding(false); }
  }

  async function test(targets: ProxyEntry[]) {
    if (!targets.length) return;
    setTests((current) => { const next = new Map(current); targets.forEach((proxy) => next.set(proxy.id, null)); return next; });
    const queue = [...targets];
    const worker = async () => {
      for (let proxy = queue.shift(); proxy && alive.current; proxy = queue.shift()) {
        const id = proxy.id;
        const result = await api.proxyTest(id).catch((e: unknown): ProxyTestReport => ({ ok: false, millis: 0, error: errorMessage(e) }));
        setTests((current) => new Map(current).set(id, result));
      }
    };
    await Promise.all(Array.from({ length: Math.min(TEST_CONCURRENCY, targets.length) }, worker));
  }

  function update(proxy: ProxyEntry, note: string | null, pool: boolean) {
    saving.current = saving.current.then(async () => {
      try { await api.proxyUpdate(proxy.id, note, pool); await refresh(); }
      catch (e) { showError(e, t("proxy.pool.updateFailed")); }
    });
  }

  async function remove(targets: ProxyEntry[]) {
    if (working || !targets.length) return;
    setWorking(true); setError("");
    try {
      const count = await api.proxyRemove(targets.map((proxy) => proxy.id));
      toast.success(t("proxy.pool.removed", { count }));
      setSelected(new Set()); setConfirming(null);
      await refresh();
    } catch (e) { setError(errorMessage(e)); setConfirming(null); }
    finally { setWorking(false); }
  }

  async function reassign() {
    if (working) return;
    setWorking(true); setError("");
    try {
      await api.proxyPoolReset();
      toast.success(t("proxy.pool.reassigned"));
      setConfirming(null);
      await refresh();
    } catch (e) { setError(errorMessage(e)); setConfirming(null); }
    finally { setWorking(false); }
  }

  const toggle = (id: number) => { setConfirming(null); setSelected((current) => { const next = new Set(current); if (!next.delete(id)) next.add(id); return next; }); };
  const allSelected = list.length > 0 && chosen.length === list.length;

  return <Dialog open onOpenChange={(open) => { if (!open && !adding && !working) close(); }}>
    <DialogContent showCloseButton={false} data-proxy-pool className="flex max-h-[min(92dvh,780px)] flex-col gap-0 overflow-hidden p-0 sm:max-w-[720px]"
      onCloseAutoFocus={returnFocus}>
      <header className="flex shrink-0 items-start gap-3 border-b px-5 py-4">
        <div className="grid size-9 shrink-0 place-items-center rounded-lg border border-primary/20 bg-primary/8 text-primary"><Network className="size-[18px]" /></div>
        <div className="min-w-0 flex-1">
          <DialogTitle className="text-[16px] font-semibold leading-5">{t("proxy.pool.title")}</DialogTitle>
          <DialogDescription className="mt-1 text-xs leading-snug">{t("proxy.pool.intro")}</DialogDescription>
        </div>
        <Button variant="ghost" size="icon-sm" aria-label={t("common.close")} onClick={close}><X /></Button>
      </header>

      <div className="scroll-thin grid min-h-0 flex-1 content-start gap-4 overflow-y-auto px-5 py-4">
        <form className="grid gap-2" onSubmit={(e) => { e.preventDefault(); void add(); }}>
          <Label htmlFor={ids + "text"}>{t("proxy.pool.add")}</Label>
          <Textarea id={ids + "text"} value={text} disabled={adding} spellCheck={false} autoComplete="off" rows={4}
            className="max-h-40 min-h-20 font-mono text-[12px] md:text-[12px]" placeholder={t("proxy.pool.placeholder")}
            onChange={(e) => { setText(e.target.value); setError(""); }} />
          <p className="text-xs leading-relaxed text-muted-foreground">{t("proxy.pool.formats")}</p>
          <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
            <label className="flex items-center gap-1.5 text-xs text-muted-foreground">{t("proxy.pool.scheme")}
              <select value={scheme} disabled={adding} onChange={(e) => setScheme(e.target.value as ProxyScheme)}
                className="h-7 rounded-md border bg-background px-1.5 text-xs text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring/50">
                <option value="socks5">SOCKS5</option><option value="http">HTTP</option>
              </select></label>
            <label className="flex items-center gap-1.5 text-xs text-muted-foreground"><Switch size="sm" checked={inPool} disabled={adding} onCheckedChange={setInPool} />{t("proxy.pool.joinPool")}</label>
            <Button type="submit" size="sm" className="ml-auto" disabled={adding || !text.trim()}>{t(adding ? "proxy.pool.adding" : "proxy.pool.addButton")}</Button>
          </div>
          {report && <p role="status" data-proxy-report className="text-xs leading-relaxed">
            {t("proxy.pool.added", { count: report.added })}
            {report.duplicates > 0 && t("proxy.pool.duplicates", { count: report.duplicates })}
            {report.invalidLines.length > 0 && <span className="text-destructive">{t("proxy.pool.invalidLines", { count: report.invalidLines.length })}</span>}
          </p>}
        </form>

        <section className="grid min-w-0 gap-2 border-t pt-4">
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="mr-auto text-sm font-medium">{t("proxy.pool.listTitle", { count: list.length })}</h3>
            {confirming === "remove" ? <>
              <span className="text-xs text-destructive">{t("proxy.pool.confirmRemove", { count: chosen.length })}</span>
              <Button type="button" variant="destructive" size="sm" disabled={working} onClick={() => void remove(chosen)}>{t("proxy.pool.removeConfirm")}</Button>
              <Button type="button" variant="outline" size="sm" disabled={working} onClick={() => setConfirming(null)}>{t("common.cancel")}</Button>
            </> : confirming === "reassign" ? <>
              <span className="text-xs text-destructive">{t("proxy.pool.confirmReassign")}</span>
              <Button type="button" variant="destructive" size="sm" disabled={working} data-proxy-reassign-confirm onClick={() => void reassign()}>{t("proxy.pool.reassign")}</Button>
              <Button type="button" variant="outline" size="sm" disabled={working} onClick={() => setConfirming(null)}>{t("common.cancel")}</Button>
            </> : <>
              {failed.length > 0 && !testing && <Button type="button" variant="outline" size="sm" data-proxy-select-failed
                onClick={() => setSelected(new Set(failed.map((proxy) => proxy.id)))}>{t("proxy.pool.selectFailed", { count: failed.length })}</Button>}
              <Button type="button" variant="outline" size="sm" disabled={!list.length || testing} onClick={() => void test(chosen.length ? chosen : list)}>
                {t(chosen.length ? "proxy.pool.testSelected" : "proxy.pool.testAll")}</Button>
              <Button type="button" variant="outline" size="sm" disabled={!list.length || working} title={t("proxy.pool.reassignHint")} onClick={() => setConfirming("reassign")}>{t("proxy.pool.reassign")}</Button>
              <Button type="button" variant="outline" size="sm" disabled={!chosen.length || working} onClick={() => setConfirming("remove")}>{t("proxy.pool.remove", { count: chosen.length })}</Button>
            </>}
          </div>

          {query.isError ? <p role="alert" className="py-4 text-xs text-destructive">{errorMessage(query.error)} <button type="button" className="underline" onClick={() => void query.refetch()}>{t("common.retry")}</button></p>
          : query.isLoading ? <p role="status" className="py-4 text-xs text-muted-foreground">{t("proxy.loading")}</p>
          : !list.length ? <p data-proxy-empty className="rounded-lg border border-dashed px-3 py-6 text-center text-xs leading-relaxed text-muted-foreground">{t("proxy.pool.empty")}</p>
          : <table className="w-full table-fixed border-separate border-spacing-0 text-[12px]">
            <thead className="text-left text-[11px] text-muted-foreground">
              <tr>
                <th className="w-7 pb-1.5 font-normal"><input type="checkbox" className="accent-primary" aria-label={t("proxy.pool.selectAll")} checked={allSelected}
                  onChange={() => { setConfirming(null); setSelected(allSelected ? new Set() : new Set(list.map((proxy) => proxy.id))); }} /></th>
                <th className="pb-1.5 font-normal">{t("proxy.pool.colAddress")}</th>
                <th className="w-[21%] pb-1.5 font-normal">{t("proxy.pool.colNote")}</th>
                <th className="w-[72px] pb-1.5 font-normal" title={t("proxy.pool.colPoolHint")}>{t("proxy.pool.colPool")}</th>
                <th className="w-[84px] pb-1.5 font-normal">{t("proxy.pool.colUsed")}</th>
                <th className="w-[112px] pb-1.5 font-normal">{t("proxy.pool.colTest")}</th>
              </tr>
            </thead>
            <tbody>{list.map((proxy) => <Row key={proxy.id} proxy={proxy} checked={selected.has(proxy.id)} result={tests.get(proxy.id)}
              onToggle={() => toggle(proxy.id)} onTest={() => void test([proxy])} onUpdate={(note, pool) => update(proxy, note, pool)} />)}</tbody>
          </table>}
        </section>
      </div>

      <footer className="flex shrink-0 items-center justify-between gap-3 border-t bg-muted/30 px-5 py-2.5">
        <p role="alert" className="min-w-0 flex-1 text-xs text-destructive select-text">{error}</p>
        <Button type="button" variant="outline" size="sm" onClick={close}>{t("common.close")}</Button>
      </footer>
    </DialogContent>
  </Dialog>;
}

function Row({ proxy, checked, result, onToggle, onTest, onUpdate }: {
  proxy: ProxyEntry; checked: boolean; result: ProxyTestReport | null | undefined;
  onToggle(): void; onTest(): void; onUpdate(note: string | null, inPool: boolean): void;
}) {
  const { t } = useTranslation();
  const label = proxyLabel(proxy);
  const [note, setNote] = useState(proxy.note ?? "");
  const saveNote = () => { const next = note.trim() || null; if (next !== proxy.note) onUpdate(next, proxy.inPool); };
  return <tr data-proxy-row={proxy.id} className="align-middle [&>td]:border-t [&>td]:py-1.5">
    <td><input type="checkbox" className="accent-primary" aria-label={t("proxy.pool.select", { name: label })} checked={checked} onChange={onToggle} /></td>
    <td className="truncate pr-2 font-mono select-text" title={label}>{label}</td>
    <td className="pr-2"><Input value={note} maxLength={64} aria-label={t("proxy.pool.noteOf", { name: label })} placeholder={t("proxy.pool.notePlaceholder")}
      className="h-7 px-2 text-[12px] md:text-[12px]" onChange={(e) => setNote(e.target.value)} onBlur={saveNote}
      onKeyDown={(e) => { if (e.key === "Enter") e.currentTarget.blur(); }} /></td>
    <td><Switch size="sm" aria-label={t("proxy.pool.poolOf", { name: label })} checked={proxy.inPool} onCheckedChange={(on) => onUpdate(note.trim() || null, on)} /></td>
    <td data-proxy-used className="text-muted-foreground tabular-nums">{proxy.accounts || proxy.groups
      ? t(proxy.groups ? "proxy.pool.usedWithGroups" : "proxy.pool.used", { accounts: proxy.accounts, groups: proxy.groups }) : t("proxy.pool.unused")}</td>
    <td data-proxy-test={result === undefined ? "none" : result === null ? "running" : result.ok ? "ok" : "failed"}>
      {result === undefined ? <Button type="button" variant="ghost" size="xs" onClick={onTest}>{t("proxy.pool.test")}</Button>
      : result === null ? <span className="flex items-center gap-1 text-muted-foreground"><LoaderCircle className="size-3 animate-spin" />{t("proxy.pool.testing")}</span>
      : <button type="button" onClick={onTest} title={result.error ?? t("proxy.pool.retest")}
          className={cn("flex max-w-full items-center gap-1 text-left", result.ok ? "text-emerald-600 dark:text-emerald-400" : "text-destructive")}>
          {result.ok ? <Check className="size-3 shrink-0" /> : <CircleAlert className="size-3 shrink-0" />}
          <span className="truncate">{result.ok ? t("proxy.pool.testOk", { millis: result.millis }) : t("proxy.pool.testFailed")}</span>
        </button>}
    </td>
  </tr>;
}
