// 邮局列表：收到 servers://changed 事件时重新拉取。

import { useQuery } from "@tanstack/react-query";
import { api } from "@/ipc";

export const SERVERS_KEY = ["servers"] as const;

export function useServers() {
  return useQuery({
    queryKey: SERVERS_KEY,
    queryFn: () => api.serverList(),
  });
}
