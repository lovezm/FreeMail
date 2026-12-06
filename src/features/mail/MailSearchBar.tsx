import { useEffect, useMemo, useRef, useState } from "react";
import { Search, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Textarea } from "@/components/ui/textarea";
import { ADDRESS_LIMIT, parseAddresses, searching } from "./mailSearch";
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
  const [editing, setEditing] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const addressButton = useRef<HTMLButtonElement>(null);
  // 这个输入框自己提交过的文字。别处把条件改了（例如「清除筛选」）时输入框跟着变，自己提交的不回写，免得盖掉正在敲的字
  const committed = useRef(search.text);
  useEffect(() => {
    if (search.text === committed.current) return;
    committed.current = search.text;
    setDraft(search.text);
  }, [search.text]);
  function commit(text: string) {
    committed.current = text;
    setSearch({ text });
  }
  useEffect(() => {
    const text = draft.trim();
    if (text === committed.current) return;
    const timer = setTimeout(() => { committed.current = text; setSearch({ text }); }, TYPING_PAUSE);
    return () => clearTimeout(timer);
  }, [draft, setSearch]);
  function applyAddresses(addresses: string[]) {
    if (addresses.length > ADDRESS_LIMIT) {
      toast.error(t("mail.search.tooMany", { limit: ADDRESS_LIMIT }));
      return false;
    }
    setSearch({ addresses });
    if (addresses.length) toast.success(t("mail.search.addressesApplied", { count: addresses.length }));
    return true;
  }
  function clear() {
    setDraft("");
    committed.current = "";
    useReader.getState().clearSearch();
  }
  const count = search.addresses.length;
  return <div className="shrink-0 space-y-1.5 border-b px-2 py-1.5">
    <div className="relative">
      <Search aria-hidden className="pointer-events-none absolute top-1/2 left-2 size-3.5 -translate-y-1/2 text-muted-foreground" />
      <input ref={input} type="text" role="searchbox" value={draft} spellCheck={false} autoComplete="off" maxLength={200}
        aria-label={t("mail.search.label")} placeholder={t("mail.search.placeholder")} title={t("mail.search.hint")}
        onChange={(e) => setDraft(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") commit(draft.trim());
          else if (e.key === "Escape" && draft) { e.stopPropagation(); setDraft(""); commit(""); }
        }}
        onPaste={(e) => {
          // 一次粘贴进来两个以上邮箱地址：当作批量收件地址，而不是搜索词
          const found = parseAddresses(e.clipboardData.getData("text"));
          if (found.length < 2) return;
          e.preventDefault();
          applyAddresses(found);
        }}
        className="h-7 w-full min-w-0 rounded-md border border-input bg-background pr-7 pl-7 text-[12px] outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/40" />
      {draft && <button type="button" aria-label={t("mail.search.clearText")} title={t("mail.search.clearText")}
        onClick={() => { setDraft(""); commit(""); input.current?.focus(); }}
        className="absolute top-1/2 right-1 grid size-5 -translate-y-1/2 place-items-center rounded text-muted-foreground hover:bg-foreground/10 hover:text-foreground"><X className="size-3.5" /></button>}
    </div>
    <div role="group" aria-label={t("mail.search.filters")} className="flex flex-wrap items-center gap-1">
      {(["unread", "today", "verification"] as const).map((kind) => <button key={kind} type="button" aria-pressed={search[kind]}
        title={t(`mail.search.${kind}Hint`)} onClick={() => setSearch({ [kind]: !search[kind] })} className={CHIP}>{t(`mail.search.${kind}`)}</button>)}
      <button ref={addressButton} type="button" aria-pressed={count > 0} aria-haspopup="dialog" title={t("mail.search.addressesHint")}
        onClick={() => setEditing(true)} className={CHIP}>{count ? t("mail.search.addressesOn", { count }) : t("mail.search.addresses")}</button>
      {searching(search) && <button type="button" onClick={clear}
        className="ml-auto rounded px-1 text-[11.5px] text-primary underline-offset-2 hover:underline">{t("mail.search.clear")}</button>}
    </div>
    {editing && <AddressDialog initial={search.addresses} onApply={applyAddresses} onClose={() => setEditing(false)}
      onReturnFocus={() => addressButton.current?.focus()} />}
  </div>;
}

function AddressDialog({ initial, onApply, onClose, onReturnFocus }: { initial: string[]; onApply(addresses: string[]): boolean; onClose(): void; onReturnFocus(): void }) {
  const { t } = useTranslation();
  const [text, setText] = useState(() => initial.join("\n"));
  const found = useMemo(() => parseAddresses(text), [text]);
  const tooMany = found.length > ADDRESS_LIMIT;
  return <Dialog open onOpenChange={(open) => { if (!open) onClose(); }}>
    <DialogContent onCloseAutoFocus={(e) => { e.preventDefault(); onReturnFocus(); }}>
      <DialogHeader><DialogTitle>{t("mail.search.addressesTitle")}</DialogTitle>
        <DialogDescription>{t("mail.search.addressesDescription")}</DialogDescription></DialogHeader>
      <form className="grid min-w-0 gap-3" onSubmit={(e) => { e.preventDefault(); if (found.length && onApply(found)) onClose(); }}>
        <Textarea autoFocus rows={8} spellCheck={false} autoComplete="off" aria-label={t("mail.search.addressesInput")} aria-invalid={tooMany}
          value={text} onChange={(e) => setText(e.target.value)} placeholder={t("mail.search.addressesPlaceholder")}
          className="max-h-64 min-h-40 overflow-auto font-mono text-[12px] md:text-[12px]" />
        <p role="status" className={tooMany ? "text-xs text-destructive" : "text-xs text-muted-foreground"}>
          {tooMany ? t("mail.search.tooMany", { limit: ADDRESS_LIMIT }) : t("mail.search.addressesFound", { count: found.length })}</p>
        <DialogFooter>
          {initial.length > 0 && <Button type="button" variant="ghost" className="sm:mr-auto" onClick={() => { onApply([]); onClose(); }}>{t("mail.search.addressesClear")}</Button>}
          <Button type="button" variant="outline" onClick={onClose}>{t("common.cancel")}</Button>
          <Button type="submit" disabled={tooMany || !found.length}>{t("mail.search.addressesApply")}</Button>
        </DialogFooter>
      </form>
    </DialogContent>
  </Dialog>;
}
