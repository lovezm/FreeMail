// 收取失败名单的整理规则：按错误类别分组、去掉已删的账号、拼成可以粘贴到表格里的文本。
// 全是纯函数，只用类型导入，Node 测试可以直接加载。

import type { ReceiveFailure } from "@/ipc/types";

/**
 * 分组的先后：先是要用户动手的（重新授权、改网络或代理、补设置），再是服务器那边的，最后是其他。
 * 服务器登录时回临时故障码（维护、连接数超限之类）在后端算网络类，归在 network 这一组，组名和提示都写了这一种；
 * 不挪到 server 组：自动收取的快速重试看的就是网络类失败
 */
export const FAILURE_KINDS = ["auth", "network", "settings", "server", "other"] as const;
export type FailureKind = (typeof FAILURE_KINDS)[number];

export interface FailureGroup {
  kind: FailureKind;
  items: ReceiveFailure[];
}

/** 错误类别（后端的 `Error::code`）归到哪一组 */
export function failureKind(code: string): FailureKind {
  switch (code) {
    case "auth": return "auth";
    case "network": return "network";
    case "invalid": return "settings";
    case "protocol": return "server";
    default: return "other";
  }
}

/** 按 FAILURE_KINDS 的先后分组，只出有内容的组，组里保持原来的顺序 */
export function groupFailures(errors: readonly ReceiveFailure[]): FailureGroup[] {
  const buckets = new Map<FailureKind, ReceiveFailure[]>(FAILURE_KINDS.map((kind) => [kind, []]));
  for (const item of errors) buckets.get(failureKind(item.code))!.push(item);
  return FAILURE_KINDS.flatMap((kind) => {
    const items = buckets.get(kind)!;
    return items.length ? [{ kind, items }] : [];
  });
}

/** 现有账号的编号到邮箱（小写）的对照，给 `stillThere` 用 */
export function accountIndex(accounts: readonly { id: number; email: string }[]): Map<number, string> {
  return new Map(accounts.map((a) => [a.id, a.email.toLowerCase()]));
}

/**
 * 这条失败记录的账号还在不在。账号编号会被之后新加的账号重复使用，账号的邮箱又改不了，
 * 所以编号和邮箱（不分大小写）都对得上才算还在；编号对上、邮箱不同的是删掉以后新加的另一个账号。
 */
export function stillThere(item: ReceiveFailure, accounts: ReadonlyMap<number, string>): boolean {
  return accounts.get(item.accountId) === item.email.toLowerCase();
}

/** 还在的账号的失败记录（已删的账号重收不了，也不用去侧栏找） */
export function presentFailures(errors: readonly ReceiveFailure[], accounts: ReadonlyMap<number, string>): ReceiveFailure[] {
  return errors.filter((item) => stillThere(item, accounts));
}

/** 失败的账号编号，去掉重复，保持顺序 */
export function failureIds(errors: readonly ReceiveFailure[]): number[] {
  return [...new Set(errors.map((item) => item.accountId))];
}

/** 制表符、换行和其他控制字符都换成一个空格：保证一行一个邮箱、一行正好两列 */
function oneCell(text: string): string {
  return text.replace(/[\t\r\n\u0000-\u001f\u007f\u0085\u2028\u2029]+/g, " ").trim();
}

/** 复制用的文本：每行「邮箱、制表符、原因」，粘贴到表格里正好两列。刷新令牌的失败名单也用它 */
export function failuresText(errors: readonly Pick<ReceiveFailure, "email" | "message">[]): string {
  return errors.map((item) => `${oneCell(item.email)}\t${oneCell(item.message)}`).join("\n");
}
