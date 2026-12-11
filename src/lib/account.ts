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

type ReceiveFacts = Pick<AccountDto, "lastProbeAt" | "lastReceiveAt" | "lastReceiveError">;

/**
 * 最近一次收取失败、而且之后没有检测通过把问题排除掉。
 * 收取成功会清空失败原因；失败以后又检测过（比如改了密码），以检测为准：检测没通过时状态灯本身就会变。
 */
export function receiveFailed(account: ReceiveFacts): boolean {
  if (account.lastReceiveError === null) return false;
  return account.lastProbeAt === null || (account.lastReceiveAt ?? 0) > account.lastProbeAt;
}

/** 中栏横幅要说的问题：状态灯异常（以检测为准），或者只是最近一次收取失败 */
export type AccountIssue =
  | {
      source: "state";
      kind: "auth" | "error";
      message: string | null;
      /** 最近一次收取也失败了、原因和上面不同时才有 */
      receiveError: string | null;
    }
  | { source: "receive"; message: string };

/** 正在检测时什么都不说：结论还没出来，收取失败的原因也可能马上被检测排除，横幅里的处理按钮这时也不能点 */
export function accountIssue(account: AccountDto): AccountIssue | null {
  const kind = statusOf(account);
  if (kind === "probing") return null;
  const failed = receiveFailed(account);
  if (kind === "auth" || kind === "error") {
    const receiveError = failed && account.lastReceiveError !== account.lastError ? account.lastReceiveError : null;
    return { source: "state", kind, message: account.lastError, receiveError };
  }
  if (failed && account.lastReceiveError !== null) return { source: "receive", message: account.lastReceiveError };
  return null;
}

/**
 * 侧栏行里要不要加「最近一次收取失败」的小标记：和横幅同一套规则。
 * 状态灯已经说明了同一个原因（比如收取确认凭据失效，状态灯变成需要重新授权）时不再重复标；检测中先不标。
 */
export function receiveBadge(account: AccountDto): boolean {
  const issue = accountIssue(account);
  if (issue === null) return false;
  return issue.source === "receive" || issue.receiveError !== null;
}

/** 中栏已经是账号状态页时，状态类问题那里已经写了，不再重复；只是收取失败的照样显示 */
export function showIssueBanner(issue: AccountIssue | null, accountStateShown: boolean): boolean {
  return issue !== null && !(accountStateShown && issue.source === "state");
}

/** 中栏账号状态页自带处理按钮的几种状态（见 AccountState）：需要重新授权、出错、未检测 */
export function stateOffersActions(kind: StatusKind): boolean {
  return kind === "auth" || kind === "error" || kind === "new";
}

/** 横幅要不要给处理按钮：中栏已经是账号状态页、而且那里自带同样的按钮时只写原因，免得同一个按钮出现两次 */
export function issueBannerActions(account: AccountDto, accountStateShown: boolean): boolean {
  return !(accountStateShown && stateOffersActions(statusOf(account)));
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
