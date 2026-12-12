import { useEffect, useMemo, useRef, useState } from "react";
import { ChevronDown, Search, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { DropdownMenu, DropdownMenuContent, DropdownMenuLabel, DropdownMenuRadioGroup, DropdownMenuRadioItem, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { Textarea } from "@/components/ui/textarea";
import { useShortcut } from "@/features/commands/useShortcut";
import { cn } from "@/lib/utils";
import { ADDRESS_LIMIT, PERIODS, parseAddresses, searching, type MailPeriod } from "./mailSearch";
import { useReader } from "./useMailbox";

/** 停止输入这么久才去查，免得每敲一个字查一次 */
const TYPING_PAUSE = 250;
const CHIP = "rounded-md border border-transparent px-1.5 py-0.5 text-[11.5px] text-muted-foreground hover:bg-foreground/5 aria-pressed:border-primary/25 aria-pressed:bg-primary/10 aria-pressed:font-semibold aria-pressed:text-primary";

/** 邮件列表上方的搜索框和快速筛选。条件对当前范围里的所有邮箱生效。 */
export function MailSearchBar() {
  const { t } = useTranslation();
  const search = useReader((s) => s.search);
  const setSearch = useReader((s) => s.setSearch);
  const [draft, setDraft] = useState(search.text);
  // 输入法还在组字：这时候框里的拼音不是要搜的词
  const [composing, setComposing] = useState(false);
  // 批量收件地址的对话框开着时，里面要先填上的文字
  const [editing, setEditing] = useState<string | null>(null);
  const input = useRef<HTMLInputElement>(null);
  // 按 / 聚焦搜索框并选中里面的字，接着打字就是新的搜索词
  useShortcut("focusSearch", () => {
    const el = input.current;
    if (!el) return false;
    el.focus();
    el.select();
  });
  const addressButton = useRef<HTMLButtonElement>(null);
  // 这个输入框自己提交过的文字。别处把条件改了（例如「清除筛选」）时输入框跟着变，自己提交的不回写，免得盖掉正在敲的字
  const committed = useRef(search.text);
  useEffect(() => {
    if (search.text === committed.current) return;
    committed.current = search.text;
    setDraft(search.text);
  }, [search.text]);
  function commit(text: string) {
    if (text === committed.current) return;
    committed.current = text;
    setSearch({ text });
  }
  useEffect(() => {
    const text = draft.trim();
    if (composing || text === committed.current) return;
    const timer = setTimeout(() => { if (text !== committed.current) { committed.current = text; setSearch({ text }); } }, TYPING_PAUSE);
    return () => clearTimeout(timer);
  }, [draft, composing, setSearch]);
  // 「清除筛选」（这里的和空状态里的是同一个动作）：连框里还没生效的字和等着提交的定时器一起清掉
  const cleared = useReader((s) => s.cleared);
  const seenCleared = useRef(cleared);
  useEffect(() => {
    if (cleared === seenCleared.current) return;
    seenCleared.current = cleared;
    committed.current = "";
    setDraft("");
  }, [cleared]);
  function applyAddresses(addresses: string[]) {
    setSearch({ addresses });
    if (addresses.length) toast.success(t("mail.search.addressesApplied", { count: addresses.length }));
  }
  const count = search.addresses.length;
  /** 开关式的快速筛选按钮 */
  const chip = (kind: "unread" | "verification" | "attachments") => <button type="button" aria-pressed={search[kind]}
    title={t(`mail.search.${kind}Hint`)} onClick={() => setSearch({ [kind]: !search[kind] })} className={CHIP}>{t(`mail.search.${kind}`)}</button>;
  return <div className="shrink-0 space-y-1.5 border-b px-2 py-1.5">
    <div className="relative">
      <Search aria-hidden className="pointer-events-none absolute top-1/2 left-2 size-3.5 -translate-y-1/2 text-muted-foreground" />
      <input ref={input} type="text" role="searchbox" value={draft} spellCheck={false} autoComplete="off" maxLength={200}
        aria-label={t("mail.search.label")} aria-keyshortcuts="/" placeholder={t("mail.search.placeholder")} title={t("mail.search.hint")}
        onChange={(e) => setDraft(e.target.value)}
        onCompositionStart={() => setComposing(true)} onCompositionEnd={() => setComposing(false)}
        onKeyDown={(e) => {
          // 组字时的回车是选字、Esc 是取消候选，都不是给搜索框的
          if (e.nativeEvent.isComposing || e.keyCode === 229) return;
          if (e.key === "Enter") commit(e.currentTarget.value.trim());
          else if (e.key === "Escape" && draft) { e.stopPropagation(); setDraft(""); commit(""); }
        }}
        onPaste={(e) => {
          // 一次粘贴进来两个以上邮箱地址：当作批量收件地址，而不是搜索词。
          // 先在对话框里把认出的地址列出来，确认以后才筛选：清单里要是混着密码，这里看得见
          const found = parseAddresses(e.clipboardData.getData("text"));
          if (found.length < 2) return;
          e.preventDefault();
          setEditing(found.join("\n"));
        }}
        className="h-7 w-full min-w-0 rounded-md border border-input bg-background pr-7 pl-7 text-[12px] outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/40" />
      {draft && <button type="button" aria-label={t("mail.search.clearText")} title={t("mail.search.clearText")}
        onClick={() => { setDraft(""); commit(""); input.current?.focus(); }}
        className="absolute top-1/2 right-1 grid size-5 -translate-y-1/2 place-items-center rounded text-muted-foreground hover:bg-foreground/10 hover:text-foreground"><X className="size-3.5" /></button>}
    </div>
    <div role="group" aria-label={t("mail.search.filters")} className="flex flex-wrap items-center gap-1">
      {chip("unread")}
      <PeriodFilter value={search.period} onChange={(period) => setSearch({ period })} />
      {chip("verification")}
      {chip("attachments")}
      <button ref={addressButton} type="button" aria-pressed={count > 0} aria-haspopup="dialog" title={t("mail.search.addressesHint")}
        onClick={() => setEditing(search.addresses.join("\n"))} className={CHIP}>{count ? t("mail.search.addressesOn", { count }) : t("mail.search.addresses")}</button>
      {/* 只看这个发件人：从右键菜单或阅读窗格设上，这里只显示和清除。地址放在 bdi 里，过长时截断，鼠标停留看完整地址 */}
      {search.from !== null && <span data-mail-from title={t("mail.search.fromHint", { address: search.from })}
        className="inline-flex max-w-56 min-w-0 items-center gap-0.5 rounded-md border border-primary/25 bg-primary/10 py-0.5 pr-0.5 pl-1.5 text-[11.5px] font-semibold text-primary">
        <span className="shrink-0">{t("mail.search.fromLabel")}</span><bdi dir="ltr" className="min-w-0 truncate">{search.from}</bdi>
        <button type="button" data-mail-from-clear aria-label={t("mail.search.fromClear")} title={t("mail.search.fromClear")}
          onClick={() => { setSearch({ from: null }); input.current?.focus(); }}
          className="grid size-4 shrink-0 place-items-center rounded text-primary/80 hover:bg-primary/15 hover:text-primary"><X className="size-3" /></button>
      </span>}
      {(searching(search) || !!draft) && <button type="button" onClick={() => useReader.getState().clearSearch()}
        className="ml-auto rounded px-1 text-[11.5px] text-primary underline-offset-2 hover:underline">{t("mail.search.clear")}</button>}
    </div>
    {editing !== null && <AddressDialog initial={editing} filtering={count > 0} onApply={applyAddresses} onClose={() => setEditing(null)}
      onReturnFocus={() => addressButton.current?.focus()} />}
  </div>;
}

/** 按收到的时间筛选：小下拉，选中后按钮上写所选时段；清除按钮单独放在旁边，不能套在触发按钮里 */
function PeriodFilter({ value, onChange }: { value: MailPeriod | null; onChange(period: MailPeriod | null): void }) {
  const { t } = useTranslation();
  const trigger = useRef<HTMLButtonElement>(null);
  return <span className="inline-flex items-center">
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <button ref={trigger} type="button" data-mail-period aria-pressed={value !== null} title={t("mail.search.period.hint")}
          className={cn(CHIP, "inline-flex items-center gap-0.5")}>
          {value === null ? t("mail.search.period.label") : t(`mail.search.period.short.${value}`)}<ChevronDown aria-hidden className="size-3" />
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="w-48">
        <DropdownMenuLabel>{t("mail.search.period.menu")}</DropdownMenuLabel>
        <DropdownMenuRadioGroup value={value ?? ""} onValueChange={(v) => onChange(PERIODS.find((p) => p === v) ?? null)}>
          <DropdownMenuRadioItem value="" data-mail-period-option="">{t("mail.search.period.any")}</DropdownMenuRadioItem>
          {PERIODS.map((p) => <DropdownMenuRadioItem key={p} value={p} data-mail-period-option={p}>{t(`mail.search.period.options.${p}`)}</DropdownMenuRadioItem>)}
        </DropdownMenuRadioGroup>
      </DropdownMenuContent>
    </DropdownMenu>
    {/* 清除按钮点完自己就消失了，焦点放回触发按钮 */}
    {value !== null && <button type="button" data-mail-period-clear aria-label={t("mail.search.period.clear")} title={t("mail.search.period.clear")}
      onClick={() => { onChange(null); trigger.current?.focus(); }}
      className="grid size-5 place-items-center rounded text-muted-foreground hover:bg-foreground/10 hover:text-foreground"><X className="size-3" /></button>}
  </span>;
}

/** 认出的地址在对话框里最多列这么多个，再多只说还有几个 */
const PREVIEW = 300;

function AddressDialog({ initial, filtering, onApply, onClose, onReturnFocus }: { initial: string; filtering: boolean; onApply(addresses: string[]): void; onClose(): void; onReturnFocus(): void }) {
  const { t } = useTranslation();
  const [text, setText] = useState(initial);
  const found = useMemo(() => parseAddresses(text), [text]);
  const tooMany = found.length > ADDRESS_LIMIT;
  // 框里清空了再点筛选，等于不再按收件地址筛选
  const usable = !tooMany && (found.length > 0 || filtering);
  return <Dialog open onOpenChange={(open) => { if (!open) onClose(); }}>
    <DialogContent onCloseAutoFocus={(e) => { e.preventDefault(); onReturnFocus(); }}>
      <DialogHeader><DialogTitle>{t("mail.search.addressesTitle")}</DialogTitle>
        <DialogDescription>{t("mail.search.addressesDescription")}</DialogDescription></DialogHeader>
      <form className="grid min-w-0 gap-3" onSubmit={(e) => { e.preventDefault(); if (usable) { onApply(found); onClose(); } }}>
        <Textarea autoFocus rows={6} spellCheck={false} autoComplete="off" aria-label={t("mail.search.addressesInput")} aria-invalid={tooMany}
          value={text} onChange={(e) => setText(e.target.value)} placeholder={t("mail.search.addressesPlaceholder")}
          className="max-h-44 min-h-28 overflow-auto font-mono text-[12px] md:text-[12px]" />
        <p role="status" className={tooMany ? "text-xs text-destructive" : "text-xs text-muted-foreground"}>
          {tooMany ? t("mail.search.tooMany", { limit: ADDRESS_LIMIT }) : t("mail.search.addressesFound", { count: found.length })}</p>
        {/* 把认出的地址列出来：清单里混着长得像邮箱的密码时，在这里能看到，删掉再筛选 */}
        {found.length > 0 && !tooMany && <ul aria-label={t("mail.search.addressesList")} className="scroll-thin max-h-32 overflow-auto rounded-md border bg-foreground/[0.02] px-2.5 py-1.5 font-mono text-[11.5px] leading-relaxed select-text">
          {found.slice(0, PREVIEW).map((address) => <li key={address} className="truncate"><bdi dir="ltr">{address}</bdi></li>)}
          {found.length > PREVIEW && <li className="font-sans text-muted-foreground">{t("mail.search.addressesMore", { count: found.length - PREVIEW })}</li>}
        </ul>}
        <DialogFooter>
          {filtering && <Button type="button" variant="ghost" className="sm:mr-auto" onClick={() => { onApply([]); onClose(); }}>{t("mail.search.addressesClear")}</Button>}
          <Button type="button" variant="outline" onClick={onClose}>{t("common.cancel")}</Button>
          <Button type="submit" disabled={!usable}>{t("mail.search.addressesApply")}</Button>
        </DialogFooter>
      </form>
    </DialogContent>
  </Dialog>;
}
