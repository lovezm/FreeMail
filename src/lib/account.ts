// 账号相关的纯函数：状态归类、地址拆分、服务器类型识别、侧栏搜索等。
// Node 测试直接 import，除了同样是纯函数的 aliasMatch.ts 只用类型导入。

import type { AccountDto, MailAlias } from "@/ipc";
import { addressResolver, splitAddress, wildcardDomain, type Resolved } from "../features/aliases/aliasMatch.ts";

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

// ---------- 凭据失效的邮箱放慢自动收取 ----------

/** 凭据失效的邮箱自动收取放慢到多久试一次（毫秒），和核心库 AUTO_AUTH_RETRY_MS 一致 */
export const AUTO_AUTH_RETRY_MS = 6 * 3_600_000;

/**
 * 开着自动收取、又需要重新授权：自动收取放慢到每 6 小时试一次。侧栏图标、提示、计数用它。
 * 和后端一样看库里的状态，检测中也算；说的是规则本身，不看时间，免得图标在 6 小时窗口两边来回变
 */
export function autoSlowed(a: Pick<AccountDto, "autoReceive" | "state">): boolean {
  return a.autoReceive && a.state === "auth_required";
}

/** 有开着自动收取、又没被放慢的邮箱：下一轮会按间隔照常来。只剩被放慢的邮箱时收取条不这么许诺 */
export function autoRoundsAhead(list: readonly Pick<AccountDto, "autoReceive" | "state">[]): boolean {
  return list.some((a) => a.autoReceive && !autoSlowed(a));
}

/**
 * 这一轮自动收取收不收它，规则和后端 auto_receive_accounts 一样：需要重新授权的，上次收取或检测（取晚的那个）
 * 以后不满 `retryMs` 就跳过；两个时刻都没有、比现在还晚（系统时间往回拨过）的照常收。
 * 后端另外看之后有没有换过凭据；模拟数据不记换凭据的时刻，这一条不模拟。模拟数据的名单用
 */
export function autoReceiveDue(
  a: Pick<AccountDto, "autoReceive" | "state" | "lastReceiveAt" | "lastProbeAt">,
  now: number,
  retryMs = AUTO_AUTH_RETRY_MS,
): boolean {
  if (!a.autoReceive) return false;
  if (a.state !== "auth_required") return true;
  const lastTry = Math.max(a.lastReceiveAt ?? 0, a.lastProbeAt ?? 0);
  return lastTry === 0 || lastTry > now || now - lastTry >= retryMs;
}

type DirectFields = Pick<AccountDto, "email" | "displayName" | "note" | "serverName" | "imapHost">;

/** 地址、显示名、备注、服务器名、主机里有这段文字。needle 已经去掉首尾空白、转成小写、不为空 */
function directMatch(account: DirectFields, needle: string): boolean {
  return (
    account.email.toLowerCase().includes(needle) ||
    (account.displayName?.toLowerCase().includes(needle) ?? false) ||
    (account.note?.toLowerCase().includes(needle) ?? false) ||
    (account.serverName?.toLowerCase().includes(needle) ?? false) ||
    (account.imapHost?.toLowerCase().includes(needle) ?? false)
  );
}

export function matchesQuery(account: AccountDto, query: string): boolean {
  const needle = query.trim().toLowerCase();
  return needle === "" || directMatch(account, needle);
}

// ---------- 侧栏搜索：别名、加号地址、整域登记、分组名 ----------

/**
 * 侧栏搜索为什么列出这个邮箱。只有地址、显示名、备注、服务器都没对上时才有：
 * alias 是名下登记的地址里有这段文字（整域登记的 *@域名 也算）；plus、domain 是输入的完整地址
 * 经加号规则或整域登记归这个邮箱；group 是所在分组的名字里有这段文字，标在组头上
 */
export type SearchReason =
  | { kind: "alias"; alias: MailAlias }
  | { kind: "plus"; address: string }
  | { kind: "domain"; address: string; rule: string }
  | { kind: "group" };

/** 命中了；reason 为 null 表示地址、显示名、备注或服务器直接对上 */
export type SearchHit = { reason: SearchReason | null };

type SearchAccount = DirectFields & Pick<AccountDto, "id" | "groupId">;

export interface SearchData {
  accounts: readonly Pick<AccountDto, "id" | "email">[];
  aliases: readonly MailAlias[];
  groups: readonly { id: number; name: string }[];
  /** 「未分组」三个字：未分组和指向已删分组的邮箱也能按它找到 */
  ungroupedLabel: string;
}

