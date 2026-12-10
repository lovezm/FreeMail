// 别名簿：登记"寄到这个地址的邮件在哪个邮箱里收"，以及从收到的邮件里发现还没登记的地址。
// 只是本机的对应关系，不在服务商那里创建或修改别名。

import { useId, useLayoutEffect, useMemo, useRef, useState, type FormEvent, type MouseEvent, type RefObject } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { AtSign, CornerDownRight, LoaderCircle, Trash2, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { useAccounts } from "@/hooks/useAccounts";
import { useReturnFocus } from "@/hooks/useReturnFocus";
import { api, type AccountDto, type AliasKind, type FoundAddress, type MailAlias } from "@/ipc";
import { isApplePrivateDomain } from "@/lib/applePrivateMail";
import { errorMessage } from "@/lib/errors";
import { cn } from "@/lib/utils";
import { useUi, type AliasBookOptions } from "@/stores/ui";
import relay from "../../../shared/apple-private-mail.json";
import { DISCOVER_LIMIT, NOTE_MAX, guessKind, splitAddress } from "./aliasMatch";
import { ALIASES_KEY, FOUND_KEY, openReceivingAccount, useAliases, useFoundAddresses } from "./useAliases";

const KINDS: AliasKind[] = ["apple", "plus", "domain", "other"];
/** 两个页面都只先画这么多行，多的靠搜索缩小 */
const LISTED = 200;
/** 邮箱不超过这么多个时，"发现的地址"不限邮箱也直接统计；再多就等用户点了再算，平时先选一个邮箱 */
const AUTO_ALL_MAILBOXES = 20;
const NO_ACCOUNTS: AccountDto[] = [];
const dateFormat = new Intl.DateTimeFormat("zh-CN", { year: "numeric", month: "numeric", day: "numeric" });
const select = "h-8 min-w-0 rounded-md border border-input bg-background px-2 text-[12.5px] outline-none focus-visible:ring-2 focus-visible:ring-ring/50";

interface Filters {
  /** 搜索框里的字，已转小写 */
  needle: string;
  accountId: number | null;
  kind: AliasKind | "all";
}

/** 别名簿的内容部分。弹窗和邮局服务器管理里的苹果那一项共用它。 */
export function AliasBookPanel({ initial, onOpen, onBack }: { initial?: AliasBookOptions; onOpen(): void; onBack?(): void }) {
  const { t } = useTranslation();
  const accounts = useAccounts();
  const aliases = useAliases();
  const [tab, setTab] = useState(initial?.tab ?? "saved");
  const [term, setTerm] = useState(initial?.search ?? "");
  const [accountId, setAccountId] = useState<number | null>(initial?.accountId ?? null);
  const [kind, setKind] = useState<AliasKind | "all">(initial?.kind ?? "all");
  // 邮箱多时，"发现的地址"要用户点过一次才统计全部邮箱；这个窗口开着期间记住
  const [scanAll, setScanAll] = useState(false);
  // 登记表单的地址框：列表里一行没了、又没有别的行可去时，焦点放到这里
  const formAddress = useRef<HTMLInputElement>(null);
  const filters: Filters = { needle: term.trim().toLowerCase(), accountId, kind };
  const list = accounts.data ?? NO_ACCOUNTS;
  const addMailbox = () => { onOpen(); useUi.getState().openAddDialog("imap"); };

  return <>
    <div className="scroll-thin grid min-h-0 flex-1 content-start gap-3 overflow-y-auto px-5 py-4">
      <div className="grid grid-cols-[minmax(0,1fr)_auto_auto] gap-2">
        <Input type="search" value={term} onChange={(e) => setTerm(e.target.value)} placeholder={t("aliases.search")} aria-label={t("aliases.search")}
          spellCheck={false} autoComplete="off" className="h-8 text-[12.5px]!" />
        <select aria-label={t("aliases.accountFilter")} title={t("aliases.accountFilter")} value={accountId ?? ""} className={cn(select, "max-w-48")}
          onChange={(e) => setAccountId(e.target.value ? Number(e.target.value) : null)}>
          <option value="">{t("aliases.allAccounts")}</option>
          {accountId !== null && !list.some((a) => a.id === accountId) && <option value={accountId}>{t("aliases.mailboxGone")}</option>}
          {list.map((a) => <option key={a.id} value={a.id}>{a.email}</option>)}
        </select>
        <select aria-label={t("aliases.kindFilter")} title={t("aliases.kindFilter")} value={kind} className={select}
          onChange={(e) => setKind(e.target.value as AliasKind | "all")}>
          <option value="all">{t("aliases.allKinds")}</option>
          {KINDS.map((k) => <option key={k} value={k}>{t(`aliases.kinds.${k}`)}</option>)}
        </select>
      </div>
      {aliases.isError || accounts.isError ? <p role="alert" className="text-xs text-destructive">{t("aliases.readError")}{" "}
        <button type="button" className="underline" onClick={() => { void aliases.refetch(); void accounts.refetch(); }}>{t("common.retry")}</button></p>
      : aliases.isPending || accounts.isPending ? <p role="status" className="text-xs text-muted-foreground">{t("aliases.loading")}</p>
      : <Tabs value={tab} onValueChange={(value) => setTab(value as typeof tab)} className="gap-3">
        <TabsList aria-label={t("aliases.tabsLabel")}>
          <TabsTrigger value="saved">{t("aliases.tabs.saved", { count: aliases.data.length })}</TabsTrigger>
          <TabsTrigger value="found">{t("aliases.tabs.found")}</TabsTrigger>
        </TabsList>
        <TabsContent value="saved" className="grid gap-3">
          <AliasForm accounts={list} initialKind={initial?.kind} initialAccount={accountId} addressRef={formAddress} onAddMailbox={addMailbox} />
          <SavedList aliases={aliases.data} accounts={list} filters={filters} onOpen={onOpen} fallback={formAddress} />
        </TabsContent>
        <TabsContent value="found" className="grid gap-3">
          <FoundList accounts={list} filters={filters} onOpen={onOpen} scanAll={scanAll} onScanAll={() => setScanAll(true)} />
        </TabsContent>
      </Tabs>}
    </div>
    {onBack && <footer className="flex shrink-0 justify-end border-t bg-muted/30 px-5 py-2.5"><Button variant="outline" size="sm" onClick={onBack}>{t("common.back")}</Button></footer>}
  </>;
}

/** 能当收信邮箱的：不是苹果转发地址的已添加邮箱 */
const receivers = (accounts: readonly AccountDto[]) => accounts.filter((a) => !isApplePrivateDomain(a.email.split("@")[1] ?? ""));

function useRefresh() {
  const qc = useQueryClient();
  return () => Promise.all([qc.invalidateQueries({ queryKey: ALIASES_KEY }), qc.invalidateQueries({ queryKey: FOUND_KEY })]);
}

/** 类型下面的说明：苹果用苹果的说法。别名簿里只在这一处讲苹果隐藏地址 */
function KindHint({ kind }: { kind: AliasKind }) {
  const { t } = useTranslation();
  if (kind === "apple") return <div data-alias-hint="apple" className="grid gap-1 text-xs leading-relaxed text-muted-foreground"><p>{t("appleMail.explain")}</p><p>{t("appleMail.localOnly")}</p></div>;
  return <p data-alias-hint={kind} className="text-xs leading-relaxed text-muted-foreground">{t(`aliases.kindHints.${kind}`)}</p>;
}

function AliasForm({ accounts, initialKind, initialAccount, addressRef, onAddMailbox }: {
  accounts: readonly AccountDto[]; initialKind?: AliasKind; initialAccount: number | null;
  addressRef: RefObject<HTMLInputElement | null>; onAddMailbox(): void;
}) {
  const { t } = useTranslation();
  const ids = useId();
  const refresh = useRefresh();
  const [address, setAddress] = useState("");
  const [kind, setKind] = useState<AliasKind>(initialKind ?? "other");
  // 用户自己选过类型以后，不再按地址去猜
  const [kindTouched, setKindTouched] = useState(false);
  const choices = receivers(accounts);
  const [accountId, setAccountId] = useState(initialAccount !== null && choices.some((a) => a.id === initialAccount) ? String(initialAccount) : "");
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const typed = address.trim();
  // 提交时整个表单暂时置灰，按钮上的焦点会掉；提交完放回地址框，接着登记下一个或者改写法
  const refocus = useRef(false);
  useLayoutEffect(() => {
    if (busy || !refocus.current) return;
    refocus.current = false;
    addressRef.current?.focus();
  }, [busy, addressRef]);

  // 写法对不对交给后端判断：后端的报错能说清是哪里不对（比如类型选了加号别名、地址里却没有加号）
  async function submit(e: FormEvent) {
    e.preventDefault();
    if (busy || !typed || !accountId) return;
    setBusy(true); setError("");
    try {
      const saved = await api.aliasSave({ address: typed, accountId: Number(accountId), kind, note: note.trim() || null });
      await refresh();
      toast.success(t("aliases.form.saved", { address: saved.address }));
      setAddress(""); setNote(""); setKindTouched(false);
    } catch (e) { setError(errorMessage(e)); }
    finally { refocus.current = true; setBusy(false); }
  }

  return <form data-alias-form onSubmit={(e) => void submit(e)} className="grid gap-2 rounded-lg border p-3">
    <h3 className="text-[13px] font-medium">{t("aliases.form.title")}</h3>
    <fieldset disabled={busy} className="grid min-w-0 gap-2">
      <div className="grid gap-1">
        <label htmlFor={ids + "address"} className="text-[12px] font-medium">{t("aliases.form.address")}</label>
        <Input ref={addressRef} id={ids + "address"} value={address} placeholder={t("aliases.form.placeholder")} autoComplete="off" spellCheck={false} className="font-mono text-[12.5px]!"
          onChange={(e) => { setAddress(e.target.value); setError(""); if (!kindTouched && e.target.value.trim()) setKind(guessKind(e.target.value, relay.domains)); }} />
      </div>
      <div className="grid grid-cols-2 gap-2">
        <div className="grid gap-1">
          <label htmlFor={ids + "kind"} className="text-[12px] font-medium">{t("aliases.form.kind")}</label>
          <select id={ids + "kind"} value={kind} className={select} onChange={(e) => { setKind(e.target.value as AliasKind); setKindTouched(true); setError(""); }}>
            {KINDS.map((k) => <option key={k} value={k}>{t(`aliases.kinds.${k}`)}</option>)}
          </select>
        </div>
        <div className="grid gap-1">
          <label htmlFor={ids + "mailbox"} className="text-[12px] font-medium">{t("aliases.form.mailbox")}</label>
          <select id={ids + "mailbox"} value={accountId} className={select} aria-describedby={choices.length ? undefined : ids + "none"}
            onChange={(e) => { setAccountId(e.target.value); setError(""); }}>
            <option value="">{t("aliases.form.pickMailbox")}</option>
            {choices.map((a) => <option key={a.id} value={a.id}>{a.note ? a.note + " · " : ""}{a.email}</option>)}
          </select>
        </div>
      </div>
      {!choices.length && <div data-alias-no-mailbox className="flex flex-wrap items-center gap-2 rounded-md border border-dashed px-2.5 py-2 text-xs">
        <p id={ids + "none"} className="min-w-0 flex-1 text-muted-foreground">{t("aliases.link.noDestinations")}</p>
        <Button type="button" size="xs" variant="outline" onClick={onAddMailbox}>{t("aliases.form.addMailbox")}</Button>
      </div>}
      <KindHint kind={kind} />
      <div className="grid grid-cols-[minmax(0,1fr)_auto] items-end gap-2">
        <div className="grid gap-1">
          <label htmlFor={ids + "note"} className="text-[12px] font-medium">{t("aliases.form.note")}</label>
          <Input id={ids + "note"} value={note} maxLength={NOTE_MAX} placeholder={t("aliases.form.notePlaceholder")} autoComplete="off" className="text-[12.5px]!"
            onChange={(e) => setNote(e.target.value)} />
        </div>
        <Button type="submit" size="sm" disabled={busy || !typed || !accountId}>{busy ? <LoaderCircle className="animate-spin" /> : null}{t(busy ? "aliases.form.saving" : "aliases.form.submit")}</Button>
      </div>
    </fieldset>
    {error && <p role="alert" data-alias-error className="text-xs text-destructive select-text">{error}</p>}
  </form>;
}

/** 一行要没了（移除、换到筛选之外的邮箱）时焦点去哪：动手时记下这一行和当时列出的顺序 */
interface Leaving { key: string; order: string[] }

/** 列表刷新以后，动手的那一行不在了，就把焦点放到它下面一行（没有就上面一行，再没有就 fallback） */
function focusAfterLeaving(leaving: Leaving, present: (key: string) => HTMLElement | null | undefined, fallback: () => HTMLElement | null | undefined) {
  const at = leaving.order.indexOf(leaving.key);
  const candidates = [...leaving.order.slice(at + 1), ...leaving.order.slice(0, Math.max(at, 0)).reverse()];
  for (const key of candidates) {
    const target = present(key);
    if (target) { target.focus(); return; }
  }
  fallback()?.focus();
}

function SavedList({ aliases, accounts, filters, onOpen, fallback }: {
  aliases: MailAlias[]; accounts: readonly AccountDto[]; filters: Filters; onOpen(): void; fallback: RefObject<HTMLInputElement | null>;
}) {
  const { t } = useTranslation();
  const emails = useMemo(() => new Map(accounts.map((a) => [a.id, a.email])), [accounts]);
  const listRef = useRef<HTMLUListElement>(null);
  const leaving = useRef<Leaving | null>(null);
  const matched = aliases.filter((alias) => (filters.accountId === null || alias.accountId === filters.accountId)
    && (filters.kind === "all" || alias.kind === filters.kind)
    && (!filters.needle || [alias.address, alias.note ?? "", emails.get(alias.accountId) ?? ""].some((text) => text.toLowerCase().includes(filters.needle))));
  const shown = matched.slice(0, LISTED);
  const rowOf = (address: string) => listRef.current?.querySelector<HTMLElement>(`li[data-alias="${CSS.escape(address)}"]`);
  useLayoutEffect(() => {
    const task = leaving.current;
    if (!task) return;
    leaving.current = null;
    // 这一行还在：它自己把焦点放回编辑按钮
    if (rowOf(task.key)) return;
    focusAfterLeaving(task, (address) => rowOf(address)?.querySelector<HTMLElement>("[data-alias-edit]"), () => fallback.current);
  }, [aliases, fallback]);
  const onAction = (address: string | null) => { leaving.current = address === null ? null : { key: address, order: shown.map((alias) => alias.address) }; };

  if (!aliases.length) return <p className="text-xs text-muted-foreground">{t("aliases.empty")}</p>;
  if (!matched.length) return <p className="text-xs text-muted-foreground">{t("aliases.noMatch")}</p>;
  return <div className="grid gap-1">
    <ul ref={listRef} data-alias-list className="divide-y">{shown.map((alias) =>
      <SavedRow key={alias.address} alias={alias} accounts={accounts} mailbox={emails.get(alias.accountId)} onOpen={onOpen} onAction={onAction} />)}</ul>
    {matched.length > LISTED && <p className="text-xs text-muted-foreground">{t("aliases.more", { count: matched.length - LISTED })}</p>}
  </div>;
}

type RowFocus = "edit" | "kind" | "save" | "cancelRemove";

function SavedRow({ alias, accounts, mailbox, onOpen, onAction }: {
  alias: MailAlias; accounts: readonly AccountDto[]; mailbox: string | undefined; onOpen(): void;
  /** 动手前告诉列表是哪一行（这一行可能会没了），失败时传 null */
  onAction(address: string | null): void;
}) {
  const { t } = useTranslation();
  const ids = useId();
  const refresh = useRefresh();
  const [mode, setMode] = useState<"view" | "edit" | "remove">("view");
  const [kind, setKind] = useState(alias.kind);
  const [accountId, setAccountId] = useState(String(alias.accountId));
  const [note, setNote] = useState(alias.note ?? "");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const whole = alias.kind === "domain";
  const choices = receivers(accounts);
  // 按钮和表单整块替换、或者按钮暂时置灰时，焦点会掉回窗口上；换完以后放到这里
  // 按钮是同一个组件，换模式时 React 会原地复用，不能靠 autoFocus
  const editButton = useRef<HTMLButtonElement>(null);
  const kindSelect = useRef<HTMLSelectElement>(null);
  const saveButton = useRef<HTMLButtonElement>(null);
  const cancelRemove = useRef<HTMLButtonElement>(null);
  const focusTo = useRef<RowFocus | null>(null);
  useLayoutEffect(() => {
    const which = focusTo.current;
    if (busy || !which) return;
    const target = { edit: editButton, kind: kindSelect, save: saveButton, cancelRemove }[which].current;
    if (!target) return;
    focusTo.current = null;
    target.focus();
  }, [mode, busy]);

  async function run(action: () => Promise<unknown>, failed: RowFocus) {
    onAction(alias.address);
    setBusy(true); setError("");
    try { await action(); await refresh(); focusTo.current = "edit"; setMode("view"); }
    catch (e) { onAction(null); setError(errorMessage(e)); focusTo.current = failed; }
    finally { setBusy(false); }
  }
  const backToView = () => { focusTo.current = "edit"; setMode("view"); };
  const startEdit = () => { setKind(alias.kind); setAccountId(String(alias.accountId)); setNote(alias.note ?? ""); setError(""); focusTo.current = "kind"; setMode("edit"); };

  return <li data-alias={alias.address} data-alias-kind={alias.kind} className="grid gap-1.5 py-2">
    <div className="flex min-w-0 flex-wrap items-center gap-2">
      <div className="min-w-0 flex-1">
        <p className="flex flex-wrap items-center gap-1.5"><span className="break-all font-mono text-[12.5px] font-medium">{alias.address}</span>
          <span data-alias-tag className="rounded border px-1 py-px text-[10.5px] text-muted-foreground">{t(`aliases.kinds.${alias.kind}`)}</span>
          {alias.note && <span data-alias-note className="text-[12px] text-muted-foreground">{alias.note}</span>}</p>
        <p data-alias-mailbox className="flex items-center gap-1 break-all text-xs text-muted-foreground"><CornerDownRight className="size-3 shrink-0" />
          {mailbox ? t("aliases.mailboxLine", { email: mailbox }) : t("aliases.mailboxGone")}</p>
      </div>
      {mode === "remove" ? <>
        <Button ref={cancelRemove} size="xs" variant="ghost" disabled={busy} onClick={backToView}>{t("common.cancel")}</Button>
        <Button size="xs" variant="destructive" disabled={busy} onClick={() => void run(() => api.aliasRemove(alias.address), "cancelRemove")}>{t("aliases.confirmRemove")}</Button>
      </> : mode === "view" && <>
        <Button size="xs" variant="outline" disabled={!mailbox} aria-label={t("aliases.openLabel", { address: alias.address })}
          onClick={() => openReceivingAccount(alias.accountId, alias.address, onOpen)}>{t("aliases.open")}</Button>
        <Button ref={editButton} size="xs" variant="ghost" data-alias-edit aria-label={t("aliases.editLabel", { address: alias.address })} onClick={startEdit}>{t("aliases.edit")}</Button>
        <Button size="icon-xs" variant="ghost" aria-label={t("aliases.remove", { address: alias.address })} title={t("aliases.remove", { address: alias.address })}
          onClick={() => { setError(""); focusTo.current = "cancelRemove"; setMode("remove"); }}><Trash2 /></Button>
      </>}
    </div>
    {mode === "remove" && <p className="text-xs text-muted-foreground">{t("aliases.removeHint")}</p>}
    {mode === "edit" && <form className="grid gap-2 rounded-md border bg-muted/20 p-2" onSubmit={(e) => {
      e.preventDefault();
      void run(() => api.aliasSave({ address: alias.address, accountId: Number(accountId), kind, note: note.trim() || null }, true), "save");
    }}>
      <fieldset disabled={busy} className="grid min-w-0 grid-cols-[auto_minmax(0,1fr)] items-center gap-2">
        <label htmlFor={ids + "kind"} className="text-[12px]">{t("aliases.form.kind")}</label>
        <select ref={kindSelect} id={ids + "kind"} value={kind} className={select} onChange={(e) => setKind(e.target.value as AliasKind)}>
          {KINDS.filter((k) => (k === "domain") === whole).map((k) => <option key={k} value={k}>{t(`aliases.kinds.${k}`)}</option>)}
        </select>
        <label htmlFor={ids + "mailbox"} className="text-[12px]">{t("aliases.form.mailbox")}</label>
        <select id={ids + "mailbox"} value={accountId} className={select} onChange={(e) => setAccountId(e.target.value)}>
          {!choices.some((a) => String(a.id) === accountId) && <option value={accountId}>{t("aliases.mailboxGone")}</option>}
          {choices.map((a) => <option key={a.id} value={a.id}>{a.note ? a.note + " · " : ""}{a.email}</option>)}
        </select>
        <label htmlFor={ids + "note"} className="text-[12px]">{t("aliases.form.note")}</label>
        <Input id={ids + "note"} value={note} maxLength={NOTE_MAX} placeholder={t("aliases.form.notePlaceholder")} autoComplete="off" className="h-8 text-[12.5px]!"
          onChange={(e) => setNote(e.target.value)} />
      </fieldset>
      <div className="flex justify-end gap-2">
        <Button type="button" size="xs" variant="ghost" disabled={busy} onClick={backToView}>{t("common.cancel")}</Button>
        <Button ref={saveButton} type="submit" size="xs" disabled={busy}>{t("aliases.save")}</Button>
      </div>
    </form>}
    {error && <p role="alert" data-alias-error className="text-xs text-destructive select-text">{error}</p>}
  </li>;
}

const foundKey = (found: Pick<FoundAddress, "accountId" | "address">) => found.accountId + " " + found.address;

function FoundList({ accounts, filters, onOpen, scanAll, onScanAll }: {
  accounts: readonly AccountDto[]; filters: Filters; onOpen(): void; scanAll: boolean; onScanAll(): void;
}) {
  const { t } = useTranslation();
  const [showCovered, setShowCovered] = useState(false);
  const [showDismissed, setShowDismissed] = useState(false);
  // 不限邮箱要读所有邮件；邮箱多时等用户点了再算，平时先选一个邮箱
  const waiting = filters.accountId === null && accounts.length > AUTO_ALL_MAILBOXES && !scanAll;
  const query = useFoundAddresses(filters.accountId, { covered: showCovered, dismissed: showDismissed }, !waiting);
  const emails = useMemo(() => new Map(accounts.map((a) => [a.id, a.email])), [accounts]);
  const found = query.data?.addresses ?? [];
  const hidden = query.data?.hidden ?? 0;
  // 已被认出的、已忽略的由后端按开关挑掉，这里只按类型和搜索词筛
  const visible = found.filter((f) => (filters.kind === "all" || f.kind === filters.kind)
    && (!filters.needle || [f.address, emails.get(f.accountId) ?? ""].some((text) => text.toLowerCase().includes(filters.needle))));
  const shown = visible.slice(0, LISTED);
  const listRef = useRef<HTMLUListElement>(null);
  const coveredToggle = useRef<HTMLInputElement>(null);
  const leaving = useRef<Leaving | null>(null);
  const rowOf = (key: string) => listRef.current?.querySelector<HTMLElement>(`li[data-found-key="${CSS.escape(key)}"]`);
  useLayoutEffect(() => {
    const task = leaving.current;
    if (!task) return;
    leaving.current = null;
    // 这一行还在（比如显示着已忽略的时候点了忽略）：它自己把焦点放回刚才的按钮
    if (rowOf(task.key)) return;
    focusAfterLeaving(task, (key) => rowOf(key)?.querySelector<HTMLElement>("button:not(:disabled)"), () => coveredToggle.current);
  }, [query.data]);
  const onAction = (key: string | null) => { leaving.current = key === null ? null : { key, order: shown.map(foundKey) }; };

  return <div className="grid gap-2">
    <p className="text-xs leading-relaxed text-muted-foreground">{t("aliases.found.intro")}</p>
    <div className="flex flex-wrap gap-x-4 gap-y-1 text-[12.5px]">
      <label className="flex cursor-pointer items-center gap-1.5"><input ref={coveredToggle} type="checkbox" className="accent-primary" checked={showCovered} onChange={(e) => setShowCovered(e.target.checked)} />{t("aliases.found.showCovered")}</label>
      <label className="flex cursor-pointer items-center gap-1.5"><input type="checkbox" className="accent-primary" checked={showDismissed} onChange={(e) => setShowDismissed(e.target.checked)} />{t("aliases.found.showDismissed", { count: query.data?.dismissed ?? 0 })}</label>
    </div>
    {waiting ? <div data-found-scope className="grid gap-2 rounded-lg border bg-muted/30 px-3 py-2.5 text-xs leading-relaxed">
      <p>{t("aliases.found.manyMailboxes", { count: accounts.length })}</p>
      <Button type="button" size="xs" variant="outline" className="justify-self-start" onClick={onScanAll}>{t("aliases.found.scanAll")}</Button>
    </div>
    : query.isError ? <p role="alert" className="text-xs text-destructive">{t("aliases.found.error")} {errorMessage(query.error)}{" "}
      <button type="button" className="underline" onClick={() => void query.refetch()}>{t("common.retry")}</button></p>
    : query.isPending ? <p role="status" className="flex items-center gap-1.5 text-xs text-muted-foreground"><LoaderCircle className="size-3.5 animate-spin" />{t("aliases.found.loading")}</p>
    // 确实没有：提示去收取。全被认出或忽略了：只说藏了几个（下面那行）。被搜索词或类型挡掉了：说没有符合条件的
    : !found.length ? !hidden && <div className="grid gap-1 py-4 text-center"><p className="text-[13px] font-medium">{t("aliases.found.empty")}</p>
      <p className="text-xs text-muted-foreground">{t("aliases.found.emptyHint")}</p></div>
    : !visible.length ? <p data-found-no-match className="text-xs text-muted-foreground">{t("aliases.found.noMatch")}</p>
    : <ul ref={listRef} data-found-list className="divide-y">{shown.map((f) =>
      <FoundRow key={foundKey(f)} found={f} mailbox={emails.get(f.accountId)} owner={f.belongsTo === null ? undefined : emails.get(f.belongsTo)}
        onOpen={onOpen} onAction={onAction} />)}</ul>}
    {!waiting && visible.length > LISTED && <p className="text-xs text-muted-foreground">{t("aliases.more", { count: visible.length - LISTED })}</p>}
    {!waiting && query.isSuccess && hidden > 0 && <p data-found-hidden className="text-xs text-muted-foreground">{t("aliases.found.hidden", { count: hidden })}</p>}
    {!waiting && query.data?.truncated && <p data-found-limit className="text-xs text-muted-foreground">{t("aliases.found.limit", { count: DISCOVER_LIMIT })}</p>}
  </div>;
}

function FoundRow({ found, mailbox, owner, onOpen, onAction }: {
  found: FoundAddress; mailbox: string | undefined;
  /** 加号地址跟着别的邮箱里的本体时，那个邮箱的地址 */
  owner: string | undefined;
  onOpen(): void;
  /** 动手前告诉列表是哪一行（这一行可能会没了），失败时传 null */
  onAction(key: string | null): void;
}) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const refresh = useRefresh();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const domain = splitAddress(found.address)?.[1] ?? "";
  const address = found.address;
  // 动手时按钮会暂时置灰、焦点会掉；这一行还在的话，做完放回刚才点的按钮
  const clicked = useRef<HTMLButtonElement | null>(null);
  useLayoutEffect(() => {
    if (busy || !clicked.current) return;
    if (clicked.current.isConnected) clicked.current.focus();
    clicked.current = null;
  }, [busy]);
  async function run(e: MouseEvent<HTMLButtonElement>, action: () => Promise<unknown>, all = true) {
    clicked.current = e.currentTarget;
    onAction(foundKey(found));
    setBusy(true); setError("");
    try { await action(); await (all ? refresh() : qc.invalidateQueries({ queryKey: FOUND_KEY })); }
    catch (failure) { onAction(null); setError(errorMessage(failure)); }
    finally { setBusy(false); }
  }
  const register = (e: MouseEvent<HTMLButtonElement>, target: string, kind: AliasKind) => run(e, async () => {
    const saved = await api.aliasSave({ address: target, accountId: found.accountId, kind, note: null });
    toast.success(t("aliases.form.saved", { address: saved.address }));
  });

  return <li data-found={address} data-found-key={foundKey(found)} data-found-account={found.accountId} data-found-dismissed={found.dismissed || undefined}
    data-found-covered={found.coveredBy ?? undefined} className="grid gap-1 py-2">
    <div className="flex min-w-0 flex-wrap items-center gap-2">
      <div className="min-w-0 flex-1">
        <p className="flex flex-wrap items-center gap-1.5"><span className="break-all font-mono text-[12.5px] font-medium">{address}</span>
          {found.dismissed && <span className="rounded border px-1 py-px text-[10.5px] text-muted-foreground">{t("aliases.found.dismissedTag")}</span>}</p>
        <p className="break-all text-xs text-muted-foreground">{t("aliases.found.mailbox", { email: mailbox ?? "…" })}
          {" · "}<span data-found-stats>{t("aliases.found.stats", { count: found.hits, date: found.lastAt > 0 ? dateFormat.format(found.lastAt) : "—" })}</span></p>
        {found.belongsTo !== null ? <p data-found-owner className="text-xs text-muted-foreground">{t("aliases.found.belongsTo", { base: found.coveredBy ?? "", email: owner ?? "…" })}</p>
        : found.coveredBy && <p data-found-rule className="text-xs text-primary/80">{t("aliases.found.covered", { rule: found.coveredBy })}</p>}
      </div>
      <fieldset disabled={busy} className="flex flex-wrap items-center gap-1">
        {/* 跟着别的邮箱里的本体的加号地址，登记到这个邮箱必定失败，不给按钮 */}
        {found.belongsTo === null && <Button size="xs" aria-label={t("aliases.found.registerLabel", { address })}
          onClick={(e) => void register(e, address, found.kind)}>{t("aliases.found.register")}</Button>}
        {found.wholeDomain && <Button size="xs" variant="outline" onClick={(e) => void register(e, "*@" + domain, "domain")}>{t("aliases.found.registerDomain", { address: "*@" + domain })}</Button>}
        <Button size="xs" variant="outline" disabled={!mailbox} aria-label={t("aliases.found.viewLabel", { address })}
          onClick={() => openReceivingAccount(found.accountId, address, onOpen)}>{t("aliases.found.view")}</Button>
        <Button size="xs" variant="ghost" aria-label={t(found.dismissed ? "aliases.found.restoreLabel" : "aliases.found.dismissLabel", { address })}
          onClick={(e) => void run(e, () => api.aliasDismiss(found.accountId, address, !found.dismissed), false)}>
          {t(found.dismissed ? "aliases.found.restore" : "aliases.found.dismiss")}</Button>
      </fieldset>
    </div>
    {error && <p role="alert" className="text-xs text-destructive select-text">{error}</p>}
  </li>;
}

