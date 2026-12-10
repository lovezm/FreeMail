// 别名簿在界面上要用的规则：猜类型、检查写法、加号地址和整个域名怎么匹配、列表里标不标"寄给"。
// 和后端 crates/core/src/alias.rs、store/alias.rs 的规则一致；最终以后端为准。
// 纯函数，单元测试直接 import，运行时不 import 任何东西：苹果的转发域名由调用方传进来。

import type { AliasKind, MailAlias, MailRow } from "@/ipc/types";

/** 别名备注最多这么多个字 */
export const NOTE_MAX = 64;
/** 自动发现最多列出这么多个地址，和后端一致 */
export const DISCOVER_LIMIT = 2000;

/** 按最后一个 @ 拆成本地部分和域名，两边都不能为空 */
export function splitAddress(address: string): [string, string] | null {
  const at = address.lastIndexOf("@");
  if (at <= 0 || at === address.length - 1) return null;
  return [address.slice(0, at), address.slice(at + 1)];
}

/** 加号地址最外层的本体：a+b+c@x 得到 a@x，取第一个加号之前的部分；以加号开头或没有加号的不算。只用来判断写法 */
export function plusBase(address: string): string | null {
  const parts = splitAddress(address.trim().toLowerCase());
  if (!parts) return null;
  const plus = parts[0].indexOf("+");
  return plus > 0 ? `${parts[0].slice(0, plus)}@${parts[1]}` : null;
}

/**
 * 加号地址逐级去掉最后一段加号得到的本体，近的在前：a+b+c@x 依次是 a+b@x、a@x。
 * 判断加号地址归谁时按这个顺序查，先查到的算数；去掉以后本地部分为空的那一级不算
 */
export function plusBases(address: string): string[] {
  const parts = splitAddress(address.trim().toLowerCase());
  if (!parts) return [];
  const out: string[] = [];
  let local = parts[0];
  for (let plus = local.lastIndexOf("+"); plus > 0; plus = local.lastIndexOf("+")) {
    local = local.slice(0, plus);
    out.push(`${local}@${parts[1]}`);
  }
  return out;
}

type Owner = { id: number; email: string };

/** 加号地址的本体归哪个邮箱：逐级去掉加号，先查到登录账号或登记过的完整地址的那一级算数；都没有时为 null */
export function plusOwner(address: string, accounts: readonly Owner[], aliases: readonly MailAlias[]): { base: string; accountId: number } | null {
  for (const base of plusBases(address)) {
    const id = accounts.find((a) => a.email.toLowerCase() === base)?.id
      ?? aliases.find((a) => a.kind !== "domain" && a.address.toLowerCase() === base)?.accountId;
    if (id !== undefined) return { base, accountId: id };
  }
  return null;
}

/** *@x 得到 x */
export function wildcardDomain(address: string): string | null {
  const text = address.trim().toLowerCase();
  return text.startsWith("*@") && text.length > 2 ? text.slice(2) : null;
}

const isAppleDomain = (domain: string, appleDomains: readonly string[]) => domain === "icloud.com" || appleDomains.includes(domain);

/** 按写法猜类型：*@ 开头是整个域名，苹果的域名是苹果隐藏地址，本地部分有加号是加号别名，其余是其他 */
export function guessKind(address: string, appleDomains: readonly string[]): AliasKind {
  const text = address.trim().toLowerCase();
  if (text.startsWith("*@")) return "domain";
  const parts = splitAddress(text);
  if (parts && isAppleDomain(parts[1], appleDomains)) return "apple";
  return plusBase(text) ? "plus" : "other";
}

function validDomain(domain: string): boolean {
  return domain.length <= 253 && domain.includes(".")
    && domain.split(".").every((label) => /^[a-z0-9-]{1,63}$/.test(label) && !label.startsWith("-") && !label.endsWith("-"));
}

