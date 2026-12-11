// 命令面板本身：搜命令，或者输入邮箱地址、别名、分组名直接跳过去。单独分块，启动后空闲时提前加载（见 CommandPalette.tsx）。
// 执行时先关面板，等面板交还焦点的那一刻再执行，免得和要打开的对话框抢焦点。

import { useDeferredValue, useEffect, useId, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { AtSign, Check, FolderOpen, Mail, Search } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { ACCOUNTS_KEY, useAccounts } from "@/hooks/useAccounts";
import { useGroups } from "@/hooks/useGroups";
import type { AccountDto, GroupDto, MailAlias } from "@/ipc";
import { resolveAddress, splitAddress } from "@/features/aliases/aliasMatch";
import { openReceivingAccount, useAliases } from "@/features/aliases/useAliases";
import { isMac } from "@/lib/platform";
import { useUi } from "@/stores/ui";
import { arrangeResults, buildJumpIndex, normalizeText, type JumpEntry, type Searchable } from "./commandSearch";
import { Keys } from "./Keys";
import { ariaShortcut, matchShortcut, shortcutDef, type Combo } from "./shortcuts";
import { useCommands, type Command } from "./useCommands";

const NO_ACCOUNTS: AccountDto[] = [];
const NO_GROUPS: GroupDto[] = [];
const NO_ALIASES: MailAlias[] = [];

type SearchCommand = Command & Searchable;
type Option =
  | { key: string; kind: "command"; command: SearchCommand }
  | { key: string; kind: "jump"; entry: JumpEntry };
/** 要执行的动作；关掉面板以后再跑 */
type Job = { run(): void; focusAfter?: "mailList" };

// 跳转索引跟着账号、分组和别名数据缓存：数据没变时再打开面板不用重建
let indexCache: { accounts: readonly AccountDto[]; groups: readonly GroupDto[]; aliases: readonly MailAlias[]; label: string; index: ReturnType<typeof buildJumpIndex> } | null = null;
function jumpIndex(accounts: readonly AccountDto[], groups: readonly GroupDto[], aliases: readonly MailAlias[], label: string) {
  if (indexCache?.accounts !== accounts || indexCache.groups !== groups || indexCache.aliases !== aliases || indexCache.label !== label) {
    indexCache = { accounts, groups, aliases, label, index: buildJumpIndex(accounts, groups, label, aliases) };
  }
  return indexCache.index;
}

/**
 * 输入的是一个完整地址、又没有完全相同的邮箱或别名，但靠加号或整域登记能找到收信邮箱时，补一条"查看寄给它的邮件"。
 */
function resolvedEntry(query: string, index: ReturnType<typeof buildJumpIndex>, accounts: readonly AccountDto[], aliases: readonly MailAlias[], t: TFunction): JumpEntry | null {
  const text = query.trim().toLowerCase();
  if (!text || /\s/.test(text) || !splitAddress(text) || text.startsWith("*@")) return null;
  if (index.accounts.some((entry) => entry.primary === text) || index.aliases.some((entry) => entry.primary === text)) return null;
  const found = resolveAddress(text, accounts, aliases);
  if (!found?.recipient || (found.via !== "plus" && found.via !== "domain")) return null;
  const mailbox = accounts.find((account) => account.id === found.accountId);
  if (!mailbox) return null;
  return { kind: "alias", id: found.accountId, label: t("commands.viewMailTo", { address: text }), address: found.recipient,
    detail: "→ " + mailbox.email, count: 0, primary: text, secondary: "" };
}

type Section = { key: string; label: string; options: Option[] };
const jumpKey = (entry: JumpEntry) => entry.kind === "alias" ? `alias:${entry.address}` : `${entry.kind}:${entry.id ?? "none"}`;
/** 显示出来的几节：查询为空时命令按邮件、查看、管理分开列。extra 是靠加号或整域登记找到的那一条，放在别名一节最前面 */
function sectionsOf(result: ReturnType<typeof arrangeResults<SearchCommand>>, empty: boolean, t: TFunction, extra: JumpEntry | null = null): Section[] {
  const out: Section[] = [];
  const toOption = (command: SearchCommand): Option => ({ key: "c:" + command.id, kind: "command", command });
  const toJump = (entry: JumpEntry): Option => ({ key: jumpKey(entry), kind: "jump", entry });
  for (const section of result.sections) {
    if (section.key === "commands") {
      if (empty) {
        for (const part of ["mail", "view", "manage"] as const) {
          const items = section.items.filter((command) => command.section === part);
          if (items.length) out.push({ key: part, label: t(`commands.sections.${part}`), options: items.map(toOption) });
        }
      } else out.push({ key: "commands", label: t("commands.sections.commands"), options: section.items.map(toOption) });
    } else {
      out.push({ key: section.key, label: t(`commands.sections.${section.key}`), options: section.items.map(toJump) });
    }
  }
  if (extra) {
    const aliases = out.find((section) => section.key === "aliases");
    if (aliases) aliases.options.unshift({ ...toJump(extra), key: "resolved:" + extra.address });
    else {
      const after = out.findIndex((section) => section.key === "accounts") + 1;
      out.splice(after, 0, { key: "aliases", label: t("commands.sections.aliases"), options: [{ ...toJump(extra), key: "resolved:" + extra.address }] });
    }
  }
  return out;
}

const FOOTER: { combo: Combo[]; label: string }[] = [
  { combo: [{ key: "ArrowUp" }, { key: "ArrowDown" }], label: "commands.footer.move" },
  { combo: [{ key: "Enter" }], label: "commands.footer.run" },
  { combo: [{ key: "Escape" }], label: "commands.footer.close" },
];

export default function PaletteDialog() {
  const { t } = useTranslation();
  const ids = useId();
  const qc = useQueryClient();
  const close = useUi((s) => s.closePalette);
  const commands = useCommands();
  const accounts = useAccounts().data ?? NO_ACCOUNTS;
  const groups = useGroups().data ?? NO_GROUPS;
  const aliases = useAliases().data ?? NO_ALIASES;
  // 打开前焦点在哪里：执行完命令后还给它
  const [before] = useState(() => document.activeElement);
  const pending = useRef<Job | null>(null);
  const [text, setText] = useState("");
  const [query, setQuery] = useState("");
  // 输入法还在组字：框里的拼音不是要搜的词
  const composing = useRef(false);
  const deferred = useDeferredValue(query);
  const [active, setActive] = useState(0);
  const [confirming, setConfirming] = useState<SearchCommand | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);

  const searchable = useMemo(() => commands.map((command): SearchCommand => ({
    ...command, primary: normalizeText(command.title), secondary: normalizeText(command.keywords),
  })), [commands]);
  const index = jumpIndex(accounts, groups, aliases, t("groups.ungrouped"));
  const search = (q: string) => arrangeResults({ commands: searchable, accounts: index.accounts, groups: index.groups, aliases: index.aliases }, q);
  const result = useMemo(() => arrangeResults({ commands: searchable, accounts: index.accounts, groups: index.groups, aliases: index.aliases }, deferred),
    [searchable, index, deferred]);
  const extra = useMemo(() => resolvedEntry(deferred, index, accounts, aliases, t), [deferred, index, accounts, aliases, t]);
  const sections = useMemo(() => sectionsOf(result, !deferred.trim(), t, extra), [result, deferred, t, extra]);
  const options = useMemo(() => sections.flatMap((section) => section.options), [sections]);
  const current = Math.min(active, options.length - 1);
  const optionId = (at: number) => `${ids}-option-${at}`;

  // 换了查询就回到第一项
  useEffect(() => setActive(0), [deferred]);
  // 从确认视图回到列表时，焦点回到输入框。打开时不用管：对话框自己会把焦点放进第一个输入框，
  // 这里要是抢先聚焦，对话框就记不住打开前焦点在哪里了
  const wasConfirming = useRef(false);
  useEffect(() => {
    if (wasConfirming.current && !confirming) input.current?.focus();
    wasConfirming.current = !!confirming;
  }, [confirming]);
  useEffect(() => {
    if (current < 0) return;
    listRef.current?.querySelector(`[id="${optionId(current)}"]`)?.scrollIntoView({ block: "nearest" });
  });

  function execute(job: Job) {
    pending.current = job;
    close();
  }

  function choose(option: Option | undefined) {
    if (!option) return;
    if (option.kind === "command") {
      const { command } = option;
      if (command.disabled) return;
      if (command.confirm) { setConfirming(command); return; }
      // 要在按键或点击的当下写剪贴板的命令：先执行再关面板，不等关闭动画
      if (command.immediate) { command.run(); close(); return; }
      execute(command);
      return;
    }
    const { entry } = option;
    if (entry.kind === "group") {
      execute({ run: () => useUi.getState().showGroupMailbox(entry.id), focusAfter: "mailList" });
      return;
    }
    if (entry.kind === "alias") {
      execute({
        focusAfter: "mailList",
        run: () => {
          // 面板开着的时候收信邮箱可能被删了
          const exists = entry.id !== null && qc.getQueryData<AccountDto[]>(ACCOUNTS_KEY)?.some((account) => account.id === entry.id);
          if (!exists || entry.id === null || !entry.address) { toast.error(t("commands.accountGone")); return; }
          openReceivingAccount(entry.id, entry.address, () => {});
        },
      });
      return;
    }
    const id = entry.id;
    execute({
      focusAfter: "mailList",
      run: () => {
        // 面板开着的时候邮箱可能被删了
        const exists = id !== null && qc.getQueryData<AccountDto[]>(ACCOUNTS_KEY)?.some((account) => account.id === id);
        if (!exists || id === null) { toast.error(t("commands.accountGone")); return; }
        useUi.getState().reveal(id);
      },
    });
  }

  function onKeyDown(e: KeyboardEvent<HTMLDivElement>) {
    // 组字时的回车是选字、方向键是挑候选，都不是给面板的
    if (e.nativeEvent.isComposing || e.keyCode === 229) return;
    if (matchShortcut(e.nativeEvent, isMac)?.def.id === "palette") {
      e.preventDefault();
      close();
      return;
    }
    if (confirming) return;
    if (e.key === "Enter") {
      e.preventDefault();
      // 打得快、结果还没跟上时，按现在框里的字重新查一次，执行第一项，不执行上一次结果里的。
      // 要排在「没有结果」的判断前面：上一次的结果是空的，现在框里的字却可能查得到
      if (query !== deferred) choose(sectionsOf(search(query), !query.trim(), t, resolvedEntry(query, index, accounts, aliases, t))[0]?.options[0]);
      else choose(options[current]);
      return;
    }
    if (!options.length) return;
    const last = options.length - 1;
    let next: number | null = null;
    if (e.key === "ArrowDown") next = current >= last ? 0 : current + 1;
    else if (e.key === "ArrowUp") next = current <= 0 ? last : current - 1;
    else if (e.key === "Home") next = 0;
    else if (e.key === "End") next = last;
    if (next === null) return;
    e.preventDefault();
    setActive(next);
  }

  return <Dialog open onOpenChange={(open) => { if (!open) close(); }}>
    <DialogContent data-command-palette showCloseButton={false}
      className="top-[14%] translate-y-0 gap-0 overflow-hidden p-0 sm:max-w-[560px]"
      onKeyDown={onKeyDown}
      onEscapeKeyDown={(e) => {
        // 确认视图里按 Esc 回到列表，不关面板
        if (!confirming) return;
        e.preventDefault();
        setConfirming(null);
      }}
      onCloseAutoFocus={(e) => {
        // 对话框默认把焦点还给触发按钮，面板没有触发按钮，自己还给打开前的位置
        e.preventDefault();
        if (before instanceof HTMLElement && before.isConnected) before.focus({ preventScroll: true });
        const job = pending.current;
        if (!job) return;
        pending.current = null;
        // 焦点先还回去再执行：命令打开的对话框关掉时，焦点也就回到这里
        job.run();
        if (job.focusAfter === "mailList") {
          requestAnimationFrame(() => document.querySelector<HTMLElement>("[data-mail-list]")?.focus({ preventScroll: true }));
        }
      }}>
      <DialogTitle className="sr-only">{t("commands.title")}</DialogTitle>
      <DialogDescription className="sr-only">{t("commands.description")}</DialogDescription>
      {confirming?.confirm ? <div data-command-confirm className="grid gap-3 p-4">
        {/* 切到确认视图时对话框没有重新打开，读屏只读新拿到焦点的按钮：按钮的说明指向问题和范围 */}
        <p id={`${ids}-confirm-text`} className="text-[13.5px] font-medium">{confirming.confirm.text}</p>
        <p id={`${ids}-confirm-detail`} className="text-[12px] text-muted-foreground">{confirming.confirm.detail}</p>
        <div className="flex justify-end gap-2">
          <Button variant="outline" size="sm" onClick={() => setConfirming(null)}>{t("commands.back")}</Button>
          <Button size="sm" autoFocus aria-describedby={`${ids}-confirm-text ${ids}-confirm-detail`}
            onClick={() => execute(confirming)}>{confirming.confirm.button}</Button>
        </div>
      </div> : <>
        <div className="relative border-b">
          <Search aria-hidden className="pointer-events-none absolute top-1/2 left-3.5 size-4 -translate-y-1/2 text-muted-foreground" />
          <input ref={input} type="text" role="combobox" value={text} maxLength={200} spellCheck={false} autoComplete="off"
            aria-label={t("commands.placeholder")} placeholder={t("commands.placeholder")}
            aria-expanded={options.length > 0} aria-controls={`${ids}-list`} aria-autocomplete="list"
            aria-activedescendant={current >= 0 ? optionId(current) : undefined}
            onChange={(e) => {
              setText(e.target.value);
              if (!composing.current) setQuery(e.target.value);
            }}
            onCompositionStart={() => { composing.current = true; }}
            onCompositionEnd={(e) => { composing.current = false; setQuery(e.currentTarget.value); }}
            className="h-11 w-full bg-transparent pr-4 pl-10 text-[13.5px] outline-none placeholder:text-muted-foreground" />
        </div>
        <div ref={listRef} className="scroll-thin max-h-[min(420px,60dvh)] overflow-y-auto p-1.5">
          <div id={`${ids}-list`} role="listbox" aria-label={t("commands.listLabel")}>
            {sections.map((section) => <div key={section.key} role="group" aria-labelledby={`${ids}-${section.key}`} data-command-section={section.key}>
              <div id={`${ids}-${section.key}`} className="px-2 pt-2 pb-1 text-[11px] font-medium text-muted-foreground">{section.label}</div>
              {section.options.map((option) => {
                const at = options.indexOf(option);
                return <PaletteOption key={option.key} id={optionId(at)} option={option} selected={at === current}
                  onPoint={() => setActive(at)} onChoose={() => choose(option)} />;
              })}
            </div>)}
          </div>
          {!options.length && <p role="status" data-command-empty className="px-3 py-8 text-center text-[12.5px] text-muted-foreground">{t("commands.empty")}</p>}
          {result.moreGroups > 0 && <p data-command-more-groups className="px-2.5 pt-1 pb-1.5 text-[11.5px] text-muted-foreground">{t("commands.moreGroups", { count: result.moreGroups })}</p>}
          {result.moreAccounts > 0 && <p data-command-more className="px-2.5 pt-1 pb-1.5 text-[11.5px] text-muted-foreground">{t("commands.moreAccounts", { count: result.moreAccounts })}</p>}
          {result.moreAliases > 0 && <p data-command-more-aliases className="px-2.5 pt-1 pb-1.5 text-[11.5px] text-muted-foreground">{t("commands.moreAliases", { count: result.moreAliases })}</p>}
        </div>
        <div aria-hidden className="flex items-center gap-3 border-t bg-muted/30 px-3 py-1.5 text-[11px] text-muted-foreground">
          {FOOTER.map((item) => <span key={item.label} className="flex items-center gap-1">
            {item.combo.map((combo, n) => <Keys key={n} combo={combo} />)}{t(item.label)}</span>)}
        </div>
      </>}
    </DialogContent>
  </Dialog>;
}

