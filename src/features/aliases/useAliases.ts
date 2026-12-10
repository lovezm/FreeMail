// 别名簿的查询，以及"打开收件邮箱并只看寄给某个地址的邮件"。

import { useQuery } from "@tanstack/react-query";
import { api, type DiscoverOptions } from "@/ipc";
import { useUi } from "@/stores/ui";
import { useReader } from "@/features/mail/useMailbox";

export const ALIASES_KEY = ["aliases"] as const;
export const FOUND_KEY = ["alias-found"] as const;

export function useAliases(enabled = true) {
  return useQuery({ queryKey: ALIASES_KEY, queryFn: () => api.aliasList(), enabled });
}

/**
 * 自动发现的地址。每次打开都重新算：删了邮件、收了新邮件都会变。
 * 只改了"显示已被认出的、已忽略的"开关时，新结果出来之前先留着同一个范围的旧结果，列表不会闪成"正在统计"
 */
export function useFoundAddresses(accountId: number | null, show: DiscoverOptions, enabled = true) {
  return useQuery({
    queryKey: [...FOUND_KEY, accountId, show.covered, show.dismissed],
    queryFn: () => api.aliasDiscover(accountId, show),
    enabled,
    staleTime: 0,
    placeholderData: (previous, previousQuery) => (previousQuery?.queryKey[1] === accountId ? previous : undefined),
  });
}

/** 打开收件邮箱，并只显示寄给这个地址的邮件；筛选可以在邮件列表上方改回"全部"。 */
export function openReceivingAccount(id: number, address: string, close: () => void) {
  useReader.getState().setFolder("all");
  useReader.getState().setRecipient({ accountId: id, address: address.trim().toLowerCase() });
  useUi.getState().reveal(id);
  close();
}
