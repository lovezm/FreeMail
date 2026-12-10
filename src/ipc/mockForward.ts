// 新邮件转发规则的模拟实现：浏览器预览里不发任何网络请求，只模拟规则的增删改、匹配和发送结果。
// 校验、遮挡和匹配规则与后端 crates/core/src/forward.rs、store/forward.rs 保持一致，报错的措辞也一样。
//
// 模拟出的发送结果（每次约 600 毫秒）。和真实程序一样，只在确定对方没收下时重试一次：
//   · 目标主机含 fail：HTTP 500，说不准对方处理了没有，不重试
//   · 目标主机含 busy：HTTP 503，重试一次后仍失败
//   · 目标主机含 timeout：等不到应答，不确定对方是否收到，不重试
//   · 所选代理的主机含 bad（?proxies=1 里的 3 号）：连不上代理，重试一次后仍失败，不改走直连
//   · 其余：HTTP 200 成功
// 验收脚本可以 import("/src/ipc/mockForward.ts") 读 mockForwardLog，核对每一次"发送"。

import { recipientMatches, splitAddress, wildcardDomain } from "@/features/aliases/aliasMatch";
import type { Api, ApiEvents } from "./api";
import type { AccountDto, AppError, ForwardConditions, ForwardFormat, ForwardResult, ForwardRule, ForwardRuleInput, GroupDto, MailRow } from "./types";

type Owner = Pick<AccountDto, "id" | "email" | "groupId">;
type Emit = <K extends keyof ApiEvents>(event: K, payload: ApiEvents[K]) => void;
type Stored = Omit<ForwardRule, "targetMasked" | "targetHost" | "skippedRecent" | "expiredRecent"> & { target: string; skipped: number[]; expired: number[] };

type LogEntry = { ruleId: number | null; mailId: number | null; test: boolean; via: number | null; ok: boolean; attempts: number };
/**
 * 每一次模拟的发送。ruleId 为 null 是还没保存的规则发的测试消息；via 是走的代理，null 是直连；attempts 为 0 是没发出去。
 * 放在全局对象上：开发服务器热更新过这个文件以后，验收脚本 import 到的可能是另一份模块，日志仍要是同一份。
 */
export const mockForwardLog: LogEntry[] = ((globalThis as { __freemailForwardLog?: LogEntry[] }).__freemailForwardLog ??= []);

const MAX_RULES = 50;
const NAME_MAX = 40;
const CONDITION_MAX = 200;
const TERMS_MAX = 20;
const TARGET_MAX = 2048;
const PER_ROUND = 20;
const DAY = 86_400_000;
/** 等着发的超过一小时就不发了 */
const PENDING_TTL = 3_600_000;

const invalid = (message: string): AppError => ({ code: "invalid", message });
const notFound = (): AppError => ({ code: "not_found", message: "未找到对应的数据" });
const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
const chars = (text: string) => [...text].length;

function validateTarget(format: ForwardFormat, raw: string): string {
  const text = raw.trim();
  if (!text) throw invalid("请填写目标地址");
  if (new TextEncoder().encode(text).length > TARGET_MAX) throw invalid(`目标地址太长了，最多 ${TARGET_MAX} 个字符`);
  if (/[\u0000-\u001f\u007f-\u009f]/.test(text)) throw invalid("目标地址里不能有换行、制表符这类字符");
  if (text.includes("#")) throw invalid("目标地址里不能带 #");
  let url: URL;
  try { url = new URL(text); } catch { throw invalid("目标地址要是以 http:// 或 https:// 开头的完整网址"); }
  if (!["http:", "https:"].includes(url.protocol) || !url.hostname) throw invalid("目标地址要是以 http:// 或 https:// 开头的完整网址");
  const has = (key: string) => (url.searchParams.get(key) ?? "").trim() !== "";
  if (format === "telegram" && !has("chat_id")) throw invalid("Telegram 的地址末尾要带上 chat_id 参数，写成 …/sendMessage?chat_id=会话编号");
  if (format === "wecom" && !has("key")) throw invalid("企业微信机器人的地址要带上 key 参数，请从群机器人的设置里整条复制");
  return url.href;
}

/** 遮住一个值：不短于 12 个字的留前四个字，其余换成 ****；短的整个换掉。 */
function keep(text: string): string {
  if (!text) return "";
  return chars(text) < 12 ? "****" : [...text].slice(0, 4).join("") + "****";
}

/** shown 是这一段前面有几个非空的段；afterHook 是上一段为 hook（飞书的令牌在它后面） */
function maskSegment(format: ForwardFormat, segment: string, shown: number, afterHook: boolean): string {
  if (!segment) return "";
  if (format === "telegram" && segment.length > 3 && segment.startsWith("bot")) {
    const id = segment.slice(3).split(":");
    return id.length > 1 && /^\d+$/.test(id[0]) ? `bot${id[0]}:****` : "bot****";
  }
  // 通用格式第一段以后的路径一律遮住：Zapier 这类地址的令牌是长短不一的一段
  if (format === "json" && shown > 0) return "****";
  if ((format === "feishu" && afterHook) || chars(segment) >= 16) return keep(segment);
  return segment;
}

