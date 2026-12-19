import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent, type MouseEvent } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { useTranslation } from "react-i18next";
import { ContextMenu, ContextMenuContent, ContextMenuTrigger } from "@/components/ui/context-menu";
import type { AccountDto, GroupDto } from "@/ipc";
import { ariaShortcut, keyName, shortcutDef } from "@/features/commands/shortcuts";
import type { SearchReason } from "@/lib/account";
import { isMac } from "@/lib/platform";
import { groupKey, useUi } from "@/stores/ui";
import { copyEmails } from "./actions";
import { AccountMenuItems, GroupMenuItems, ListMenuItems } from "./AccountMenu";
import { accountRowHeight, AccountRow } from "./AccountRow";
import { GROUP_ROW_HEIGHT, GroupHeaderRow } from "./GroupHeaderRow";
import { bucketize } from "./takeNext";

const LIST_KEYS = ["Enter F2", ariaShortcut(shortcutDef("accountCopy"), isMac)].join(" ");

/** 页面上选中的文字落在这个元素里 */
function textSelectedIn(element: Element): boolean {
  const selection = window.getSelection();
  return !!selection && !selection.isCollapsed && element.contains(selection.anchorNode);
}

interface AccountListProps {
  /** 经过搜索与筛选后要显示的账号 */
  accounts: AccountDto[];
  /** 全部账号，用来还原选择集对应的账号对象 */
  allAccounts: AccountDto[];
  groups: GroupDto[];
  /** 搜索或筛选中：展示匹配账号，临时展开，不写入平时的折叠偏好。 */
  filtering: boolean;
  /** 侧栏搜索靠别名、加号地址或整域登记找到的邮箱和原因 */
  reasons?: ReadonlyMap<number, SearchReason>;
  /** 组名对上侧栏搜索的分组，「未分组」是 null */
  groupHits?: ReadonlySet<number | null>;
}

/** 列表里的一行：组头，或者一个账号 */
type ListRow =
  | { kind: "group"; key: string; group: GroupDto | null; count: number; collapsed: boolean }
  | { kind: "account"; key: string; account: AccountDto };

/** 右键点在了哪里，决定菜单显示哪一组内容 */
type MenuTarget = { kind: "blank" } | { kind: "accounts" } | { kind: "group"; group: GroupDto | null };

/**
 * 账号列表：按分组折叠展示。虚拟滚动把组头和账号都当作行，只渲染视口附近的行，
 * 几百上千个账号也保持流畅。
 * 选择方式：单击单选；Cmd/Ctrl 点选；Shift 连选；方向键移动，按住 Shift 扩展；
 * Cmd/Ctrl+A 全选；Cmd/Ctrl+C 按显示顺序复制所选的地址；Esc 收回到单选；Delete（macOS 上为 Cmd+Backspace）删除。
 * 折叠起来的账号不参与这些操作。
 */
