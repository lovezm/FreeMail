// 界面状态：侧栏选择、中栏显示范围、对话框开关、栏宽、分组折叠。
// 只有栏宽和分组的折叠状态会写入 localStorage，其余都是会话内状态。

import { create } from "zustand";
import { persist } from "zustand/middleware";
import type { AccountDto, AliasKind, GroupDto, MailScope } from "@/ipc";

export type AddAccountTab = "microsoft" | "import" | "imap";

/** 中栏显示的范围：全部收件箱，或某一个账号 */
export type Scope = "all" | number;

export const SIDEBAR_WIDTH = { min: 240, max: 420, initial: 312 } as const;
export const LIST_WIDTH = { min: 280, max: 560, initial: 352 } as const;

const EMPTY_SELECTION: ReadonlySet<number> = new Set();

/** 分组在界面状态里的键：真实分组用 g<id>，“未分组”用 none */
export function groupKey(groupId: number | null): string {
  return groupId === null ? "none" : `g${groupId}`;
}

/** “新建分组 / 重命名分组”对话框的状态 */
export type GroupDialogState =
  | {
      mode: "create";
      /** 建好之后顺便移进去的账号 */
      moveIds: number[];
      /** 建好之后通知发起方，例如让下拉框选中新分组 */
      onCreated?: (group: GroupDto) => void;
    }
  | { mode: "rename"; group: GroupDto };

export type NoteTarget = Pick<AccountDto, "id" | "email" | "note">;
/** 设置代理的对象：一批邮箱，或者一个分组 */
export type ProxyRouteTarget =
  | { kind: "accounts"; accounts: Pick<AccountDto, "id" | "email" | "proxy">[] }
  | { kind: "group"; group: GroupDto };

/** 打开别名簿时先停在哪一页、按什么筛选 */
export interface AliasBookOptions {
  tab?: "saved" | "found";
  kind?: AliasKind;
  accountId?: number | null;
  /** 先填进搜索框的字，比如某个地址 */
  search?: string;
}

/** 有自己的窗口开关、出错时要清掉的几层错误边界：账号栏、邮件列表、App 里的对话框那一层 */
export type WindowLayer = "sidebar" | "list" | "dialogs";

/** 侧栏的选中状态，撤销取号时用来恢复 */
export type SelectionSnapshot = { scope: Scope; groupMailbox: { id: number | null } | null; selectedIds: ReadonlySet<number>; anchorId: number | null };

/** 批量窗口只冻结目标身份，不保留账号的凭据或整条邮件。 */
export type AccountActionTarget = Pick<AccountDto, "id" | "email" | "provider">;
/** 打开编辑窗时先把焦点放到哪一项：password 是密码框（「修改密码」按钮用） */
export type AccountEditorFocus = "password";
type AccountAction = "export" | "refresh";

interface UiState {
  scope: Scope;
  groupMailbox: { id: number | null } | null;
  /** 侧栏里被选中的账号（可多选） */
  selectedIds: ReadonlySet<number>;
  /** Shift 连选的起点 */
  anchorId: number | null;
  /** 希望侧栏滚动到并显示出来的账号（选中的那几个），侧栏处理后清空 */
  revealIds: number[] | null;

  addDialog: { open: boolean; tab: AddAccountTab };
  /** 等待二次确认的删除目标；null 表示没有待确认的删除 */
  removeTarget: number[] | null;
  noteTargets: NoteTarget[] | null;
  accountAction: { kind: AccountAction; targets: AccountActionTarget[] } | null;
  /** 只保留当前编辑账号的编号，凭据留在弹窗自身。 */
  editingAccountId: number | null;
  /** 编辑窗打开后先聚焦哪一项；null 表示照常 */
  editingFocus: AccountEditorFocus | null;
  groupDialog: GroupDialogState | null;
  /** 等待二次确认的待删除分组 */
  removeGroupTarget: GroupDto | null;
  /** 本地 API 服务的设置窗口；侧栏按钮和账号右键的提示都能打开它 */
  localApiOpen: boolean;
  /** 新邮件转发规则的窗口 */
  forwardOpen: boolean;
  /** 正在给谁设置代理 */
  proxyRoute: ProxyRouteTarget | null;
  /** 代理池窗口；收发设置和设置代理的对话框都能打开它 */
  proxyPoolOpen: boolean;
  /** 邮局服务器管理窗口；侧栏的「更多」菜单和命令面板都能打开它 */
  serverManagerOpen: boolean;
  /** 别名簿窗口；侧栏的「更多」菜单和命令面板都能打开它 */
  aliasBook: AliasBookOptions | null;
  /** 收发设置窗口；邮件列表顶部的按钮和命令面板都能打开它 */
  receiveSettingsOpen: boolean;
  /** 备份与恢复窗口；侧栏的「更多」菜单和命令面板都能打开它 */
  backupOpen: boolean;
  /** 按清单选中账号的窗口。粘贴带进来的地址留在侧栏自己的状态里，不进这里 */
  selectByListOpen: boolean;
  /** 命令面板 */
  paletteOpen: boolean;
  /** 键盘快捷键说明窗口 */
  shortcutHelpOpen: boolean;
  /** 取码表看的是哪个范围；null 表示没开着。侧栏右键菜单、中栏工具条和命令面板都能打开 */
  codeTable: { scope: MailScope } | null;
  /** 折叠起来的分组（groupKey），记在本机 */
  collapsedGroups: string[];

