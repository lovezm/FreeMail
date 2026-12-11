// 把账号的通道、服务器信息拼成给人看的一句话。悬停提示和中栏都会用到。

import type { TFunction } from "i18next";
import type { AccountDto, ImapSecurity } from "@/ipc";

export function securityLabel(t: TFunction, security: ImapSecurity | null): string {
  switch (security) {
    case "tls":
      return t("security.tls");
    case "starttls":
      return t("security.starttls");
    case "none":
      return t("security.none");
    default:
      return "";
  }
}

/** 例如“微软邮箱 · IMAP 通道（实时）”或“imap.qq.com:993 · SSL/TLS” */
export function describeRoute(t: TFunction, account: AccountDto): string {
  if (account.provider === "microsoft") {
    const channel =
      account.channel === "imap"
        ? t("channel.msImap")
        : account.channel === "graph"
          ? t("channel.msGraph")
          : t("channel.msUnknown");
    return `${t("provider.microsoft")} · ${channel}`;
  }
  const endpoint = account.imapHost ? `${account.imapHost}${account.imapPort ? `:${account.imapPort}` : ""}` : "";
  const security = securityLabel(t, account.imapSecurity);
  return [endpoint || t("provider.imap"), security].filter(Boolean).join(" · ");
}

const stampFormat = new Intl.DateTimeFormat("zh-CN", { dateStyle: "medium", timeStyle: "short" });

/** 上次收取、上次检测这类时刻，写成绝对时间；没有过时写“还没有”。 */
export function stampText(t: TFunction, at: number | null): string {
  return at === null ? t("list.facts.never") : stampFormat.format(new Date(at));
}
