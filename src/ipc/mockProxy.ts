// 代理池的模拟实现：浏览器预览里不连任何代理，只模拟清单的增删改、路由设置和测试结果。
// 解析规则和后端 crates/core/src/proxy.rs 保持一致。

import type { Api } from "./api";
import type { AccountDto, AppError, GroupDto, ProxyEntry, ProxyRoute, ProxyScheme } from "./types";

type Owner = Pick<AccountDto, "id" | "groupId" | "proxy">;
type Stored = Omit<ProxyEntry, "accounts" | "groups"> & { password: string | null };

const invalid = (message: string): AppError => ({ code: "invalid", message });
const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

/** 把一行认成代理；认不出返回 null。 */
function parseLine(line: string, fallback: ProxyScheme): Omit<Stored, "id" | "note" | "inPool"> | null {
  let scheme: string = fallback;
  let rest = line;
  const marked = /^([a-z0-9+.-]+):\/\/(.*?)\/?$/i.exec(line);
  if (marked) { scheme = marked[1].toLowerCase(); rest = marked[2]; }
  if (scheme === "socks5h") scheme = "socks5";
  if (scheme !== "http" && scheme !== "socks5") return null;
  const endpoint = /^(\[[0-9a-fA-F:.]+\]|[^\s:@/\[\]]+):(\d{1,5})$/;
  let host = "", port = "", auth: string | null = null;
  const colon = /^(\[[0-9a-fA-F:.]+\]|[^\s:@/\[\]]+):(\d{1,5})(?::(.*))?$/.exec(rest);
  if (colon && !marked) { [, host, port] = colon; auth = colon[3] ?? null; }
  else {
    const at = rest.lastIndexOf("@");
    const left = at < 0 ? "" : rest.slice(0, at), right = at < 0 ? rest : rest.slice(at + 1);
    const forward = endpoint.exec(right), backward = marked ? null : endpoint.exec(left);
    if (forward) { [, host, port] = forward; auth = at < 0 ? null : left; }
    else if (backward) { [, host, port] = backward; auth = right; }
    else return null;
  }
  const number = Number(port);
  if (number < 1 || number > 65535) return null;
  if (auth === null) return { scheme, host: host.toLowerCase(), port: number, username: null, password: null };
  const split = auth.indexOf(":");
  if (split < 1 || split === auth.length - 1) return null;
  const decode = (text: string) => { try { return marked ? decodeURIComponent(text) : text; } catch { return text; } };
  return { scheme, host: host.toLowerCase(), port: number, username: decode(auth.slice(0, split)), password: decode(auth.slice(split + 1)) };
}

const sameProxy = (a: Omit<Stored, "id" | "note" | "inPool">, b: Omit<Stored, "id" | "note" | "inPool">) =>
  a.scheme === b.scheme && a.host === b.host && a.port === b.port && a.username === b.username && a.password === b.password;

/**
 * `rulesUsing` 给出转发规则指定的代理编号（一条规则一个，可以重复）：被指定着的代理不能删。
 * 返回值里的 `hosts` 不是 Api 的一部分，给转发规则的模拟实现查代理用。
 */
