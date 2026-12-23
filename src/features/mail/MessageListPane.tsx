import { useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react";
import { toast } from "sonner";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Check, ChevronDown, ChevronLeft, ChevronRight, ClipboardCopy, Copy, Download, FileOutput, Forward, KeyRound, Mail, MailOpen, Paperclip, RefreshCcw, SearchX, Timer, Trash2, ShieldAlert, Inbox, LoaderCircle, Plus, Settings2, Table2, TriangleAlert, UserRoundSearch } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { Button } from "@/components/ui/button";
import { ContextMenu, ContextMenuContent, ContextMenuGroup, ContextMenuItem, ContextMenuLabel, ContextMenuSeparator, ContextMenuTrigger } from "@/components/ui/context-menu";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuLabel, DropdownMenuSeparator, DropdownMenuShortcut, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { ForwardMail, TrashMail, type MailAction } from "./MailActionDialogs";
import { chosenMarks, currentMailId, emptyMailSelection, followReading, keyboardTargets, mailMenuSnapshot, openedMail, ownersOfSelectedMail, pickMail, pruneMailSelection, seenToggle, stepMail } from "./mailSelection";
import { PaneHeader } from "@/components/app/PaneHeader";
import { StatusDot } from "@/features/accounts/StatusDot";
import { aliasVia, recipientOptions } from "@/features/aliases/aliasMatch";
import { FOUND_KEY, useAliases } from "@/features/aliases/useAliases";
import { useAccounts, ACCOUNTS_KEY } from "@/hooks/useAccounts";
import { useGroups } from "@/hooks/useGroups";
import { api, type AccountDto, type MailAlias, type MailFolder, type MailQuery, type MailScope, type MailRow } from "@/ipc";
import { accountIssue, accountLabel, issueBannerActions, showIssueBanner, statusOf } from "@/lib/account";
import { cn } from "@/lib/utils";
import { errorMessage } from "@/lib/errors";
import { useUi } from "@/stores/ui";
import { AccountIssueBanner } from "./AccountIssueBanner";
import { AccountState, MultiSelectionState } from "./AccountState";
import { EmptyState } from "./EmptyState";
import { MailSearchBar } from "./MailSearchBar";
import { onlyPeriod, sinceFor, toMailQuery } from "./mailSearch";
import { MailTime } from "./MailTime";
import { copyLatestCode, copyLatestLink, copyMailCode, RowVerification } from "./MailVerification";
import { ReceiveSettingsDialog } from "./ReceiveSettingsDialog";
import { ReceiveStrips } from "./ReceiveJobStrip";
import { useJobStatus, useMarkAllRead, useMarkSeen, useReader, useReceiveCurrent, useStartReceive } from "./useMailbox";
import { CodeWatchStrip } from "./CodeWatchStrip";
import { WATCH_SECONDS, watchBlock, type WatchBlock } from "./codeWatch";
import { rememberedSeconds, useStartWatch, useWatchStatus } from "./useCodeWatch";
import { useShortcut } from "@/features/commands/useShortcut";
import { ariaShortcut, comboText, shortcutDef } from "@/features/commands/shortcuts";
import { isMac } from "@/lib/platform";
import { senderAddress, senderLabel, visibleText } from "@/lib/mailAddress";
import { copySenderAddress, showOnlySender } from "./senderActions";
import { useClockValue } from "@/hooks/useMinuteClock";

const NO_MAIL: MailRow[] = [];
const PAGE_SIZE = 50;
/** 按住 J、K 不放时只挪焦点：松开（这么久没有新的重复按键）以后才打开停下的那封 */
const HOLD_PAUSE = 150;
/** 邮件列表容器上写明可以用的键，读屏能读出来 */
const LIST_KEYS = (["mailNext", "mailPrev", "mailToggleSeen", "mailCopyCode", "mailCopyLatestCode", "mailCopyLatestLink", "mailDelete"] as const).map((id) => ariaShortcut(shortcutDef(id), isMac)).join(" ");
/** 复制最新验证码的按键，按平台写，例如 ⇧C 或 Shift+C */
const LATEST_KEY = comboText(shortcutDef("mailCopyLatestCode").combos[0], isMac);
const WATCH_KEY_TEXT = comboText(shortcutDef("mailWatch").combos[0], isMac);
const WATCH_ARIA = ariaShortcut(shortcutDef("mailWatch"), isMac);

/** 不能开始等验证码的原因，写给人看的 */
function watchBlockText(t: TFunction, block: WatchBlock): string {
  if (block.key === "noScope") return t("shortcuts.noScope");
  if (block.key === "busy") return t("shortcuts.watchBusy");
  return t("mail.watch.tooMany", { count: block.count });
}

