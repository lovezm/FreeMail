// 命令面板的检索：把命令、邮箱、分组按输入的词打分排序。纯函数，单元测试直接 import，运行时不 import 任何东西。
// 不做拼音和子序列模糊匹配：每个词必须在文字里原样出现。

/** NFKC 规范化（全角的 Ｑ 也能匹配 q）、小写、合并空白、去掉首尾空白 */
export function normalizeText(s: string): string {
  return s.normalize("NFKC").toLowerCase().replace(/\s+/g, " ").trim();
}

const MAX_TERMS = 8;
const MAX_TERM_LENGTH = 100;

/** 把输入拆成词：最多 8 个，去重，每个词最长 100 字 */
export function splitQuery(q: string): string[] {
  const terms: string[] = [];
  for (const word of normalizeText(q.slice(0, 2000)).split(" ")) {
    const term = word.slice(0, MAX_TERM_LENGTH);
    if (!term || terms.includes(term)) continue;
    terms.push(term);
    if (terms.length === MAX_TERMS) break;
  }
  return terms;
}

/** 可检索的条目：两段文字都已规范化 */
export interface Searchable {
  primary: string;
  secondary: string;
}

/** 这些字符后面算一个词的开头。全角冒号经 NFKC 会变成半角，两个都留着 */
const BOUNDARY = new Set([" ", ".", "@", "_", "-", "+", "/", "·", ":", "："]);

function scoreIn(text: string, term: string): number {
  if (!text) return 0;
  if (text === term) return 100;
  let at = text.indexOf(term);
  if (at < 0) return 0;
  if (at === 0) return 80;
  for (; at >= 0; at = text.indexOf(term, at + 1)) {
    if (BOUNDARY.has(text[at - 1])) return 60;
  }
  return 40;
}

/**
 * 每个词先在主要文字里找：整串相等 100，开头 80，词首 60，其他位置 40；找不到再去次要文字里找，分数减半。
 * 每个词都要命中，总分是各词得分之和；0 表示不匹配。
 */
export function matchScore(item: Searchable, terms: readonly string[]): number {
  let total = 0;
  for (const term of terms) {
    const score = scoreIn(item.primary, term) || scoreIn(item.secondary, term) / 2;
    if (!score) return 0;
    total += score;
  }
  return total;
}

/** 取得分最高的前 limit 项，同分保持原来的先后；只维护前几名，不整体排序。total 是匹配的总数 */
export function topMatches<T extends Searchable>(items: readonly T[], terms: readonly string[], limit: number): { items: T[]; total: number } {
  const top: { item: T; score: number }[] = [];
  let total = 0;
  for (const item of items) {
    const score = matchScore(item, terms);
    if (!score) continue;
    total += 1;
    if (top.length >= limit && score <= top[top.length - 1].score) continue;
    let at = top.length;
    while (at > 0 && top[at - 1].score < score) at -= 1;
    top.splice(at, 0, { item, score });
    if (top.length > limit) top.pop();
  }
  return { items: top.map((entry) => entry.item), total };
}

/** 跳转的目标：一个邮箱，或一个分组（id 为 null 是「未分组」） */
export interface JumpEntry extends Searchable {
  kind: "account" | "group";
  id: number | null;
  /** 显示的主文字：邮箱地址或组名 */
  label: string;
  /** 显示的副文字：邮箱的备注和所在分组 */
  detail: string;
  /** 分组里有几个邮箱；邮箱条目为 0 */
  count: number;
}

interface AccountLike {
  id: number;
  email: string;
  note: string | null;
  displayName: string | null;
  groupId: number | null;
}
interface GroupLike {
  id: number;
  name: string;
}

/**
 * 建跳转用的索引。邮箱的主要文字是地址，次要文字是备注和显示名；不放分组名，免得输入组名时刷出一堆邮箱。
 * 指向已删除分组的邮箱和侧栏一样算未分组；有未分组的邮箱时加一条「未分组」。
 */
export function buildJumpIndex(accounts: readonly AccountLike[], groups: readonly GroupLike[], ungroupedLabel: string): { accounts: JumpEntry[]; groups: JumpEntry[] } {
  const names = new Map(groups.map((group) => [group.id, group.name]));
  const counts = new Map<number | null, number>();
  const accountEntries = accounts.map((account): JumpEntry => {
    const groupId = account.groupId !== null && names.has(account.groupId) ? account.groupId : null;
    counts.set(groupId, (counts.get(groupId) ?? 0) + 1);
    const extra = [account.note, account.displayName].filter((text): text is string => !!text);
    return {
      kind: "account", id: account.id, label: account.email, count: 0,
      detail: [account.note, groupId === null ? ungroupedLabel : names.get(groupId)].filter(Boolean).join(" · "),
      primary: normalizeText(account.email), secondary: normalizeText(extra.join(" ")),
    };
  });
  const groupEntries = groups.map((group): JumpEntry => ({
    kind: "group", id: group.id, label: group.name, detail: "", count: counts.get(group.id) ?? 0,
    primary: normalizeText(group.name), secondary: "",
  }));
  const ungrouped = counts.get(null) ?? 0;
  if (ungrouped > 0) {
    groupEntries.push({ kind: "group", id: null, label: ungroupedLabel, detail: "", count: ungrouped, primary: normalizeText(ungroupedLabel), secondary: "" });
  }
  return { accounts: accountEntries, groups: groupEntries };
}

export const ACCOUNT_LIMIT = 8;
export const GROUP_LIMIT = 5;

export type ResultSection<C> =
  | { key: "commands"; items: C[] }
  | { key: "groups" | "accounts"; items: JumpEntry[] };

/**
 * 排出面板里的几节结果。查询为空时只列命令；查询里有 @ 时邮箱排最前，否则命令在前。
 * 邮箱最多 8 个、分组最多 5 个，命令不限；moreAccounts、moreGroups 是没显示出来的符合条件的邮箱数和分组数。
 */
export function arrangeResults<C extends Searchable>(
  input: { commands: readonly C[]; accounts: readonly JumpEntry[]; groups: readonly JumpEntry[] },
  query: string,
): { sections: ResultSection<C>[]; moreAccounts: number; moreGroups: number } {
  const terms = splitQuery(query);
  if (!terms.length) return { sections: input.commands.length ? [{ key: "commands", items: [...input.commands] }] : [], moreAccounts: 0, moreGroups: 0 };
  const commands = topMatches(input.commands, terms, Infinity).items;
  const groups = topMatches(input.groups, terms, GROUP_LIMIT);
  const accounts = topMatches(input.accounts, terms, ACCOUNT_LIMIT);
  const all: Record<"commands" | "groups" | "accounts", ResultSection<C>> = {
    commands: { key: "commands", items: commands },
    groups: { key: "groups", items: groups.items },
    accounts: { key: "accounts", items: accounts.items },
  };
  const order = terms.some((term) => term.includes("@")) ? (["accounts", "groups", "commands"] as const) : (["commands", "groups", "accounts"] as const);
  return {
    sections: order.map((key) => all[key]).filter((section) => section.items.length > 0),
    moreAccounts: accounts.total - accounts.items.length,
    moreGroups: groups.total - groups.items.length,
  };
}
