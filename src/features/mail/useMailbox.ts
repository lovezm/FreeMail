import { useMemo } from "react";
import { useIsMutating, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { create } from "zustand";
import { api, type MailRow, type MailScope, type MailFolder, type ReceiveFolders, type ReceiveJob } from "@/ipc";
import { showError } from "@/lib/errors";
import { useUi } from "@/stores/ui";

export function useMailScope(): MailScope {
  const ids = useUi((s) => s.selectedIds);
  const group = useUi((s) => s.groupMailbox);
  return useMemo(() => group ? { kind: "group", groupId: group.id } : ids.size
    ? { kind: "accounts", ids: [...ids].sort((a, b) => a - b) } : { kind: "all" }, [ids, group]);
}
export const useReader = create<{ folder: MailFolder; setFolder(folder: MailFolder): void; selected: { scope: string; row: MailRow } | null; select(scope: string, row: MailRow | null): void }>((set) => ({
  folder: "all", setFolder: (folder) => set({ folder, selected: null }),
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
    mutationKey: ["start-receive"], networkMode: "always", mutationFn: ({ scope, folders }: { scope: MailScope; folders: ReceiveFolders }) => api.receiveStart(scope, folders),
    // 旧的状态查询可能比开始命令更晚返回；丢弃旧结果。
    onMutate: () => qc.cancelQueries({ queryKey: ["receive-status"] }),
    onSuccess: (job) => { qc.setQueryData<ReceiveJob>(["receive-status"], job); },
    onError: (e) => { showError(e); void qc.invalidateQueries({ queryKey: ["receive-status"] }); },
  });
  return { pending, start: start.mutate };
}
