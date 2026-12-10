import { useEffect, useId, useMemo, useRef, useState } from "react";
import { ArrowLeft, LoaderCircle, Send, TriangleAlert } from "lucide-react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { Textarea } from "@/components/ui/textarea";
import { useAliases } from "@/features/aliases/useAliases";
import { proxyLabel, useProxies } from "@/features/proxy/proxy";
import { useAccounts } from "@/hooks/useAccounts";
import { useGroups } from "@/hooks/useGroups";
import { api } from "@/ipc";
import type { ForwardConditions, ForwardFormat, ForwardResult, ForwardRule, ForwardRuleInput, ForwardScope } from "@/ipc";
import { errorMessage } from "@/lib/errors";
import { cn } from "@/lib/utils";
import { useUi } from "@/stores/ui";
import { FORWARD_FORMATS, formatLabel, placeholderOf } from "./forward";

/** 邮箱清单最多列出这么多个，多的靠搜索缩小 */
const LISTED = 200;
const NO_CONDITIONS: ForwardConditions = { sender: "", subject: "", recipient: "", verificationOnly: false };

type TestOutcome = { result: ForwardResult } | { error: string };

/** 新建或编辑一条转发规则。`rule` 为 null 是新建。 */
export function ForwardRuleEditor({ rule, onDone }: { rule: ForwardRule | null; onDone(): void }) {
  const { t } = useTranslation();
  const ids = useId();
  const accounts = useAccounts().data;
  const groupList = useGroups().data;
  const groups = groupList ?? [];
  const proxies = useProxies();
  const aliases = useAliases().data ?? [];
  const [name, setName] = useState(rule?.name ?? "");
  const [enabled, setEnabled] = useState(rule?.enabled ?? true);
  const [scopeKind, setScopeKind] = useState<ForwardScope["kind"]>(rule?.scope.kind ?? "all");
  const [accountIds, setAccountIds] = useState<ReadonlySet<number>>(() => new Set(rule?.scope.kind === "accounts" ? rule.scope.ids : []));
  const [groupIds, setGroupIds] = useState<ReadonlySet<number>>(() => new Set(rule?.scope.kind === "groups" ? rule.scope.ids : []));
  const [conditions, setConditions] = useState<ForwardConditions>(rule?.conditions ?? NO_CONDITIONS);
  const [format, setFormat] = useState<ForwardFormat>(rule?.format ?? "telegram");
  // 编辑时留空表示不改已保存的地址
  const [target, setTarget] = useState("");
  const [proxyId, setProxyId] = useState<number | null>(rule?.proxyId ?? null);
  const [search, setSearch] = useState("");
  const [busy, setBusy] = useState<"save" | "test" | null>(null);
  const [error, setError] = useState("");
  const [test, setTest] = useState<TestOutcome | null>(null);
  const errorRef = useRef<HTMLParagraphElement>(null);
  const testRef = useRef<HTMLParagraphElement>(null);
  // 离开编辑页以后，还在路上的测试和保存的结果不再往界面上写
  const alive = useRef(true);
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);
  useEffect(() => { if (error) errorRef.current?.scrollIntoView({ block: "nearest" }); }, [error]);
  useEffect(() => { if (test) testRef.current?.scrollIntoView({ block: "nearest" }); }, [test]);

  const needle = search.trim().toLowerCase();
  const matched = useMemo(() => (accounts ?? []).filter((account) =>
    !needle || account.email.toLowerCase().includes(needle) || (account.note ?? "").toLowerCase().includes(needle)), [accounts, needle]);
  const listed = matched.slice(0, LISTED);
  // 选过、后来被删掉的邮箱和分组：界面上没法取消勾选，不算进去也不提交。清单还没读到时先不过滤
  const knownAccounts = useMemo(() => accounts ? new Set(accounts.map((account) => account.id)) : null, [accounts]);
  const knownGroups = useMemo(() => groupList ? new Set(groupList.map((group) => group.id)) : null, [groupList]);
  const pickedAccounts = [...accountIds].filter((id) => !knownAccounts || knownAccounts.has(id));
  const pickedGroups = [...groupIds].filter((id) => !knownGroups || knownGroups.has(id));
  const typed = target.trim();
  // 不是 https 时提醒一句；编辑时没填新地址就看已保存的那个
  const plain = typed ? /^http:\/\//i.test(typed) : !!rule?.targetMasked.startsWith("http://");

  const changed = () => { setError(""); setTest(null); };
  const setCondition = <K extends keyof ForwardConditions>(key: K, value: ForwardConditions[K]) => { changed(); setConditions((current) => ({ ...current, [key]: value })); };
  /** 从别名簿选一个地址追加到收件地址框里；已经有了就不重复加 */
  const addRecipient = (address: string) => {
    const current = conditions.recipient;
    const words = current.split(/[,，、\n]/).map((word) => word.trim().toLowerCase()).filter(Boolean);
    if (!address || words.includes(address.toLowerCase())) return;
    setCondition("recipient", words.length ? `${current.replace(/[\s,，、]+$/, "")}, ${address}` : address);
  };
  const toggleIn = (set: (update: (current: ReadonlySet<number>) => ReadonlySet<number>) => void, id: number) => {
    changed();
    set((current) => { const next = new Set(current); if (!next.delete(id)) next.add(id); return next; });
  };

  function input(): ForwardRuleInput {
    const scope: ForwardScope = scopeKind === "all" ? { kind: "all" }
      : scopeKind === "accounts" ? { kind: "accounts", ids: pickedAccounts }
      : { kind: "groups", ids: pickedGroups };
    return { name, enabled, scope, conditions, format, target: typed || null, proxyId };
  }

  async function sendTest() {
    if (busy) return;
    setBusy("test"); setTest(null); setError("");
    try {
      const result = await api.forwardRuleTest(rule?.id ?? null, input());
      if (alive.current) setTest({ result });
    } catch (e) {
      if (alive.current) setTest({ error: errorMessage(e) });
    } finally {
      if (alive.current) setBusy(null);
    }
  }

  async function save() {
    if (busy) return;
    setBusy("save"); setError("");
    try {
      const saved = await api.forwardRuleSave(rule?.id ?? null, input());
      toast.success(t(rule ? "forward.saved" : "forward.created", { name: saved.name }));
      onDone();
    } catch (e) {
      if (alive.current) { setError(errorMessage(e)); setBusy(null); }
    }
  }

  const reason = (result: ForwardResult) => [result.http !== null ? `HTTP ${result.http}` : null, result.detail].filter(Boolean).join("：")
    + (result.attempts > 1 ? t("forward.testRetried") : "");

  return <form className="flex min-h-0 flex-1 flex-col" data-forward-editor={rule ? rule.id : "new"} onSubmit={(e) => { e.preventDefault(); void save(); }}>
    <header className="flex shrink-0 items-start gap-3 border-b px-5 py-4">
      <Button type="button" variant="ghost" size="icon-sm" aria-label={t("forward.back")} title={t("forward.back")} disabled={busy === "save"} onClick={onDone}><ArrowLeft /></Button>
      <div className="min-w-0 flex-1">
        <DialogTitle className="text-[16px] font-semibold leading-5">{t(rule ? "forward.editTitle" : "forward.newTitle")}</DialogTitle>
        <DialogDescription className="mt-1 text-xs leading-snug">{t("forward.editorIntro")}</DialogDescription>
      </div>
    </header>

    <div className="scroll-thin grid min-h-0 flex-1 content-start gap-4 overflow-y-auto px-5 py-4">
      <p ref={errorRef} role="alert" data-forward-error className={cn("text-xs text-destructive select-text", !error && "hidden")}>{error}</p>
      <fieldset disabled={busy === "save"} className="grid min-w-0 gap-4">
        <div className="grid grid-cols-[minmax(0,1fr)_auto] items-end gap-3">
          <div className="space-y-1.5">
            <Label htmlFor={ids + "name"}>{t("forward.name")}</Label>
            {/* 整页换成编辑页时原来有焦点的按钮没了：焦点直接放进第一个框 */}
            <Input id={ids + "name"} value={name} maxLength={40} autoComplete="off" autoFocus placeholder={t("forward.namePlaceholder")} onChange={(e) => { changed(); setName(e.target.value); }} />
          </div>
          <label className="flex h-9 items-center gap-2 text-[13px]"><Switch checked={enabled} aria-label={t("forward.enabled")} onCheckedChange={(on) => { changed(); setEnabled(on); }} />{t("forward.enabled")}</label>
        </div>

        <div role="radiogroup" aria-label={t("forward.scope.title")} className="grid gap-2 border-t pt-4">
          <span className="text-sm font-medium">{t("forward.scope.title")}</span>
          <div className="flex flex-wrap gap-x-5 gap-y-1.5">
            {(["all", "accounts", "groups"] as const).map((kind) => <label key={kind} className="flex cursor-pointer items-center gap-1.5 text-[13px]">
              <input type="radio" name={ids + "scope"} value={kind} className="accent-primary" checked={scopeKind === kind} onChange={() => { changed(); setScopeKind(kind); }} />
              {t(`forward.scope.${kind}`)}
            </label>)}
          </div>
          {scopeKind === "accounts" && <div className="grid gap-1.5 rounded-lg border p-2">
            <div className="flex items-center gap-2">
              {/* 搜索框在表单里：回车会把整条规则保存掉，拦下来 */}
              <Input value={search} aria-label={t("forward.scope.search")} placeholder={t("forward.scope.search")} className="h-7 text-[12px] md:text-[12px]" spellCheck={false} autoComplete="off"
                onChange={(e) => setSearch(e.target.value)} onKeyDown={(e) => { if (e.key === "Enter" && !e.nativeEvent.isComposing) e.preventDefault(); }} />
              <span data-forward-picked className="shrink-0 text-xs text-muted-foreground">{t("forward.scope.picked", { count: pickedAccounts.length })}</span>
            </div>
            <div className="flex gap-1">
              <Button type="button" variant="ghost" size="xs" disabled={!listed.length} onClick={() => { changed(); setAccountIds((current) => new Set([...current, ...listed.map((account) => account.id)])); }}>{t("forward.scope.pickListed")}</Button>
              <Button type="button" variant="ghost" size="xs" disabled={!pickedAccounts.length} onClick={() => { changed(); setAccountIds(new Set()); }}>{t("forward.scope.clear")}</Button>
            </div>
            <ul className="scroll-thin max-h-40 overflow-y-auto">
              {listed.map((account) => <li key={account.id}><label className="flex cursor-pointer items-center gap-2 rounded px-1 py-0.5 text-[12px] hover:bg-muted/50">
                <input type="checkbox" className="accent-primary" checked={accountIds.has(account.id)} onChange={() => toggleIn(setAccountIds, account.id)} />
                <span className="truncate font-mono">{account.email}</span>
              </label></li>)}
            </ul>
            {matched.length > LISTED && <p className="text-xs text-muted-foreground">{t("forward.scope.more", { count: matched.length - LISTED })}</p>}
            {accounts && !matched.length && <p className="text-xs text-muted-foreground">{t("forward.scope.noMatch")}</p>}
          </div>}
          {scopeKind === "groups" && <div className="grid gap-1 rounded-lg border p-2">
            {groups.length ? groups.map((group) => <label key={group.id} className="flex cursor-pointer items-center gap-2 rounded px-1 py-0.5 text-[12px] hover:bg-muted/50">
              <input type="checkbox" className="accent-primary" checked={groupIds.has(group.id)} onChange={() => toggleIn(setGroupIds, group.id)} />
              <span className="truncate">{group.name}</span>
            </label>) : <p className="text-xs text-muted-foreground">{t("forward.scope.noGroups")}</p>}
          </div>}
        </div>

        <div className="grid gap-3 border-t pt-4">
          <div>
            <span className="text-sm font-medium">{t("forward.condition.title")}</span>
            <p className="mt-1 text-xs leading-relaxed text-muted-foreground">{t("forward.condition.hint")}</p>
          </div>
          {(["sender", "subject", "recipient"] as const).map((key) => <div key={key} className="grid grid-cols-[7rem_minmax(0,1fr)] items-start gap-2">
            <Label htmlFor={ids + key} className="pt-2 text-[13px] font-normal">{t(`forward.condition.${key}`)}</Label>
            <div className="grid min-w-0 gap-1">
              <Textarea id={ids + key} rows={1} value={conditions[key]} spellCheck={false} autoComplete="off" placeholder={t(`forward.condition.${key}Placeholder`)}
                className="min-h-8 resize-y py-1.5 text-[12px] md:text-[12px]" onChange={(e) => setCondition(key, e.target.value)} />
              {key === "recipient" && aliases.length > 0 && <select aria-label={t("forward.condition.fromAliases")} value="" data-forward-aliases
                onChange={(e) => addRecipient(e.target.value)}
                className="h-7 min-w-0 justify-self-start rounded-md border bg-background px-2 text-[12px] text-muted-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring/50">
                <option value="">{t("forward.condition.fromAliases")}</option>
                {aliases.map((alias) => <option key={alias.address} value={alias.address}>{alias.note ? `${alias.address} · ${alias.note}` : alias.address}</option>)}
              </select>}
            </div>
          </div>)}
          <label className="flex items-center gap-2 text-[13px]">
            <Switch checked={conditions.verificationOnly} aria-label={t("forward.condition.verificationOnlyLabel")} onCheckedChange={(on) => setCondition("verificationOnly", on)} />
            {t("forward.condition.verificationOnlyLabel")}
          </label>
        </div>

        <div className="grid gap-3 border-t pt-4">
          <div className="grid grid-cols-[7rem_minmax(0,1fr)] items-center gap-2">
            <Label htmlFor={ids + "format"} className="text-[13px] font-normal">{t("forward.formatLabel")}</Label>
            <select id={ids + "format"} value={format} onChange={(e) => { changed(); setFormat(e.target.value as ForwardFormat); }}
              className="h-8 min-w-0 rounded-md border bg-background px-2 text-[13px] outline-none focus-visible:ring-2 focus-visible:ring-ring/50">
              {FORWARD_FORMATS.map((item) => <option key={item} value={item}>{formatLabel(t, item)}</option>)}
            </select>
          </div>
          <div className="grid grid-cols-[7rem_minmax(0,1fr)] items-start gap-2">
            <Label htmlFor={ids + "target"} className="pt-2 text-[13px] font-normal">{t("forward.target")}</Label>
            <div className="grid min-w-0 gap-1">
              <Input id={ids + "target"} value={target} spellCheck={false} autoComplete="off" className="font-mono text-[12px] md:text-[12px]"
                placeholder={!rule ? placeholderOf(format) : rule.targetHost ? t("forward.targetKeep", { masked: rule.targetMasked }) : t("forward.targetLost")}
                title={rule?.targetHost ? rule.targetMasked : undefined}
                onChange={(e) => { changed(); setTarget(e.target.value); }} />
              {/* 占位放不下这句：遮过的地址常常比输入框还宽 */}
              {rule?.targetHost && <p data-forward-keep className="text-xs leading-relaxed text-muted-foreground">{t("forward.targetKeepHint")}</p>}
              <p className="text-xs leading-relaxed text-muted-foreground">{t(`forward.targetHint.${format}`)}</p>
              {plain && <p data-forward-plain className="flex items-start gap-1.5 text-xs leading-relaxed text-amber-700 dark:text-amber-400"><TriangleAlert className="mt-px size-3.5 shrink-0" />{t("forward.plainHttp")}</p>}
            </div>
          </div>
          <div className="grid grid-cols-[7rem_minmax(0,1fr)] items-center gap-2">
            <Label htmlFor={ids + "proxy"} className="text-[13px] font-normal">{t("forward.route.label")}</Label>
            <div className="flex min-w-0 items-center gap-2">
              <select id={ids + "proxy"} value={proxyId ?? ""} onChange={(e) => { changed(); setProxyId(e.target.value ? Number(e.target.value) : null); }}
                className="h-8 min-w-0 flex-1 rounded-md border bg-background px-2 font-mono text-[12px] outline-none focus-visible:ring-2 focus-visible:ring-ring/50">
                <option value="">{t("forward.route.direct")}</option>
                {proxyId !== null && proxies.data && !proxies.data.some((proxy) => proxy.id === proxyId) && <option value={proxyId}>{t("forward.route.proxyGone")}</option>}
                {(proxies.data ?? []).map((proxy) => <option key={proxy.id} value={proxy.id}>{proxyLabel(proxy)}{proxy.note ? `  ${proxy.note}` : ""}</option>)}
              </select>
              <Button type="button" variant="ghost" size="sm" onClick={() => useUi.getState().openProxyPool()}>{t("proxy.manage")}</Button>
            </div>
          </div>
          <p className="text-xs leading-relaxed text-muted-foreground">{t("forward.route.hint")}</p>
        </div>

        <div className="grid gap-2 border-t pt-4">
          <div className="flex items-center gap-3">
            <Button type="button" variant="outline" size="sm" disabled={busy !== null} onClick={() => void sendTest()}>
              {busy === "test" ? <LoaderCircle className="animate-spin" /> : <Send />}{t(busy === "test" ? "forward.testing" : "forward.test")}</Button>
            <span className="text-xs text-muted-foreground">{t("forward.testHint")}</span>
          </div>
          {test && <p ref={testRef} role="status" data-forward-test={"result" in test ? (test.result.ok ? "ok" : "failed") : "error"}
            className={cn("text-xs leading-relaxed select-text", "result" in test && test.result.ok ? "text-emerald-600 dark:text-emerald-400" : "text-destructive")}>
            {"result" in test
              ? test.result.ok ? t("forward.testOk", { http: test.result.http ?? "" }) : t("forward.testFailed", { reason: reason(test.result) })
              : test.error}
          </p>}
          <p className="text-xs leading-relaxed text-muted-foreground">{t("forward.privacy")}</p>
        </div>
      </fieldset>
    </div>

    <footer className="flex shrink-0 items-center justify-end gap-2 border-t bg-muted/30 px-5 py-2.5">
      <Button type="button" variant="outline" size="sm" disabled={busy === "save"} onClick={onDone}>{t("common.cancel")}</Button>
      <Button type="submit" size="sm" disabled={busy !== null}>{t(busy === "save" ? "forward.saving" : "common.save")}</Button>
    </footer>
  </form>;
}