function PaletteOption({ id, option, selected, onPoint, onChoose }: { id: string; option: Option; selected: boolean; onPoint(): void; onChoose(): void }) {
  const { t } = useTranslation();
  const row = "flex min-h-8 cursor-default items-center gap-2.5 rounded-md px-2.5 py-1.5 text-[13px] aria-disabled:opacity-55 aria-selected:bg-accent aria-selected:text-accent-foreground";
  const shared = {
    id, role: "option", "aria-selected": selected,
    // 点选项时焦点留在输入框里
    onMouseDown: (e: { preventDefault(): void }) => e.preventDefault(),
    onMouseMove: () => { if (!selected) onPoint(); },
    onClick: onChoose,
  } as const;
  if (option.kind === "jump") {
    const { entry } = option;
    const Icon = entry.kind === "account" ? Mail : entry.kind === "alias" ? AtSign : FolderOpen;
    return <div {...shared} className={row}
      data-jump-account={entry.kind === "account" ? entry.id ?? undefined : undefined}
      data-jump-alias={entry.kind === "alias" ? entry.address : undefined}
      data-jump-group={entry.kind === "group" ? entry.id ?? "none" : undefined}>
      <Icon aria-hidden className="size-4 shrink-0 text-muted-foreground" />
      <span className="min-w-0 flex-1 truncate"><bdi>{entry.label}</bdi></span>
      <span className="shrink-0 truncate text-[11.5px] text-muted-foreground">
        {entry.kind === "group" ? t("commands.groupCount", { count: entry.count }) : entry.detail}</span>
    </div>;
  }
  const { command } = option;
  const def = command.shortcut ? shortcutDef(command.shortcut) : null;
  // 开关类写「已开启」，几选一的（文件夹）写「当前」
  const state = command.checked !== undefined ? (command.checked ? "on" : "off") : command.current ? "current" : undefined;
  return <div {...shared} className={row} data-command={command.id}
    aria-disabled={command.disabled ? true : undefined}
    aria-keyshortcuts={def ? ariaShortcut(def, isMac) : undefined}
    data-command-state={state}>
    <span className="grid min-w-0 flex-1">
      <span className="truncate">{command.title}</span>
      {command.disabled && <span className="truncate text-[11px] text-muted-foreground">{command.disabled}</span>}
    </span>
    {(state === "on" || state === "current") && <span className="flex shrink-0 items-center gap-1 text-[11px] text-primary">
      <Check aria-hidden className="size-3.5" />{t(state === "on" ? "commands.on" : "commands.current")}</span>}
    {def && <Keys combo={def.combos[0]} />}
  </div>;
}