/** 逐段遮路径，把（原来的段，遮过的段）交给 each。maskTarget 和 secretsOf 共用 */
function walkPath(format: ForwardFormat, path: string, each: (segment: string, masked: string) => void): void {
  let shown = 0;
  let afterHook = false;
  for (const segment of path.split("/")) {
    each(segment, maskSegment(format, segment, shown, afterHook));
    afterHook = segment === "hook";
    if (segment) shown++;
  }
}

function maskTarget(format: ForwardFormat, raw: string): string {
  let url: URL;
  try { url = new URL(raw); } catch { return "****"; }
  let out = url.protocol + "//";
  if (url.username || url.password) out += keep(url.username) + (url.password ? ":****" : "") + "@";
  out += url.hostname + (url.port ? ":" + url.port : "");
  const path: string[] = [];
  walkPath(format, url.pathname, (_, masked) => path.push(masked));
  out += path.join("/");
  if (url.search) {
    out += "?" + url.search.slice(1).split("&").map((pair) => {
      const at = pair.indexOf("=");
      if (at < 0) return keep(pair);
      const name = pair.slice(0, at);
      return format === "telegram" && name === "chat_id" ? pair : `${name}=${keep(pair.slice(at + 1))}`;
    }).join("&");
  }
  return out;
}

/** 地址里被遮住的那些片段，连同解码后的写法；不到 4 个字的不算。 */
function secretsOf(format: ForwardFormat, raw: string): string[] {
  let url: URL;
  try { url = new URL(raw); } catch { return []; }
  const found = [url.username, url.password];
  walkPath(format, url.pathname, (segment, masked) => {
    if (format === "telegram" && segment.length > 3 && segment.startsWith("bot")) found.push(segment.slice(3), segment.slice(3).split(":").slice(1).join(":"));
    else if (masked !== segment) found.push(segment);
  });
  for (const pair of url.search.slice(1).split("&").filter(Boolean)) {
    const at = pair.indexOf("=");
    if (at < 0) found.push(pair);
    else if (!(format === "telegram" && pair.slice(0, at) === "chat_id")) found.push(pair.slice(at + 1));
  }
  const decoded = found.map((text) => { try { return decodeURIComponent(text.replace(/\+/g, " ")); } catch { return text; } });
  return [...new Set([...found, ...decoded])].filter((text) => chars(text) >= 4).sort((a, b) => b.length - a.length);
}

function scrub(text: string, secrets: string[]): string {
  let out = text;
  for (const secret of secrets) out = out.split(secret).join("****");
  out = out.replace(/[\u0000-\u001f\u007f-\u009f]/g, " ").split(/\s+/).filter(Boolean).join(" ");
  return chars(out) > 160 ? [...out].slice(0, 160).join("") + "…" : out;
}

function terms(text: string): string[] {
  return text.split(/[,，、\n]/).map((term) => term.trim()).filter(Boolean).map((term) => term.toLowerCase());
}

function matches(conditions: ForwardConditions, row: MailRow): boolean {
  if (row.kind === "sent") return false;
  if (conditions.verificationOnly && !row.code && !row.link) return false;
  const hit = (rule: string, fields: string[]) => { const list = terms(rule); return !list.length || list.some((term) => fields.some((field) => field.includes(term))); };
  const recipients = [...(row.recipients ?? []).map((r) => r.address.toLowerCase()), row.email.toLowerCase()];
  const wanted = terms(conditions.recipient);
  return hit(conditions.sender, [row.sender.toLowerCase()]) && hit(conditions.subject, [row.subject.toLowerCase()])
    && (!wanted.length || wanted.some((term) => recipients.some((address) => recipientHits(term, address))));
}

/** 收件地址条件里的一个词：*@域名 要求域名正好相同；其他词按包含算，完整地址也认它的加号变体 */
function recipientHits(term: string, address: string): boolean {
  if (wildcardDomain(term) !== null) return recipientMatches(term, address);
  return address.includes(term) || (!!splitAddress(term) && recipientMatches(term, address));
}

function cleanCondition(text: string): string {
  const trimmed = text.trim();
  if (chars(trimmed) > CONDITION_MAX) throw invalid(`每个条件最多 ${CONDITION_MAX} 个字`);
  const count = terms(trimmed).length;
  if (count > TERMS_MAX) throw invalid(`每个条件最多写 ${TERMS_MAX} 个词`);
  return count ? trimmed : "";
}

