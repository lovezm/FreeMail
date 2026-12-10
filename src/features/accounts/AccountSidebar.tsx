import { lazy, Suspense, useDeferredValue, useEffect, useMemo, useRef, useState } from "react";
import { FolderPlus, Inbox, Plug, Plus, RotateCw, Search, SearchX, Send, Server, X } from "lucide-react";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { PaneHeader } from "@/components/app/PaneHeader";
import { Logo } from "@/components/brand/Logo";
import { Button } from "@/components/ui/button";
import { useAccounts } from "@/hooks/useAccounts";
import { useGroups } from "@/hooks/useGroups";
import { api, type AccountDto, type GroupDto } from "@/ipc";
import { LOCAL_API_KEY } from "@/features/local-api/localApi";
import { hasFailure, useForwardRules } from "@/features/forward/forward";
import { formatUnread, groupOf, matchesQuery, type StatusGroup } from "@/lib/account";
import { errorMessage } from "@/lib/errors";
import { isMac, TRAFFIC_LIGHT_WIDTH } from "@/lib/platform";
import { cn } from "@/lib/utils";
import { useUi } from "@/stores/ui";
import { AccountList } from "./AccountList";
import { ACCOUNT_ROW_HEIGHT } from "./AccountRow";
import { ReleaseFooter } from "@/components/app/ReleaseFooter";
import { ProbeIndicator } from "./ProbeIndicator";
import { SidebarEmpty } from "./SidebarEmpty";

type Filter = "all" | StatusGroup;

const ServerManager = lazy(() => import("@/features/servers/ServerManager").then((m) => ({ default: m.ServerManager })));
const LocalApiDialog = lazy(() => import("@/features/local-api/LocalApiDialog").then((m) => ({ default: m.LocalApiDialog })));
const ForwardRulesDialog = lazy(() => import("@/features/forward/ForwardRulesDialog").then((m) => ({ default: m.ForwardRulesDialog })));

/**
 * 顶部一排按钮按侧栏内容宽度收放：窄时收紧间距、"添加账号"只留图标，再窄（只有 Windows 和 Linux）收起"新建分组"
 * （账号右键菜单里也能新建）。Windows 和 Linux 左边是 82 像素宽的标志，比 macOS 的红绿灯多占地方，断点各算各的，
 * 侧栏拖到最窄（240）时按钮也不越过右边界。类名要写全，Tailwind 才认得出来。
 */
const HEADER = isMac
  ? { bar: "gap-0.5 @min-[260px]/accounts:gap-1 @min-[330px]/accounts:gap-2", group: "", add: "@max-[330px]/accounts:pr-1.5", text: "hidden @min-[330px]/accounts:inline" }
  : { bar: "gap-0.5 @min-[280px]/accounts:gap-1 @min-[356px]/accounts:gap-2", group: "@max-[256px]/accounts:hidden", add: "@max-[356px]/accounts:pr-1.5", text: "hidden @min-[356px]/accounts:inline" };

const NO_ACCOUNTS: AccountDto[] = [];
const NO_GROUPS: GroupDto[] = [];