function validLocal(local: string): boolean {
  return local.length <= 64 && local !== "*" && !local.startsWith(".") && !local.endsWith(".") && !local.includes("..")
    && /^[a-z0-9!#$%&'*+\-/=?^_`{|}~.]+$/.test(local);
}

/**
 * 整理并检查别名的写法：去掉首尾空白、转小写；写法不对时返回 null。
 * 只查写法（公共邮箱的域名不能整域登记这类规则由后端判断），报错的原因以后端为准。
 */
export function normalizeAlias(raw: string, kind: AliasKind, appleDomains: readonly string[] = []): string | null {
  const address = raw.trim().toLowerCase();
  if (!address || address.length > 254 || !/^[\x21-\x7e]+$/.test(address)) return null;
  if (address.startsWith("*@")) return kind === "domain" && validDomain(address.slice(2)) ? address : null;
  if (kind === "domain") return null;
  const parts = splitAddress(address);
  if (!parts || !validLocal(parts[0]) || !validDomain(parts[1])) return null;
  if (kind === "apple" && !isAppleDomain(parts[1], appleDomains)) return null;
  if (kind === "plus" && !plusBase(address)) return null;
  return address;
}

/**
 * 收件地址的筛选条件认不认这个地址：完整地址认它本身和它的加号变体（a@x 认 a+任何东西@x），
 * *@域名 只认域名完全相同的，不认子域名。下划线等都按普通字符比较。空条件认一切。
 */
export function recipientMatches(filter: string, address: string): boolean {
  const rule = filter.trim().toLowerCase();
  const text = address.trim().toLowerCase();
  if (!rule) return true;
  const domain = wildcardDomain(rule);
  if (domain !== null) return splitAddress(text)?.[1] === domain;
  if (text === rule) return true;
  const want = splitAddress(rule);
  const have = splitAddress(text);
  return !!want && !!have && have[1] === want[1] && have[0].startsWith(want[0] + "+");
}

/**
 * 这个邮箱的规则能不能认出这个地址；能的话给出是哪条：某个已登记的地址（含它的加号变体）、
 * 邮箱本身的加号变体，或者 *@域名。完整地址的规则优先于整域登记。
 */
export function aliasCoverage(address: string, accountEmail: string, aliasesOfAccount: readonly MailAlias[]): string | null {
  for (const rule of [accountEmail.toLowerCase(), ...aliasesOfAccount.filter((a) => a.kind !== "domain").map((a) => a.address)]) {
    if (recipientMatches(rule, address)) return rule;
  }
  return aliasesOfAccount.find((a) => a.kind === "domain" && recipientMatches(a.address, address))?.address ?? null;
}

const KIND_ORDER = { to: 0, cc: 1, delivered: 2 } as const;

/**
 * 邮件列表里要不要标"寄给某某"，标哪个地址。按收件人、抄送、投递地址的顺序找，邮箱本身不标：
 * 登记过的完整地址和它的加号变体、邮箱自己的加号地址总是标；只靠整域登记认出来的地址，
 * 在收件人或抄送里已经有邮箱本身时不标（免得把同域名的同事标出来）。
 */
export function aliasVia(row: Pick<MailRow, "recipients">, accountEmail: string, aliasesOfAccount: readonly MailAlias[]): { address: string; alias: MailAlias | null } | null {
  const mailbox = accountEmail.trim().toLowerCase();
  const recipients = [...(row.recipients ?? [])].sort((a, b) => KIND_ORDER[a.kind] - KIND_ORDER[b.kind]);
  const withSelf = recipients.some((r) => r.kind !== "delivered" && r.address.toLowerCase() === mailbox);
  const exact = aliasesOfAccount.filter((a) => a.kind !== "domain");
  const domains = aliasesOfAccount.filter((a) => a.kind === "domain");
  for (const recipient of recipients) {
    const address = recipient.address.toLowerCase();
    if (address === mailbox) continue;
    const alias = exact.find((a) => recipientMatches(a.address, address));
    if (alias) return { address, alias };
    if (recipientMatches(mailbox, address)) return { address, alias: null };
    const domain = withSelf ? undefined : domains.find((a) => recipientMatches(a.address, address));
    if (domain) return { address, alias: domain };
  }
  return null;
}

export type AddressVia = "account" | "alias" | "plus" | "domain";

/**
 * 这个地址的邮件在哪个邮箱里收，和后端的优先级一样：登录账号本身、登记的地址（含 *@域名 本身）、
 * 加号地址（逐级去掉加号，最近的本体是账号或登记过的完整地址）、整域登记。recipient 为 null 表示这个邮箱的邮件都算。
 */
export function resolveAddress(address: string, accounts: readonly Owner[], aliases: readonly MailAlias[]):
  { accountId: number; recipient: string | null; via: AddressVia } | null {
  const text = address.trim().toLowerCase();
  if (!text) return null;
  const account = (email: string) => accounts.find((a) => a.email.toLowerCase() === email);
  const alias = (key: string) => aliases.find((a) => a.address.toLowerCase() === key);
  const own = account(text);
  if (own) return { accountId: own.id, recipient: null, via: "account" };
  const listed = alias(text);
  if (listed) return { accountId: listed.accountId, recipient: text, via: listed.kind === "domain" ? "domain" : "alias" };
  if (wildcardDomain(text) !== null) return null;
  const owner = plusOwner(text, accounts, aliases);
  if (owner) return { accountId: owner.accountId, recipient: text, via: "plus" };
  const parts = splitAddress(text);
  const whole = parts ? alias(`*@${parts[1]}`) : undefined;
  return whole ? { accountId: whole.accountId, recipient: text, via: "domain" } : null;
}

/**
 * 邮件列表上方"收件地址"下拉框的选项：这个邮箱登记的别名，按地址排序；正在用的筛选不在里面时也列上，
 * 改回全部之前不会凭空消失。有备注时写成"地址 · 备注"；整个域名的写法由 domainLabel 给出。
 */
export function recipientOptions(aliases: readonly MailAlias[], accountId: number, current: string | null,
  domainLabel: (address: string) => string = (address) => address): { value: string; label: string }[] {
  const options = new Map<string, string>();
  for (const alias of aliases) {
    if (alias.accountId !== accountId) continue;
    const address = alias.address.toLowerCase();
    const name = alias.kind === "domain" ? domainLabel(address) : address;
    options.set(address, alias.note ? `${name} · ${alias.note}` : name);
  }
  const wanted = current?.trim().toLowerCase();
  if (wanted && !options.has(wanted)) options.set(wanted, wildcardDomain(wanted) !== null ? domainLabel(wanted) : wanted);
  return [...options].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)).map(([value, label]) => ({ value, label }));
}
