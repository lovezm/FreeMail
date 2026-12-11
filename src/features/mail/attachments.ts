// 附件区域用到的小工具。纯函数，Node 测试直接引用（tests/attachments.test.mjs），所以除了同样是纯函数的 backup.ts 只用类型导入。

import type { AttachmentList, AttachmentProgress, AttachmentSaveAllResult, MailAttachment } from "@/ipc/types";
import { formatBytes } from "../backup/backup.ts";

/** 单个附件或一次全部保存超过这个大小，保存前要确认一次（和后端一致） */
export const LARGE_ATTACHMENT = 100 * 1024 * 1024;

/** 文案键 mail.attachments.kinds.<种类> */
export type KindKey = "pdf" | "word" | "sheet" | "slides" | "archive" | "image" | "text" | "mail" | "calendar" | "audio" | "video" | "file";

const BY_EXTENSION: Record<string, KindKey> = {
  pdf: "pdf",
  doc: "word", docx: "word", rtf: "word", odt: "word", pages: "word",
  xls: "sheet", xlsx: "sheet", csv: "sheet", ods: "sheet", numbers: "sheet",
  ppt: "slides", pptx: "slides", odp: "slides", key: "slides",
  zip: "archive", rar: "archive", "7z": "archive", gz: "archive", tgz: "archive", tar: "archive", bz2: "archive", xz: "archive",
  png: "image", jpg: "image", jpeg: "image", gif: "image", webp: "image", heic: "image", bmp: "image", tif: "image", tiff: "image", svg: "image",
  txt: "text", md: "text", log: "text", json: "text", xml: "text",
  eml: "mail", msg: "mail",
  ics: "calendar",
  mp3: "audio", m4a: "audio", wav: "audio", flac: "audio", aac: "audio", ogg: "audio",
  mp4: "video", mov: "video", avi: "video", mkv: "video", webm: "video",
};

/** 按类型和扩展名给出附件的种类，用来选图标和写"PDF · 1.2 MB"里的类型名。 */
export function kindLabel(mime: string, fileName: string): KindKey {
  const ext = /\.([A-Za-z0-9]{1,16})$/.exec(fileName)?.[1]?.toLowerCase();
  if (ext && BY_EXTENSION[ext]) return BY_EXTENSION[ext];
  const type = mime.toLowerCase();
  if (type === "application/pdf") return "pdf";
  if (type.startsWith("message/")) return "mail";
  if (type === "text/calendar") return "calendar";
  if (type.includes("spreadsheet") || type.includes("excel")) return "sheet";
  if (type.includes("presentation") || type.includes("powerpoint")) return "slides";
  if (type.includes("wordprocessing") || type === "application/msword") return "word";
  if (type.includes("zip") || type.includes("compressed") || type.includes("rar") || type === "application/gzip") return "archive";
  if (type.startsWith("image/")) return "image";
  if (type.startsWith("audio/")) return "audio";
  if (type.startsWith("video/")) return "video";
  if (type.startsWith("text/")) return "text";
  return "file";
}

/** 大小写成好读的样子；是估算时前面加"约"。 */
export function sizeText(item: Pick<MailAttachment, "size" | "approx">): string {
  return (item.approx ? "约 " : "") + formatBytes(item.size);
}

/** 要列出来的附件：内嵌图片默认收起，点开以后才列。 */
export function visibleItems(list: AttachmentList, showInline: boolean): MailAttachment[] {
  return list.items.filter((item) => showInline || !item.inline);
}

/** "全部保存"会存的附件：不含内嵌图片和云端链接（和后端一致）。 */
export function savableItems(list: AttachmentList): MailAttachment[] {
  return list.items.filter((item) => !item.inline && item.kind !== "link");
}

/** 合计大小，有一个是估算就算估算。 */
export function totalSize(items: readonly MailAttachment[]): { size: number; approx: boolean } {
  return { size: items.reduce((sum, item) => sum + item.size, 0), approx: items.some((item) => item.approx) };
}

/** 文案键 mail.attachments.<键> */
export type SummaryKey = "summary" | "summaryApprox" | "summaryPartial" | "summaryPartialApprox" | "summaryCount";

/**
 * 附件区域标题里的摘要。个数是全部附件（含云端链接和清单截断后没列出的），大小只算能下载的：
 * 没有能下载的只写个数；有云端链接或者清单截断时，写明大小是"可下载的"那部分。
 */
export function summaryOf(list: AttachmentList): { key: SummaryKey; count: number; size: string } {
  const savable = savableItems(list);
  const total = totalSize(savable);
  const size = formatBytes(total.size);
  if (!savable.length) return { key: "summaryCount", count: list.count, size };
  const partial = list.truncated || list.items.some((item) => !item.inline && item.kind === "link");
  const key: SummaryKey = partial ? (total.approx ? "summaryPartialApprox" : "summaryPartial") : (total.approx ? "summaryApprox" : "summary");
  return { key, count: list.count, size };
}

/** 全部保存部分失败时，提示条里最多列这么多种原因 */
export const MAX_FAILURE_GROUPS = 3;

/**
 * 把没存成的附件按原因归拢：同一个原因（例如登录不上）只写一次。名字和清单里显示的一样，
 * 后端没给名字时按附件编号去清单里找文件名。`more` 是列不下的那些原因涉及的附件数。
 */
export function groupFailures(failed: AttachmentSaveAllResult["failed"], items: readonly MailAttachment[]): { groups: { message: string; names: string[] }[]; more: number } {
  const byMessage = new Map<string, string[]>();
  for (const f of failed) {
    const name = f.name || items.find((item) => item.part === f.part)?.fileName || f.part;
    byMessage.set(f.message, [...(byMessage.get(f.message) ?? []), name]);
  }
  const all = [...byMessage].map(([message, names]) => ({ message, names }));
  const groups = all.slice(0, MAX_FAILURE_GROUPS);
  return { groups, more: all.slice(MAX_FAILURE_GROUPS).reduce((sum, group) => sum + group.names.length, 0) };
}

/** 进行中的保存在界面上怎么说：文案键 mail.attachments.<键>；正在接收时为空，改画进度条。 */
export function stageKey(progress: AttachmentProgress | undefined, cancelling: boolean): "cancelling" | "queued" | "connecting" | null {
  if (cancelling) return "cancelling";
  if (progress?.stage === "queued") return "queued";
  if (progress?.stage === "connecting") return "connecting";
  return null;
}

/** "在访达中显示"按系统换叫法：macOS 访达，Windows 资源管理器，其他系统打开所在文件夹。 */
export function revealLabelKey(userAgent: string): "mail.attachments.revealMac" | "mail.attachments.revealWindows" | "mail.attachments.revealOther" {
  if (/Mac OS X|Macintosh/.test(userAgent)) return "mail.attachments.revealMac";
  if (/Windows/.test(userAgent)) return "mail.attachments.revealWindows";
  return "mail.attachments.revealOther";
}