/** 侧栏搜索的查找表，账号、别名、分组变了才重建 */
export interface SearchIndex {
  aliasesOf(accountId: number): readonly MailAlias[] | undefined;
  /** 分组编号和小写的组名，「未分组」的编号是 null */
  names: readonly { id: number | null; name: string }[];
  groupIds: ReadonlySet<number>;
  /** 一个完整地址归哪个邮箱；查找表第一次用到时才建 */
  resolve(address: string): Resolved | null;
}

export function searchIndex({ accounts, aliases, groups, ungroupedLabel }: SearchData): SearchIndex {
  const byAccount = new Map<number, MailAlias[]>();
  for (const alias of aliases) {
    const list = byAccount.get(alias.accountId);
    if (list) list.push(alias);
    else byAccount.set(alias.accountId, [alias]);
  }
  let resolver: ((address: string) => Resolved | null) | null = null;
  return {
    aliasesOf: (accountId) => byAccount.get(accountId),
    names: [...groups.map((group) => ({ id: group.id, name: group.name.toLowerCase() })), { id: null, name: ungroupedLabel.toLowerCase() }],
    groupIds: new Set(groups.map((group) => group.id)),
    resolve(address) {
      resolver ??= addressResolver(accounts, aliases);
      return resolver(address);
    },
  };
}

/** 组名至少输入这么多个字才算对上：输入单字「未」「组」这类时，不把整组整组地列出来 */
export const GROUP_MIN_CHARS = 2;

const DIRECT: SearchHit = { reason: null };
const BY_GROUP: SearchHit = { reason: { kind: "group" } };
const NO_GROUPS: ReadonlySet<number | null> = new Set();

/**
 * 按一次查询建出逐个判断的函数，规则和 matchesQuery 一样把整段文字当一个词、不分大小写，不做拼音和模糊匹配。
 * 依次看：地址、显示名、备注、服务器；名下登记的地址；输入的是完整地址时，经加号规则或整域登记归不归这个邮箱
 * （查询只解析一次，规则全在 aliasMatch 的 addressResolver 里；只写了一半的地址对不上任何登记，不猜）；
 * 所在分组的名字（指向已删分组的算未分组，至少输入两个字才看组名）。groups 是名字对上的分组，「未分组」是 null
 */
export interface SidebarSearch {
  /** 列不列出这个邮箱、为什么；null 是不列 */
  hit(account: SearchAccount): SearchHit | null;
  /**
   * 按 N 取下一个未用邮箱时认不认它：地址、显示名、备注、服务器直接对上的和所在分组的名字对上的认；
   * 只靠别名、加号地址、整域登记找到的不认（取号复制的是邮箱的登录地址，不是搜的那个别名），侧栏照样列出它们
   */
  takeable(account: SearchAccount): boolean;
  groups: ReadonlySet<number | null>;
}

export function sidebarSearch(index: SearchIndex, query: string): SidebarSearch {
  const needle = query.trim().toLowerCase();
  if (needle === "") return { hit: () => DIRECT, takeable: () => true, groups: NO_GROUPS };
  const full = !/\s/.test(needle) && splitAddress(needle) !== null && wildcardDomain(needle) === null;
  const resolved = full ? index.resolve(needle) : null;
  // 经登录账号本身或登记过的完整地址对上的，上面的子串已经认出来了
  const viaRule: SearchHit | null = resolved?.via === "plus" ? { reason: { kind: "plus", address: needle } }
    : resolved?.via === "domain" ? { reason: { kind: "domain", address: needle, rule: `*@${splitAddress(needle)![1]}` } }
    : null;
  const groups = [...needle].length < GROUP_MIN_CHARS ? NO_GROUPS
    : new Set(index.names.filter((group) => group.name.includes(needle)).map((group) => group.id));
  const inGroup = (account: SearchAccount) =>
    groups.size > 0 && groups.has(account.groupId !== null && index.groupIds.has(account.groupId) ? account.groupId : null);
  return {
    groups,
    hit(account) {
      if (directMatch(account, needle)) return DIRECT;
      const alias = index.aliasesOf(account.id)?.find((item) => item.address.includes(needle));
      if (alias) return { reason: { kind: "alias", alias } };
      if (viaRule && resolved!.accountId === account.id) return viaRule;
      return inGroup(account) ? BY_GROUP : null;
    },
    takeable: (account) => directMatch(account, needle) || inGroup(account),
  };
}