/** 账号侧栏：顶部工具区（添加、搜索、全部收件箱、状态筛选）＋虚拟滚动的账号列表＋底部任务条。 */
export function AccountSidebar() {
  const { t } = useTranslation();
  const { data, isPending, isError, error, refetch, isRefetching } = useAccounts();
  const accounts = data ?? NO_ACCOUNTS;
  const groupQuery = useGroups();
  const groups = groupQuery.data ?? NO_GROUPS;
  const [serverManagerOpen, setServerManagerOpen] = useState(false);
  const serverButtonRef = useRef<HTMLButtonElement>(null);
  const localApiButtonRef = useRef<HTMLButtonElement>(null);
  const forwardButtonRef = useRef<HTMLButtonElement>(null);

  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<Filter>("all");
  const deferredQuery = useDeferredValue(query);
  const searchRef = useRef<HTMLInputElement>(null);

  const scope = useUi((state) => state.scope);
  const groupMailbox = useUi((state) => state.groupMailbox);
  const selectedCount = useUi((state) => state.selectedIds.size);
  const revealId = useUi((state) => state.revealId);
  const openAddDialog = useUi((state) => state.openAddDialog);
  const localApiOpen = useUi((state) => state.localApiOpen);
  const localApi = useQuery({ queryKey: LOCAL_API_KEY, queryFn: () => api.localApiState() }).data?.status;
  const forwardOpen = useUi((state) => state.forwardOpen);
  // 有规则最近一次没发成时在入口上标红点，不打开窗口也看得到
  const forwardFailed = hasFailure(useForwardRules().data);
  const showAllInboxes = useUi((state) => state.showAllInboxes);

  const counts = useMemo(() => {
    const result = { all: accounts.length, ok: 0, problem: 0, pending: 0, fresh: 0, unread: 0 };
    for (const account of accounts) {
      result[groupOf(account)] += 1;
      result.fresh += account.fresh;
      result.unread += account.unread;
    }
    return result;
  }, [accounts]);

  const visible = useMemo(
    () =>
      accounts.filter(
        (account) => (filter === "all" || groupOf(account) === filter) && matchesQuery(account, deferredQuery),
      ),
    [accounts, filter, deferredQuery],
  );

  // 账号被删除后，清掉指向它们的选择
  useEffect(() => {
    if (data) useUi.getState().pruneSelection(new Set(data.map((account) => account.id)));
  }, [data]);

  // 即使筛选结果为空、列表已经卸载，也要清除看不见的选择。
  useEffect(() => {
    const { selectedIds, selectMany, revealId } = useUi.getState();
    if (!data || selectedIds.size === 0 || revealId !== null) return;
    const visibleIds = new Set(visible.map((account) => account.id));
    const kept = [...selectedIds].filter((id) => visibleIds.has(id));
    if (kept.length !== selectedIds.size) selectMany(kept);
  }, [visible, data]);

  // 要定位的账号被当前的搜索或筛选挡住了：先把它们清掉
  useEffect(() => {
    if (revealId === null) return;
    const exists = accounts.some((account) => account.id === revealId);
    const shown = visible.some((account) => account.id === revealId);
    if (exists && !shown) {
      setQuery("");
      setFilter("all");
    }
  }, [revealId, accounts, visible]);

  // Cmd/Ctrl+F 聚焦搜索框
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "f" && !event.shiftKey && !event.altKey) {
        if (document.querySelector("[role=dialog],[role=alertdialog]")) return;
        event.preventDefault();
        searchRef.current?.focus();
        searchRef.current?.select();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  const loadFailed = isError || groupQuery.isError;
  const refreshing = isRefetching || groupQuery.isRefetching;
  const hasAccounts = accounts.length > 0;
  const filtering = filter !== "all" || deferredQuery.trim() !== "";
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
          className={HEADER.group}
          aria-label={t("groups.createTitle")}
          title={t("groups.createTitle")}
          onClick={() => useUi.getState().openGroupCreate()}
        >
          <FolderPlus />
        </Button>
        <Button
          ref={serverButtonRef}
          variant="ghost"
          size="icon-sm"
          aria-label={t("serverManager.title")}
          title={t("serverManager.title")}
          aria-haspopup="dialog"
          aria-expanded={serverManagerOpen}
          onClick={() => setServerManagerOpen(true)}
        >
          <Server />
        </Button>
        <Button
          ref={localApiButtonRef}
          variant="ghost"
          size="icon-sm"
          className="relative"
          aria-label={t("localApi.title")}
          title={localApi?.running ? t("localApi.entryRunning", { address: localApi.address ?? "" })
            : localApi?.error ? t("localApi.entryFailed", { reason: localApi.error }) : t("localApi.title")}
          data-local-api-entry={localApi?.running ? "running" : localApi?.error ? "error" : "stopped"}
          aria-haspopup="dialog"
          aria-expanded={localApiOpen}
          onClick={() => useUi.getState().openLocalApi()}
        >
          <Plug />
          {/* 开着或者没起来时在按钮上留个记号：启动时端口被占用，不打开窗口也看得到 */}
          {(localApi?.running || localApi?.error) && <span aria-hidden className={cn("absolute right-1 top-1 size-1.5 rounded-full", localApi.running ? "bg-emerald-500" : "bg-destructive")} />}
        </Button>
        <Button
          ref={forwardButtonRef}
          variant="ghost"
          size="icon-sm"
          className="relative"
          aria-label={t("forward.title")}
          title={forwardFailed ? t("forward.entryFailed") : t("forward.title")}
          data-forward-entry={forwardFailed ? "error" : "ok"}
          aria-haspopup="dialog"
          aria-expanded={forwardOpen}
          onClick={() => useUi.getState().openForward()}
        >
          <Send />
          {forwardFailed && <span aria-hidden className="absolute right-1 top-1 size-1.5 rounded-full bg-destructive" />}
        </Button>
        <Button size="sm" className={HEADER.add} aria-label={t("accounts.add")} title={t("accounts.add")} onClick={() => openAddDialog()}>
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
          <div className="px-2.5 pb-2">
            <div className="relative">
              <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-faint" />
              <input
                ref={searchRef}
                value={query}
                onChange={(event) => setQuery(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === "Escape" && query !== "") {
                    event.stopPropagation();
                    setQuery("");
                  }
                }}
                placeholder={t("accounts.searchPlaceholder")}
                aria-label={t("accounts.searchPlaceholder")}
                spellCheck={false}
                autoComplete="off"
                className="h-[30px] w-full rounded-md border border-sidebar-border bg-background/70 pr-7 pl-8 text-[12.5px] outline-none transition-[border-color,box-shadow,background-color] placeholder:text-faint focus-visible:border-ring focus-visible:bg-background focus-visible:ring-3 focus-visible:ring-ring/30"
              />
              {query !== "" && (
                <button
                  type="button"
                  aria-label={t("accounts.clearSearch")}
                  onClick={() => {
                    setQuery("");
                    searchRef.current?.focus();
                  }}
                  className="absolute top-1/2 right-1.5 grid size-5 -translate-y-1/2 place-items-center rounded text-faint outline-none hover:bg-sidebar-accent hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50"
                >
                  <X className="size-3" />
                </button>
              )}
            </div>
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

          <StatusFilter filter={filter} onChange={setFilter} counts={counts} />

          {visible.length > 0 || (!filtering && groups.length > 0) ? (
            <AccountList
              key={JSON.stringify([filter, deferredQuery.trim()])}
              accounts={visible}
              allAccounts={accounts}
              groups={groups}
              filtering={filtering}
            />
          ) : (
            <div className="flex flex-1 flex-col items-center gap-2 px-6 pt-10 text-center">
              <SearchX className="size-5 text-faint" />
              <p className="text-[12.5px] text-muted-foreground">{t("accounts.noMatch")}</p>
              <Button
                variant="ghost"
                size="xs"
                onClick={() => {
                  setQuery("");
                  setFilter("all");
                }}
              >
                {t("accounts.clearFilters")}
              </Button>
            </div>
          )}
        </>
      )}

      <ProbeIndicator />
      <ReleaseFooter />
      {serverManagerOpen && <Suspense fallback={null}>
        <ServerManager onClose={() => setServerManagerOpen(false)} onReturnFocus={() => serverButtonRef.current?.focus()} />
      </Suspense>}
      {localApiOpen && <Suspense fallback={null}>
        <LocalApiDialog onClose={() => useUi.getState().closeLocalApi()} onReturnFocus={() => localApiButtonRef.current?.focus()} />
      </Suspense>}
      {forwardOpen && <Suspense fallback={null}>
        <ForwardRulesDialog onClose={() => useUi.getState().closeForward()} onReturnFocus={() => forwardButtonRef.current?.focus()} />
      </Suspense>}
    </div>
  );
}