  sidebarWidth: number;
  listWidth: number;

  showAllInboxes(): void;
  showGroupMailbox(id: number | null): void;
  selectOnly(id: number): void;
  toggleSelect(id: number): void;
  /** 在当前可见顺序 orderedIds 里，从起点连选到 id */
  selectRange(orderedIds: number[], id: number): void;
  selectMany(ids: number[]): void;
  /** 账号列表变化后，清掉已经不存在的选择 */
  pruneSelection(existingIds: ReadonlySet<number>): void;
  reveal(id: number): void;
  /**
   * 在侧栏选中这些账号并定位到它们：挡住它们的搜索和筛选清掉、所在的分组展开、滚到第一个。
   * 侧栏只认还在的账号；一个都不在时一直等着（新加的账号可能还没出现在列表里）
   */
  revealAccounts(ids: readonly number[]): void;
  clearReveal(): void;
  /** 恢复到之前记下的选中状态 */
  restoreSelection(snapshot: SelectionSnapshot): void;

  openAddDialog(tab?: AddAccountTab): void;
  setAddDialogTab(tab: AddAccountTab): void;
  closeAddDialog(): void;
  openAccountEditor(id: number, focus?: AccountEditorFocus): void;
  closeAccountEditor(): void;
  openAccountAction(kind: AccountAction, targets: readonly AccountActionTarget[]): void;
  closeAccountAction(): void;
  openNoteDialog(accounts: NoteTarget[]): void;
  closeNoteDialog(): void;
  requestRemove(ids: number[]): void;
  clearRemove(): void;
  openGroupCreate(moveIds?: number[], onCreated?: (group: GroupDto) => void): void;
  openGroupRename(group: GroupDto): void;
  closeGroupDialog(): void;
  requestRemoveGroup(group: GroupDto): void;
  clearRemoveGroup(): void;
  openLocalApi(): void;
  closeLocalApi(): void;
  openForward(): void;
  closeForward(): void;
  /** 给一批邮箱或一个分组设置代理 */
  openProxyRoute(target: ProxyRouteTarget): void;
  closeProxyRoute(): void;
  openProxyPool(): void;
  closeProxyPool(): void;
  openServerManager(): void;
  closeServerManager(): void;
  openAliasBook(options?: AliasBookOptions): void;
  closeAliasBook(): void;
  openReceiveSettings(): void;
  closeReceiveSettings(): void;
  openBackup(): void;
  closeBackup(): void;
  openSelectByList(): void;
  closeSelectByList(): void;
  openPalette(): void;
  closePalette(): void;
  openShortcutHelp(): void;
  closeShortcutHelp(): void;
  /** 打开取码表。选中邮箱的范围里一个邮箱都没有时不打开 */
  openCodeTable(scope: MailScope): void;
  closeCodeTable(): void;
  /**
   * 关掉某一层错误边界自己渲染的窗口（栏宽、折叠、侧栏选中都不动），给错误边界的清理用。
   * sidebar 是账号栏里的邮局服务器管理、本地 API、转发规则、别名簿、备份与恢复、按清单选中；list 是收发设置；
   * dialogs 是 App 里的那一组对话框。别的层开着的窗口不动，免得关掉人家没保存的内容、绕过人家防丢内容的保护。
   * 添加账号窗口的收尾（重置微软登录、清掉看过的导入结果）不在这里，见 features/add-account/closeAddAccount.ts
   */
  closeLayerWindows(layer: WindowLayer): void;
  setGroupCollapsed(key: string, collapsed: boolean): void;

  setSidebarWidth(width: number): void;
  setListWidth(width: number): void;
}

const clamp = (value: number, min: number, max: number) => Math.min(max, Math.max(min, value));

/** 选择集变化后，中栏应该跟到哪里：恰好选中一个就显示它，否则保持不变 */
function scopeAfter(selection: ReadonlySet<number>, current: Scope): Scope {
  if (selection.size === 1) return [...selection][0];
  if (selection.size === 0) return "all";
  return current;
}

