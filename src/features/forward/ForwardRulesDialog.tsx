import { useLayoutEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Pencil, Plus, Send, Trash2, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Switch } from "@/components/ui/switch";
import { proxyLabel, useProxies } from "@/features/proxy/proxy";
import { useAccounts } from "@/hooks/useAccounts";
import { useGroups } from "@/hooks/useGroups";
import { useReturnFocus } from "@/hooks/useReturnFocus";
import { api } from "@/ipc";
import type { ForwardRule } from "@/ipc";
import { errorMessage } from "@/lib/errors";
import { cn } from "@/lib/utils";
import { FORWARD_KEY, MAX_FORWARD_RULES, conditionSummary, formatLabel, resultLine, scopeSummary, useForwardRules } from "./forward";
import { ForwardRuleEditor } from "./ForwardRuleEditor";

/** 新邮件转发规则：列表，以及在同一个窗口里切过去的编辑页。 */
export function ForwardRulesDialog({ onClose, onReturnFocus }: { onClose(): void; onReturnFocus(): void }) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const query = useForwardRules();
  const rules = query.data ?? [];
  // 关掉以后焦点回到打开前的位置；那里已经不在了，再回到 onReturnFocus 指定的按钮
  const returnFocus = useReturnFocus(true, onReturnFocus);
  // null 是列表；"new" 是新建；否则是在改哪一条
  const [editing, setEditing] = useState<ForwardRule | "new" | null>(null);
  // 删除要再点一次确认
  const [confirming, setConfirming] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const full = rules.length >= MAX_FORWARD_RULES;
  const listRef = useRef<HTMLUListElement>(null);
  const newButtonRef = useRef<HTMLButtonElement>(null);
  // 回到列表、删掉一条以后焦点放到哪：规则编号是那一行的编辑按钮，"new" 是新建按钮。
  // 列表和编辑页整块替换，原来有焦点的按钮已经不在了，不放的话焦点落在窗口上，键盘用户得从头按 Tab
  const returnTo = useRef<number | "new" | null>(null);

  const refresh = () => qc.invalidateQueries({ queryKey: FORWARD_KEY });

  useLayoutEffect(() => {
    const target = returnTo.current;
    if (editing || busy || target === null) return;
    returnTo.current = null;
    const row = typeof target === "number" ? listRef.current?.querySelector<HTMLButtonElement>(`[data-forward-rule="${target}"] [data-forward-edit]`) : null;
    (row ?? newButtonRef.current)?.focus();
  }, [editing, busy, rules]);

  /** 从编辑页回到列表，焦点回到刚才那一行（新建的回到新建按钮） */
  const backToList = () => {
    returnTo.current = editing === "new" || editing === null ? "new" : editing.id;
    setEditing(null);
  };

  async function toggle(rule: ForwardRule, on: boolean) {
    setError("");
    try { await api.forwardRuleSetEnabled(rule.id, on); await refresh(); }
    catch (e) { setError(errorMessage(e)); }
  }

  async function remove(rule: ForwardRule) {
    if (busy) return;
    setBusy(true); setError("");
    try {
      await api.forwardRuleRemove([rule.id]);
      toast.success(t("forward.removed", { name: rule.name }));
      // 焦点放到下一行（删的是最后一行就放到上一行），一条不剩时放到新建按钮
      const at = rules.findIndex((item) => item.id === rule.id);
      returnTo.current = (rules[at + 1] ?? rules[at - 1])?.id ?? "new";
      setConfirming(null);
      await refresh();
    } catch (e) { setError(errorMessage(e)); setConfirming(null); }
    finally { setBusy(false); }
  }

  return <Dialog open onOpenChange={(open) => { if (!open && !busy) onClose(); }}>
    <DialogContent showCloseButton={false} data-forward-dialog={editing ? "editor" : "list"}
      className="flex max-h-[min(92dvh,800px)] flex-col gap-0 overflow-hidden p-0 sm:max-w-[640px]"
      onCloseAutoFocus={returnFocus}
      // 编辑页里按 Esc 回到列表、点窗口外面不关窗口，免得填了一半的内容一下子没了
      onEscapeKeyDown={(e) => { if (editing) { e.preventDefault(); backToList(); } }}
      onPointerDownOutside={(e) => { if (editing) e.preventDefault(); }}>
      {editing
        ? <ForwardRuleEditor key={editing === "new" ? "new" : editing.id} rule={editing === "new" ? null : editing}
            onDone={() => { backToList(); void refresh(); }} />
        : <>
          <header className="flex shrink-0 items-start gap-3 border-b px-5 py-4">
            <div className="grid size-9 shrink-0 place-items-center rounded-lg border border-primary/20 bg-primary/8 text-primary"><Send className="size-[18px]" /></div>
            <div className="min-w-0 flex-1">
              <DialogTitle className="text-[16px] font-semibold leading-5">{t("forward.title")}</DialogTitle>
              <DialogDescription className="mt-1 text-xs leading-snug">{t("forward.intro")}</DialogDescription>
            </div>
            <Button variant="ghost" size="icon-sm" aria-label={t("common.close")} disabled={busy} onClick={onClose}><X /></Button>
          </header>

          <div className="scroll-thin grid min-h-0 flex-1 content-start gap-3 overflow-y-auto px-5 py-4">
            {query.isError ? <p role="alert" className="py-4 text-xs text-destructive">{errorMessage(query.error)} <button type="button" className="underline" onClick={() => void query.refetch()}>{t("common.retry")}</button></p>
            : query.isLoading ? <p role="status" className="py-4 text-xs text-muted-foreground">{t("forward.loading")}</p>
            : !rules.length ? <div data-forward-empty className="grid gap-2 rounded-lg border border-dashed px-4 py-6 text-xs leading-relaxed text-muted-foreground">
                <p>{t("forward.empty")}</p>
                <p>{t("forward.privacy")}</p>
              </div>
            : <ul ref={listRef} className="grid gap-2">{rules.map((rule) => <RuleRow key={rule.id} rule={rule} busy={busy} confirming={confirming === rule.id}
                onToggle={(on) => void toggle(rule, on)} onEdit={() => { setConfirming(null); setEditing(rule); }}
                onAskRemove={() => setConfirming(rule.id)} onCancelRemove={() => setConfirming(null)} onRemove={() => void remove(rule)} />)}</ul>}
          </div>

          <footer className="flex shrink-0 items-center justify-between gap-3 border-t bg-muted/30 px-5 py-2.5">
            <div className="min-w-0 flex-1">
              <p role="alert" className="text-xs text-destructive select-text">{error}</p>
              {full && !error && <p data-forward-limit className="text-xs text-muted-foreground">{t("forward.limit", { count: MAX_FORWARD_RULES })}</p>}
            </div>
            <Button type="button" variant="outline" size="sm" disabled={busy} onClick={onClose}>{t("common.close")}</Button>
            <Button ref={newButtonRef} type="button" size="sm" disabled={busy || full} title={full ? t("forward.limit", { count: MAX_FORWARD_RULES }) : undefined}
              onClick={() => { setConfirming(null); setEditing("new"); }}><Plus />{t("forward.new")}</Button>
          </footer>
        </>}
    </DialogContent>
  </Dialog>;
}

