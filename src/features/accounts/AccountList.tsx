import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent, type MouseEvent } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { useTranslation } from "react-i18next";
import { ContextMenu, ContextMenuContent, ContextMenuTrigger } from "@/components/ui/context-menu";
import type { AccountDto } from "@/ipc";
import { useUi } from "@/stores/ui";
import { AccountMenuItems, ListMenuItems } from "./AccountMenu";
import { ACCOUNT_ROW_HEIGHT, AccountRow } from "./AccountRow";

interface AccountListProps {
  /** 经过搜索与筛选后要显示的账号，顺序即显示顺序 */
  accounts: AccountDto[];
  /** 全部账号，用来还原选择集对应的账号对象 */
  allAccounts: AccountDto[];
}

/**
 * 账号列表：虚拟滚动，只渲染视口附近的行，几百上千个账号也保持流畅。
 * 选择方式：单击单选；Cmd/Ctrl 点选；Shift 连选；方向键移动，按住 Shift 扩展；
 * Cmd/Ctrl+A 全选；Esc 收回到单选；Delete（macOS 上为 Cmd+Backspace）删除。
 */
export function AccountList({ accounts, allAccounts }: AccountListProps) {
  const { t } = useTranslation();
  const selectedIds = useUi((state) => state.selectedIds);
  const revealId = useUi((state) => state.revealId);

  const scrollRef = useRef<HTMLDivElement>(null);
  /** 键盘移动的当前位置；与 Shift 连选的起点分开记 */
  const cursorRef = useRef<number | null>(null);
  /** 这次右键是否点在某一行上，决定菜单显示哪一组内容 */
  const [menuOnRow, setMenuOnRow] = useState(false);

  const orderedIds = useMemo(() => accounts.map((account) => account.id), [accounts]);
  const orderedIdsRef = useRef(orderedIds);
  orderedIdsRef.current = orderedIds;

  const virtualizer = useVirtualizer({
    count: accounts.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => ACCOUNT_ROW_HEIGHT,
    getItemKey: (index) => accounts[index].id,
    overscan: 12,
  });

  // 新添加或刚登录成功的账号：滚动到它
  useEffect(() => {
    if (revealId === null) return;
    const index = orderedIds.indexOf(revealId);
    if (index === -1) return;
    virtualizer.scrollToIndex(index, { align: "center" });
    cursorRef.current = revealId;
    useUi.getState().clearReveal();
  }, [revealId, orderedIds, virtualizer]);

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
    setMenuOnRow(true);
  }, []);

  const selectAll = useCallback(() => {
    useUi.getState().selectMany(orderedIdsRef.current);
  }, []);

  const handleKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const ui = useUi.getState();
    const mod = event.metaKey || event.ctrlKey;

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
      virtualizer.scrollToIndex(nextIndex, { align: "auto" });
      return;
    }

    if (mod && event.key.toLowerCase() === "a") {
      event.preventDefault();
      selectAll();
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
      ui.requestRemove([...ui.selectedIds]);
    }
  };

  const targets = useMemo(
    () => allAccounts.filter((account) => selectedIds.has(account.id)),
    [allAccounts, selectedIds],
  );

  return (
    <ContextMenu>
      <ContextMenuTrigger asChild>
        <div
          ref={scrollRef}
          role="listbox"
          aria-multiselectable="true"
          aria-label={t("accounts.listLabel")}
          tabIndex={0}
          onKeyDown={handleKeyDown}
          onContextMenu={(event) => {
            if (!(event.target as HTMLElement).closest("[role=option]")) setMenuOnRow(false);
          }}
          className="scroll-thin min-h-0 flex-1 overflow-y-auto px-2 pb-2 outline-none"
        >
          <div className="relative w-full" style={{ height: virtualizer.getTotalSize() }}>
            {virtualizer.getVirtualItems().map((item) => {
              const account = accounts[item.index];
              return (
                <AccountRow
                  key={item.key}
                  account={account}
                  selected={selectedIds.has(account.id)}
                  onClick={handleClick}
                  onContextMenu={handleRowContextMenu}
                  start={item.start}
                />
              );
            })}
          </div>
        </div>
      </ContextMenuTrigger>
      <ContextMenuContent className="min-w-52">
        {menuOnRow && targets.length > 0 ? (
          <AccountMenuItems targets={targets} />
        ) : (
          <ListMenuItems onSelectAll={selectAll} canSelectAll={orderedIds.length > 0} />
        )}
      </ContextMenuContent>
    </ContextMenu>
  );
}
