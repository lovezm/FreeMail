// 代理清单的查询键和几处界面共用的文字。

import { useQuery } from "@tanstack/react-query";
import type { TFunction } from "i18next";
import { api } from "@/ipc";
import type { ProxyEntry, ProxyRoute } from "@/ipc";

export const PROXIES_KEY = ["proxies"] as const;

export function useProxies(enabled = true) {
  // 代理池是邮箱第一次联网时才分的，"在用"的数字随时会变：每次打开都重新读
  return useQuery({ queryKey: PROXIES_KEY, queryFn: () => api.proxyList(), enabled, staleTime: 0 });
}

/** 清单里一个代理的写法：协议、用户名、主机和端口，不含密码。 */
export function proxyLabel(proxy: Pick<ProxyEntry, "scheme" | "host" | "port" | "username">): string {
  return `${proxy.scheme}://${proxy.username ? `${proxy.username}@` : ""}${proxy.host}:${proxy.port}`;
}

export function sameRoute(a: ProxyRoute, b: ProxyRoute): boolean {
  return a.mode === b.mode && (a.mode !== "fixed" || (b.mode === "fixed" && a.proxyId === b.proxyId));
}

/** 侧栏提示里的一行：这个邮箱或分组单独设置了什么。跟随上级时返回 null，不占地方。 */
export function routeNote(t: TFunction, route: ProxyRoute): string | null {
  return route.mode === "inherit" ? null : t("proxy.badge." + route.mode);
}
