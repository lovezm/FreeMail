// 备份与恢复界面共用的小工具。纯函数，Node 测试直接引用（tests/backup.test.mjs），所以这里只用类型导入。

import type { BackupPhase, BackupProgress } from "@/ipc";

/** 估算大小的查询键：生成备份、恢复之后让它重新取 */
export const BACKUP_ESTIMATE_KEY = ["backupEstimate"] as const;

/** 全部阶段，顺序就是大致的先后。每个阶段在文案里有一句 backup.phase.<阶段> */
export const BACKUP_PHASES: readonly BackupPhase[] = ["snapshot", "prepare", "compact", "write", "verify", "drain", "decrypt", "upgrade", "check", "replace"];

/** 进度按字节算的阶段；其余按条数（换钥、检查）或步数（升级、替换）算 */
const BYTE_PHASES: ReadonlySet<BackupPhase> = new Set(["snapshot", "compact", "write", "verify", "decrypt"]);
/** 只是在等、没有进度可报的阶段（恢复前叫停收取、等正在收的收完）：进度条留空，不显示数字 */
const WAIT_PHASES: ReadonlySet<BackupPhase> = new Set(["drain"]);

export const phaseKey = (phase: BackupPhase) => `backup.phase.${phase}`;

/** 字节数写成好读的样子：1023 B、9 KB、1.5 MB、155 MB */
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  const shown = value >= 100 ? String(Math.round(value)) : value.toFixed(1).replace(/\.0$/, "");
  return `${shown} ${units[unit]}`;
}

/** 进度条的百分比，总数为 0 时按做完算（只是在等的阶段除外） */
export function progressPercent(progress: BackupProgress | null): number {
  if (!progress || WAIT_PHASES.has(progress.phase)) return 0;
  if (progress.total <= 0) return 100;
  return Math.min(100, Math.max(0, (progress.done / progress.total) * 100));
}

/** 「已处理 x / 共 y」里的两个数：按字节的阶段写成大小，其余写成数字；只是在等的阶段没有 */
export function progressCounts(progress: BackupProgress): { done: string; total: string } | null {
  if (WAIT_PHASES.has(progress.phase)) return null;
  if (BYTE_PHASES.has(progress.phase)) return { done: formatBytes(progress.done), total: formatBytes(progress.total) };
  return { done: progress.done.toLocaleString("zh-CN"), total: progress.total.toLocaleString("zh-CN") };
}
