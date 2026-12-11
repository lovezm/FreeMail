import { useDeferredValue, useMemo, useRef, useState, type ClipboardEvent, type DragEvent } from "react";
import { Copy, FileUp } from "lucide-react";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Textarea } from "@/components/ui/textarea";
import { matchAccountList, type ListMatch } from "@/features/aliases/aliasMatch";
import { useAliases } from "@/features/aliases/useAliases";
import { decodeImportBytes, ImportFileError, isImportFileName, MAX_IMPORT_FILE_BYTES } from "@/features/add-account/importFile";
// 上限沿用邮件列表批量筛选收件地址的 5000：再多文本框和对照都会卡
import { ADDRESS_LIMIT, parseAddresses } from "@/features/mail/mailSearch";
import { useReturnFocus } from "@/hooks/useReturnFocus";
import type { AccountDto, MailAlias } from "@/ipc";
import { showError } from "@/lib/errors";
import { cn } from "@/lib/utils";

/** 两个清单在窗口里各列这么多条，再多只说还有几个，复制时一并带上 */
const PREVIEW = 300;
const NO_ALIASES: MailAlias[] = [];

const hasFiles = (event: DragEvent) => Array.from(event.dataTransfer?.types ?? []).includes("Files");

interface SelectByListDialogProps {
  /** 打开时先放进文本框的地址（侧栏搜索框里粘贴进来、已经认出的那些） */
  initial: string;
  /** 全部邮箱，不是侧栏筛选后的 */
  accounts: AccountDto[];
  onConfirm(ids: number[]): void;
  onClose(): void;
  /** 取消关窗时，打开前的位置已经不在了，焦点回到这里 */
  onReturnFocus(): void;
}

/**
 * 按清单选中账号：粘贴或拖入一份地址清单，实时对照出对上的邮箱，确认后在侧栏里一并选中。
 * 别名、加号地址和整域登记换算到收信的邮箱，单独列出来；没找到的也列出来，两份都能复制。
 * 原文只把认出的地址放进文本框，别的内容不进框、不进界面状态、不写日志，关窗就丢。
 */
