// 账号相关的纯函数：状态归类、地址拆分、服务器类型识别等。

import type { AccountDto } from "@/ipc";

/** 界面上的五种状态：可用 / 需重新授权 / 出错 / 未探测 / 探测中 */
export type StatusKind = "ok" | "auth" | "error" | "new" | "probing";

export function statusOf(account: AccountDto): StatusKind {
  if (account.probing) return "probing";
  switch (account.state) {
    case "ok":
      return "ok";
    case "auth_required":
      return "auth";
    case "error":
      return "error";
    case "new":
      return "new";
  }
}

/** 汇总与筛选用的三大类 */
export type StatusGroup = "ok" | "problem" | "pending";

export function groupOf(account: AccountDto): StatusGroup {
  const kind = statusOf(account);
  if (kind === "ok") return "ok";
  if (kind === "auth" || kind === "error") return "problem";
  return "pending";
}

/** 展示名不会替代账号的收发地址；在选择发件人等位置同时展示二者。 */
export function accountLabel(account: Pick<AccountDto, "note" | "email">): string {
  return account.note ? `${account.note} · ${account.email}` : account.email;
}

export function splitEmail(email: string): [local: string, domain: string] {
  const at = email.lastIndexOf("@");
  if (at <= 0) return [email, ""];
  return [email.slice(0, at), email.slice(at + 1)];
}

const SERVER_FAMILIES: [pattern: RegExp, label: string][] = [
  [/(^|\.)exmail\.qq\.com$/, "腾讯企业"],
  [/(^|\.)qq\.com$/, "QQ"],
  [/(^|\.)163\.com$/, "163"],
  [/(^|\.)126\.com$/, "126"],
  [/(^|\.)yeah\.net$/, "Yeah"],
  [/(^|\.)(gmail|googlemail)\.com$/, "Gmail"],
  [/(^|\.)yahoo\./, "Yahoo"],
  [/(^|\.)(me|icloud)\.com$/, "iCloud"],
  [/(^|\.)(aliyun|alibaba-inc)\.com$/, "阿里云"],
  [/(^|\.)sina\.(com|cn)$/, "新浪"],
  [/(^|\.)sohu\.com$/, "搜狐"],
  [/(^|\.)139\.com$/, "139"],
  [/(^|\.)(office365|outlook)\.com$/, "Outlook"],
  [/(^|\.)fastmail\.com$/, "Fastmail"],
  [/(^|\.)zoho\./, "Zoho"],
];

/** 自定义 IMAP 账号的服务器类型短名；认不出来时返回 null，由界面显示“自定义”。 */
export function serverFamily(host: string | null): string | null {
  if (!host) return null;
  const normalized = host.trim().toLowerCase();
  for (const [pattern, label] of SERVER_FAMILIES) {
    if (pattern.test(normalized)) return label;
  }
  return null;
}

/** 需要重新登录的微软账号 */
export function canRelogin(account: AccountDto): boolean {
  return account.provider === "microsoft" && account.state === "auth_required" && !account.probing;
}

/** 通道探测失败（或 IMAP 通道出错）的微软账号，可以尝试改用 Graph 授权 */
export function canSwitchToGraph(account: AccountDto): boolean {
  return (
    account.provider === "microsoft" &&
    account.state === "error" &&
    account.channel !== "graph" &&
    !account.probing
  );
}

export function matchesQuery(account: AccountDto, query: string): boolean {
  const needle = query.trim().toLowerCase();
  if (needle === "") return true;
  return (
    account.email.toLowerCase().includes(needle) ||
    (account.displayName?.toLowerCase().includes(needle) ?? false) ||
    (account.note?.toLowerCase().includes(needle) ?? false) ||
    (account.serverName?.toLowerCase().includes(needle) ?? false) ||
    (account.imapHost?.toLowerCase().includes(needle) ?? false)
  );
}

export function formatUnread(count: number): string {
  return count > 999 ? "999+" : String(count);
}