export function createMockProxy(
  getAccounts: () => Owner[],
  getGroups: () => GroupDto[],
  poolByDefault: () => Promise<boolean>,
  changed: (what: "accounts" | "groups") => void,
  rulesUsing: () => number[] = () => [],
): Pick<Api, "proxyList" | "proxyImport" | "proxyUpdate" | "proxyRemove" | "proxyPoolReset" | "proxyTest" | "accountSetProxy" | "groupSetProxy"> & { hosts(): { id: number; host: string }[] } {
  // 地址栏带 ?proxies=1 时先放三个代理，省得每次手动添加
  const seeded = new URLSearchParams(location.search).get("proxies") === "1";
  let proxies: Stored[] = seeded ? [
    { id: 1, scheme: "socks5", host: "10.20.0.1", port: 1080, username: null, password: null, note: "示例一号", inPool: true },
    { id: 2, scheme: "socks5", host: "10.20.0.2", port: 1080, username: "demo", password: "demo", note: null, inPool: true },
    { id: 3, scheme: "http", host: "bad.proxy.example", port: 8080, username: null, password: null, note: null, inPool: true },
  ] : [];
  let nextId = proxies.length + 1;
  // 代理池分给各邮箱的代理。真实程序在邮箱第一次联网时才分，这里读清单时就分好
  const assigned = new Map<number, number>();

  const pooled = (account: Owner, byDefault: boolean) => {
    if (account.proxy.mode !== "inherit") return account.proxy.mode === "pool";
    const group = getGroups().find((item) => item.id === account.groupId)?.proxy.mode ?? "inherit";
    return group === "pool" || (group === "inherit" && byDefault);
  };
  function requireProxy(route: ProxyRoute) {
    if (route.mode === "fixed" && !proxies.some((proxy) => proxy.id === route.proxyId)) throw invalid("指定的代理已经不在清单里了，请重新设置代理");
  }

  return {
    hosts: () => proxies.map(({ id, host }) => ({ id, host })),

    async proxyList() {
      await sleep(80);
      const byDefault = await poolByDefault();
      const accounts = getAccounts(), groups = getGroups();
      const open = new Set(proxies.filter((proxy) => proxy.inPool).map((proxy) => proxy.id));
      const load = new Map<number, number>();
      const users = accounts.filter((account) => pooled(account, byDefault));
      for (const account of users) {
        const kept = assigned.get(account.id);
        if (kept !== undefined && open.has(kept)) load.set(kept, (load.get(kept) ?? 0) + 1);
      }
      for (const account of users) {
        const kept = assigned.get(account.id);
        if ((kept !== undefined && open.has(kept)) || !open.size) continue;
        const least = [...open].sort((a, b) => (load.get(a) ?? 0) - (load.get(b) ?? 0) || a - b)[0];
        assigned.set(account.id, least);
        load.set(least, (load.get(least) ?? 0) + 1);
      }
      return proxies.map(({ password: _password, ...proxy }) => {
        const fixedGroups = groups.filter((group) => group.proxy.mode === "fixed" && group.proxy.proxyId === proxy.id);
        const direct = accounts.filter((account) => account.proxy.mode === "fixed" && account.proxy.proxyId === proxy.id).length;
        const viaGroup = accounts.filter((account) => account.proxy.mode === "inherit" && fixedGroups.some((group) => group.id === account.groupId)).length;
        return { ...proxy, accounts: direct + viaGroup + (load.get(proxy.id) ?? 0), groups: fixedGroups.length };
      });
    },

    async proxyImport(text, scheme, inPool) {
      await sleep(120);
      const lines = text.split(/\r?\n/);
      const report = { added: 0, duplicates: 0, invalidLines: [] as number[] };
      let any = false;
      lines.forEach((raw, index) => {
        const line = raw.trim();
        if (!line || line.startsWith("#")) return;
        any = true;
        const parsed = parseLine(line, scheme);
        if (!parsed) report.invalidLines.push(index + 1);
        else if (proxies.some((proxy) => sameProxy(proxy, parsed))) report.duplicates += 1;
        else { proxies.push({ ...parsed, id: nextId++, note: null, inPool }); report.added += 1; }
      });
      if (!any) throw invalid("请先粘贴代理地址，一行一个");
      return report;
    },

    async proxyUpdate(id, note, inPool) {
      await sleep(60);
      const proxy = proxies.find((item) => item.id === id);
      if (!proxy) throw { code: "not_found", message: "未找到对应的数据" } satisfies AppError;
      const trimmed = note?.trim() || null;
      if (trimmed && Array.from(trimmed).length > 64) throw invalid("代理备注最多 64 个字符");
      proxy.note = trimmed;
      proxy.inPool = inPool;
    },

    async proxyRemove(ids) {
      await sleep(100);
      const doomed = new Set(ids);
      const accounts = getAccounts().filter((account) => account.proxy.mode === "fixed" && doomed.has(account.proxy.proxyId)).length;
      const groups = getGroups().filter((group) => group.proxy.mode === "fixed" && doomed.has(group.proxy.proxyId)).length;
      const rules = rulesUsing().filter((id) => doomed.has(id)).length;
      if (rules > 0) throw invalid(`还有 ${accounts} 个邮箱、${groups} 个分组、${rules} 条转发规则指定了要删的代理，不能删除。请先给它们换一个代理或改成别的方式`);
      if (accounts + groups > 0) throw invalid(`还有 ${accounts} 个邮箱、${groups} 个分组指定了要删的代理，不能删除。请先给它们换一个代理或改成别的方式`);
      const before = proxies.length;
      proxies = proxies.filter((proxy) => !doomed.has(proxy.id));
      return before - proxies.length;
    },

    async proxyPoolReset() {
      await sleep(80);
      const count = assigned.size;
      assigned.clear();
      return count;
    },

    async proxyTest(id) {
      const proxy = proxies.find((item) => item.id === id);
      if (!proxy) throw { code: "not_found", message: "未找到对应的数据" } satisfies AppError;
      // 主机名里带 bad 的当作连不上，其余的当作可用
      const fails = proxy.host.includes("bad");
      const millis = fails ? 40 : 120 + (id * 37) % 200;
      await sleep(millis);
      return { ok: !fails, millis, error: fails ? "连不上代理服务器：连接被拒绝，请检查地址和端口" : null };
    },

    async accountSetProxy(ids, route) {
      await sleep(80);
      const selected = new Set(ids);
      if (!selected.size) throw invalid("请先选择要设置代理的邮箱");
      const targets = getAccounts().filter((account) => selected.has(account.id));
      if (targets.length !== selected.size) throw invalid("所选邮箱已发生变化，请重新选择后再设置代理");
      requireProxy(route);
      targets.forEach((account) => { account.proxy = { ...route }; });
      changed("accounts");
      return targets.length;
    },

    async groupSetProxy(id, route) {
      await sleep(80);
      const group = getGroups().find((item) => item.id === id);
      if (!group) throw { code: "not_found", message: "未找到对应的数据" } satisfies AppError;
      requireProxy(route);
      group.proxy = { ...route };
      changed("groups");
    },
  };
}