/** 标题按当前范围切换，但任务指示始终跟踪全局的后台任务。 */
export function MessageListPane() {
  const { t } = useTranslation();
  const accountQuery = useAccounts();
  const groups = useGroups().data;
  // 「收取邮件」按钮、R 键和命令面板共用同一套范围和禁用条件
  const receiver = useReceiveCurrent();
  const { scope, folder, members } = receiver;
  const setFolder = useReader((s) => s.setFolder);
  const single = scope.kind === "accounts" && members.length === 1 ? members[0] : null;
  // 点开了一个邮箱：它的新邮件都看到了，侧栏数字清零。看着它的时候又收到的也一样
  const viewing = single?.id;
  const unviewed = (single?.fresh ?? 0) > 0;
  useEffect(() => {
    if (viewing !== undefined && unviewed) void api.accountMarkViewed([viewing]).catch(() => {});
  }, [viewing, unviewed]);
  // 只看单个账号、而且别名簿里有它的别名时，可以按收件地址筛选
  const aliases = useAliases().data;
  const filter = useReader((s) => s.recipient);
  const setRecipient = useReader((s) => s.setRecipient);
  const recipient = single && filter?.accountId === single.id ? filter.address : null;
  const options = useMemo(() => single ? recipientOptions(aliases ?? [], single.id, recipient, (address) => t("aliases.wholeDomainOption", { address })) : [],
    [aliases, single, recipient, t]);
  const search = useReader((s) => s.search);
  const jumps = useReader((s) => s.jumps);
  // 起点只在真变了时才变：「今天」「最近 7 天」跨零点时换，「最近 15 分钟」每分钟换；不按时间筛选时一直是 null，不重绘
  const since = useClockValue((now) => sinceFor(search.period, now));
  const query = useMemo(() => toMailQuery(search, since), [search, since]);
  // 列表的身份按所选时段算，不按起点算：起点每分钟往后挪时列表不能整个重建
  const listKey = JSON.stringify([scope, folder, recipient, query && { ...query, since: search.period }, jumps]);
  const title = scope.kind === "group" ? (groups?.find((g) => g.id === scope.groupId)?.name ?? t("groups.ungrouped"))
    : scope.kind === "accounts" ? (single ? accountLabel(single) : t("list.multiTitle", { count: members.length })) : t("accounts.allInboxes");

  const settingsButton = useRef<HTMLButtonElement>(null);
  // 从右键菜单选了「只看这个发件人」：列表按新条件整个重建，菜单关上时原来那一行已经不在了。
  // 旧列表在这里记一笔，新列表挂上以后取走，读到数据再把焦点放回去
  const refocusList = useRef(false);
  const settingsOpen = useUi((s) => s.receiveSettingsOpen);
  const status = useJobStatus();
  const job = status.data;
  const receiveDisabled = receiver.disabled;
  useShortcut("receive", () => {
    if (!receiver.members.length) { toast.info(t("shortcuts.noScope")); return; }
    if (receiver.running) { toast.info(t("shortcuts.receiveBusy")); return; }
    if (!receiver.disabled) receiver.receive();
  });
  // 复制当前范围最新的验证码：Shift+C、工具条按钮、命令面板共用
  const copyLatest = () => copyLatestCode({ scope, folder, recipient, query, aliases: aliases ?? [], onReceive: receiver.receiveIncoming });
  useShortcut("mailCopyLatestCode", () => {
    if (!members.length) { toast.info(t("shortcuts.noScope")); return; }
    void copyLatest();
  });
  // 复制当前范围最新的验证链接：Shift+L、命令面板共用
  const copyLatestLinkHere = () => copyLatestLink({ scope, folder, recipient, query, aliases: aliases ?? [], onReceive: receiver.receiveIncoming });
  useShortcut("mailCopyLatestLink", () => {
    if (!members.length) { toast.info(t("shortcuts.noScope")); return; }
    void copyLatestLinkHere();
  });
  // 等验证码：收取下拉菜单、Shift+R、命令面板共用。全局收取进行中照样可以开始
  const watching = useWatchStatus((s) => s !== null).data ?? false;
  const block = watchBlock(members.length, watching);
  const startWatch = useStartWatch();
  const lastSeconds = rememberedSeconds();
  useShortcut("mailWatch", () => {
    if (block) { toast.info(watchBlockText(t, block)); return; }
    startWatch(members.map((a) => a.id), rememberedSeconds(), recipient);
  });
  const qc = useQueryClient();
  const completedId = job && !job.running ? job.id : null;
  // 大批次未结束时，已落盘的分页也可先读。不在每封邮件写入时反复查询数据库。
  const lastPreview = useRef({ id: "", when: 0, messages: 0 });
  useEffect(() => {
    if (!job?.running || !job.messages) return;
    const previous = lastPreview.current;
    const now = Date.now();
    if (previous.id === job.id && (previous.messages === job.messages || now - previous.when < 2000)) return;
    lastPreview.current = { id: job.id, messages: job.messages, when: now };
    void qc.invalidateQueries({ queryKey: ["mail-list"], refetchType: "active" });
  }, [job, qc]);
  useEffect(() => {
    if (!completedId) return;
    void qc.invalidateQueries({ queryKey: ["mail-list"] });
    void qc.invalidateQueries({ queryKey: ["mail-content"] });
    void qc.invalidateQueries({ queryKey: ACCOUNTS_KEY });
    // 新收下来的邮件可能带来没登记过的收件地址
    void qc.invalidateQueries({ queryKey: FOUND_KEY });
  }, [completedId, qc]);

  return <div className="flex h-full min-h-0 flex-col">
    <PaneHeader className="border-b px-3">
      <h1 data-tauri-drag-region title={title} className="min-w-0 flex-1 truncate text-[13px] font-semibold">{title}</h1>
      <Button ref={settingsButton} variant="ghost" size="icon-sm" aria-label={t("mail.settings")} title={t("mail.settings")} aria-haspopup="dialog"
        onClick={() => useUi.getState().openReceiveSettings()}><Settings2 /></Button>
    </PaneHeader>
    <div className="flex min-w-0 shrink-0 items-center justify-between gap-2 border-b px-3 py-2">
      <span className="flex min-w-0 items-center gap-1.5 truncate text-[11.5px] text-muted-foreground">
        {single ? <><StatusDot kind={statusOf(single)} />{t("status." + statusOf(single))}</> : t("list.accountCount", { count: members.length })}
      </span>
      {/* 主按钮是增量：只下载新邮件。全量重新收取和等验证码收在旁边的小菜单里。 */}
      <div className="flex shrink-0 items-center">
        {/* 范围里不止一个邮箱时才有：每个邮箱一行，看各自最新的验证码 */}
        {members.length > 1 && <Button size="icon-sm" variant="ghost" className="mr-0.5" data-code-table-button aria-haspopup="dialog"
          aria-label={t("mail.codeTable.button")} title={t("mail.codeTable.buttonHint")} onClick={() => useUi.getState().openCodeTable(scope)}><Table2 /></Button>}
        <Button size="icon-sm" variant="ghost" className="mr-1" data-copy-latest-code disabled={!members.length}
          aria-label={t("mail.latestCode.button")} title={t("mail.latestCode.buttonHint", { key: LATEST_KEY })}
          aria-keyshortcuts={ariaShortcut(shortcutDef("mailCopyLatestCode"), isMac)} onClick={() => void copyLatest()}><ClipboardCopy /></Button>
        <Button size="sm" variant="outline" className="rounded-r-none" disabled={receiveDisabled} aria-keyshortcuts="R"
          title={`${t(folder === "sent" ? "mail.fetchSent" : "mail.fetch." + scope.kind)}：${t("mail.fetchSyncHint")}`}
          onClick={() => receiver.receive("sync")}>{receiver.running ? <LoaderCircle className="animate-spin" /> : <Download />}
          {t(job?.running ? "mail.running" : folder === "sent" ? "mail.fetchSent" : "mail.fetchShort")}</Button>
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button size="sm" variant="outline" className="-ml-px rounded-l-none px-1.5" disabled={!members.length} data-receive-more
              aria-label={t("mail.fetchMore")} title={t("mail.fetchMore")}><ChevronDown /></Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="w-64">
            <DropdownMenuItem className="items-start" disabled={receiveDisabled} onSelect={() => receiver.receive("full")}>
              <RefreshCcw className="mt-0.5" />
              <span className="grid gap-0.5"><span>{t("mail.fetchFull")}</span>
                <span className="text-[11px] leading-snug text-muted-foreground">{t("mail.fetchFullHint")}</span></span>
            </DropdownMenuItem>
            <DropdownMenuSeparator />
            <DropdownMenuLabel>{t("mail.watch.menu")}</DropdownMenuLabel>
            <p data-watch-note className="px-1.5 pb-1 text-[11px] leading-snug text-muted-foreground">{block ? watchBlockText(t, block) : t("mail.watch.hint")}</p>
            {WATCH_SECONDS.map((seconds) => <DropdownMenuItem key={seconds} data-watch-seconds={seconds} disabled={!!block}
              aria-keyshortcuts={seconds === lastSeconds ? WATCH_ARIA : undefined}
              onSelect={() => startWatch(members.map((a) => a.id), seconds, recipient)}>
              <Timer />{t("mail.watch.minutes", { count: seconds / 60 })}
              {seconds === lastSeconds && <><Check aria-hidden className="text-primary" /><DropdownMenuShortcut>{WATCH_KEY_TEXT}</DropdownMenuShortcut></>}
            </DropdownMenuItem>)}
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
    </div>
    <div role="group" aria-label={t("mail.folders")} className="grid shrink-0 grid-cols-4 gap-0.5 border-b px-2 py-1.5">
      {(["all", "inbox", "junk", "sent"] as const).map((f) => <button key={f} type="button" aria-pressed={folder === f}
        onClick={() => setFolder(f)} title={t(f === "all" ? "mail.allHint" : "mail.folder." + f)}
        className="rounded-md px-1 py-1 text-[11.5px] text-muted-foreground hover:bg-foreground/5 aria-pressed:bg-primary/10 aria-pressed:font-semibold aria-pressed:text-primary">{t("mail.folder." + f)}</button>)}
    </div>
    {single && options.length > 0 && <label className="flex shrink-0 items-center gap-2 border-b px-3 py-1.5 text-[11.5px] text-muted-foreground">
      <span className="shrink-0">{t("mail.recipientFilter")}</span>
      <select aria-label={t("mail.recipientFilter")} value={recipient ?? ""} onChange={(e) => setRecipient(e.target.value ? { accountId: single.id, address: e.target.value } : null)}
        className="h-7 min-w-0 flex-1 rounded-md border border-input bg-background px-1.5 text-[12px] text-foreground">
        <option value="">{t("mail.recipientAll")}</option>
        {options.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
      </select>
    </label>}
    <MailSearchBar />
    {job && <ReceiveStrips status={job} />}
    <CodeWatchStrip />
    {status.isError && <div role="alert" className="border-b px-3 py-1.5 text-xs text-destructive">{t("mail.statusError")} <button className="underline" onClick={() => void status.refetch()}>{t("common.retry")}</button></div>}
    <MailList key={listKey} scope={scope} folder={folder} recipient={recipient} query={query} members={members} pending={accountQuery.isPending} refocus={refocusList} />
    {settingsOpen && <ReceiveSettingsDialog onClose={() => useUi.getState().closeReceiveSettings()} onReturnFocus={() => settingsButton.current?.focus()} />}
  </div>;
}

/** 对当前范围做一次全量收取：给升级前的旧邮件补上附件个数。 */
function RefetchFullButton({ scope, folder }: { scope: MailScope; folder: MailFolder }) {
  const { t } = useTranslation();
  const receive = useStartReceive();
  const job = useJobStatus();
  return <Button size="sm" disabled={receive.pending || job.isPending || !!job.data?.running}
    onClick={() => receive.start({ scope, folders: folder === "sent" ? "sent" : "incoming", mode: "full" })}>
    <RefreshCcw />{t("mail.search.refetchFull")}</Button>;
}

function MailList({ scope, folder, recipient, query: filter, members, pending, refocus }: { scope: MailScope; folder: MailFolder; recipient: string | null; query: MailQuery | null; members: AccountDto[]; pending: boolean;
  refocus: RefObject<boolean> }) {
  const { t } = useTranslation();
  const [page, setPage] = useState(0);
  const [marked, setMarked] = useState(emptyMailSelection);
  const [target, setTarget] = useState<ReturnType<typeof mailMenuSnapshot<MailRow>> | null>(null);
  const [action, setAction] = useState<MailAction | null>(null);
  const trigger = useRef<HTMLElement | null>(null);
  const list = useRef<HTMLDivElement>(null);
  const movingFocusToDialog = useRef(false);
  // 用 Delete 删掉邮件以后，焦点落到原位置的下一封：按键时记下候选，删成了再记下删掉了哪些
  const deleteFrom = useRef<number[] | null>(null);
  const restore = useRef<{ removed: ReadonlySet<number>; candidates: number[] } | null>(null);
  const returnFocus = () => {
    if (restore.current) { restoreFocus(); return; }
    if (trigger.current?.isConnected) trigger.current.focus();
    else list.current?.focus();
  };
  const openAction = (next: MailAction) => { movingFocusToDialog.current = true; deleteFrom.current = null; setAction(next); };
  const key = JSON.stringify([scope, folder]);
  const selected = useReader((s) => s.selected);
  const select = useReader((s) => s.select);
  const markSeen = useMarkSeen();
  const query = useQuery({ queryKey: ["mail-list", scope, folder, recipient, filter, page], queryFn: () => api.mailList(scope, folder, page * PAGE_SIZE, PAGE_SIZE, recipient, filter),
    staleTime: 0, gcTime: 60000,
    // 同一个列表里查询参数只会因为翻页或起点后移而变。起点后移时先接着显示上一份结果，后台查好再换：
    // 不闪「正在读取」，勾选、滚动和键盘焦点都在；翻页照旧显示读取中
    placeholderData: (previous, previousQuery) => previousQuery?.queryKey[5] === page ? previous : undefined });
  // 寄给别名、加号地址或整域登记的地址的邮件，在列表里标出是寄给哪个地址的
  const aliases = useAliases().data;
  const aliasesByAccount = useMemo(() => {
    const byAccount = new Map<number, MailAlias[]>();
    for (const alias of aliases ?? []) byAccount.set(alias.accountId, [...(byAccount.get(alias.accountId) ?? []), alias]);
    return byAccount;
  }, [aliases]);
  const items = query.data?.items ?? NO_MAIL;
  const itemsRef = useRef(items);
  itemsRef.current = items;
  const pageIds = useMemo(() => items.map(row => row.id), [items]);
  const pageIdsRef = useRef(pageIds);
  pageIdsRef.current = pageIds;
  // J、K 上一次停在第几行：正在读的那封从列表里消失以后（开着「未读」读完了一封），从这个位置接着走
  const cursorAt = useRef<number | null>(null);
  // 走过页尾或页首、正在等着翻页：往哪边翻，以及按键当时焦点在哪儿（新的一页出来以后据此决定要不要把焦点放过去）
  const waitingEdge = useRef<{ edge: 1 | -1; focus: Element | null } | null>(null);
  // 按住不放时等着打开的那一封
  const openTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const cancelOpen = () => {
    if (openTimer.current) clearTimeout(openTimer.current);
    openTimer.current = null;
  };
  useEffect(() => () => { if (openTimer.current) clearTimeout(openTimer.current); }, []);
  const actionRef = useRef(action);
  actionRef.current = action;
  const visibleIds = useMemo(() => new Set(pageIds), [pageIds]);
  const markedCount = pageIds.reduce((n, id) => n + Number(marked.ids.has(id)), 0);
  // 用户主动勾的：点开时顺带勾上的那一封不算。翻页拦不拦、U 和 Delete 作用于哪几封按它算
  const chosen = chosenMarks(marked);
  const chosenCount = pageIds.reduce((n, id) => n + Number(chosen.has(id)), 0);
  const allMarked = !!items.length && markedCount === items.length;
  const total = query.data?.total ?? 0;
  const pageCount = Math.max(1, Math.ceil(total / PAGE_SIZE));
  useEffect(() => {
    if (!query.data) return;
    setMarked(prev => pruneMailSelection(prev, visibleIds));
    if (page >= pageCount) {
      waitingEdge.current = null;
      setMarked(emptyMailSelection()); setTarget(null); setPage(pageCount - 1);
    }
    // J、K 走过页尾或页首翻过来的：打开新一页的第一封（往下）或最后一封（往上），换下上一页正在读的那封。
    // 新的一页是空的（这段时间里邮件被删了）：只清掉记录
    const waiting = waitingEdge.current;
    waitingEdge.current = null;
    const rows = query.data.items;
    const arrived = waiting ? rows[waiting.edge > 0 ? 0 : rows.length - 1] : undefined;
    if (waiting && arrived) {
      select(key, arrived, "keyboard");
      cursorAt.current = rows.indexOf(arrived);
      // 焦点还在原处、在列表里或者掉到了页面上才放过去；等的时候点进了别处（比如搜索框）就不抢，和 restoreFocus 一样
      const active = document.activeElement;
      if (!active || active === document.body || active === waiting.focus || list.current?.contains(active)) focusRow(arrived.id);
    }
    // 打开着的邮件不在列表里了：没有筛选时说明它被删了，取消选中。
    // 有筛选时多半只是不再符合条件（开着「未读」读了一封未读邮件），留着让人读完；真被删掉的在 onRemoved 里取消
    else if (selected?.scope === key && !rows.some((r) => r.id === selected.row.id)) { if (!filter) select(key, null); }
    else if (selected?.scope === key) {
      const fresh = rows.find((r) => r.id === selected.row.id);
      // 换成新数据时保留原来的打开方式：只有用户真的点开，才会把同一封的打开方式改成点开
      if (fresh && fresh !== selected.row) select(key, fresh, selected.by);
    }
  }, [key, query.data, selected, select, page, pageCount, visibleIds, filter]);
  // 新的一页没取到：不再等着翻页
  useEffect(() => { if (query.isError) waitingEdge.current = null; }, [query.isError]);
  // 正在读的那封在本页时，记下它在第几行
  useEffect(() => {
    if (selected?.scope !== key) return;
    const at = pageIds.indexOf(selected.row.id);
    if (at >= 0) cursorAt.current = at;
  }, [pageIds, selected, key]);
  // 换了一封读（J、K、走过页尾翻页、删掉以后接着打开下一封）：点开上一封时顺带的勾选跟着清掉，
  // 连选起点换成这一封。不然焦点离开列表以后 U、Delete 会落到上一封上，走到页尾也会因为「本页勾选了邮件」不翻页。
  // 在绘制前换掉，不闪一下上一封的勾选
  const readingNow = selected?.scope === key ? selected.row.id : null;
  useLayoutEffect(() => { setMarked(prev => followReading(prev, readingNow)); }, [readingNow]);
  // 接着上一个列表的焦点（见 MessageListPane 的 refocusList）：挂上时取走记号，读到数据以后放回正在读的那一行，
  // 它不在新列表里时放到列表上。等的时候点进了别处（比如搜索框）就不抢
  const refocusOnLoad = useRef(false);
  // 只在有记号时改：开发模式下挂上时的 effect 会连跑两次，第二次不能把取走的记号冲掉
  useEffect(() => { if (refocus.current) { refocusOnLoad.current = true; refocus.current = false; } }, [refocus]);
  useEffect(() => {
    if (!refocusOnLoad.current || !query.data) return;
    refocusOnLoad.current = false;
    const active = document.activeElement;
    if (active && active !== document.body && !list.current?.contains(active)) return;
    if (readingNow === null || !focusRow(readingNow)) list.current?.focus();
  }, [query.data]);
  function go(next: number) {
    waitingEdge.current = null; cursorAt.current = null; cancelOpen();
    select(key, null); setTarget(null); setMarked(emptyMailSelection()); setPage(next);
  }
  // 右键的那封的发件地址：只认真实地址，取不到时两项都不可点
  const menuSender = target ? senderAddress(target.row.sender) : null;
  /** 右键菜单里的「只看这个发件人」：条件真的变了时列表会整个重建，记下来让新列表接着放焦点 */
  function onlySenderFromMenu(address: string) {
    refocus.current = useReader.getState().search.from !== address;
    showOnlySender(address);
  }
  const menuOwners = useMemo(() => !target ? null : {
    row: ownersOfSelectedMail([target.row], members),
    checked: ownersOfSelectedMail(target.checked, members),
  }, [target, members]);
  function openOwnerAction(kind: "refresh" | "export", owners: readonly AccountDto[] | null, fromMenu = false) {
    if (!owners?.length) {
      toast.error("选中邮件的所属邮箱已变化，请刷新列表后重试");
      return;
    }
    movingFocusToDialog.current = fromMenu;
    useUi.getState().openAccountAction(kind, owners);
  }
  function markPage() { setMarked({ ids: new Set(pageIds), anchor: pageIds[0] ?? null }); }
  function onRemoved(removed: number[]) {
    const completed = new Set(removed);
    if (deleteFrom.current) {
      restore.current = { removed: completed, candidates: deleteFrom.current };
      deleteFrom.current = null;
    }
    // 删除结果回来时这里还是删除开始那次渲染的旧闭包：正在读哪封、本页有哪些，一律读当前值
    const reading = useReader.getState().selected;
    if (reading && completed.has(reading.row.id)) {
      if (reading.scope === key) {
        // 删掉的是正在读的那封：接着打开原位置的下一封，没有了再往上找；找不到才清空阅读窗格
        const ids = pageIdsRef.current;
        const at = ids.indexOf(reading.row.id);
        const order = at < 0 ? [] : [...ids.slice(at + 1), ...ids.slice(0, at).reverse()];
        const nextId = order.find(id => !completed.has(id));
        const row = nextId === undefined ? undefined : itemsRef.current.find(item => item.id === nextId);
        if (row) select(key, row, "keyboard"); else select(key, null);
      } else select(reading.scope, null);
    }
    setMarked(prev => ({
      ...prev,
      ids: new Set([...prev.ids].filter(id => !completed.has(id))),
      anchor: prev.anchor !== null && completed.has(prev.anchor) ? null : prev.anchor,
    }));
  }
  /** 把焦点放到某一封邮件那一行的按钮上 */
  function focusRow(id: number): boolean {
    const button = list.current?.querySelector<HTMLElement>(`button[data-mail-id="${id}"]`);
    if (!button) return false;
    button.focus({ preventScroll: true });
    button.scrollIntoView({ block: "nearest" });
    return true;
  }
  // 删完以后列表刷新了才挪焦点；删除的确认框开着时不动，等它关掉时由 returnFocus 来挪
  function restoreFocus() {
    const pending = restore.current;
    if (!pending) return;
    const ids = pageIdsRef.current;
    if (ids.some(id => pending.removed.has(id))) return;
    restore.current = null;
    // 等的这段时间里焦点已经去了别处（比如刷新失败以后点进了搜索框）：不再抢回来
    const active = document.activeElement;
    if (active && active !== document.body && !list.current?.contains(active)) return;
    const next = pending.candidates.find(id => ids.includes(id));
    if (next === undefined || !focusRow(next)) list.current?.focus();
  }
  useEffect(() => { if (!actionRef.current) restoreFocus(); }, [pageIds]);
  /** 焦点所在的那一行 */
  function focusedId(): number | null {
    const active = document.activeElement;
    const row = active instanceof Element && list.current?.contains(active) ? active.closest<HTMLElement>("li[data-mail-row]") : null;
    return row ? Number(row.dataset.mailRow) : null;
  }
  const readingId = () => selected?.scope === key ? selected.row.id : null;
  /** 当前邮件：焦点所在的那一行，其次是阅读窗格里开着的那封（macOS 上点按钮不给按钮焦点） */
  const currentId = () => currentMailId(pageIds, focusedId(), readingId());
  /**
   * 用键盘打开一封：不改主动勾的勾选（点开上一封时顺带勾上的由上面的 followReading 清掉），打开方式记成键盘（停留 1 秒才标已读）。
   * 按住不放（held）时等 150 毫秒没有新的重复按键才打开，连按翻过的那些不打开、不读正文
   */
  function openByKeyboard(id: number, held: boolean) {
    cancelOpen();
    const open = () => {
      openTimer.current = null;
      const row = itemsRef.current.find(item => item.id === id);
      if (row) select(key, row, "keyboard");
    };
    if (held) openTimer.current = setTimeout(open, HOLD_PAUSE);
    else open();
  }
  /** 走过页尾或页首：翻到下一页或上一页，新的一页出来以后由上面的 effect 打开第一封或最后一封。阅读窗格不清空 */
  function turnPage(edge: 1 | -1, event: KeyboardEvent | null) {
    // 已经在等翻页、按住不放（到页尾停住）、已经是第一页或最后一页：都停住
    if (waitingEdge.current || event?.repeat) return;
    const next = page + edge;
    if (next < 0 || next >= pageCount) return;
    // 翻页会清掉本页的勾选：先停在这一页，提示用固定的编号，连按也不会叠起来。点开时顺带勾上的那一封不算
    if (chosenCount > 0) { toast.info(t("shortcuts.pageKeepsMarked"), { id: "mail-page-edge" }); return; }
    waitingEdge.current = { edge, focus: document.activeElement };
    cursorAt.current = null;
    cancelOpen();
    setTarget(null);
    setPage(next);
  }
  function move(step: 1 | -1, event: KeyboardEvent | null) {
    const next = stepMail(pageIds, currentId(), step, cursorAt.current);
    // 列表是空的（包括翻页后还在读取）：不拦按键，方向键照常滚动，也不会排第二次翻页
    if (next === null) return false;
    if ("edge" in next) {
      const id = currentId();
      if (id !== null) focusRow(id);
      turnPage(next.edge, event);
      return;
    }
    focusRow(next.id);
    cursorAt.current = pageIds.indexOf(next.id);
    // 从命令面板来的没有按键事件，不算按住，立即打开
    openByKeyboard(next.id, !!event?.repeat);
  }
  const noMail = () => toast.info(t("shortcuts.noMail"));
  useShortcut("mailNext", (event) => move(1, event));
  useShortcut("mailPrev", (event) => move(-1, event));
  useShortcut("mailToggleSeen", () => {
    const { rows } = keyboardTargets(items, chosen, focusedId(), readingId());
    if (!rows.length) { noMail(); return; }
    const change = seenToggle(rows);
    if (change.ids.length) markSeen(change);
  });
  useShortcut("mailCopyCode", () => {
    const id = currentId();
    const row = id === null ? undefined : items.find(item => item.id === id);
    // 没有当前邮件时多半是想要最新的验证码：告诉他按哪个键
    if (!row) { toast.info(t("shortcuts.noMailCode", { key: LATEST_KEY })); return; }
    if (!row.code) { toast.info(t("shortcuts.noCode")); return; }
    void copyMailCode(row.code, row.id);
  });
  useShortcut("mailDelete", () => {
    const id = currentId();
    const { rows, batch } = keyboardTargets(items, chosen, focusedId(), readingId());
    if (!rows.length) { noMail(); return; }
    // 默认只删本机副本，确认框的默认焦点在「取消」上；永久删除只能从右键菜单进入
    const anchor = id ?? rows[0].id;
    const at = pageIds.indexOf(anchor);
    const gone = new Set(rows.map(row => row.id));
    // 删掉以后先找原位置后面的，没有了再往前找
    deleteFrom.current = [...pageIds.slice(at + 1), ...pageIds.slice(0, at).reverse()].filter(n => !gone.has(n));
    trigger.current = list.current?.querySelector<HTMLElement>(`button[data-mail-id="${anchor}"]`) ?? null;
    setAction({ kind: "local", target: batch ? "selection" : "current", rows });
  });
  let body;
  // 中栏这时是不是账号状态页：是的话，状态类问题那里已经写了，横幅不再重复
  let accountState = false;
  if (query.isError) body = <EmptyState tone="danger" icon={<TriangleAlert />} title={t("mail.listError")} description={errorMessage(query.error)}
    actions={<Button size="sm" variant="outline" onClick={() => void query.refetch()}>{t("common.retry")}</Button>} />;
  else if (query.isPending || pending) body = <EmptyState icon={<LoaderCircle className="animate-spin" />} title={t("mail.loading")} />;
  // 「有附件」筛选为空时，多半是升级前的邮件还不知道有没有附件：增量收取补不上，只有全量收取能补
  else if (total === 0 && filter?.attachments && members.length) body = <EmptyState icon={<SearchX />} title={t("mail.search.emptyTitle")}
    description={t("mail.search.attachmentsEmptyHint")}
    actions={<><Button size="sm" variant="outline" onClick={() => useReader.getState().clearSearch()}>{t("mail.search.clear")}</Button>
      <RefetchFullButton scope={scope} folder={folder} /></>} />;
  // 只按时间筛选为空：说明讲时间，不讲文字搜索；可以只放开时间这一个条件（「今天」过了零点也会走到这里）
  else if (total === 0 && filter && onlyPeriod(filter) && members.length) body = <EmptyState icon={<SearchX />} title={t("mail.search.emptyTitle")}
    description={t("mail.search.period.emptyHint")}
    actions={<Button size="sm" variant="outline" data-period-any onClick={() => useReader.getState().setSearch({ period: null })}>{t("mail.search.period.any")}</Button>} />;
  else if (total === 0 && filter && members.length) body = <EmptyState icon={<SearchX />} title={t("mail.search.emptyTitle")}
    description={t(scope.kind === "all" ? "mail.search.emptyHint" : "mail.search.emptyHintScoped")}
    actions={<><Button size="sm" variant="outline" onClick={() => useReader.getState().clearSearch()}>{t("mail.search.clear")}</Button>
      {scope.kind !== "all" && <Button size="sm" onClick={() => useUi.getState().showAllInboxes()}>{t("mail.search.everywhere")}</Button>}</>} />;
  else if (total === 0 && recipient) body = <EmptyState icon={<Inbox />} title={t("mail.recipientEmpty")} description={t("mail.recipientEmptyHint")} />;
  else if (total === 0 && folder === "all" && scope.kind === "accounts" && members.length === 1) {
    accountState = true;
    body = <AccountState account={members[0]} />;
  }
  else if (total === 0 && folder === "all" && scope.kind === "accounts" && members.length > 1) body = <MultiSelectionState accounts={members} />;
  else if (total === 0) body = <EmptyState icon={<Inbox />} title={t(!members.length ? (scope.kind === "group" ? "mail.emptyGroup" : "list.noAccounts.title") : "mail.emptyTitle")}
    description={t(!members.length ? (scope.kind === "group" ? "mail.emptyGroupHint" : "list.noAccounts.description") : (folder === "sent" ? "mail.emptySent" : "mail.emptyDescription"))}
    actions={!members.length && scope.kind === "all" && <Button size="sm" onClick={() => useUi.getState().openAddDialog()}><Plus />{t("accounts.add")}</Button>} />;
  else body = <ContextMenu onOpenChange={open => { if (!open) setTarget(null); }}><ContextMenuTrigger asChild><ul onContextMenu={(e) => {
    if (!(e.target instanceof Element) || !e.target.closest("li[data-mail-row]")) e.preventDefault();
  }} aria-label={t("mail.list")} className="divide-y select-none">
    {items.map((row) => {
      const reading = selected?.scope === key && selected.row.id === row.id;
      const checked = marked.ids.has(row.id);
      const subject = row.subject || t("mail.noSubject");
      const via = aliasVia(row, row.email, aliasesByAccount.get(row.accountId) ?? []);
      return <li key={row.id} data-mail-row={row.id} onContextMenu={(e) => {
        const el = e.target instanceof Element ? e.target.closest<HTMLElement>("button, input") : null;
        trigger.current = el ?? e.currentTarget.querySelector("button");
        setTarget(mailMenuSnapshot(row, items, marked.ids));
      }} onKeyDown={(e) => {
        if (e.key !== "ContextMenu" && !(e.shiftKey && e.key === "F10")) return;
        e.preventDefault(); const el = e.target as HTMLElement; const rect = el.getBoundingClientRect();
        el.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: rect.left + 12, clientY: rect.top + rect.height / 2 }));
      }} className={cn("group flex min-w-0 items-stretch border-l-2 border-l-transparent hover:bg-foreground/[0.035]",
        checked && "bg-primary/[0.07] hover:bg-primary/[0.09]", reading && "border-l-primary")}>
        <label className="flex w-8 shrink-0 cursor-pointer items-center justify-center">
          <input type="checkbox" checked={checked} aria-label={`选择邮件：${subject}（${row.email}）`}
            onChange={(e) => {
              const shift = "shiftKey" in e.nativeEvent && e.nativeEvent.shiftKey === true;
              setMarked(prev => pickMail(prev, pageIds, row.id, true, shift));
            }} className="size-3.5 cursor-pointer accent-primary" />
        </label>
        <button type="button" data-mail-id={row.id} aria-pressed={!!reading} aria-haspopup="menu" onClick={(e) => {
          const modified = e.metaKey || e.ctrlKey;
          // 不带修饰键：打开这封，顺带勾上它（原有行为），记成顺带的勾选
          if (!modified && !e.shiftKey) { setMarked(openedMail(row.id)); select(key, row); return; }
          setMarked(prev => pickMail(prev, pageIds, row.id, modified, e.shiftKey));
        }} className="grid min-w-0 flex-1 grid-cols-[6px_minmax(0,1fr)] gap-2 py-2.5 pr-3 text-left outline-none focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset">
        <span className={cn("mt-1.5 size-1.5 rounded-full", !row.seen && "bg-primary")} aria-label={t(row.seen ? "mail.seen" : "mail.unseen")} />
        <span className="min-w-0 space-y-0.5"><span className="flex items-baseline justify-between gap-2">
          {/* 只写名字，冒充写法照旧写完整原文；鼠标停留看完整发件人（去掉方向控制符），阅读窗格里也是完整的 */}
          <span data-mail-sender className="truncate text-[12px] text-muted-foreground" title={visibleText(row.sender) || undefined}><bdi>{senderLabel(row.sender) || t("mail.noSender")}</bdi></span>
          <MailTime at={row.receivedAt} /></span>
          <span className="flex min-w-0 items-center gap-1">
            <span className={cn("block truncate text-[13px]", !row.seen && "font-semibold")}>{row.subject || t("mail.noSubject")}</span>
            {(row.attachmentCount ?? 0) > 0 && <Paperclip data-mail-attachment role="img" aria-label={t("mail.hasAttachments", { count: row.attachmentCount })}
              className="size-3 shrink-0 text-muted-foreground" />}
          </span>
          <span title={row.folder} className="block truncate text-[11px] text-faint">{via && <><span data-mail-alias className="text-primary/80">{via.alias?.note ? t("mail.viaAliasNote", { address: via.address, note: via.alias.note }) : t("mail.viaAlias", { address: via.address })}</span> · </>}{row.email} · {t("mail.folder." + row.kind)}</span>
        </span>
      </button><RowVerification row={row} /></li>;
    })}
  </ul></ContextMenuTrigger>
    <ContextMenuContent onCloseAutoFocus={(e) => {
      e.preventDefault();
      if (!movingFocusToDialog.current) returnFocus();
      movingFocusToDialog.current = false;
    }}>
      <ContextMenuLabel className="max-w-64 truncate">{target?.row.subject || t("mail.noSubject")}</ContextMenuLabel>
      <ContextMenuSeparator />
      <ContextMenuItem disabled={!target} onSelect={() => { if (target) openAction({ kind: "forward", row: target.row }); }}><Forward />转发这封邮件</ContextMenuItem>
      <ContextMenuGroup aria-label={t("mail.senderMenu.label")}>
        <ContextMenuSeparator />
        <ContextMenuLabel className="max-w-64 truncate text-[11px]">{t("mail.senderMenu.label")}{menuSender && <> · <bdi dir="ltr">{menuSender}</bdi></>}</ContextMenuLabel>
        <ContextMenuItem data-copy-sender disabled={!menuSender} onSelect={() => { if (menuSender) copySenderAddress(menuSender); }}><Copy />{t("mail.senderMenu.copy")}</ContextMenuItem>
        {target?.row.kind !== "sent" && <ContextMenuItem data-only-sender disabled={!menuSender} onSelect={() => { if (menuSender) onlySenderFromMenu(menuSender); }}>
          <UserRoundSearch />{t("mail.senderMenu.only")}</ContextMenuItem>}
        {target && !menuSender && <p data-sender-note className="max-w-64 px-2 pb-1 text-[11px] leading-snug text-muted-foreground">{t("mail.senderMenu.noAddress")}</p>}
        {/* 和下面刷新令牌、导出凭据那几项隔开 */}
        <ContextMenuSeparator />
      </ContextMenuGroup>
      <ContextMenuItem disabled={!menuOwners?.row?.some(a => a.provider === "microsoft")} onSelect={() => {
        openOwnerAction("refresh", menuOwners?.row ?? null, true);
      }}><KeyRound />刷新这封邮件所属邮箱的令牌</ContextMenuItem>
      <ContextMenuItem disabled={!menuOwners?.checked?.some(a => a.provider === "microsoft")} onSelect={() => {
        openOwnerAction("refresh", menuOwners?.checked ?? null, true);
      }}><KeyRound />刷新选中邮件所属邮箱的令牌</ContextMenuItem>
      <ContextMenuItem disabled={!target?.checked.length} onSelect={() => {
        openOwnerAction("export", menuOwners?.checked ?? null, true);
      }}><FileOutput />导出选中邮件所属邮箱凭据</ContextMenuItem>
      <ContextMenuGroup aria-label={t("mail.seenMenu.label")}>
        <ContextMenuSeparator />
        <ContextMenuLabel className="text-[11px]">{t("mail.seenMenu.label")}</ContextMenuLabel>
        <ContextMenuItem disabled={!target} onSelect={() => {
          if (target) markSeen({ ids: [target.row.id], seen: !target.row.seen });
        }}>{target?.row.seen ? <Mail /> : <MailOpen />}{t(target?.row.seen ? "mail.seenMenu.unreadClicked" : "mail.seenMenu.readClicked")}</ContextMenuItem>
        {(["read", "unread"] as const).map(to => {
          const seen = to === "read";
          // 只列出状态确实会变的邮件；一封都不会变时这一项不可点
          const ids = target?.checked.filter(row => row.seen !== seen).map(row => row.id) ?? [];
          return <ContextMenuItem key={to} disabled={!ids.length} onSelect={() => markSeen({ ids, seen })}>
            {seen ? <MailOpen /> : <Mail />}{t(`mail.seenMenu.${to}Selected`, { count: ids.length })}</ContextMenuItem>;
        })}
      </ContextMenuGroup>
      {(["local", "purge"] as const).map(kind => {
        const permanent = kind === "purge";
        const Icon = permanent ? ShieldAlert : Trash2;
        return <ContextMenuGroup key={kind} aria-label={t(`mail.deleteModes.${kind}.name`)}>
          <ContextMenuSeparator />
          <ContextMenuLabel className="text-[11px]">{t(`mail.deleteModes.${kind}.label`)}</ContextMenuLabel>
          <ContextMenuItem variant={permanent ? "destructive" : "default"} disabled={!target} onSelect={() => {
            if (target) openAction({ kind, target: "clicked", rows: [target.row] });
          }}><Icon />{t(`mail.deleteModes.${kind}.itemClicked`)}</ContextMenuItem>
          <ContextMenuItem variant={permanent ? "destructive" : "default"} disabled={!target?.checked.length} onSelect={() => {
            if (target?.checked.length) openAction({ kind, target: "selection", rows: target.checked });
          }}><Icon />{t(`mail.deleteModes.${kind}.itemSelected`, { count: target?.checked.length ?? 0 })}</ContextMenuItem>
        </ContextMenuGroup>;
      })}
    </ContextMenuContent>
  </ContextMenu>;
  // 只看一个邮箱时，它的状态灯异常或者最近一次收取失败，在列表上方说明原因和怎么处理；读取完以后才判断，免得先闪一下
  const single = scope.kind === "accounts" && members.length === 1 ? members[0] : null;
  const issue = single && !query.isPending && !pending ? accountIssue(single) : null;
  return <>
    {single && issue && showIssueBanner(issue, accountState) &&
      <AccountIssueBanner key={[single.id, issue.source, issue.message ?? ""].join("|")} account={single} issue={issue}
        actions={issueBannerActions(single, accountState)} />}
    {items.length > 0 && <div className="flex shrink-0 flex-wrap items-center gap-2 border-b px-2.5 py-1.5 text-[11px] text-muted-foreground">
      <label className="flex cursor-pointer items-center gap-1.5" title="仅作用于当前页：Ctrl / ⌘ + A 全选，Shift 连选，Ctrl / ⌘ 点选不连续邮件。">
        <input type="checkbox" checked={allMarked} ref={el => { if (el) el.indeterminate = markedCount > 0 && !allMarked; }}
          onChange={() => { if (allMarked) setMarked(emptyMailSelection()); else markPage(); }}
          className="size-3.5 cursor-pointer accent-primary" />全选本页
      </label>
      <span className="ml-auto tabular-nums" role="status" aria-live="polite">已选 {markedCount} 封</span>
      {folder !== "sent" && !filter && !recipient && <ReadAllButton scope={scope} folder={folder} />}
      {markedCount > 0 && <button type="button" aria-haspopup="dialog" className="rounded text-primary underline-offset-2 hover:underline"
        onClick={() => openOwnerAction("export", ownersOfSelectedMail(items.filter(row => marked.ids.has(row.id)), members))}>导出所属邮箱凭据</button>}
      {markedCount > 0 && <button className="text-primary underline-offset-2 hover:underline" onClick={() => setMarked(emptyMailSelection())}>清除选择</button>}
    </div>}
    <div ref={list} tabIndex={-1} key={page} data-mail-list aria-keyshortcuts={LIST_KEYS} onKeyDown={(e) => {
      // Radix 菜单通过 portal 挂到外部，但 React 仍会把它的键盘事件向这里冒泡。
      // Escape 仅用于关闭菜单或确认框；清除选区用可见的「清除选择」。
      if (e.defaultPrevented || !e.currentTarget.contains(e.target as Node)) return;
      if ((e.metaKey || e.ctrlKey) && !e.altKey && e.key.toLowerCase() === "a") {
        e.preventDefault(); markPage();
      }
    }} className="scroll-thin min-h-0 flex-1 overflow-auto">{body}</div>
    <footer className="flex h-9 shrink-0 items-center justify-between gap-1 border-t px-3 text-[11.5px] text-muted-foreground">
      <span role="status">{query.data && t("mail.count", { count: total })}</span>
      {pageCount > 1 && <div className="flex items-center gap-1"><Button variant="ghost" size="icon-xs" aria-label={t("mail.prev")} disabled={!page} onClick={() => go(page - 1)}><ChevronLeft /></Button>
        <span className="tabular-nums">{page + 1} / {pageCount}</span><Button variant="ghost" size="icon-xs" aria-label={t("mail.next")} disabled={page + 1 >= pageCount} onClick={() => go(page + 1)}><ChevronRight /></Button></div>}
    </footer>
    {action?.kind === "forward" && <ForwardMail row={action.row} onClose={() => setAction(null)} returnFocus={returnFocus} />}
    {action && action.kind !== "forward" && <TrashMail mode={action.kind} rows={action.rows} target={action.target} onRemoved={onRemoved} onClose={() => setAction(null)} returnFocus={returnFocus} />}
  </>;
}

