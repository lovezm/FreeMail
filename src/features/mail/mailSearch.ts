// 邮件列表的搜索与筛选条件。条件只留在内存里，不落盘。
import type { MailQuery } from "@/ipc/types";

export interface MailSearch {
  /** 搜索框里已经生效的文字 */
  text: string;
  unread: boolean;
  today: boolean;
  verification: boolean;
  /** 批量筛选的收件地址，小写、不重复 */
  addresses: string[];
}
export const NO_SEARCH: MailSearch = { text: "", unread: false, today: false, verification: false, addresses: [] };
/** 一次最多按这么多个收件地址筛选，和后端的上限一致 */
export const ADDRESS_LIMIT = 5000;

export function searching(search: MailSearch): boolean {
  return !!search.text.trim() || search.unread || search.today || search.verification || search.addresses.length > 0;
}

/** 换成列表命令的参数；没有任何条件时是 null。`midnight` 是今天零点的毫秒时间戳。 */
export function toMailQuery(search: MailSearch, midnight: number): MailQuery | null {
  if (!searching(search)) return null;
  return { text: search.text.trim(), addresses: search.addresses, unread: search.unread, since: search.today ? midnight : null, verification: search.verification };
}

const ADDRESS = /^[^\s@]+@[^\s@.]+(\.[^\s@.]+)+$/;
// 导入格式里隔开各栏的东西：三个以上连字符（两个的留着，国际化域名里有）、竖线、制表符、冒号
const FIELD = /^(-{3,}|[|\t:：])$/;
const TOKENS = /(-{3,}|[|\t:：]|[^\S\t]+|[,;，；、])/;
/**
 * 从粘贴的文字里取出邮箱地址，结果是小写、不重复的，保持出现的先后。
 * 每行一个、用逗号或空格隔开的清单都可以。「邮箱----密码」这类导入格式也可以：
 * 一行里邮箱地址后面跟着分栏符时，这一行只取到这里，后面的密码即使长得像邮箱也不要。
 */
export function parseAddresses(text: string): string[] {
  const found = new Set<string>();
  for (const line of text.split(/\r?\n/)) {
    let taken = false;
    for (const piece of line.split(TOKENS)) {
      if (FIELD.test(piece)) {
        if (taken) break;
        continue;
      }
      const address = piece.replace(/^[<("'“‘（【[]+|[>)"'”’）】\].。]+$/g, "").toLowerCase();
      if (!ADDRESS.test(address)) continue;
      found.add(address);
      taken = true;
    }
  }
  return [...found];
}