function RuleRow({ rule, busy, confirming, onToggle, onEdit, onAskRemove, onCancelRemove, onRemove }: {
  rule: ForwardRule; busy: boolean; confirming: boolean;
  onToggle(on: boolean): void; onEdit(): void; onAskRemove(): void; onCancelRemove(): void; onRemove(): void;
}) {
  const { t } = useTranslation();
  const accounts = useAccounts().data ?? [];
  const groups = useGroups().data ?? [];
  const proxies = useProxies().data;
  const proxy = rule.proxyId === null ? null : proxies?.find((item) => item.id === rule.proxyId);
  const route = rule.proxyId === null ? t("forward.route.direct")
    : proxy ? t("forward.route.proxy", { name: proxyLabel(proxy) }) : proxies ? t("forward.route.proxyGone") : t("forward.route.proxyLoading");
  const last = rule.last;
  return <li data-forward-rule={rule.id} data-forward-result={last ? (last.ok ? "ok" : "failed") : "none"}
    className={cn("grid grid-cols-[auto_minmax(0,1fr)_auto] items-start gap-3 rounded-lg border px-3 py-2.5", !rule.enabled && "bg-muted/30")}>
    <Switch className="mt-0.5" aria-label={rule.name} checked={rule.enabled} disabled={busy} onCheckedChange={onToggle} />
    <div className="grid min-w-0 gap-0.5 text-xs leading-relaxed">
      <div className="flex min-w-0 items-center gap-2">
        <span className={cn("truncate text-[13px] font-medium", !rule.enabled && "text-muted-foreground")}>{rule.name}</span>
        <span className="shrink-0 rounded border px-1.5 text-[11px] text-muted-foreground">{formatLabel(t, rule.format)}</span>
        {!rule.enabled && <span className="shrink-0 text-[11px] text-muted-foreground">{t("forward.disabled")}</span>}
      </div>
      <span className="text-muted-foreground">{scopeSummary(t, rule, accounts, groups)} · {conditionSummary(t, rule.conditions)}</span>
      <span data-forward-target className={cn("truncate font-mono text-[11px] select-text", rule.targetHost ? "text-muted-foreground" : "text-destructive")} title={rule.targetMasked}>{rule.targetMasked}</span>
      <span className="text-muted-foreground">{route}</span>
      <span data-forward-last className={cn(last && !last.ok ? "text-destructive" : "text-muted-foreground", "select-text")}>
        {last ? resultLine(t, last) : t("forward.result.none")}</span>
      {rule.skippedRecent > 0 && <span className="text-amber-700 dark:text-amber-400">{t("forward.skipped", { count: rule.skippedRecent })}</span>}
      {rule.expiredRecent > 0 && <span data-forward-expired className="text-amber-700 dark:text-amber-400">{t("forward.expired", { count: rule.expiredRecent })}</span>}
    </div>
    <div className="flex shrink-0 items-center gap-1">
      {confirming ? <>
        <span className="text-xs text-destructive">{t("forward.confirmRemove")}</span>
        <Button type="button" variant="destructive" size="sm" disabled={busy} onClick={onRemove}>{t("forward.removeConfirm")}</Button>
        <Button type="button" variant="outline" size="sm" disabled={busy} onClick={onCancelRemove}>{t("common.cancel")}</Button>
      </> : <>
        <Button type="button" variant="ghost" size="icon-sm" data-forward-edit aria-label={t("forward.editOf", { name: rule.name })} title={t("forward.edit")} disabled={busy} onClick={onEdit}><Pencil /></Button>
        <Button type="button" variant="ghost" size="icon-sm" aria-label={t("forward.removeOf", { name: rule.name })} title={t("forward.remove")} disabled={busy} onClick={onAskRemove}><Trash2 /></Button>
      </>}
    </div>
  </li>;
}
