// 分组列表：收到 groups://changed 事件时重新拉取。

import { useQuery } from "@tanstack/react-query";
import { api } from "@/ipc";

export const GROUPS_KEY = ["groups"] as const;

export function useGroups() {
  return useQuery({
    queryKey: GROUPS_KEY,
    queryFn: () => api.groupList(),
  });
}
