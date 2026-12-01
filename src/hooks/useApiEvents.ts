// 在应用根部订阅后端事件，并分发给 react-query 与各个状态仓库。

import { useEffect } from "react";
import { useQueryClient, type QueryClient } from "@tanstack/react-query";
import { api } from "@/ipc";
import type { ApiEvents, Unlisten } from "@/ipc";
import { showError } from "@/lib/errors";
import { useMsLogin } from "@/stores/msLogin";
import { useTasks } from "@/stores/tasks";
import { ACCOUNTS_KEY } from "./useAccounts";
import { GROUPS_KEY } from "./useGroups";
import { SERVERS_KEY } from "./useServers";

/**
 * 批量探测时 accounts://changed 会连续到达。这里把每一类数据的刷新串行化：
 * 拉取进行中又收到事件，就在这一次结束后再拉一次，既不漏掉最后的变化，也不会互相打断。
 */
function createRefresher(queryClient: QueryClient, queryKey: readonly unknown[]): () => void {
  let running = false;
  let dirty = false;
  return () => {
    if (running) {
      dirty = true;
      return;
    }
    running = true;
    void (async () => {
      try {
        do {
          dirty = false;
          await queryClient.refetchQueries({ queryKey });
        } while (dirty);
      } finally {
        running = false;
      }
    })();
  };
}

export function useApiEvents(): void {
  const queryClient = useQueryClient();

  useEffect(() => {
    let disposed = false;
    const unlisteners: Unlisten[] = [];

    const subscribe = <K extends keyof ApiEvents>(event: K, handler: (payload: ApiEvents[K]) => void) => {
      api
        .on(event, handler)
        .then((unlisten) => {
          if (disposed) unlisten();
          else unlisteners.push(unlisten);
        })
        .catch((error: unknown) => showError(error));
    };

    const refreshAccounts = createRefresher(queryClient, ACCOUNTS_KEY);
    subscribe("accounts://changed", () => {
      refreshAccounts();
      void queryClient.invalidateQueries({ queryKey: ["apple-aliases"] });
      void queryClient.invalidateQueries({ queryKey: ["mail-list"] });
    });
    subscribe("groups://changed", createRefresher(queryClient, GROUPS_KEY));
    subscribe("servers://changed", createRefresher(queryClient, SERVERS_KEY));
    subscribe("probe://progress", (event) => useTasks.getState().handleProgress(event));
    subscribe("probe://finished", (event) => useTasks.getState().handleFinished(event));
    subscribe("auth://ms-finished", (event) => useMsLogin.getState().handleFinished(event));

    return () => {
      disposed = true;
      for (const unlisten of unlisteners) unlisten();
    };
  }, [queryClient]);
}
