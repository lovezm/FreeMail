import { lazy, Suspense, useCallback, useDeferredValue, useEffect, useLayoutEffect, useMemo, useRef, useState, type ClipboardEvent, type RefObject } from "react";
import { FolderPlus, Inbox, Plus, RotateCw, Search, SearchX, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { PaneHeader } from "@/components/app/PaneHeader";
import { Logo } from "@/components/brand/Logo";
import { Button } from "@/components/ui/button";
import { useAccounts } from "@/hooks/useAccounts";
import { useGroups } from "@/hooks/useGroups";
import { useClockValue } from "@/hooks/useMinuteClock";
import type { AccountDto, GroupDto, MailAlias } from "@/ipc";
import { useAliases } from "@/features/aliases/useAliases";
import { ariaShortcut, shortcutDef } from "@/features/commands/shortcuts";
import { useShortcut } from "@/features/commands/useShortcut";
import { parseAddresses } from "@/features/mail/mailSearch";
import {
  attentionCounts, formatUnread, groupOf, needsAttention, searchIndex, sidebarSearch, type AttentionKind, type SearchReason,
} from "@/lib/account";
import { errorMessage } from "@/lib/errors";
import { isMac, TRAFFIC_LIGHT_WIDTH } from "@/lib/platform";
import { canvasFont } from "@/lib/textFit";
import { cn } from "@/lib/utils";
import { useUi } from "@/stores/ui";
import { AccountList } from "./AccountList";
import { AttentionMenu } from "./AttentionMenu";
import { AttentionNow } from "./attentionNow";
import { ACCOUNT_ROW_HEIGHT } from "./AccountRow";
import { ReleaseFooter } from "@/components/app/ReleaseFooter";
import { ProbeIndicator } from "./ProbeIndicator";
import { SidebarEmpty } from "./SidebarEmpty";
import { SidebarMoreMenu } from "./SidebarMoreMenu";
import { StatusFilter, type Filter } from "./StatusFilter";
import { useTakeNext } from "./useTakeNext";

const ServerManager = lazy(() => import("@/features/servers/ServerManager").then((m) => ({ default: m.ServerManager })));
const LocalApiDialog = lazy(() => import("@/features/local-api/LocalApiDialog").then((m) => ({ default: m.LocalApiDialog })));
const ForwardRulesDialog = lazy(() => import("@/features/forward/ForwardRulesDialog").then((m) => ({ default: m.ForwardRulesDialog })));
const AliasBookDialog = lazy(() => import("@/features/aliases/AliasBook").then((m) => ({ default: m.AliasBookDialog })));
const BackupDialog = lazy(() => import("@/features/backup/BackupDialog").then((m) => ({ default: m.BackupDialog })));
const SelectByListDialog = lazy(() => import("./SelectByListDialog").then((m) => ({ default: m.SelectByListDialog })));

/**
 * 顶部一排按钮按侧栏内容宽度收放：「新建分组」「更多」「添加账号」三个，窄时收紧间距、"添加账号"只留图标。
 * Windows 和 Linux 左边是 82 像素宽的标志，比 macOS 的红绿灯多占地方，断点各算各的；
 * 实测带文字的"添加账号"宽 87 像素，macOS 内容宽 280、其他平台 300 起显示文字时还留着二十来像素可以拖动窗口，
 * 侧栏拖到最窄（240）时三个按钮都不越过右边界。类名要写全，Tailwind 才认得出来。
 */
const HEADER = isMac
  ? { bar: "gap-1 @min-[280px]/accounts:gap-2", add: "@max-[280px]/accounts:pr-1.5", text: "hidden @min-[280px]/accounts:inline" }
  : { bar: "gap-1 @min-[300px]/accounts:gap-2", add: "@max-[300px]/accounts:pr-1.5", text: "hidden @min-[300px]/accounts:inline" };

const NO_ACCOUNTS: AccountDto[] = [];
const NO_GROUPS: GroupDto[] = [];
const NO_ALIASES: MailAlias[] = [];
const NO_SELECTION: ReadonlySet<number> = new Set();
const NO_ATTENTION: readonly AttentionKind[] = [];
const SEARCH_KEYS = ariaShortcut(shortcutDef("accountSearch"), isMac);

/** 账号侧栏：顶部工具区（添加、搜索、全部收件箱、状态筛选）＋虚拟滚动的账号列表＋底部任务条。 */
export function AccountSidebar() {
  const { t } = useTranslation();
  const { data, isPending, isError, error, refetch, isRefetching } = useAccounts();
  const accounts = data ?? NO_ACCOUNTS;
  const groupQuery = useGroups();
  const groups = groupQuery.data ?? NO_GROUPS;
  // 别名簿和中栏共用一份缓存；读不到时只是搜不到别名
  const aliases = useAliases().data ?? NO_ALIASES;
  // 邮局服务器管理、别名簿、本地 API、转发规则从「更多」菜单或命令面板打开。关掉以后焦点回到打开前的位置，
  // 那里已经不在了才回到这个按钮（从菜单打开时，打开前的位置就是这个按钮）
  const moreButtonRef = useRef<HTMLButtonElement>(null);
  const serverManagerOpen = useUi((state) => state.serverManagerOpen);

  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<Filter>("all");
  // 只看没标为已用的邮箱。当前选中的照样显示：刚取的号不会被移出选中，中栏也不会跳回全部收件箱
  const [unusedOnly, setUnusedOnly] = useState(false);
  // 「留意」里勾选的几项，符合任意一项就列出。和「未用」一样，当前选中的照样显示
  const [attention, setAttention] = useState<readonly AttentionKind[]>(NO_ATTENTION);
  const attentionOn = attention.length > 0;
  const sticky = useUi((state) => (unusedOnly || attentionOn ? state.selectedIds : NO_SELECTION));
  const deferredQuery = useDeferredValue(query);
  const searchRef = useRef<HTMLInputElement>(null);
  // 侧栏搜索框里粘贴进来、要带进「按清单选中账号」窗口的地址。只留认出的地址，关窗就清掉
  const [listSeed, setListSeed] = useState("");
  const selectByListOpen = useUi((state) => state.selectByListOpen);

  const scope = useUi((state) => state.scope);
  const groupMailbox = useUi((state) => state.groupMailbox);
  const selectedCount = useUi((state) => state.selectedIds.size);
  const revealIds = useUi((state) => state.revealIds);
  const openAddDialog = useUi((state) => state.openAddDialog);
  const localApiOpen = useUi((state) => state.localApiOpen);
  const forwardOpen = useUi((state) => state.forwardOpen);
  const aliasBook = useUi((state) => state.aliasBook);
  const backupOpen = useUi((state) => state.backupOpen);
  const showAllInboxes = useUi((state) => state.showAllInboxes);

  // 令牌天数按满 24 小时算：账号清单一刷新（收取、检测、刷新令牌之后都会）就重算，另外每过一小时重算一次，
  // 程序开着几天、又没有收取和检测时也不会停在几天前。悬停提示按同一个时刻算（AttentionNow），和计数、筛选对得上
  const hour = useClockValue((ms) => Math.floor(ms / 3_600_000));
  const now = useMemo(() => Date.now(), [accounts, hour]);
  const hits = useMemo(() => attentionCounts(accounts, now), [accounts, now]);

  // 新邮件和未读数照旧算全部；开着「未用」或「留意」时四个页签只数筛选后剩下的
  const counts = useMemo(() => {
    const result = { all: 0, ok: 0, problem: 0, pending: 0, fresh: 0, unread: 0, used: 0 };
    for (const account of accounts) {
      result.fresh += account.fresh;
      result.unread += account.unread;
      if (account.usedAt !== null) result.used += 1;
      if (unusedOnly && account.usedAt !== null) continue;
      if (attentionOn && !needsAttention(account, attention, now)) continue;
      result.all += 1;
      result[groupOf(account)] += 1;
    }
    return result;
  }, [accounts, unusedOnly, attentionOn, attention, now]);

  // 搜索：查找表只在账号、别名、分组变了时重建，每次按键只按查询建一次判断函数，几千个邮箱、上万个别名也不卡
  const ungroupedLabel = t("groups.ungrouped");
  const index = useMemo(() => searchIndex({ accounts, aliases, groups, ungroupedLabel }), [accounts, aliases, groups, ungroupedLabel]);
  const search = useMemo(() => sidebarSearch(index, deferredQuery), [index, deferredQuery]);

  /** 侧栏除搜索以外的显示条件 */
  const shown = useCallback(
    (account: AccountDto) =>
      (!unusedOnly || account.usedAt === null || sticky.has(account.id))
      && (!attentionOn || sticky.has(account.id) || needsAttention(account, attention, now))
      && (filter === "all" || groupOf(account) === filter),
    [unusedOnly, attentionOn, attention, now, sticky, filter],
  );
  /**
   * 取下一个未用邮箱只在侧栏列出的邮箱里挑（输入组名时就在这个组里挑），但只靠别名、加号地址、整域登记列出来的不取：
   * 复制的是登录地址，不是搜的那个别名
   */
  const takeable = useCallback((account: AccountDto) => shown(account) && search.takeable(account), [shown, search]);
  // 列出的邮箱，和靠别名、加号地址、整域登记找到的那些的原因（分组名的原因标在组头上，不进这里）
  const { visible, reasons } = useMemo(() => {
    const reasons = new Map<number, SearchReason>();
    const visible = accounts.filter((account) => {
      if (!shown(account)) return false;
      const hit = search.hit(account);
      if (hit?.reason && hit.reason.kind !== "group") reasons.set(account.id, hit.reason);
      return hit !== null;
    });
    return { visible, reasons };
  }, [accounts, shown, search]);

  // 账号被删除后，清掉指向它们的选择
  useEffect(() => {
    if (data) useUi.getState().pruneSelection(new Set(data.map((account) => account.id)));
  }, [data]);

  // 即使筛选结果为空、列表已经卸载，也要清除看不见的选择。
  useEffect(() => {
    const { selectedIds, selectMany, revealIds } = useUi.getState();
    if (!data || selectedIds.size === 0 || revealIds !== null) return;
    const visibleIds = new Set(visible.map((account) => account.id));
    const kept = [...selectedIds].filter((id) => visibleIds.has(id));
    if (kept.length !== selectedIds.size) selectMany(kept);
  }, [visible, data]);

  // 要定位的账号有被当前的搜索或筛选挡住的：先把条件清掉。一个都还不在列表里时等着（新加的账号还没刷新出来）
  useEffect(() => {
    if (revealIds === null) return;
    const known = new Set(accounts.map((account) => account.id));
    const wanted = revealIds.filter((id) => known.has(id));
    if (!wanted.length) return;
    const shown = new Set(visible.map((account) => account.id));
    if (wanted.some((id) => !shown.has(id))) {
      setQuery("");
      setFilter("all");
    }
  }, [revealIds, accounts, visible]);

  // ⌘F（其他平台 Ctrl+F）聚焦搜索框；搜索框不在（还在加载、没有账号）时不拦按键
  useShortcut("accountSearch", () => {
    const el = searchRef.current;
    if (!el) return false;
    el.focus();
    el.select();
  });

  const returnToMore = () => moreButtonRef.current?.focus();
  const loadFailed = isError || groupQuery.isError;
  const refreshing = isRefetching || groupQuery.isRefetching;
  const hasAccounts = accounts.length > 0;
  const filtering = filter !== "all" || deferredQuery.trim() !== "" || unusedOnly || attentionOn;

  // N：取下一个未用邮箱（复制地址、标为已用、选中）。命令面板也走这里
  const take = useTakeNext(takeable, filtering, groups);
  useShortcut("accountTakeNext", () => take());

  const clearFilters = () => {
    setQuery("");
    setFilter("all");
    setUnusedOnly(false);
    setAttention(NO_ATTENTION);
  };
  const toggleAttention = (kind: AttentionKind) =>
    setAttention((list) => (list.includes(kind) ? list.filter((item) => item !== kind) : [...list, kind]));
  // 一次粘贴进来两个以上邮箱地址：当作按清单选中，而不是搜索词。先在窗口里对照，确认以后才选中
  const pasteList = (event: ClipboardEvent<HTMLInputElement>) => {
    if (!hasAccounts) return;
    const found = parseAddresses(event.clipboardData.getData("text"));
    if (found.length < 2) return;
    event.preventDefault();
    setListSeed(found.join("\n"));
    useUi.getState().openSelectByList();
  };
  const allActive = !groupMailbox && scope === "all" && selectedCount === 0;
  useEffect(() => {
    if (groupMailbox && groupMailbox.id !== null && groupQuery.data && !groups.some((g) => g.id === groupMailbox.id)) showAllInboxes();
  }, [groupMailbox, groupQuery.data, groups, showAllInboxes]);

  return (
    <div className="@container/accounts flex h-full min-h-0 flex-col">
      <PaneHeader className={cn("pr-2.5", HEADER.bar)} style={{ paddingLeft: isMac ? TRAFFIC_LIGHT_WIDTH : 12 }}>
        {!isMac && (
          <div data-tauri-drag-region className="flex items-center gap-1.5">
            <Logo className="pointer-events-none" />
          </div>
        )}
        <div data-tauri-drag-region className="h-full flex-1" />
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={t("groups.createTitle")}
          title={t("groups.createTitle")}
          data-group-create-entry
          onClick={() => useUi.getState().openGroupCreate()}
        >
          <FolderPlus />
        </Button>
        <SidebarMoreMenu triggerRef={moreButtonRef} />
        <Button size="sm" className={HEADER.add} aria-label={t("accounts.add")} title={t("accounts.add")} data-add-account-entry onClick={() => openAddDialog()}>
          <Plus data-icon="inline-start" />
          <span className={HEADER.text}>{t("accounts.add")}</span>
        </Button>
      </PaneHeader>

      {(isPending || groupQuery.isPending) && !loadFailed ? (
        <SidebarSkeleton />
      ) : loadFailed ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-3 px-6 text-center">
          <p className="text-[13px] font-medium">{t(isError ? "accounts.loadFailed" : "groups.loadFailed")}</p>
          <p className="text-[12px] leading-relaxed text-muted-foreground select-text">{errorMessage(error ?? groupQuery.error)}</p>
          <Button variant="outline" size="sm" disabled={refreshing} onClick={() => void Promise.all([refetch(), groupQuery.refetch()])}>
            <RotateCw className={cn(refreshing && "animate-spin")} />
            {t("common.retry")}
          </Button>
        </div>
      ) : !hasAccounts && groups.length === 0 ? (
        <SidebarEmpty />
      ) : (
        <>
          {/* 搜索框右边是「留意」按钮 */}
          <div className="flex items-center gap-1 px-2.5 pb-2">
            <SearchBox inputRef={searchRef} query={query} onQuery={setQuery} onPaste={pasteList} />
            <AttentionMenu selected={attention} counts={hits} onToggle={toggleAttention} onClear={() => setAttention(NO_ATTENTION)} />
          </div>

          <div className="px-2">
            <button
              type="button"
              data-selected={allActive}
              onClick={showAllInboxes}
              className="flex h-[30px] w-full items-center gap-2 rounded-md px-2 text-left text-[13px] font-medium transition-colors outline-none hover:bg-sidebar-accent focus-visible:ring-2 focus-visible:ring-ring/50 data-[selected=true]:bg-primary/[0.11] dark:data-[selected=true]:bg-primary/[0.17]"
            >
              <Inbox className={cn("size-[15px] shrink-0", allActive ? "text-primary" : "text-muted-foreground")} />
              <span className="flex-1 truncate">{t("accounts.allInboxes")}</span>
              {counts.fresh > 0 && (
                <span data-fresh className="font-mono text-[11px] font-medium text-primary tabular-nums"
                  title={t("accounts.freshTitle", { fresh: counts.fresh, unread: counts.unread })}>
                  {formatUnread(counts.fresh)}
                </span>
              )}
            </button>
          </div>

          <StatusFilter filter={filter} onChange={setFilter} counts={counts}
            unused={counts.used > 0 || unusedOnly
              ? { on: unusedOnly, count: accounts.length - counts.used, toggle: () => setUnusedOnly((on) => !on) } : null} />

          {visible.length > 0 || (!filtering && groups.length > 0) ? (
            <AttentionNow.Provider value={now}>
              <AccountList
                key={JSON.stringify([filter, deferredQuery.trim(), unusedOnly, [...attention].sort()])}
                accounts={visible}
                allAccounts={accounts}
                groups={groups}
                filtering={filtering}
                reasons={reasons}
                groupHits={search.groups}
              />
            </AttentionNow.Provider>
          ) : (
            <div className="flex flex-1 flex-col items-center gap-2 px-6 pt-10 text-center">
              <SearchX className="size-5 text-faint" />
              <p className="text-[12.5px] text-muted-foreground">{t("accounts.noMatch")}</p>
              <Button variant="ghost" size="xs" onClick={clearFilters}>
                {t("accounts.clearFilters")}
              </Button>
            </div>
          )}
        </>
      )}

      <ProbeIndicator />
      <ReleaseFooter />
      {serverManagerOpen && <Suspense fallback={null}>
        <ServerManager onClose={() => useUi.getState().closeServerManager()} onReturnFocus={returnToMore} />
      </Suspense>}
      {localApiOpen && <Suspense fallback={null}>
        <LocalApiDialog onClose={() => useUi.getState().closeLocalApi()} onReturnFocus={returnToMore} />
      </Suspense>}
      {forwardOpen && <Suspense fallback={null}>
        <ForwardRulesDialog onClose={() => useUi.getState().closeForward()} onReturnFocus={returnToMore} />
      </Suspense>}
      {aliasBook && <Suspense fallback={null}>
        <AliasBookDialog options={aliasBook} onClose={() => useUi.getState().closeAliasBook()} onReturnFocus={returnToMore} />
      </Suspense>}
      {backupOpen && <Suspense fallback={null}>
        <BackupDialog onClose={() => useUi.getState().closeBackup()} onReturnFocus={returnToMore} />
      </Suspense>}
      {selectByListOpen && <Suspense fallback={null}>
        <SelectByListDialog
          initial={listSeed}
          accounts={accounts}
          onConfirm={(ids) => {
            useUi.getState().closeSelectByList();
            setListSeed("");
            // 挡住它们的搜索和筛选清掉、所在的分组展开、滚到第一个，都由定位的现有逻辑做
            useUi.getState().revealAccounts(ids);
          }}
          onClose={() => {
            useUi.getState().closeSelectByList();
            setListSeed("");
          }}
          onReturnFocus={returnToMore}
        />
      </Suspense>}
    </div>
  );
}