export function SelectByListDialog({ initial, accounts, onConfirm, onClose, onReturnFocus }: SelectByListDialogProps) {
  const { t } = useTranslation();
  const [text, setText] = useState(initial);
  const [dragging, setDragging] = useState(false);
  const confirmed = useRef(false);
  const returnFocus = useReturnFocus(true, onReturnFocus);
  const aliasQuery = useAliases();
  const aliases = aliasQuery.data ?? NO_ALIASES;
  const aliasLoading = aliasQuery.isPending;

  // 文本框跟手，对照跟在后面：几千行时打字不卡
  const deferred = useDeferredValue(text);
  const found = useMemo(() => parseAddresses(deferred), [deferred]);
  const tooMany = found.length > ADDRESS_LIMIT;
  const match = useMemo<ListMatch | null>(
    () => (tooMany ? null : matchAccountList(found, accounts, aliases)),
    [found, tooMany, accounts, aliases],
  );
  const checking = text !== deferred;
  const count = match?.ids.length ?? 0;

  function submit() {
    if (aliasLoading) return;
    // 按现在框里的内容重算一遍，不用滞后的结果
    const now = parseAddresses(text);
    if (now.length > ADDRESS_LIMIT) return;
    const result = matchAccountList(now, accounts, aliases);
    if (!result.ids.length) return;
    confirmed.current = true;
    onConfirm(result.ids);
  }

  async function copyLines(lines: string[], done: string) {
    try {
      await navigator.clipboard.writeText(lines.join("\n"));
      toast.success(t(done, { count: lines.length }));
    } catch (error) {
      showError(error, t("accounts.copyFailed"));
    }
  }

  function onPaste(event: ClipboardEvent<HTMLTextAreaElement>) {
    // 认出地址时只粘贴认出的地址，原文的其余部分（密码、备注）不进框；一个都认不出时照常粘贴。
    // 和普通粘贴一样：有选区时替换选区，没有时插在光标处。重复的地址交给对照去重，框里不删
    const pasted = parseAddresses(event.clipboardData.getData("text"));
    if (!pasted.length) return;
    event.preventDefault();
    const el = event.currentTarget;
    const { selectionStart: start, selectionEnd: end, value } = el;
    // 插在一行中间时前后补上换行，不和旁边的字连成一个地址
    const before = start > 0 && value[start - 1] !== "\n" ? "\n" : "";
    const after = end < value.length && value[end] !== "\n" ? "\n" : "";
    const insert = before + pasted.join("\n") + after;
    // 走浏览器的插入命令，⌘Z 能撤回这次粘贴；不支持时直接改值
    if (!document.execCommand("insertText", false, insert)) {
      el.setRangeText(insert, start, end, "end");
      setText(el.value);
    }
  }

  async function onDrop(event: DragEvent<HTMLDivElement>) {
    if (!hasFiles(event)) return;
    // 默认行为在这里拦：窗口上的导入拖放落在这个窗口里时不管
    event.preventDefault();
    setDragging(false);
    const files = Array.from(event.dataTransfer.files);
    const file = files[0];
    if (!file) return;
    if (!isImportFileName(file.name)) {
      toast.error(t("import.file.unsupported"));
      return;
    }
    if (file.size > MAX_IMPORT_FILE_BYTES) {
      toast.error(t("accounts.selectByList.fileTooLarge"));
      return;
    }
    let content: string;
    try {
      content = decodeImportBytes(new Uint8Array(await file.arrayBuffer())).text;
    } catch (error) {
      toast.error(t("import.file.readFailed"), { description: error instanceof ImportFileError ? error.message : t("import.readFailed") });
      return;
    }
    if (files.length > 1) toast.info(t("accounts.selectByList.fileMultiple", { name: file.name }));
    // .csv 是按逗号分栏的：每行只取第一个地址，「邮箱,密码,辅助邮箱」里的辅助邮箱不算进来
    const read = parseAddresses(content, /\.csv$/i.test(file.name));
    if (!read.length) {
      toast.error(t("accounts.selectByList.noAddress"));
      return;
    }
    // 太多时只提示，不写进文本框，免得几十万行把窗口卡住
    if (read.length > ADDRESS_LIMIT) {
      toast.error(t("accounts.selectByList.fileTooMany", { count: read.length, limit: ADDRESS_LIMIT }));
      return;
    }
    setText(read.join("\n"));
  }

  const summary = aliasLoading ? t("accounts.selectByList.aliasLoading")
    : tooMany ? t("accounts.selectByList.tooMany", { limit: ADDRESS_LIMIT, count: found.length })
      : checking ? t("accounts.selectByList.checking")
        // 一个地址都没认出：框空着时说怎么填，有内容时说没认出，不给一串 0
        : found.length === 0 ? t(deferred.trim() ? "accounts.selectByList.noneFound" : "accounts.selectByList.empty")
        : t("accounts.selectByList.summary", {
          count,
          matched: (match?.direct.length ?? 0) + (match?.viaAlias.length ?? 0),
          alias: match?.viaAlias.length ?? 0,
          missing: match?.missing.length ?? 0,
        });
  const viaAlias = match?.viaAlias ?? [];
  const missing = match?.missing ?? [];

  return (
    <Dialog open onOpenChange={(open) => { if (!open) onClose(); }}>
      <DialogContent
        data-list-drop-zone
        data-select-list-dialog
        className={cn("flex max-h-[calc(100vh-3rem)] flex-col sm:max-w-[560px]", dragging && "ring-2 ring-primary")}
        onDragOver={(event) => {
          if (!hasFiles(event)) return;
          event.preventDefault();
          event.dataTransfer.dropEffect = "copy";
          setDragging(true);
        }}
        onDragLeave={(event) => {
          if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setDragging(false);
        }}
        onDrop={(event) => void onDrop(event)}
        onCloseAutoFocus={(event) => {
          if (!confirmed.current) {
            returnFocus(event);
            return;
          }
          // 确认以后焦点交给侧栏的账号列表；清掉筛选时列表会重新挂载，等下一帧再找
          event.preventDefault();
          requestAnimationFrame(() => {
            document.querySelector<HTMLElement>("[data-shortcut-area=sidebar] [role=listbox]")?.focus({ preventScroll: true });
          });
        }}
      >
        <DialogHeader>
          <DialogTitle>{t("accounts.selectByList.title")}</DialogTitle>
          <DialogDescription>{t("accounts.selectByList.description")}</DialogDescription>
        </DialogHeader>
        <form className="flex min-h-0 min-w-0 flex-col gap-3" onSubmit={(event) => { event.preventDefault(); submit(); }}>
          <div className="relative">
            <Textarea
              autoFocus
              rows={6}
              spellCheck={false}
              autoComplete="off"
              aria-label={t("accounts.selectByList.input")}
              aria-invalid={tooMany}
              value={text}
              onChange={(event) => setText(event.target.value)}
              onPaste={onPaste}
              placeholder={t("accounts.selectByList.placeholder")}
              className="max-h-44 min-h-28 overflow-auto font-mono text-[12px] md:text-[12px]"
            />
            {dragging && (
              <div aria-hidden className="pointer-events-none absolute inset-0 grid place-items-center rounded-lg border-2 border-dashed border-primary bg-background/85 text-[12.5px] font-medium text-primary">
                <span className="flex items-center gap-1.5"><FileUp className="size-4" />{t("accounts.selectByList.dropHere")}</span>
              </div>
            )}
          </div>
          <p data-select-list-summary role="status" aria-invalid={tooMany || undefined}
            className={tooMany ? "text-xs text-destructive" : "text-xs text-muted-foreground"}>
            {summary}
          </p>
          {aliasQuery.isError && <p className="text-xs text-warn">{t("accounts.selectByList.aliasFailed")}</p>}
          <div className="scroll-thin -mr-2 grid min-h-0 gap-3 overflow-y-auto pr-2">
            {viaAlias.length > 0 && (
              <section data-select-list-alias className="grid min-w-0 gap-1">
                <div className="flex items-center justify-between gap-2">
                  <h3 className="text-[12px] font-medium">{t("accounts.selectByList.viaAliasTitle", { count: viaAlias.length })}</h3>
                  {/* 每行是「地址⇥所属邮箱」，粘进表格正好两列 */}
                  <Button type="button" variant="ghost" size="xs" data-copy="alias"
                    onClick={() => void copyLines(viaAlias.map((row) => `${row.address}\t${row.email}`), "accounts.selectByList.copiedAlias")}>
                    <Copy />{t("accounts.selectByList.copy")}
                  </Button>
                </div>
                <ul className="scroll-thin max-h-32 overflow-auto rounded-md border bg-foreground/[0.02] px-2.5 py-1.5 font-mono text-[11.5px] leading-relaxed select-text">
                  {viaAlias.slice(0, PREVIEW).map((row) => (
                    <li key={row.address} className="flex min-w-0 gap-1.5">
                      <bdi dir="ltr" className="min-w-0 truncate">{row.address}</bdi>
                      <span className="shrink-0 text-faint">→</span>
                      <bdi dir="ltr" className="min-w-0 truncate">{row.email}</bdi>
                      <span className="ml-auto shrink-0 font-sans text-[11px] text-muted-foreground">{t(`accounts.selectByList.via.${row.via}`)}</span>
                    </li>
                  ))}
                  {viaAlias.length > PREVIEW && (
                    <li className="font-sans text-muted-foreground">{t("accounts.selectByList.more", { count: viaAlias.length - PREVIEW })}</li>
                  )}
                </ul>
              </section>
            )}
            {missing.length > 0 && (
              <section data-select-list-missing className="grid min-w-0 gap-1">
                <div className="flex items-center justify-between gap-2">
                  <h3 className="text-[12px] font-medium">{t("accounts.selectByList.missingTitle", { count: missing.length })}</h3>
                  <Button type="button" variant="ghost" size="xs" data-copy="missing"
                    onClick={() => void copyLines(missing, "accounts.selectByList.copiedMissing")}>
                    <Copy />{t("accounts.selectByList.copy")}
                  </Button>
                </div>
                {/* 像邮箱的密码也会出现在这里，先看得见，再复制 */}
                <ul className="scroll-thin max-h-32 overflow-auto rounded-md border bg-foreground/[0.02] px-2.5 py-1.5 font-mono text-[11.5px] leading-relaxed select-text">
                  {missing.slice(0, PREVIEW).map((address) => <li key={address} className="truncate"><bdi dir="ltr">{address}</bdi></li>)}
                  {missing.length > PREVIEW && (
                    <li className="font-sans text-muted-foreground">{t("accounts.selectByList.more", { count: missing.length - PREVIEW })}</li>
                  )}
                </ul>
              </section>
            )}
          </div>
          <DialogFooter>
            <Button type="button" variant="outline" onClick={onClose}>{t("common.cancel")}</Button>
            <Button type="submit" data-select-list-confirm disabled={aliasLoading || tooMany || count === 0}>
              {t("accounts.selectByList.confirm", { count })}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
