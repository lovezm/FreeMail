// 别名簿的模拟实现：浏览器预览里只放在内存里。规则和后端 crates/core/src/alias.rs、store/alias.rs 一致，
// 报错的措辞也一样；自动发现按示例邮件现算，和后端的 SQL 同一套条件。

import builtins from "../../shared/mail-providers.json";
import relay from "../../shared/apple-private-mail.json";
import { DISCOVER_LIMIT, NOTE_MAX, aliasCoverage, guessKind, normalizeAlias, plusBase, plusBases, plusOwner, recipientMatches, splitAddress, wildcardDomain } from "@/features/aliases/aliasMatch";
import type { Api } from "./api";
import type { AliasKind, AppError, Discovery, MailAlias, MailRow } from "./types";

type Owner = { id: number; email: string };

/** 登记成别名的地址不能再作为登录账号添加。苹果隐藏地址另有苹果的说明 */
export const ALIAS_LOGIN_HINT = "这个地址已在别名簿里登记为别名，邮件由它对应的收信邮箱接收，不能再作为登录账号添加；要添加请先在别名簿里移除它";
export const aliasLoginHint = (kind: AliasKind) => kind === "apple" ? relay.loginHint : ALIAS_LOGIN_HINT;

/** 公共邮箱的域名（内置邮局目录、常见邮箱预设、苹果转发域名）不能整域登记，和后端的清单一致 */
const PUBLIC_DOMAINS = new Set([...builtins.flatMap((provider) => provider.domains), ...relay.domains,
  "qq.com", "vip.qq.com", "foxmail.com", "163.com", "126.com", "yeah.net", "sina.com", "sina.cn", "sohu.com", "139.com", "aliyun.com",
  "gmail.com", "googlemail.com", "icloud.com", "me.com", "mac.com", "yahoo.com", "zoho.com", "yandex.com"]);

const fail = (message: string): AppError => ({ code: "invalid", message });
const pause = () => new Promise<void>((resolve) => setTimeout(resolve, 80));

/** 和后端 alias::normalize 一样的检查和报错 */
function normalize(raw: string, kind: AliasKind): string {
  const address = raw.trim().toLowerCase();
  if (!address) throw fail("请填写别名地址");
  if (address.length > 254 || !/^[\x21-\x7e]+$/.test(address)) throw fail("别名地址只能用英文字符，最长 254 个字符；中文域名请写成 xn-- 开头的形式");
  if (address.startsWith("*@")) {
    if (kind !== "domain") throw fail("*@域名 只能登记为「整个域名」");
    if (!normalizeAlias(address, "domain")) throw fail("整个域名要写成 *@域名，例如 *@mydomain.example");
    if (PUBLIC_DOMAINS.has(address.slice(2))) throw fail("公共邮箱的域名不能整域登记，请登记完整地址");
    return address;
  }
  if (kind === "domain") throw fail("整个域名要写成 *@域名，例如 *@mydomain.example");
  if (!normalizeAlias(address, "other")) throw fail("请填写完整有效的邮箱地址，例如 alias@example.com");
  if (kind === "apple" && !normalizeAlias(address, "apple", relay.domains)) throw fail("苹果隐藏地址只能是 icloud.com 或苹果隐私转发域名下的地址");
  if (kind === "plus" && !plusBase(address)) throw fail("加号别名的 @ 前面要有加号，例如 name+shop@example.com");
  return address;
}

function cleanNote(raw: string | null): string | null {
  const note = raw?.trim() || null;
  if (note && [...note].length > NOTE_MAX) throw fail(`别名备注最多 ${NOTE_MAX} 个字`);
  if (note && /\p{Cc}/u.test(note)) throw fail("别名备注里不能有换行或控制字符");
  return note;
}

/**
 * `getAccounts` 给出现有的邮箱，`getRows` 给出模拟收下来的全部邮件（自动发现按它现算）。
 * 返回界面要的接口，以及模拟数据其他部分要用的：某个邮箱的别名、某个地址登记成了哪类、删邮箱时一并清掉。
 */