/**
 * 输入框放得下完整的占位文字就用它，放不下（侧栏拖窄时）换成短的。按输入框的实际宽度和字体量，
 * 侧栏宽度变了、字体换好了都重新量；读屏名称一直用完整的那句
 */
function useFittingPlaceholder(inputRef: RefObject<HTMLInputElement | null>, full: string, short: string): string {
  const [fits, setFits] = useState(true);
  useLayoutEffect(() => {
    const input = inputRef.current;
    const context = document.createElement("canvas").getContext("2d");
    if (!input || !context) return;
    const measure = () => {
      const style = getComputedStyle(input);
      // clientWidth 在有的浏览器里不去掉内边距，按外框宽度自己减
      const room = input.getBoundingClientRect().width - parseFloat(style.borderLeftWidth) - parseFloat(style.borderRightWidth)
        - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
      context.font = canvasFont(style);
      setFits(context.measureText(full).width <= room);
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(input);
    document.fonts?.addEventListener("loadingdone", measure);
    return () => {
      observer.disconnect();
      document.fonts?.removeEventListener("loadingdone", measure);
    };
  }, [inputRef, full]);
  return fits ? full : short;
}

interface SearchBoxProps {
  inputRef: RefObject<HTMLInputElement | null>;
  query: string;
  onQuery(query: string): void;
  onPaste(event: ClipboardEvent<HTMLInputElement>): void;
}

/** 侧栏搜索框。输入框的右内边距只在有搜索词、出现清空按钮时才留，侧栏最窄时占位文字也放得下 */
function SearchBox({ inputRef, query, onQuery, onPaste }: SearchBoxProps) {
  const { t } = useTranslation();
  const label = t("accounts.searchPlaceholder");
  const placeholder = useFittingPlaceholder(inputRef, label, t("accounts.searchPlaceholderShort"));
  return (
    <div className="relative min-w-0 flex-1">
      <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-faint" />
      <input
        ref={inputRef}
        value={query}
        onChange={(event) => onQuery(event.target.value)}
        onPaste={onPaste}
        onKeyDown={(event) => {
          if (event.key === "Escape" && query !== "") {
            event.stopPropagation();
            onQuery("");
          }
        }}
        placeholder={placeholder}
        aria-label={label}
        aria-keyshortcuts={SEARCH_KEYS}
        spellCheck={false}
        autoComplete="off"
        className={cn(
          "h-[30px] w-full rounded-md border border-sidebar-border bg-background/70 pl-8 text-[12.5px] outline-none transition-[border-color,box-shadow,background-color] placeholder:text-faint focus-visible:border-ring focus-visible:bg-background focus-visible:ring-3 focus-visible:ring-ring/30",
          query !== "" ? "pr-7" : "pr-2",
        )}
      />
      {query !== "" && (
        <button
          type="button"
          aria-label={t("accounts.clearSearch")}
          onClick={() => {
            onQuery("");
            inputRef.current?.focus();
          }}
          className="absolute top-1/2 right-1.5 grid size-5 -translate-y-1/2 place-items-center rounded text-faint outline-none hover:bg-sidebar-accent hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50"
        >
          <X className="size-3" />
        </button>
      )}
    </div>
  );
}

/** 首次加载账号列表时的占位骨架，行高与真实行一致，加载完成后不会跳动。 */
function SidebarSkeleton() {
  const widths = [62, 78, 54, 70, 84, 58, 74, 66, 80, 52, 72, 60];
  return (
    <div className="flex-1 overflow-hidden px-2.5 pt-[104px]" aria-hidden="true">
      {widths.map((width, index) => (
        <div
          key={index}
          className="flex items-center gap-2 px-1.5"
          style={{ height: ACCOUNT_ROW_HEIGHT, opacity: 1 - index * 0.07 }}
        >
          <span className="size-2 shrink-0 rounded-full bg-foreground/10" />
          <span className="h-2.5 animate-pulse rounded-sm bg-foreground/[0.08]" style={{ width: `${width}%` }} />
        </div>
      ))}
    </div>
  );
}
