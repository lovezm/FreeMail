// 账号列表：用 react-query 管理，数据只在收到 accounts://changed 事件时重新拉取。

import { useQuery } from "@tanstack/react-query";
import { api } from "@/ipc";

export const ACCOUNTS_KEY = ["accounts"] as const;

export function useAccounts() {
  return useQuery({
    queryKey: ACCOUNTS_KEY,
    queryFn: () => api.accountList(),
  });
}
