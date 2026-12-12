import { useEffect, useMemo, useState } from "react";
import { useIsMutating, useMutation, useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { create } from "zustand";
import { ACCOUNTS_KEY, useAccounts } from "@/hooks/useAccounts";
import { api, type AccountDto, type MailPage, type MailRow, type MailScope, type MailFolder, type ReceiveFolders, type ReceiveMode, type ReceiveStatus } from "@/ipc";
import { showError } from "@/lib/errors";
import { useUi } from "@/stores/ui";
import { NO_SEARCH, type MailSearch } from "./mailSearch";

export const RECEIVE_SETTINGS_KEY = ["receive-settings"];
/** 收发设置。阅读窗格据此决定打开邮件时是否标为已读。 */
export function useReceiveSettings() {
  return useQuery({ queryKey: RECEIVE_SETTINGS_KEY, queryFn: api.receiveSettings, staleTime: 60000 });
}

/**
 * 侧栏的选择换成邮件范围。选中邮件用的键是 JSON.stringify([范围, 文件夹])，
 * 列表、阅读窗格和等验证码打开邮件时都靠这一个函数拼出一字不差的范围。
 */
export function scopeOf(ids: ReadonlySet<number>, group: { id: number | null } | null): MailScope {
  return group ? { kind: "group", groupId: group.id } : ids.size
    ? { kind: "accounts", ids: [...ids].sort((a, b) => a - b) } : { kind: "all" };
}

export function useMailScope(): MailScope {
  const ids = useUi((s) => s.selectedIds);
  const group = useUi((s) => s.groupMailbox);
  return useMemo(() => scopeOf(ids, group), [ids, group]);
}
/** 只看寄给某个收件地址的邮件。筛选跟着账号走：换到别的账号或多选时自然不生效。 */
export interface RecipientFilter { accountId: number; address: string }
/**
 * 邮件是怎么打开的：鼠标点开、回车打开、从通知或等验证码打开的算 pointer；用 J、K 或方向键翻到的算 keyboard。
 * 键盘翻到的要停留一会儿才算在读（见 useDwell），翻过去的不标已读、不联网
 */
export type OpenedBy = "pointer" | "keyboard";
export const useReader = create<{ folder: MailFolder; setFolder(folder: MailFolder): void;
  recipient: RecipientFilter | null; setRecipient(recipient: RecipientFilter | null): void;
  search: MailSearch; setSearch(change: Partial<MailSearch>): void;
  /** 清掉所有搜索与筛选条件。`cleared` 每清一次加一，搜索框据此把还没生效的字也清掉 */
  clearSearch(): void; cleared: number;
  /** 每从通知跳进来一次加一。列表据此从第一页重新开始，不停在之前翻到的那一页 */
  jumps: number;
  selected: { scope: string; row: MailRow; by: OpenedBy } | null; select(scope: string, row: MailRow | null, by?: OpenedBy): void }>((set) => ({
  folder: "all", setFolder: (folder) => set({ folder, selected: null }),
  recipient: null, setRecipient: (recipient) => set({ recipient, selected: null }),
  // 搜索与筛选跟着列表走，换范围、换文件夹都保留；打开着的邮件不在结果里时由列表自己取消
  search: NO_SEARCH, setSearch: (change) => set((s) => ({ search: { ...s.search, ...change } })),
  cleared: 0, clearSearch: () => set((s) => ({ search: NO_SEARCH, cleared: s.cleared + 1 })),
  jumps: 0,
  selected: null, select: (scope, row, by = "pointer") => set({ selected: row ? { scope, row, by } : null }),
}));

/**
 * 阅读窗格显示的是哪封：选中的邮件属于当前范围和文件夹时才算，否则为空。
 * key 在范围、文件夹或这封邮件（按编号）变了时都会变，阅读窗格的错误边界用它作复位的键；
 * 同一封邮件只是已读状态变了、或者打开方式变了时不变。`by` 是这封邮件的打开方式
 */
export function useVisibleMail(): { row: MailRow | null; key: string; by: OpenedBy } {
  const scope = useMailScope();
  const folder = useReader((s) => s.folder);
  const selected = useReader((s) => s.selected);
  const scopeKey = JSON.stringify([scope, folder]);
  const row = selected?.scope === scopeKey ? selected.row : null;
  return { row, key: scopeKey + "|" + (row?.id ?? ""), by: selected?.by ?? "pointer" };
}

/** 键盘翻到的邮件停留这么久才算在读：自动标已读、去取还不知道的附件清单 */
export const DWELL_MS = 1000;

/**
 * 键盘翻到的邮件，active 为真以后停留满 1 秒才算在读；鼠标点开、回车打开的立刻算，by 变成 pointer 时也立刻算。
 * 用的地方随邮件挂载、换一封就卸载，所以切到别的邮件就等于取消计时
 */
export function useDwell(by: OpenedBy, active = true): boolean {
  const [done, setDone] = useState(false);
  const waiting = by === "keyboard" && active && !done;
  useEffect(() => {
    if (!waiting) return;
    const timer = setTimeout(() => setDone(true), DWELL_MS);
    return () => clearTimeout(timer);
  }, [waiting]);
  return by !== "keyboard" || done;
}

/**
 * 点了新邮件通知以后：回到全部邮件、去掉筛选，打开通知里的那封。通知里是好几封时 `mail` 为空，只回到列表。
 * 列表要重新取：手里的旧结果还没有这封新邮件，拿它来对会把刚选中的邮件当成"已经不在了"而取消。
 */
export function openMailFromNotice(qc: QueryClient, mail: MailRow | null) {
  useUi.getState().showAllInboxes();
  const scope: MailScope = { kind: "all" };
  // 从通知打开的算点开：照旧立刻标已读
  useReader.setState((s) => ({ folder: "all", recipient: null, search: NO_SEARCH, cleared: s.cleared + 1, jumps: s.jumps + 1,
    selected: mail ? { scope: JSON.stringify([scope, "all"]), row: mail, by: "pointer" } : null }));
  void qc.resetQueries({ queryKey: ["mail-list"] });
  void qc.invalidateQueries({ queryKey: ACCOUNTS_KEY });
}

export function useJobStatus() {
  return useQuery<ReceiveStatus | null>({ queryKey: ["receive-status"], queryFn: api.receiveStatus,
    refetchInterval: (q) => q.state.status === "error" ? 5000 : q.state.data?.running ? 800 : false,
    refetchOnWindowFocus: "always", refetchOnMount: "always", refetchIntervalInBackground: true });
}

export function useStartReceive() {
  const qc = useQueryClient();
  const pending = useIsMutating({ mutationKey: ["start-receive"] }) > 0;
  const start = useMutation({
    mutationKey: ["start-receive"], networkMode: "always",
    // 不指定方式时用增量：只下载新邮件，并同步已读状态和服务器上的删除
    mutationFn: ({ scope, folders, mode = "sync" }: { scope: MailScope; folders: ReceiveFolders; mode?: ReceiveMode }) => api.receiveStart(scope, folders, mode),
    // 旧的状态查询可能比开始命令更晚返回；丢弃旧结果。
    onMutate: () => qc.cancelQueries({ queryKey: ["receive-status"] }),
    // 后端交回的是占位以后的整份状态：被换下来的手动任务可能刚并进上次手动收取
    onSuccess: (status) => { qc.setQueryData<ReceiveStatus>(["receive-status"], status); },
    onError: (e) => { showError(e); void qc.invalidateQueries({ queryKey: ["receive-status"] }); },
  });
  return { pending, start: start.mutate };
}

/** 一个范围里有哪些邮箱 */
export function membersOf<T extends { id: number; groupId: number | null }>(accounts: readonly T[], scope: MailScope): T[] {
  if (scope.kind === "all") return [...accounts];
  if (scope.kind === "group") return accounts.filter((a) => a.groupId === scope.groupId);
  const ids = new Set(scope.ids);
  return accounts.filter((a) => ids.has(a.id));
}

const NO_ACCOUNTS: AccountDto[] = [];

/** 正在收取：开始命令还没回来，或者后台任务还在跑。按点下的当下判断，不用渲染时的旧值 */
function receiveBusy(qc: QueryClient): boolean {
  return qc.isMutating({ mutationKey: ["start-receive"] }) > 0 || !!qc.getQueryData<ReceiveStatus>(["receive-status"])?.running;
}

/**
 * 叫停编号是 `jobId` 的收取：还没开始的邮箱不再收，正在收的收完。列表上方的「停止」和命令面板共用。
 * 编号对不上（已经换了一轮）时后端什么也不做。
 */
export function stopReceive(qc: QueryClient, jobId: string) {
  void (async () => {
    // 旧的状态查询可能比叫停命令更晚返回；丢弃旧结果
    await qc.cancelQueries({ queryKey: ["receive-status"] });
    try {
      qc.setQueryData<ReceiveStatus | null>(["receive-status"], await api.receiveCancel(jobId));
    } catch (error) {
      showError(error);
      void qc.invalidateQueries({ queryKey: ["receive-status"] });
    }
  })();
}

/**
 * 收取当前范围：邮件列表上的「收取邮件」按钮、R 键和命令面板共用。
 * 看的是已发送时收已发送，否则收收件箱和垃圾箱；`disabled` 在正在收取或范围里没有邮箱时为真。
 * `receiveIncoming` 不管看的是哪个文件夹，都收收件箱和垃圾箱：验证码提示里的「收取」用，验证码只在来信里。
 */
export function useReceiveCurrent() {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const accounts = useAccounts().data ?? NO_ACCOUNTS;
  const scope = useMailScope();
  const folder = useReader((s) => s.folder);
  const members = useMemo(() => membersOf(accounts, scope), [accounts, scope]);
  const status = useJobStatus();
  const { pending, start } = useStartReceive();
  const running = pending || !!status.data?.running;
  const folders: ReceiveFolders = folder === "sent" ? "sent" : "incoming";
  const disabled = !members.length || running || status.isPending;
  return {
    scope, folder, members, folders, running, disabled, job: status.data ?? null,
    receive: (mode: ReceiveMode = "sync") => start({ scope, folders, mode }),
    // 提示里的按钮可能过了好几秒才点：那时再看一次是不是正在收
    receiveIncoming: () => {
      if (!members.length) { toast.info(t("shortcuts.noScope")); return; }
      if (receiveBusy(qc)) { toast.info(t("shortcuts.receiveBusy")); return; }
      start({ scope, folders: "incoming", mode: "sync" });
    },
  };
}

/** 把一个范围（和文件夹）里的未读邮件全部标为已读并写回服务器。本机先改好，写回的结果随后提示。 */
export function useMarkAllRead() {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const mark = useMutation({
    mutationKey: ["mail-read-all"], networkMode: "always",
    mutationFn: ({ scope, folder }: { scope: MailScope; folder: MailFolder }) => api.mailMarkAllRead(scope, folder),
    onSuccess: (outcome) => {
      if (!outcome.marked) { toast.info(t("mail.readAll.none")); return; }
      toast.success(t("mail.readAll.done", { count: outcome.marked }));
      if (outcome.pending > 0 && outcome.errors.length) {
        toast.warning(t("mail.seenPending", { count: outcome.pending }), { description: outcome.errors[0] });
      }
    },
    onError: (e) => showError(e),
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: ["mail-list"] });
      void qc.invalidateQueries({ queryKey: ACCOUNTS_KEY });
    },
  });
  return { markAllRead: mark.mutate, pending: mark.isPending };
}

/** 把邮件标为已读或未读。列表先按新状态显示，写回服务器的结果随后提示。 */
export function useMarkSeen() {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const mark = useMutation({
    mutationKey: ["mail-seen"], networkMode: "always",
    mutationFn: ({ ids, seen }: { ids: number[]; seen: boolean }) => api.mailSetSeen(ids, seen),
    onMutate: ({ ids, seen }) => {
      const changed = new Set(ids);
      qc.setQueriesData<MailPage>({ queryKey: ["mail-list"] }, (page) => page && {
        ...page, items: page.items.map((row) => changed.has(row.id) && row.seen !== seen ? { ...row, seen } : row),
      });
    },
    onSuccess: (outcome) => {
      // 本机已经改好；这里只说明服务器那边还没同步
      if (outcome.pending > 0 && outcome.errors.length) {
        toast.warning(t("mail.seenPending", { count: outcome.pending }), { description: outcome.errors[0] });
      }
    },
    onError: (e) => showError(e),
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: ["mail-list"] });
      void qc.invalidateQueries({ queryKey: ACCOUNTS_KEY });
    },
  });
  return mark.mutate;
}