interface StatusFilterProps {
  filter: Filter;
  onChange(filter: Filter): void;
  counts: { all: number; ok: number; problem: number; pending: number };
}

/** 汇总兼筛选：共多少账号、多少可用、多少异常、多少待检测；点一下只看那一类。 */
function StatusFilter({ filter, onChange, counts }: StatusFilterProps) {
  const { t } = useTranslation();
  const items: { key: Filter; count: number; dot?: string }[] = [
    { key: "all", count: counts.all },
    { key: "ok", count: counts.ok, dot: "bg-ok" },
    { key: "problem", count: counts.problem, dot: "bg-danger" },
    { key: "pending", count: counts.pending, dot: "bg-idle" },
  ];

  return (
    <div
      role="tablist"
      aria-label={t("accounts.filter.label")}
      className="mx-2.5 mt-2.5 mb-1.5 flex items-center gap-0.5 border-b border-sidebar-border pb-1.5"
    >
      {items.map((item) => {
        const active = filter === item.key;
        return (
          <button
            key={item.key}
            type="button"
            role="tab"
            aria-selected={active}
            onClick={() => onChange(active && item.key !== "all" ? "all" : item.key)}
            className={cn(
              // 宽度按内容分配：数字到了三位数也不会把文字挤成省略号
              "flex h-6 min-w-0 flex-auto items-center justify-center gap-1 rounded-[5px] px-1 text-[11.5px] whitespace-nowrap transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring/50",
              active
                ? "bg-foreground/[0.08] font-medium text-foreground"
                : "text-muted-foreground hover:bg-sidebar-accent hover:text-foreground",
            )}
          >
            {item.dot && <span className={cn("size-[5px] shrink-0 rounded-full", item.dot)} />}
            <span className="truncate">{t(`accounts.filter.${item.key}`)}</span>
            <span className={cn("font-mono text-[11px] tabular-nums", active ? "text-foreground/70" : "text-faint")}>
              {item.count}
            </span>
          </button>
        );
      })}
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
