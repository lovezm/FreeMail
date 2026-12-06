import { useMemo } from "react";
import { useIsMutating, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { create } from "zustand";
import { ACCOUNTS_KEY } from "@/hooks/useAccounts";
import { api, type MailPage, type MailRow, type MailScope, type MailFolder, type ReceiveFolders, type ReceiveJob, type ReceiveMode } from "@/ipc";
import { showError } from "@/lib/errors";
import { useUi } from "@/stores/ui";
import { NO_SEARCH, type MailSearch } from "./mailSearch";

export const RECEIVE_SETTINGS_KEY = ["receive-settings"];
/** 收发设置。阅读窗格据此决定打开邮件时是否标为已读。 */
export function useReceiveSettings() {
  return useQuery({ queryKey: RECEIVE_SETTINGS_KEY, queryFn: api.receiveSettings, staleTime: 60000 });
}

export function useMailScope(): MailScope {
  const ids = useUi((s) => s.selectedIds);
  const group = useUi((s) => s.groupMailbox);
  return useMemo(() => group ? { kind: "group", groupId: group.id } : ids.size
    ? { kind: "accounts", ids: [...ids].sort((a, b) => a - b) } : { kind: "all" }, [ids, group]);
}
/** 只看寄给某个收件地址的邮件。筛选跟着账号走：换到别的账号或多选时自然不生效。 */
export interface RecipientFilter { accountId: number; address: string }
export const useReader = create<{ folder: MailFolder; setFolder(folder: MailFolder): void;
  recipient: RecipientFilter | null; setRecipient(recipient: RecipientFilter | null): void;
  search: MailSearch; setSearch(change: Partial<MailSearch>): void;
  /** 清掉所有搜索与筛选条件。`cleared` 每清一次加一，搜索框据此把还没生效的字也清掉 */
  clearSearch(): void; cleared: number;
  selected: { scope: string; row: MailRow } | null; select(scope: string, row: MailRow | null): void }>((set) => ({
  folder: "all", setFolder: (folder) => set({ folder, selected: null }),
  recipient: null, setRecipient: (recipient) => set({ recipient, selected: null }),
  // 搜索与筛选跟着列表走，换范围、换文件夹都保留；打开着的邮件不在结果里时由列表自己取消
  search: NO_SEARCH, setSearch: (change) => set((s) => ({ search: { ...s.search, ...change } })),
  cleared: 0, clearSearch: () => set((s) => ({ search: NO_SEARCH, cleared: s.cleared + 1 })),
  selected: null, select: (scope, row) => set({ selected: row ? { scope, row } : null }),
}));

export function useJobStatus() {
  return useQuery({ queryKey: ["receive-status"], queryFn: api.receiveStatus,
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
    onSuccess: (job) => { qc.setQueryData<ReceiveJob>(["receive-status"], job); },
    onError: (e) => { showError(e); void qc.invalidateQueries({ queryKey: ["receive-status"] }); },
  });
  return { pending, start: start.mutate };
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
