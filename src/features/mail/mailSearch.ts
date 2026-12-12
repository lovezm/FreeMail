// 邮件列表的搜索与筛选条件。条件只留在内存里，不落盘。
// 纯函数，Node 测试直接引用（tests/mail-search.test.mjs），所以除了同样是纯函数的 mailTime.ts 只用类型导入。
import type { MailQuery } from "@/ipc/types";
import { dayStart } from "../../lib/mailTime.ts";

/** 按收到的时间筛选：最近 15 分钟、最近 1 小时、今天、最近 7 天（含今天）、最近 30 天（含今天） */
export type MailPeriod = "15m" | "1h" | "today" | "7d" | "30d";
export const PERIODS: readonly MailPeriod[] = ["15m", "1h", "today", "7d", "30d"];

export interface MailSearch {
  /** 搜索框里已经生效的文字 */
  text: string;
  unread: boolean;
  /** 只看这段时间里收到的；不按时间筛选时是 null */
  period: MailPeriod | null;
  verification: boolean;
  /** 只看有附件的 */
  attachments: boolean;
  /** 批量筛选的收件地址，小写、不重复 */
  addresses: string[];
  /** 只看这个发件地址发来的（右键菜单或阅读窗格里的「只看这个发件人」）；已校验、英文字母小写。不按发件人筛选时是 null */
  from: string | null;
}
export const NO_SEARCH: MailSearch = { text: "", unread: false, period: null, verification: false, attachments: false, addresses: [], from: null };
/** 一次最多按这么多个收件地址筛选，和后端的上限一致 */
export const ADDRESS_LIMIT = 5000;

export function searching(search: MailSearch): boolean {
  return !!search.text.trim() || search.unread || search.period !== null || search.verification || search.attachments || search.addresses.length > 0
    || search.from !== null;
}

/**
 * 时段的起点（毫秒时间戳）。15m、1h 按整分钟取整再往前推，所以起点每分钟才变一次；
 * today 用本地零点；7d、30d 用本地零点再往前推 6 天、29 天，所以后三种只在零点变。不按时间筛选时是 null
 */
export function sinceFor(period: MailPeriod | null, now: number): number | null {
  if (period === null) return null;
  if (period === "15m" || period === "1h") return Math.floor(now / 60_000) * 60_000 - (period === "15m" ? 15 : 60) * 60_000;
  return dayStart(now, period === "7d" ? 6 : period === "30d" ? 29 : 0);
}

/** 换成列表命令的参数；没有任何条件时是 null。`since` 是用 sinceFor 按 search.period 算好的起点，不按时间筛选时忽略 */
export function toMailQuery(search: MailSearch, since: number | null): MailQuery | null {
  if (!searching(search)) return null;
  return { text: search.text.trim(), addresses: search.addresses, unread: search.unread, since: search.period ? since : null, verification: search.verification, attachments: search.attachments,
    from: search.from };
}

/** 只按时间筛选、没有别的条件。这时列表为空，说明要讲时间，并给一个只放开时间的按钮 */
export function onlyPeriod(query: MailQuery): boolean {
  return query.since !== null && !query.text && !query.addresses.length && !query.unread && !query.verification && !query.attachments && !query.from;
}

const LOCAL = /[a-z0-9._%+-]/i;
// 域名各段只有字母、数字和连字符，最后一段只有字母（或国际化域名的 xn-- 写法），后面不能还连着字母数字。
// 这样粘在地址后面的东西（「邮箱--密码」「邮箱/密码」）不会被算进地址里
const DOMAIN = /^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+(?:xn--[a-z0-9-]{1,59}|[a-z]{2,24})(?![a-z0-9])(?!\.[a-z0-9])/i;
// 地址后面紧跟着制表符或这些符号，说明这一行是「邮箱、密码、备注」这样分栏的，后面几栏不要
const COLUMN = /^(?:\t|[^\S\t]*[-|｜:：/\\#=_~—–])/;
/**
 * 从粘贴的文字里取出邮箱地址，结果是小写、不重复的，保持出现的先后。
 * 每行一个、用逗号或空格隔开的清单、带显示名的写法都可以。「邮箱----密码」这类分栏的清单，
 * 一行里取到第一个地址为止。用空格或逗号分栏时分不出哪个是密码，所以界面在筛选前会把认出的地址列出来。
 * firstPerLine 为真时每行都只取第一个地址：用在明知是按逗号分栏的 .csv 文件上，后面几栏的密码、辅助邮箱不要。
 */
export function parseAddresses(text: string, firstPerLine = false): string[] {
  const found = new Set<string>();
  for (const line of text.split(/\r\n|[\r\n]/)) {
    let from = 0;
    for (let at = line.indexOf("@", from); at >= 0; at = line.indexOf("@", from)) {
      from = at + 1;
      // 往左取 @ 前面的部分；连着两个连字符是分栏符，不往前越过
      let start = at;
      while (start > 0 && at - start < 64 && LOCAL.test(line[start - 1]) && line.slice(start - 2, start) !== "--") start--;
      while (start < at && !/[a-z0-9]/i.test(line[start])) start++;
      const domain = DOMAIN.exec(line.slice(at + 1, at + 256));
      if (start === at || !domain) continue;
      // 网址里「用户名:密码@主机」的那一段不是邮箱
      if (line.slice(line.slice(0, at).search(/\S*$/), at).includes("://")) continue;
      const end = at + 1 + domain[0].length;
      found.add(line.slice(start, end).toLowerCase());
      if (firstPerLine || COLUMN.test(line.slice(end, end + 16))) break;
      from = end;
    }
  }
  return [...found];
}