export function AccountList({ accounts, allAccounts, groups, filtering, reasons, groupHits }: AccountListProps) {
  const { t } = useTranslation();
  const selectedIds = useUi((state) => state.selectedIds);
  const revealIds = useUi((state) => state.revealIds);
  const openAccountEditor = useUi((state) => state.openAccountEditor);
  const savedCollapsed = useUi((state) => state.collapsedGroups);
  // 查询结果默认展开；只在当前筛选视图里折叠，不覆盖普通视图的折叠偏好。
  const [filteredCollapsed, setFilteredCollapsed] = useState<string[]>([]);
  const collapsedGroups = filtering ? filteredCollapsed : savedCollapsed;

  const scrollRef = useRef<HTMLDivElement>(null);
  /** 键盘移动的当前位置；与 Shift 连选的起点分开记 */
  const cursorRef = useRef<number | null>(null);
  const [menuTarget, setMenuTarget] = useState<MenuTarget>({ kind: "blank" });

  // 分组按分组列表的顺序，未分组排最后（指向已删除分组的账号按未分组处理）；取下一个未用邮箱按同样的顺序挑
  const buckets = useMemo(() => bucketize(accounts, groups), [accounts, groups]);

  const rows = useMemo<ListRow[]>(() => {
    const collapsed = new Set(collapsedGroups);
    const result: ListRow[] = [];
    for (const { group, members } of buckets) {
      // “未分组”没有账号时不占一行；真实分组只在没有搜索和筛选时才显示空的
      if (members.length === 0 && (group === null || filtering)) continue;
      const key = groupKey(group?.id ?? null);
      const isCollapsed = collapsed.has(key);
      result.push({ kind: "group", key: `h${key}`, group, count: members.length, collapsed: isCollapsed });
      if (isCollapsed) continue;
      for (const account of members) result.push({ kind: "account", key: `a${account.id}`, account });
    }
    return result;
  }, [buckets, collapsedGroups, filtering]);

  /** 当前展开可见的账号，按显示顺序；连选、全选、方向键都以它为准 */
  const orderedIds = useMemo(
    () => rows.flatMap((row) => (row.kind === "account" ? [row.account.id] : [])),
    [rows],
  );
  const orderedIdsRef = useRef(orderedIds);
  orderedIdsRef.current = orderedIds;

  const rowIndexById = useMemo(() => {
    const map = new Map<number, number>();
    rows.forEach((row, index) => {
      if (row.kind === "account") map.set(row.account.id, index);
    });
    return map;
  }, [rows]);

  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: useCallback(
      (index: number) => {
        const row = rows[index];
        return row.kind === "group" ? GROUP_ROW_HEIGHT : accountRowHeight(row.account);
      },
      [rows],
    ),
    getItemKey: useCallback((index: number) => rows[index].key, [rows]),
    overscan: 12,
  });

  // 折叠分组后清掉不可见的选择，避免对看不见的账号执行快捷操作
  useEffect(() => {
    const { selectedIds: current, selectMany } = useUi.getState();
    if (current.size === 0 || useUi.getState().revealIds !== null) return;
    const visible = new Set(orderedIds);
    const kept = [...current].filter((id) => visible.has(id));
    if (kept.length !== current.size) selectMany(kept);
  }, [orderedIds]);

  // 要定位的账号（新添加的、刚登录成功的、从失败名单选中的一批）：所在的分组折叠着就先展开，
  // 全部露出来以后滚到最靠前的那个。还不在的账号不等；一个都不在时等着（新加的账号可能还没刷新出来）
  useEffect(() => {
    if (revealIds === null) return;
    const known = new Set(allAccounts.map((account) => account.id));
    const wanted = revealIds.filter((id) => known.has(id));
    if (!wanted.length) return;
    const hidden = wanted.filter((id) => !rowIndexById.has(id));
    if (hidden.length) {
      const listed = new Map(accounts.map((account) => [account.id, account]));
      const keys = new Set<string>();
      for (const id of hidden) {
        const account = listed.get(id);
        // 不在当前列表里的是被搜索或筛选挡住了：侧栏清掉条件以后，列表会重新挂载
        if (!account) continue;
        const grouped = groups.some((group) => group.id === account.groupId);
        keys.add(groupKey(grouped ? account.groupId : null));
      }
      if (!filtering) for (const key of keys) useUi.getState().setGroupCollapsed(key, false);
      else if (keys.size) setFilteredCollapsed((old) => old.some((key) => keys.has(key)) ? old.filter((key) => !keys.has(key)) : old);
      return;
    }
    const first = wanted.reduce((best, id) => rowIndexById.get(id)! < rowIndexById.get(best)! ? id : best);
    virtualizer.scrollToIndex(rowIndexById.get(first)!, { align: "center" });
    cursorRef.current = first;
    useUi.getState().clearReveal();
  }, [revealIds, rowIndexById, accounts, allAccounts, groups, filtering, virtualizer]);

  const handleClick = useCallback((event: MouseEvent, account: AccountDto) => {
    const ui = useUi.getState();
    cursorRef.current = account.id;
    if (event.shiftKey) ui.selectRange(orderedIdsRef.current, account.id);
    else if (event.metaKey || event.ctrlKey) ui.toggleSelect(account.id);
    else ui.selectOnly(account.id);
  }, []);

  const handleRowContextMenu = useCallback((account: AccountDto) => {
    const ui = useUi.getState();
    // 右键点在选择集之外：先改为只选中这一行，菜单就针对它
    if (!ui.selectedIds.has(account.id)) {
      ui.selectOnly(account.id);
      cursorRef.current = account.id;
    }
    setMenuTarget({ kind: "accounts" });
  }, []);

  const handleGroupToggle = useCallback((group: GroupDto | null) => {
    const ui = useUi.getState();
    const key = groupKey(group?.id ?? null);
    if (!filtering) ui.setGroupCollapsed(key, !ui.collapsedGroups.includes(key));
    else setFilteredCollapsed((old) => old.includes(key) ? old.filter((item) => item !== key) : [...old, key]);
  }, [filtering]);

  const handleGroupContextMenu = useCallback((group: GroupDto | null) => {
    setMenuTarget({ kind: "group", group });
  }, []);

  const selectAll = useCallback(() => {
    useUi.getState().selectMany(orderedIdsRef.current);
  }, []);

  /** 组里当前列出的邮箱（搜索、筛选时只算列出的），按显示顺序 */
  const groupMembers = (group: GroupDto | null) =>
    buckets.find((bucket) => (bucket.group?.id ?? null) === (group?.id ?? null))?.members.map((account) => account.id) ?? [];
  // 分组折叠着也能选中：展开、滚到第一个都交给上面定位的逻辑，普通视图和筛选视图各按各的折叠状态处理
  const selectGroupMembers = (group: GroupDto | null) => {
    const ids = groupMembers(group);
    if (ids.length) useUi.getState().revealAccounts(ids);
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const mod = event.metaKey || event.ctrlKey;
    if (mod && event.key.toLowerCase() === "a") {
      event.preventDefault();
      scrollRef.current?.focus({ preventScroll: true });
      selectAll();
      return;
    }
    // ⌘C（其他平台 Ctrl+C）按显示顺序复制所选、看得见的邮箱地址。只有选中的文字落在这个列表里时才让浏览器照常复制：
    // 阅读窗格里先前选中的文字在焦点移到列表以后还留着，不能让它顶替所选的地址
    if (mod && keyName(event.nativeEvent) === "c" && !event.shiftKey && !event.altKey && !event.repeat && !textSelectedIn(event.currentTarget)) {
      const picked = useUi.getState().selectedIds;
      const byId = new Map(accounts.map((account) => [account.id, account]));
      const list = orderedIds.flatMap((id) => (picked.has(id) ? [byId.get(id)!] : []));
      if (list.length) {
        event.preventDefault();
        void copyEmails(list);
      }
      return;
    }
    // 组头保留按钮本身的回车和空格；删除快捷键只针对账号列表。
    if ((event.target as HTMLElement).closest("[data-group-header]") && event.key !== "Escape") return;
    const ui = useUi.getState();

    if ((event.key === "Enter" || event.key === "F2") && !mod && !event.shiftKey && !event.altKey && !event.repeat && ui.selectedIds.size === 1) {
      const [id] = ui.selectedIds;
      if (rowIndexById.has(id)) {
        event.preventDefault();
        openAccountEditor(id);
      }
      return;
    }

    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      if (orderedIds.length === 0) return;
      const step = event.key === "ArrowDown" ? 1 : -1;
      const from = cursorRef.current ?? ui.anchorId ?? (ui.scope === "all" ? null : ui.scope);
      const fromIndex = from === null ? -1 : orderedIds.indexOf(from);
      const nextIndex =
        fromIndex === -1
          ? step === 1
            ? 0
            : orderedIds.length - 1
          : Math.min(orderedIds.length - 1, Math.max(0, fromIndex + step));
      const nextId = orderedIds[nextIndex];
      cursorRef.current = nextId;
      if (event.shiftKey) ui.selectRange(orderedIds, nextId);
      else ui.selectOnly(nextId);
      const rowIndex = rowIndexById.get(nextId);
      if (rowIndex !== undefined) virtualizer.scrollToIndex(rowIndex, { align: "auto" });
      return;
    }

    if (event.key === "Escape" && ui.selectedIds.size > 1) {
      event.preventDefault();
      const keep = cursorRef.current ?? ui.anchorId;
      if (keep !== null && ui.selectedIds.has(keep)) ui.selectOnly(keep);
      else ui.showAllInboxes();
      return;
    }

    if ((event.key === "Delete" || (event.key === "Backspace" && mod)) && ui.selectedIds.size > 0) {
      event.preventDefault();
      ui.requestRemove([...ui.selectedIds].filter((id) => rowIndexById.has(id)));
    }
  };

  const targets = useMemo(
    () => allAccounts.filter((account) => selectedIds.has(account.id) && rowIndexById.has(account.id)),
    [allAccounts, selectedIds, rowIndexById],
  );

  return (
    <ContextMenu>
      <ContextMenuTrigger asChild>
        <div
          ref={scrollRef}
          role="listbox"
          aria-multiselectable="true"
          aria-label={t("accounts.listLabel")}
          aria-keyshortcuts={LIST_KEYS}
          tabIndex={0}
          onKeyDown={handleKeyDown}
          onContextMenu={(event) => {
            const element = event.target as HTMLElement;
            if (!element.closest("[role=option]") && !element.closest("[data-group-header]")) {
              setMenuTarget({ kind: "blank" });
            }
          }}
          className="scroll-thin min-h-0 flex-1 overflow-y-auto px-2 pb-2 outline-none"
        >
          <div className="relative w-full" style={{ height: virtualizer.getTotalSize() }}>
            {virtualizer.getVirtualItems().map((item) => {
              const row = rows[item.index];
              if (row.kind === "group") {
                return (
                  <GroupHeaderRow
                    key={item.key}
                    group={row.group}
                    label={row.group?.name ?? t("groups.ungrouped")}
                    count={row.count}
                    collapsed={row.collapsed}
                    start={item.start}
                    onToggle={handleGroupToggle}
                    onContextMenu={handleGroupContextMenu}
                    nameHit={groupHits?.has(row.group?.id ?? null) ?? false}
                  />
                );
              }
              return (
                <AccountRow
                  key={item.key}
                  account={row.account}
                  selected={selectedIds.has(row.account.id)}
                  onClick={handleClick}
                  onEdit={openAccountEditor}
                  onContextMenu={handleRowContextMenu}
                  start={item.start}
                  hit={reasons?.get(row.account.id) ?? null}
                />
              );
            })}
          </div>
        </div>
      </ContextMenuTrigger>
      <ContextMenuContent className="min-w-52">
        {menuTarget.kind === "accounts" && targets.length > 0 ? (
          <AccountMenuItems targets={targets} groups={groups} />
        ) : menuTarget.kind === "group" ? (
          <GroupMenuItems
            group={menuTarget.group}
            listed={groupMembers(menuTarget.group).length}
            filtering={filtering}
            onSelectMembers={() => selectGroupMembers(menuTarget.group)}
          />
        ) : (
          <ListMenuItems onSelectAll={selectAll} canSelectAll={orderedIds.length > 0} hasAccounts={allAccounts.length > 0} />
        )}
      </ContextMenuContent>
    </ContextMenu>
  );
}
