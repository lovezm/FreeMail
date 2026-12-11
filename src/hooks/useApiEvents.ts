// 在应用根部订阅后端事件，并分发给 react-query 与各个状态仓库。

import { useEffect } from "react";
import { useQueryClient, type QueryClient } from "@tanstack/react-query";
import { api } from "@/ipc";
import type { ApiEvents, Unlisten } from "@/ipc";
import { openMailFromNotice, RECEIVE_SETTINGS_KEY } from "@/features/mail/useMailbox";
import { handleWatchEvent } from "@/features/mail/useCodeWatch";
import { PROXIES_KEY } from "@/features/proxy/proxy";
import { FORWARD_KEY } from "@/features/forward/forward";
import { ALIASES_KEY, FOUND_KEY } from "@/features/aliases/useAliases";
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

    // 删邮箱、删分组时，转发规则里指定的邮箱和分组跟着去掉（数据库级联删除，后端不另发 forward://changed）。
    // 规则列表一直有侧栏在看着、不会自己过期，这里不刷新的话，编辑页会带着已删的分组去保存
    const refreshForward = createRefresher(queryClient, FORWARD_KEY);
    const refreshAccounts = createRefresher(queryClient, ACCOUNTS_KEY);
    subscribe("accounts://changed", () => {
      refreshAccounts();
      // 删邮箱时数据库级联删掉它的别名和忽略记录
      void queryClient.invalidateQueries({ queryKey: ALIASES_KEY });
      void queryClient.invalidateQueries({ queryKey: FOUND_KEY });
      void queryClient.invalidateQueries({ queryKey: ["mail-list"] });
      // 删邮箱、换分组、改代理设置都会改各代理"在用"的数字
      void queryClient.invalidateQueries({ queryKey: PROXIES_KEY });
      refreshForward();
    });
    const refreshGroups = createRefresher(queryClient, GROUPS_KEY);
    subscribe("groups://changed", () => {
      refreshGroups();
      void queryClient.invalidateQueries({ queryKey: PROXIES_KEY });
      refreshForward();
    });
    subscribe("servers://changed", createRefresher(queryClient, SERVERS_KEY));
    subscribe("probe://progress", (event) => useTasks.getState().handleProgress(event));
    subscribe("probe://finished", (event) => useTasks.getState().handleFinished(event));
    subscribe("auth://ms-finished", (event) => useMsLogin.getState().handleFinished(event));
    // 后台自动收取起了任务或收完了：去读进度，列表上方的进度条跟着出现
    subscribe("receive://changed", () => void queryClient.invalidateQueries({ queryKey: ["receive-status"] }));
    subscribe("receive://settings", () => void queryClient.invalidateQueries({ queryKey: RECEIVE_SETTINGS_KEY }));
    subscribe("mail://open", ({ mail }) => openMailFromNotice(queryClient, mail));
    // 等验证码：每秒的进度，和等到、超时、取消、失败。界面刷新后的等待条靠 WATCH_KEY 的查询在挂载时取一次
    subscribe("mail://watch", (event) => handleWatchEvent(queryClient, event));
    // 转发规则改了，或者后台发完转发、最近结果变了
    subscribe("forward://changed", refreshForward);

    return () => {
      disposed = true;
      for (const unlisten of unlisteners) unlisten();
    };
  }, [queryClient]);
}
