// 浏览器演示只生成本地示例邮件，不连接任何邮箱，也不持久化代理凭据。
import { publicMailUrl } from "@/lib/mailUrl";
import type { Api } from "./api";
import type { AccountDto, MailContent, MailRow, MailScope, OutgoingMail, ReceiveJob, ReceiveSettings } from "./types";

type Owner = Pick<AccountDto, "id" | "email" | "groupId" | "state" | "unread">;

export function createMockReceive(getAccounts: () => Owner[], onReceiveAuthorized: (id: number) => void): Pick<Api,
  "mailTranslate" | "mailTranslateLocal" | "mailTranslationSettings" | "mailCopyLink" | "receiveStart" | "receiveStatus" | "receiveSettings" | "receiveSettingsSave" | "mailSend" | "mailList" | "mailBody" | "mailContent" | "mailSetSeen" | "mailDeleteLocal" | "mailPurge" | "mailOpenLink" | "mailImage"> {
  let settings: ReceiveSettings = { concurrency: 40, proxyUrl: null, markReadOnOpen: true };
  // 地址栏带 ?seenFail=1 时模拟"写回服务器失败"：本机照常改，结果里说明还没同步
  const seenFails = new URLSearchParams(location.search).get("seenFail") === "1";
  let job: ReceiveJob | null = null;
  const rows = new Map<number, MailRow>();
  const bodies = new Map<number, MailContent>();
  const locallyHidden = new Set<number>();
  const serverPurged = new Set<number>();
  const sent: (OutgoingMail & { id: number; stamp: number })[] = [];
  const baseDate = Date.now();
  function members(scope: MailScope) {
    const ids = scope.kind === "accounts" ? new Set(scope.ids) : null;
    return getAccounts().filter((a) => scope.kind === "all" || (scope.kind === "group" ? a.groupId === scope.groupId : ids!.has(a.id)));
  }
  return {
    receiveSettings: async () => ({ ...settings }),
    receiveSettingsSave: async (s) => { settings = { ...s }; return { ...s }; },
    receiveStatus: async () => job ? structuredClone(job) : null,
    mailSend: async (draft) => {
      const a = getAccounts().find((a) => a.id === draft.accountId);
      if (!a || a.email !== draft.expectedFrom) throw new Error("发件账号已变更，请重新选择");
      if (a.state === "error" || a.state === "auth_required") throw new Error("示例发件账号连接失败");
      sent.push({ ...draft, id: -1 - sent.length, stamp: Date.now() });
    },
    receiveStart: async (scope, folders, mode = "full") => {
      if (job?.running) throw new Error("已有收信任务正在进行");
      const targets = members(scope);
      if (!targets.length) throw new Error("所选范围没有账号");
      const current: ReceiveJob = { id: crypto.randomUUID(), mode, total: targets.length, done: 0, failed: 0, messages: 0, running: true, errors: [] };
      job = current;
      let next = 0;
      async function worker() {
        while (next < targets.length) {
          const a = targets[next++];
          await new Promise((r) => setTimeout(r, 420));
          if (a.state === "auth_required" || a.state === "error") {
            current.failed++;
            current.errors.push({ accountId: a.id, email: a.email, message: "示例账号连接失败，请检查登录状态" });
          } else {
            onReceiveAuthorized(a.id);
            if (folders === "sent") for (const m of sent.filter((m) => m.accountId === a.id)) {
              if (serverPurged.has(m.id) || locallyHidden.has(m.id)) continue;
              current.messages++;
              if (rows.has(m.id)) continue;
              rows.set(m.id, { id: m.id, accountId: a.id, email: a.email, folder: "Sent", kind: "sent", sender: a.email, subject: m.subject, receivedAt: m.stamp, seen: true });
              bodies.set(m.id, { text: m.body, html: null, complete: true, legacy: false });
            }
            for (let i = 0; i < (folders === "sent" ? 2 : 54); i++) {
              const id = a.id * 1000 + i + (folders === "sent" ? 54 : 0);
              if (serverPurged.has(id) || locallyHidden.has(id)) continue;
              if (mode === "full" || !rows.has(id)) current.messages++;
              if (rows.has(id)) continue;
              const subject = ["项目进展周报", "收件确认", "设计稿评审邀请", "下次会议安排"][i % 4] + " · " + (i + 1);
              rows.set(id, { id, accountId: a.id, email: a.email, folder: folders === "sent" ? "Sent" : i % 7 ? "INBOX" : "Junk", kind: folders === "sent" ? "sent" : i % 7 ? "inbox" : "junk", sender: "示例通讯 <news@example.invalid>", subject, receivedAt: baseDate - i * 3600000 - a.id * 1000, seen: i % 3 === 0 });
              const text = subject + "\n\n这是一封浏览器预览使用的示例邮件。请在本周五前回复。\nhttps://example.invalid/weekly";
              const html = i % 4 === 3 ? null : `<!doctype html><html><head><style>.letter {border-top: 3px solid #285c9a}</style></head><body><table class="letter" width="100%" cellpadding="14" style="background:#f1f5fa;color:#193c65"><tr><td><strong>${subject}</strong></td></tr></table><p>这是一封浏览器预览使用的示例邮件。</p><p>请在<strong>本周五前</strong>回复。</p><a href="https://example.invalid/weekly">查看周报</a><img src="https://example.invalid/weekly.png" width="24" height="12" alt="周报标记"></body></html>`;
              bodies.set(id, { text, html, complete: true, legacy: false });
              if (folders !== "sent" && i % 3 !== 0) a.unread++;
            }
          }
          current.done++;
        }
      }
      void Promise.all(Array.from({ length: Math.min(settings.concurrency, targets.length) }, worker)).then(() => { current.running = false; });
      return structuredClone(current);
    },
    mailList: async (scope, folder, offset, limit) => {
      const owners = new Set(members(scope).map((a) => a.id));
      const all = [...rows.values()].filter((r) => owners.has(r.accountId) && (folder === "all" ? r.kind !== "sent" : r.kind === folder)).sort((a, b) => b.receivedAt - a.receivedAt || b.id - a.id);
      return { total: all.length, items: all.slice(offset, offset + limit) };
    },
    mailBody: async (id) => read(id).text,
    mailContent: async (id) => ({ ...read(id) }),
    mailImage: async (url) => {
      // 浏览器演示只返回内存内样图，绝不向邮件中的远程主机发请求。
      if (url !== "https://example.invalid/weekly.png") throw new Error("演示模式不下载远程图片");
      return "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLbtAAAAABJRU5ErkJggg==";
    },
    mailTranslate: async (id) => { read(id); return "这是一封浏览器预览用的示例译文，未调用系统翻译。"; },
    mailTranslateLocal: async (id) => { read(id); return "这是一封浏览器预览用的示例译文，未连接本机翻译服务。"; },
    mailTranslationSettings: async () => { throw new Error("请在桌面程序里打开系统翻译设置"); },
    mailCopyLink: async (value) => {const url = publicMailUrl(value); if (!url) throw new Error("链接地址无效"); await navigator.clipboard.writeText(url);},
    mailOpenLink: async (value) => {
      const url = publicMailUrl(value);
      if (!url) throw new Error("该链接不是受支持的网页地址");
      window.open(url, "_blank", "noopener,noreferrer");
    },
    mailSetSeen: async (ids, seen) => {
      let changed = 0;
      for (const id of ids) {
        const row = rows.get(id);
        if (!row || row.seen === seen) continue;
        const owner = getAccounts().find((a) => a.id === row.accountId);
        rows.set(id, { ...row, seen });
        if (owner && row.kind !== "sent") owner.unread = Math.max(0, owner.unread + (seen ? -1 : 1));
        changed++;
      }
      await new Promise((r) => setTimeout(r, 120));
      return seenFails && changed ? { synced: 0, pending: changed, errors: ["示例：邮箱服务器暂时连不上"] } : { synced: changed, pending: 0, errors: [] };
    },
    mailDeleteLocal: async (id) => remove(id, locallyHidden),
    mailPurge: async (id) => remove(id, serverPurged),
  };
  function remove(id: number, target: Set<number>) {
    read(id);
    const row = rows.get(id)!;
    const owner = getAccounts().find((a) => a.id === row.accountId)!;
    if (!row.seen && row.kind !== "sent") owner.unread = Math.max(0, owner.unread - 1);
    target.add(id); rows.delete(id); bodies.delete(id);
  }
  function read(id: number): MailContent {
    const body = bodies.get(id);
    if (!body || !getAccounts().some((a) => a.id === rows.get(id)?.accountId)) throw new Error("这封邮件已不存在");
    return body;
  }
}