export const useUi = create<UiState>()(
  persist(
    (set, get) => ({
      scope: "all",
      groupMailbox: null,
      selectedIds: EMPTY_SELECTION,
      anchorId: null,
      revealIds: null,
      addDialog: { open: false, tab: "imap" },
      removeTarget: null,
      noteTargets: null,
      accountAction: null,
      editingAccountId: null,
      editingFocus: null,
      groupDialog: null,
      removeGroupTarget: null,
      localApiOpen: false,
      forwardOpen: false,
      proxyRoute: null,
      proxyPoolOpen: false,
      serverManagerOpen: false,
      aliasBook: null,
      receiveSettingsOpen: false,
      backupOpen: false,
      selectByListOpen: false,
      paletteOpen: false,
      shortcutHelpOpen: false,
      codeTable: null,
      collapsedGroups: [],
      sidebarWidth: SIDEBAR_WIDTH.initial,
      listWidth: LIST_WIDTH.initial,

      showGroupMailbox: (id) => set({ scope: "all", groupMailbox: { id }, selectedIds: EMPTY_SELECTION, anchorId: null }),
      showAllInboxes: () => set({ scope: "all", groupMailbox: null, selectedIds: EMPTY_SELECTION, anchorId: null }),

      selectOnly: (id) => set({ scope: id, groupMailbox: null, selectedIds: new Set([id]), anchorId: id }),

      toggleSelect: (id) => {
        const next = new Set(get().selectedIds);
        if (next.has(id)) next.delete(id);
        else next.add(id);
        set({ groupMailbox: null, selectedIds: next, anchorId: id, scope: scopeAfter(next, get().scope) });
      },

      selectRange: (orderedIds, id) => {
        const { anchorId } = get();
        const from = anchorId === null ? -1 : orderedIds.indexOf(anchorId);
        const to = orderedIds.indexOf(id);
        if (to === -1) return;
        if (from === -1) {
          get().selectOnly(id);
          return;
        }
        const [start, end] = from <= to ? [from, to] : [to, from];
        const next = new Set(orderedIds.slice(start, end + 1));
        // 连选不移动起点，这样可以反复调整范围
        set({ groupMailbox: null, selectedIds: next, scope: scopeAfter(next, get().scope) });
      },

      selectMany: (ids) => {
        const next = new Set(ids);
        set({
          selectedIds: next,
          groupMailbox: null,
          anchorId: ids.length > 0 ? ids[0] : null,
          scope: scopeAfter(next, get().scope),
        });
      },

      pruneSelection: (existingIds) => {
        const { selectedIds, scope, anchorId } = get();
        let changed = false;
        const next = new Set<number>();
        for (const id of selectedIds) {
          if (existingIds.has(id)) next.add(id);
          else changed = true;
        }
        const scopeGone = scope !== "all" && !existingIds.has(scope);
        if (!changed && !scopeGone) return;
        set({
          selectedIds: changed ? next : selectedIds,
          anchorId: anchorId !== null && existingIds.has(anchorId) ? anchorId : null,
          scope: scopeGone ? scopeAfter(next, "all") : scopeAfter(next, scope),
        });
      },

      reveal: (id) => get().revealAccounts([id]),
      revealAccounts: (ids) => {
        const unique = [...new Set(ids)];
        if (!unique.length) return;
        const next = new Set(unique);
        set({ selectedIds: next, anchorId: unique[0], groupMailbox: null, scope: scopeAfter(next, get().scope), revealIds: unique });
      },
      clearReveal: () => set({ revealIds: null }),
      restoreSelection: ({ scope, groupMailbox, selectedIds, anchorId }) => set({ scope, groupMailbox, selectedIds, anchorId, revealIds: null }),

      openAddDialog: (tab = "imap") => set({ addDialog: { open: true, tab } }),
      setAddDialogTab: (tab) => set((state) => ({ addDialog: { ...state.addDialog, tab } })),
      closeAddDialog: () => set((state) => ({ addDialog: { ...state.addDialog, open: false } })),
      openAccountEditor: (id, focus) => set({ editingAccountId: id, editingFocus: focus ?? null }),
      closeAccountEditor: () => set({ editingAccountId: null, editingFocus: null }),
      openAccountAction: (kind, accounts) => {
        const targets = new Map<number, AccountActionTarget>();
        for (const { id, email, provider } of accounts) {
          if (Number.isSafeInteger(id) && id > 0 && !targets.has(id)) targets.set(id, { id, email, provider });
        }
        if (!targets.size) return;
        set({ accountAction: { kind, targets: [...targets.values()] } });
      },
      closeAccountAction: () => set({ accountAction: null }),
      openNoteDialog: (accounts) => set({
        noteTargets: accounts.length ? accounts.map(({ id, email, note }) => ({ id, email, note })) : null,
      }),
      closeNoteDialog: () => set({ noteTargets: null }),
      requestRemove: (ids) => set({ removeTarget: ids.length > 0 ? ids : null }),
      clearRemove: () => set({ removeTarget: null }),
      openGroupCreate: (moveIds = [], onCreated) => set({ groupDialog: { mode: "create", moveIds, onCreated } }),
      openGroupRename: (group) => set({ groupDialog: { mode: "rename", group } }),
      closeGroupDialog: () => set({ groupDialog: null }),
      requestRemoveGroup: (group) => set({ removeGroupTarget: group }),
      clearRemoveGroup: () => set({ removeGroupTarget: null }),
      openLocalApi: () => set({ localApiOpen: true }),
      closeLocalApi: () => set({ localApiOpen: false }),
      openForward: () => set({ forwardOpen: true }),
      closeForward: () => set({ forwardOpen: false }),
      openProxyRoute: (target) => {
        if (target.kind === "group") { set({ proxyRoute: { kind: "group", group: { ...target.group } } }); return; }
        if (!target.accounts.length) return;
        // 只留对话框用得到的几项，固定在打开那一刻
        set({ proxyRoute: { kind: "accounts", accounts: target.accounts.map(({ id, email, proxy }) => ({ id, email, proxy })) } });
      },
      closeProxyRoute: () => set({ proxyRoute: null }),
      openProxyPool: () => set({ proxyPoolOpen: true }),
      closeProxyPool: () => set({ proxyPoolOpen: false }),
      openServerManager: () => set({ serverManagerOpen: true }),
      closeServerManager: () => set({ serverManagerOpen: false }),
      openAliasBook: (options = {}) => set({ aliasBook: { ...options } }),
      closeAliasBook: () => set({ aliasBook: null }),
      openReceiveSettings: () => set({ receiveSettingsOpen: true }),
      closeReceiveSettings: () => set({ receiveSettingsOpen: false }),
      openBackup: () => set({ backupOpen: true }),
      closeBackup: () => set({ backupOpen: false }),
      openSelectByList: () => set({ selectByListOpen: true }),
      closeSelectByList: () => set({ selectByListOpen: false }),
      openPalette: () => set({ paletteOpen: true }),
      closePalette: () => set({ paletteOpen: false }),
      openShortcutHelp: () => set({ shortcutHelpOpen: true }),
      closeShortcutHelp: () => set({ shortcutHelpOpen: false }),
      openCodeTable: (scope) => {
        if (scope.kind === "accounts" && !scope.ids.length) return;
        // 固定在打开那一刻：之后侧栏怎么选都不影响这张表看哪些邮箱
        set({ codeTable: { scope: scope.kind === "accounts" ? { kind: "accounts", ids: [...scope.ids] } : { ...scope } } });
      },
      closeCodeTable: () => set({ codeTable: null }),
      closeLayerWindows: (layer) => set((state) => {
        if (layer === "sidebar") {
          return { serverManagerOpen: false, localApiOpen: false, forwardOpen: false, aliasBook: null, backupOpen: false, selectByListOpen: false };
        }
        if (layer === "list") return { receiveSettingsOpen: false };
        // 编辑账号的焦点和编号一起清，和 closeAccountEditor 保持一致
        return {
          addDialog: { ...state.addDialog, open: false }, removeTarget: null, noteTargets: null, accountAction: null,
          editingAccountId: null, editingFocus: null, groupDialog: null, removeGroupTarget: null,
          proxyRoute: null, proxyPoolOpen: false, paletteOpen: false, shortcutHelpOpen: false, codeTable: null,
        };
      }),
      setGroupCollapsed: (key, collapsed) =>
        set((state) => {
          const has = state.collapsedGroups.includes(key);
          if (has === collapsed) return state;
          return {
            collapsedGroups: collapsed
              ? [...state.collapsedGroups, key]
              : state.collapsedGroups.filter((item) => item !== key),
          };
        }),

      setSidebarWidth: (width) =>
        set({ sidebarWidth: clamp(Math.round(width), SIDEBAR_WIDTH.min, SIDEBAR_WIDTH.max) }),
      setListWidth: (width) => set({ listWidth: clamp(Math.round(width), LIST_WIDTH.min, LIST_WIDTH.max) }),
    }),
    {
      name: "freemail.layout",
      version: 1,
      partialize: (state) => ({
        sidebarWidth: state.sidebarWidth,
        listWidth: state.listWidth,
        collapsedGroups: state.collapsedGroups,
      }),
    },
  ),
);