/** 列表上方的「全部标为已读」：当前范围和文件夹里的未读邮件全部标为已读并写回服务器，点了要再确认一次。 */
function ReadAllButton({ scope, folder }: { scope: MailScope; folder: MailFolder }) {
  const { t } = useTranslation();
  const { markAllRead, pending } = useMarkAllRead();
  const [confirming, setConfirming] = useState(false);
  // 换了范围或文件夹就收起确认，免得确认的是另一批邮件
  const key = JSON.stringify([scope, folder]);
  useEffect(() => setConfirming(false), [key]);
  if (!confirming) return <button type="button" data-read-all disabled={pending} className="text-primary underline-offset-2 hover:underline disabled:opacity-50"
    onClick={() => setConfirming(true)}>{t("mail.readAll.button")}</button>;
  // 确认条单独占一行，窄的时候也不会把按钮挤断
  return <span className="flex w-full items-center justify-end gap-2">
    <span className="min-w-0 text-foreground">{t("mail.readAll.confirm")}</span>
    <button type="button" data-read-all-confirm className="shrink-0 font-medium whitespace-nowrap text-primary underline-offset-2 hover:underline"
      onClick={() => { setConfirming(false); markAllRead({ scope, folder }); }}>{t("mail.readAll.confirmButton")}</button>
    <button type="button" className="shrink-0 whitespace-nowrap underline-offset-2 hover:underline" onClick={() => setConfirming(false)}>{t("common.cancel")}</button>
  </span>;
}