export function formatUnread(count: number): string {
  return count > 999 ? "999+" : String(count);
}

// ---------- 需要留意的邮箱（侧栏「留意」筛选） ----------

/** 侧栏「令牌久未刷新」和编辑窗提示共用的门槛（天）。只是本机记录，不是到期日 */
export const TOKEN_STALE_DAYS = 60;

const DAY_MS = 86_400_000;

/** 上次成功刷新距今几天，向下取整；时钟往回拨时算 0；没有记录或不是安全整数时为 null */
export function tokenAgeDays(refreshedAt: number | null, now: number): number | null {
  if (refreshedAt === null || !Number.isSafeInteger(refreshedAt) || !Number.isFinite(now)) return null;
  return Math.max(0, Math.floor((now - refreshedAt) / DAY_MS));
}

/** 微软邮箱、有记录、满门槛天数 */
export function tokenStale(a: Pick<AccountDto, "provider" | "tokenRefreshedAt">, now: number): boolean {
  if (a.provider !== "microsoft") return false;
  const days = tokenAgeDays(a.tokenRefreshedAt, now);
  return days !== null && days >= TOKEN_STALE_DAYS;
}

/**
 * 微软邮箱、本机没有刷新记录、已经检测过、不在检测中。
 * 不拿添加时间推算：添加得早不代表令牌旧，换过令牌的记录也会清空
 */
export function tokenUnknown(a: Pick<AccountDto, "provider" | "tokenRefreshedAt" | "state" | "probing">): boolean {
  if (a.provider !== "microsoft" || a.state === "new" || a.probing) return false;
  return a.tokenRefreshedAt === null || !Number.isSafeInteger(a.tokenRefreshedAt);
}

/** 「留意」里的三项：最近一次收取失败、微软令牌久未刷新、微软令牌没有本机刷新记录 */
export type AttentionKind = "receiveFailed" | "tokenStale" | "tokenUnknown";
export const ATTENTION_KINDS: readonly AttentionKind[] = ["receiveFailed", "tokenStale", "tokenUnknown"];

function hits(a: AccountDto, kind: AttentionKind, now: number): boolean {
  switch (kind) {
    case "receiveFailed":
      // 最近一次收取确实失败了就算，检测中先不算；失败以后又检测过的以检测为准（receiveFailed 已经处理）。
      // 不照搬行内小三角（receiveBadge）：收取时确认凭据失效的邮箱，状态灯变成需要重新授权、原因和收取失败的一样，
      // 行里有状态灯就不重复标，这里却正是要找出来的
      return receiveFailed(a) && !a.probing;
    case "tokenStale":
      return tokenStale(a, now);
    case "tokenUnknown":
      return tokenUnknown(a);
  }
}

/** 勾了几项时满足任意一项就算；一项都没勾时谁都不算 */
export function needsAttention(a: AccountDto, kinds: readonly AttentionKind[], now: number): boolean {
  return kinds.some((kind) => hits(a, kind, now));
}

export type AttentionCounts = Record<AttentionKind, number> & { any: number };

/** 每一项命中多少个，any 是三项的并集 */
export function attentionCounts(list: readonly AccountDto[], now: number): AttentionCounts {
  const counts: AttentionCounts = { receiveFailed: 0, tokenStale: 0, tokenUnknown: 0, any: 0 };
  for (const a of list) {
    let any = false;
    for (const kind of ATTENTION_KINDS) {
      if (hits(a, kind, now)) {
        counts[kind] += 1;
        any = true;
      }
    }
    if (any) counts.any += 1;
  }
  return counts;
}

/**
 * 批量结果里失败的账号编号：去重、保持先后顺序。
 * 给了现有的账号清单时只留还在的：编号和地址（不分大小写）都对得上才算。账号可能在批量进行中或之后被删，
 * 编号又会被之后新加的账号重复使用，只看编号会选中一个无关的邮箱。没给清单（还没读到）时先当它们都在
 */
export function failedAccountIds(
  results: readonly { accountId: number; email: string; ok: boolean }[],
  accounts?: readonly Pick<AccountDto, "id" | "email">[],
): number[] {
  const present = accounts && new Map(accounts.map((a) => [a.id, a.email.toLowerCase()]));
  const seen = new Set<number>();
  for (const r of results) {
    if (r.ok || (present && present.get(r.accountId) !== r.email.toLowerCase())) continue;
    seen.add(r.accountId);
  }
  return [...seen];
}