export function createMockAliases(getAccounts: () => Owner[], getRows: () => MailRow[]) {
  const aliases = new Map<string, MailAlias>();
  /** 忽略过的地址，按邮箱记 */
  const dismissed = new Map<number, Set<string>>();
  const sorted = () => [...aliases.values()].sort((a, b) => (a.address < b.address ? -1 : a.address > b.address ? 1 : 0));
  const accountOf = (email: string) => getAccounts().find((account) => account.email.toLowerCase() === email.toLowerCase());
  const emailOf = (id: number) => getAccounts().find((account) => account.id === id)?.email ?? "";
  // 地址栏带 ?aliasFail=list 时，开头两次读取别名簿失败；?aliasFail=discover 时，开头一次统计收件地址失败。
  // 用来看界面的出错提示和重试。读取别名簿在程序启动时（邮件列表）可能已经用掉一次
  const failMode = new URLSearchParams(location.search).get("aliasFail");
  const failures = { list: failMode === "list" ? 2 : 0, discover: failMode === "discover" ? 1 : 0 };

  const api: Pick<Api, "aliasList" | "aliasSave" | "aliasRemove" | "aliasDiscover" | "aliasDismiss"> = {
    async aliasList() {
      await pause();
      if (failures.list > 0) { failures.list -= 1; throw { code: "db", message: "模拟：读取别名簿失败" } satisfies AppError; }
      return sorted().map((alias) => ({ ...alias }));
    },
    async aliasSave(input, allowMove = false) {
      await pause();
      const address = normalize(input.address, input.kind);
      const note = cleanNote(input.note);
      const target = getAccounts().find((account) => account.id === input.accountId);
      if (!target) throw fail("收信邮箱已不存在，请重新选择");
      if (relay.domains.includes(splitAddress(target.email.toLowerCase())?.[1] ?? "")) throw fail("请选择实际收件邮箱，而不是另一个 Apple 隐私转发地址");
      const existing = aliases.get(address);
      // 新登记，或者换了收信邮箱：加号地址跟着本体走
      const moving = existing?.accountId !== input.accountId;
      let followers: MailAlias[] = [];
      if (input.kind !== "domain") {
        if (target.email.toLowerCase() === address) throw fail("别名不能和收信邮箱本身相同");
        if (accountOf(address)) throw fail("这个地址已经是登录账号，不能再登记为别名");
        if (moving) {
          const owner = plusOwner(address, getAccounts(), sorted());
          if (owner && owner.accountId !== input.accountId) throw fail(`这个加号地址本来就归 ${emailOf(owner.accountId)} 这个邮箱，不能登记到别的邮箱`);
          // 登记在别的邮箱下、跟着这个地址的加号地址；中间隔着登录账号的跟着那个账号
          const follows = (variant: string) => {
            for (const base of plusBases(variant)) {
              if (base === address) return true;
              if (accountOf(base)) return false;
            }
            return false;
          };
          followers = sorted().filter((alias) => alias.kind !== "domain" && alias.accountId !== input.accountId && alias.address !== address
            && recipientMatches(address, alias.address) && follows(alias.address));
        }
      }
      if (existing && existing.accountId !== input.accountId && !allowMove) {
        throw fail(`${input.kind === "domain" ? "这个域名已整域登记到" : "这个地址已登记到"} ${emailOf(existing.accountId)}，要换收信邮箱请在别名簿里编辑`);
      }
      if (followers.length && !allowMove) {
        throw fail(`它的加号地址 ${followers[0].address} 已登记到 ${emailOf(followers[0].accountId)}；加号地址要和本体在同一个邮箱，请先在别名簿里把它改到这次选的邮箱，或者移除它`);
      }
      for (const follower of followers) aliases.set(follower.address, { ...follower, accountId: input.accountId });
      const saved: MailAlias = { address, accountId: input.accountId, kind: input.kind, note, createdAt: existing?.createdAt ?? Date.now() };
      aliases.set(address, saved);
      for (const set of dismissed.values()) set.delete(address);
      return { ...saved };
    },
    async aliasRemove(address) {
      await pause();
      aliases.delete(address.trim().toLowerCase());
    },
    async aliasDiscover(accountId, show) {
      await pause();
      if (failures.discover > 0) { failures.discover -= 1; throw { code: "db", message: "模拟：统计收件地址失败" } satisfies AppError; }
      const accounts = getAccounts();
      const owners = new Map(accounts.map((account) => [account.id, account.email.toLowerCase()]));
      const emails = new Set(owners.values());
      const all = sorted();
      const counted = new Map<string, { accountId: number; address: string; mails: Set<number>; lastAt: number }>();
      for (const row of getRows()) {
        const mailbox = owners.get(row.accountId);
        if (row.kind === "sent" || !row.recipients || mailbox === undefined || (accountId != null && row.accountId !== accountId)) continue;
        // 收件人或抄送里有这个邮箱认得的地址（邮箱本身、登记在它名下的完整地址，以及它们的加号地址）：
        // 邮件是经由它收到的，其他地址是一起收到的人；经由的那个地址本身照常统计
        const known = [mailbox, ...all.filter((alias) => alias.accountId === row.accountId && alias.kind !== "domain").map((alias) => alias.address)];
        const via = new Set(row.recipients.filter((r) => r.kind !== "delivered" && known.some((rule) => recipientMatches(rule, r.address)))
          .map((r) => r.address.toLowerCase()));
        for (const recipient of row.recipients) {
          const address = recipient.address.toLowerCase();
          if (address === mailbox || emails.has(address) || aliases.has(address) || (via.size > 0 && !via.has(address))) continue;
          const key = row.accountId + " " + address;
          const entry = counted.get(key) ?? { accountId: row.accountId, address, mails: new Set<number>(), lastAt: 0 };
          entry.mails.add(row.id);
          entry.lastAt = Math.max(entry.lastAt, row.receivedAt);
          counted.set(key, entry);
        }
      }
      const wildcards = new Set(all.flatMap((alias) => wildcardDomain(alias.address) ?? []));
      const result: Discovery = { addresses: [], hidden: 0, dismissed: 0, truncated: false };
      // 先按开关挑出要列的，再按出现次数取前面的：已被认出的、已忽略的再多也挤不掉要处理的地址
      const ordered = [...counted.values()]
        .sort((a, b) => b.mails.size - a.mails.size || b.lastAt - a.lastAt || (a.address < b.address ? -1 : a.address > b.address ? 1 : 0));
      for (const entry of ordered) {
        let coveredBy = aliasCoverage(entry.address, owners.get(entry.accountId) ?? "", all.filter((alias) => alias.accountId === entry.accountId));
        // 邮箱自己的规则认不出、但本体在别的邮箱：它跟着本体走，不能登记到这个邮箱
        let belongsTo: number | null = null;
        const owner = coveredBy === null ? plusOwner(entry.address, accounts, all) : null;
        if (owner && owner.accountId !== entry.accountId) { coveredBy = owner.base; belongsTo = owner.accountId; }
        const ignored = !!dismissed.get(entry.accountId)?.has(entry.address);
        const shownCovered = show.covered || coveredBy === null;
        if (ignored && shownCovered) result.dismissed += 1;
        if (!shownCovered || (ignored && !show.dismissed)) { result.hidden += 1; continue; }
        if (result.addresses.length >= DISCOVER_LIMIT) { result.truncated = true; continue; }
        const domain = splitAddress(entry.address)?.[1] ?? "";
        result.addresses.push({
          address: entry.address, accountId: entry.accountId, hits: entry.mails.size, lastAt: entry.lastAt,
          kind: guessKind(entry.address, relay.domains), coveredBy, belongsTo, dismissed: ignored,
          wholeDomain: !!domain && !!normalizeAlias("*@" + domain, "domain") && !PUBLIC_DOMAINS.has(domain) && !wildcards.has(domain),
        });
      }
      return result;
    },
    async aliasDismiss(accountId, raw, on) {
      await pause();
      const address = raw.trim().toLowerCase();
      if (!splitAddress(address) || address.length > 254) throw fail("请给出完整的地址");
      if (!on) { dismissed.get(accountId)?.delete(address); return; }
      if (!getAccounts().some((account) => account.id === accountId)) throw fail("这个邮箱已不存在");
      dismissed.set(accountId, (dismissed.get(accountId) ?? new Set()).add(address));
    },
  };

  return {
    api,
    /** 某个邮箱的别名，按地址排序 */
    aliasesOf: (accountId: number) => sorted().filter((alias) => alias.accountId === accountId),
    /** 这个完整地址登记成了哪类别名；整个域名的登记不算 */
    exactKind: (email: string): AliasKind | null => {
      const alias = aliases.get(email.trim().toLowerCase());
      return alias && alias.kind !== "domain" ? alias.kind : null;
    },
    /** 删邮箱时，它的别名和忽略记录一并清掉（后端是数据库级联删除） */
    forget: (ids: Iterable<number>) => {
      const gone = new Set(ids);
      for (const [address, alias] of aliases) if (gone.has(alias.accountId)) aliases.delete(address);
      for (const id of gone) dismissed.delete(id);
    },
  };
}