/** 别名簿的弹窗外壳：「更多」菜单和命令面板都能打开它。 */
export function AliasBookDialog({ options, onClose, onReturnFocus }: { options: AliasBookOptions; onClose(): void; onReturnFocus(): void }) {
  const { t } = useTranslation();
  // 关掉以后焦点回到打开前的位置；那里已经不在了，再回到 onReturnFocus 指定的按钮
  const returnFocus = useReturnFocus(true, onReturnFocus);
  return <Dialog open onOpenChange={(open) => { if (!open) onClose(); }}>
    <DialogContent showCloseButton={false} className="flex max-h-[min(92dvh,780px)] flex-col gap-0 overflow-hidden p-0 sm:max-w-[680px]"
      onCloseAutoFocus={returnFocus}>
      <header className="flex shrink-0 items-start gap-3 border-b px-5 py-4">
        <div className="grid size-9 shrink-0 place-items-center rounded-lg border border-primary/20 bg-primary/8 text-primary"><AtSign className="size-[18px]" /></div>
        <div className="min-w-0 flex-1">
          <DialogTitle className="text-[16px] font-semibold leading-5">{t("aliases.title")}</DialogTitle>
          <DialogDescription className="mt-1 text-xs leading-snug">{t("aliases.intro")}</DialogDescription>
        </div>
        <Button variant="ghost" size="icon-sm" aria-label={t("common.close")} onClick={onClose}><X /></Button>
      </header>
      <AliasBookPanel initial={options} onOpen={onClose} />
    </DialogContent>
  </Dialog>;
}