export function createMockForward(
  getAccounts: () => Owner[],
  getGroups: () => Pick<GroupDto, "id">[],
  getProxies: () => { id: number; host: string }[],
  emit: Emit,
): { api: Pick<Api, "forwardRuleList" | "forwardRuleSave" | "forwardRuleRemove" | "forwardRuleSetEnabled" | "forwardRuleTest">; arrived(rows: MailRow[]): void; proxyIdsInUse(): number[] } {
  let rules: Stored[] = [];
  let nextId = 1;
  // 同一条规则同一封邮件只发一次
  const delivered = new Set<string>();
  // 同一条规则按顺序发
  const queues = new Map<number, Promise<void>>();

  function view(rule: Stored): ForwardRule {
    const accounts = new Set(getAccounts().map((a) => a.id));
    const groups = new Set(getGroups().map((g) => g.id));
    const scope = rule.scope.kind === "accounts" ? { kind: "accounts" as const, ids: rule.scope.ids.filter((id) => accounts.has(id)) }
      : rule.scope.kind === "groups" ? { kind: "groups" as const, ids: rule.scope.ids.filter((id) => groups.has(id)) } : rule.scope;
    const { target, skipped, expired, ...rest } = rule;
    const recent = (list: number[]) => list.filter((at) => at > Date.now() - DAY).length;
    return structuredClone({ ...rest, scope, targetMasked: maskTarget(rule.format, target), targetHost: new URL(target).hostname, skippedRecent: recent(skipped), expiredRecent: recent(expired) });
  }

  function covers(rule: Stored, owner: Owner): boolean {
    if (rule.scope.kind === "all") return true;
    if (rule.scope.kind === "accounts") return rule.scope.ids.includes(owner.id);
    return owner.groupId !== null && rule.scope.ids.includes(owner.groupId);
  }

  /** 模拟发一条：按目标主机和代理给出结果，记一笔日志。 */
  async function deliver(format: ForwardFormat, target: string, proxyId: number | null, ruleId: number | null, mailId: number | null, test: boolean): Promise<ForwardResult> {
    await sleep(600);
    const secrets = secretsOf(format, target);
    const host = new URL(target).hostname;
    const done = (ok: boolean, http: number | null, detail: string | null, attempts: number): ForwardResult => {
      mockForwardLog.push({ ruleId, mailId, test, via: proxyId, ok, attempts });
      return { ok, http, detail: detail === null ? null : scrub(detail, secrets), test, at: Date.now(), attempts };
    };
    if (proxyId !== null) {
      const proxy = getProxies().find((item) => item.id === proxyId);
      if (!proxy) return done(false, null, "指定的代理已不存在，请重新选择", 0);
      if (proxy.host.includes("bad")) return done(false, null, "经代理发送失败：无法连接到服务器，请检查网络或代理设置", 2);
    }
    if (host.includes("timeout")) return done(false, null, (proxyId !== null ? "经代理发送失败：" : "") + "20 秒内没有等到对方应答；不确定对方是否收到，没有重发", 1);
    // 模拟对方在报错里原样带出地址：写进结果前要把密钥去掉
    if (host.includes("fail")) return done(false, 500, `internal error for ${target}`, 1);
    if (host.includes("busy")) return done(false, 503, `service unavailable for ${target}`, 2);
    return done(true, 200, null, 1);
  }

  function readTarget(id: number | null, input: ForwardRuleInput): string {
    if (input.target !== null) return validateTarget(input.format, input.target);
    const stored = id === null ? undefined : rules.find((rule) => rule.id === id);
    if (id === null) throw invalid("请填写目标地址");
    if (!stored) throw notFound();
    return validateTarget(input.format, stored.target);
  }

  return {
    api: {
      async forwardRuleList() {
        await sleep(80);
        return rules.map(view);
      },

      async forwardRuleSave(id, input) {
        await sleep(120);
        const name = input.name.trim();
        if (!name) throw invalid("请填写规则名称");
        if (chars(name) > NAME_MAX) throw invalid(`规则名称不能超过 ${NAME_MAX} 个字`);
        const conditions = {
          sender: cleanCondition(input.conditions.sender),
          subject: cleanCondition(input.conditions.subject),
          recipient: cleanCondition(input.conditions.recipient),
          verificationOnly: input.conditions.verificationOnly,
        };
        const scope = input.scope.kind === "all" ? input.scope : { kind: input.scope.kind, ids: [...new Set(input.scope.ids)].sort((a, b) => a - b) };
        if (scope.kind === "accounts" && !scope.ids.length) throw invalid("请至少选择一个邮箱");
        if (scope.kind === "groups" && !scope.ids.length) throw invalid("请至少选择一个分组");
        const existing = id === null ? undefined : rules.find((rule) => rule.id === id);
        if (id !== null && !existing) throw notFound();
        let target: string;
        if (input.target !== null) target = validateTarget(input.format, input.target);
        else if (!existing) throw invalid("请填写目标地址");
        else target = validateTarget(input.format, existing.target);
        if (scope.kind === "accounts") {
          const known = new Set(getAccounts().map((a) => a.id));
          if (!scope.ids.every((member) => known.has(member))) throw invalid("部分选中的邮箱已被移除，请重新选择");
        }
        if (scope.kind === "groups") {
          const known = new Set(getGroups().map((g) => g.id));
          if (!scope.ids.every((member) => known.has(member))) throw invalid("部分选中的分组已被删除，请重新选择");
        }
        if (input.proxyId !== null && !getProxies().some((proxy) => proxy.id === input.proxyId)) throw invalid("指定的代理已经不在清单里了，请重新选择");
        const fields = { name, enabled: input.enabled, scope: scope as Stored["scope"], conditions, format: input.format, target, proxyId: input.proxyId };
        let saved: Stored;
        if (existing) {
          // 照原样再填一遍地址不算改了地址
          const changed = target !== existing.target || existing.format !== input.format || existing.proxyId !== input.proxyId;
          Object.assign(existing, fields, changed ? { last: null } : {});
          saved = existing;
        } else {
          if (rules.length >= MAX_RULES) throw invalid(`转发规则最多 ${MAX_RULES} 条`);
          saved = { id: nextId++, ...fields, last: null, createdAt: Date.now(), skipped: [], expired: [] };
          rules.push(saved);
        }
        emit("forward://changed", null);
        return view(saved);
      },

      async forwardRuleRemove(ids) {
        await sleep(80);
        const doomed = new Set(ids);
        const before = rules.length;
        rules = rules.filter((rule) => !doomed.has(rule.id));
        emit("forward://changed", null);
        return before - rules.length;
      },

      async forwardRuleSetEnabled(id, enabled) {
        await sleep(60);
        const rule = rules.find((item) => item.id === id);
        if (!rule) throw notFound();
        rule.enabled = enabled;
        emit("forward://changed", null);
      },

      async forwardRuleTest(id, input) {
        const target = readTarget(id, input);
        const stored = id === null ? undefined : rules.find((item) => item.id === id);
        // 测的正是已保存的设置时才记到规则上；还没保存的改动测出来的结果只给编辑页看
        const same = !!stored && stored.target === target && stored.format === input.format && stored.proxyId === input.proxyId;
        const result = await deliver(input.format, target, input.proxyId, id, null, true);
        const rule = same ? rules.find((item) => item.id === id) : undefined;
        if (rule) { rule.last = result; emit("forward://changed", null); }
        return result;
      },
    },

    /**
     * 收取时新到的邮件（真实程序里是这一轮才入库的）：照后端的规则入队并"发送"。
     * 第一次收取的积压不会交到这里（见 mockReceive 的 onArrived）；模拟数据里的邮件编号也不会因为挪文件夹而变，
     * 所以不必像后端那样给积压记指纹。
     */
    arrived(rows) {
      const owners = new Map(getAccounts().map((a) => [a.id, a]));
      for (const rule of rules.filter((item) => item.enabled)) {
        const picked = rows.filter((row) => {
          const owner = owners.get(row.accountId);
          return owner && covers(rule, owner) && row.receivedAt > Date.now() - DAY && row.receivedAt >= rule.createdAt - 600_000
            && matches(rule.conditions, row) && !delivered.has(`${rule.id}:${row.id}`);
        }).sort((a, b) => b.receivedAt - a.receivedAt || b.id - a.id);
        picked.forEach((row) => delivered.add(`${rule.id}:${row.id}`));
        if (picked.length > PER_ROUND) { rule.skipped.push(...picked.slice(PER_ROUND).map(() => Date.now())); emit("forward://changed", null); }
        const queuedAt = Date.now();
        // 每轮留最新的 20 封，发的时候从旧到新
        for (const row of picked.slice(0, PER_ROUND).reverse()) {
          const chain = (queues.get(rule.id) ?? Promise.resolve()).then(async () => {
            const current = rules.find((item) => item.id === rule.id);
            if (!current) return;
            // 等了一小时以上的不发，在列表上计数
            if (Date.now() - queuedAt > PENDING_TTL) { current.expired.push(Date.now()); emit("forward://changed", null); return; }
            // 等着的时候规则被停用、改了范围或条件，这封不再符合：不发
            const owner = getAccounts().find((a) => a.id === row.accountId);
            if (!current.enabled || !owner || !covers(current, owner) || !matches(current.conditions, row)) return;
            current.last = await deliver(current.format, current.target, current.proxyId, current.id, row.id, false);
            emit("forward://changed", null);
          });
          queues.set(rule.id, chain);
        }
      }
    },

    proxyIdsInUse: () => rules.flatMap((rule) => (rule.proxyId === null ? [] : [rule.proxyId])),
  };
}
