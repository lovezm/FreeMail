// 取码表在界面上的几条规则：时间窗口和种类的选项、起点怎么算、表格怎么排、哪些邮箱算还没收到、什么时候不能查。
// 纯函数，只有类型导入，Node 测试直接引用（tests/code-table.test.mjs）。
// 浏览器预览的模拟层（src/ipc/mockReceive.ts）用这里的 latestVerifications 代替后端的查询：规则、上限和报错都照后端
// （crates/core/src/store/mail.rs 的 latest_verifications、src-tauri/src/receive.rs 的 mail_latest_verifications），
// 两边共用 tests/fixtures/latest-code-cases.json，结果要一致。

import type { AppError, MailRow, VerificationWant } from "@/ipc/types";

/** 可以选的时间窗口（分钟）：最近 5 分钟、15 分钟、1 小时、24 小时 */
export const CODE_TABLE_WINDOWS = [5, 15, 60, 1440] as const;
export type CodeTableWindow = (typeof CODE_TABLE_WINDOWS)[number];
/** 打开时的时间窗口 */
export const CODE_TABLE_DEFAULT_WINDOW: CodeTableWindow = 15;
/** 可以选的种类，下拉框里按这个顺序 */
export const CODE_TABLE_WANTS = ["any", "code", "link"] as const satisfies readonly VerificationWant[];
/** 打开时的种类：验证码或验证链接都算 */
export const CODE_TABLE_DEFAULT_WANT: VerificationWant = "any";
/** 一次最多查这么多个邮箱，和后端一致 */
export const CODE_TABLE_LIMIT = 5000;
/** 起点最早只能是这么久以前，和后端一致 */
export const CODE_TABLE_LOOKBACK_MS = 7 * 24 * 60 * 60 * 1000;
/** 表格开着时隔多久重查一次本机（不连服务器） */
export const CODE_TABLE_POLL_MS = 4000;
/** 收到了的行换了顺序以后这么久（毫秒）内表格不接指针点击，免得点到刚挪到指针下的另一行 */
export const CODE_TABLE_SETTLE_MS = 500;
/** 收到了的、还没收到的，各自一次最多列出这么多行；几千个邮箱时不一下子画几千行 */
export const CODE_TABLE_CHUNK = 200;

/** 时间窗口的起点：现在往前推这么多分钟。正好在起点收到的也算 */
export function codeTableSince(minutes: number, now: number): number {
  return now - minutes * 60_000;
}

/** 下拉框里选出来的值；不认识的（被改坏了）回到默认 */
export function pickWindow(raw: string | number): CodeTableWindow {
  const minutes = Number(raw);
  return (CODE_TABLE_WINDOWS as readonly number[]).includes(minutes) ? (minutes as CodeTableWindow) : CODE_TABLE_DEFAULT_WINDOW;
}

export function pickWant(raw: string): VerificationWant {
  return (CODE_TABLE_WANTS as readonly string[]).includes(raw) ? (raw as VerificationWant) : CODE_TABLE_DEFAULT_WANT;
}

type Member = { id: number; email: string };

/** 收到了的一行：哪个邮箱，最新的那封 */
export interface CodeTableEntry<T extends Member> { account: T; row: MailRow }
export interface CodeTable<T extends Member> {
  /** 按邮件时间从新到旧 */
  found: CodeTableEntry<T>[];
  /** 还没收到的邮箱，按范围里的顺序（侧栏顺序） */
  waiting: T[];
}

/** a 比 b 新：邮件时间晚的新，同一时间编号大的新（和后端的排序一样） */
function newer(a: MailRow, b: MailRow): boolean {
  return a.receivedAt > b.receivedAt || (a.receivedAt === b.receivedAt && a.id > b.id);
}

/**
 * 把后端给的行和范围里的邮箱对起来。后端已经每个邮箱只给一行，这里再守一次：同一个邮箱有几行时只留最新的；
 * 不在范围里的行丢掉（刚删掉的、刚移出分组的）。收到了的按邮件时间从新到旧，其余的邮箱都算还没收到，按范围里的顺序。
 */
export function buildCodeTable<T extends Member>(members: readonly T[], rows: readonly MailRow[]): CodeTable<T> {
  const byId = new Map(members.map((member) => [member.id, member]));
  const best = new Map<number, MailRow>();
  for (const row of rows) {
    if (!byId.has(row.accountId)) continue;
    const kept = best.get(row.accountId);
    if (!kept || newer(row, kept)) best.set(row.accountId, row);
  }
  const found = [...best.values()]
    .sort((a, b) => b.receivedAt - a.receivedAt || b.id - a.id)
    .map((row) => ({ account: byId.get(row.accountId)!, row }));
  return { found, waiting: members.filter((member) => !best.has(member.id)) };
}

/** 不能查的原因：范围里没有邮箱，或者邮箱多于 5000 个 */
export type CodeTableBlock = { key: "noScope" } | { key: "tooMany"; count: number };

export function codeTableBlock(count: number): CodeTableBlock | null {
  if (count <= 0) return { key: "noScope" };
  if (count > CODE_TABLE_LIMIT) return { key: "tooMany", count };
  return null;
}

/** 「复制这些地址」写进剪贴板的内容：一行一个，按给的顺序 */
export function addressLines(accounts: readonly Member[]): string {
  return accounts.map((account) => account.email).join("\n");
}

/** 这一封合不合要的种类。两样都有的邮件哪一种都算（后端按识别结果的两个位比） */
function wanted(row: MailRow, want: VerificationWant): boolean {
  if (want === "code") return !!row.code;
  if (want === "link") return !!row.link;
  return !!row.code || !!row.link;
}

const invalid = (message: string): AppError => ({ code: "invalid", message });

/**
 * 模拟层的取码表查询，逐条照后端：种类只认 code、link、any；编号去重后最多 5000 个；起点不能早于 now 往前 7 天；
 * 报错不回显传入的值。只看收件箱和垃圾箱、邮件时间不早于起点、合要的种类的邮件，每个邮箱取最新的一封（时间相同取编号大的），
 * 没有的邮箱不返回，按时间从新到旧。`rows` 由调用方给，已经去掉了不存在的邮箱的邮件
 */
export function latestVerifications(rows: Iterable<MailRow>, ids: readonly number[], since: number, want: string, now: number): MailRow[] {
  if (!(CODE_TABLE_WANTS as readonly string[]).includes(want)) throw invalid("取码表只能按验证码、验证链接或任一来查");
  const asked = new Set(ids);
  if (asked.size > CODE_TABLE_LIMIT) throw invalid(`取码表一次最多查 ${CODE_TABLE_LIMIT} 个邮箱`);
  if (since < now - CODE_TABLE_LOOKBACK_MS) throw invalid("取码表最多只看最近 7 天收到的邮件");
  const best = new Map<number, MailRow>();
  for (const row of rows) {
    if (!asked.has(row.accountId) || row.kind === "sent" || row.receivedAt < since || !wanted(row, want as VerificationWant)) continue;
    const kept = best.get(row.accountId);
    if (!kept || newer(row, kept)) best.set(row.accountId, row);
  }
  return [...best.values()].sort((a, b) => b.receivedAt - a.receivedAt || b.id - a.id);
}
