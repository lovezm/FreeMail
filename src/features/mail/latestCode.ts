// 一键复制当前范围最新的验证码（Shift+C、工具条按钮、命令面板）和最新的验证链接（Shift+L、命令面板）：
// 查哪些邮件、取哪一封、提示里写来自哪个地址。两者查的是同一批邮件，只是取的那一封不同。
// 纯函数，Node 测试直接引用（tests/latest-code.test.mjs），所以除了同样是纯函数的 aliasMatch.ts 只用类型导入；
// 查邮件的函数由调用方传进来。

import type { MailAlias, MailFolder, MailPage, MailQuery, MailRow, MailScope } from "@/ipc/types";
import { aliasVia } from "../aliases/aliasMatch.ts";

/** 只看最新的这么多封带验证码或验证链接的邮件，不往后翻页 */
export const LATEST_CODE_WINDOW = 20;

/** 最新的那些带验证码或验证链接的邮件里没有验证码。界面据此提示「没有找到验证码」，不当成复制失败 */
export class NoRecentCode extends Error {
  constructor() {
    super("没有找到验证码");
    this.name = "NoRecentCode";
  }
}

/** 最新的那些带验证码或验证链接的邮件里没有验证链接。界面据此提示「没有找到验证链接」，不当成复制失败 */
export class NoRecentLink extends Error {
  constructor() {
    super("没有找到验证链接");
    this.name = "NoRecentLink";
  }
}

/** 当前列表的范围、文件夹、收件地址下拉框和搜索条件 */
export interface LatestCodeArgs { scope: MailScope; folder: MailFolder; recipient: string | null; query: MailQuery | null }

export type MailListFn = (scope: MailScope, folder: MailFolder, offset: number, limit: number, recipient?: string | null, query?: MailQuery | null) => Promise<MailPage>;

type CodeRow = MailRow & { code: string };
type LinkRow = MailRow & { link: string };

const NO_QUERY: MailQuery = { text: "", addresses: [], unread: false, since: null, verification: false, attachments: false, from: null };

/**
 * 查邮件的参数：当前搜索条件叠加「有验证码或验证链接」，从第 0 封取 20 封。
 * 已发送里的邮件不识别验证码，看的是已发送时改查来信（收件箱加垃圾箱）。
 */
export function latestCodeRequest(args: LatestCodeArgs): Parameters<MailListFn> {
  const folder: MailFolder = args.folder === "sent" ? "all" : args.folder;
  return [args.scope, folder, 0, LATEST_CODE_WINDOW, args.recipient, { ...(args.query ?? NO_QUERY), verification: true }];
}

/** 第一封认出了验证码的；只有验证链接的跳过 */
export function pickLatestCode(rows: readonly MailRow[]): CodeRow | null {
  return rows.find((row): row is CodeRow => !!row.code) ?? null;
}

/** 查一次，取最新的验证码邮件；没有时抛 NoRecentCode，不翻页 */
export async function findLatestCode(list: MailListFn, args: LatestCodeArgs): Promise<CodeRow> {
  const page = await list(...latestCodeRequest(args));
  const row = pickLatestCode(page.items);
  if (!row) throw new NoRecentCode();
  return row;
}

/** 第一封认出了验证链接的；同时带验证码的也算 */
export function pickLatestLink(rows: readonly MailRow[]): LinkRow | null {
  return rows.find((row): row is LinkRow => !!row.link) ?? null;
}

/** 查一次，取最新的验证链接邮件；没有时抛 NoRecentLink，不翻页 */
export async function findLatestLink(list: MailListFn, args: LatestCodeArgs): Promise<LinkRow> {
  const page = await list(...latestCodeRequest(args));
  const row = pickLatestLink(page.items);
  if (!row) throw new NoRecentLink();
  return row;
}

/** 提示里的「来自」：收下这封邮件的邮箱，寄给别名或加号地址时另给出那个地址 */
export function codeSource(row: MailRow, aliases: readonly MailAlias[]): { mailbox: string; via: string | null } {
  const via = aliasVia(row, row.email, aliases.filter((alias) => alias.accountId === row.accountId));
  return { mailbox: row.email, via: via?.address ?? null };
}
