// 读入账号文件：识别编码，转成文本。纯函数，单元测试直接 import，运行时不 import 任何东西。
// 解码放在界面里做，浏览器预览和桌面程序走同一套代码，后端不用再多一套解码。

export type ImportEncoding = "utf-8" | "utf-16le" | "utf-16be" | "gbk";

/** 文件超过这个大小就不读了，避免误选大文件把界面卡住 */
export const MAX_IMPORT_FILE_BYTES = 20 * 1024 * 1024;
/** 能读入的扩展名（小写） */
export const IMPORT_FILE_EXTENSIONS = [".txt", ".csv", ".tsv"];

/** 文件读不了的原因，message 可以直接展示 */
export class ImportFileError extends Error {}

/** 文件名的扩展名（小写，带点）；没有扩展名时为空串 */
export function fileExtension(name: string): string {
  const dot = name.lastIndexOf(".");
  return dot <= 0 ? "" : name.slice(dot).toLowerCase();
}

export function isImportFileName(name: string): boolean {
  return IMPORT_FILE_EXTENSIONS.includes(fileExtension(name));
}

const startsWith = (bytes: Uint8Array, prefix: number[]) => prefix.every((byte, i) => bytes[i] === byte);

/**
 * 按字节标记认出 UTF-8 和 UTF-16；没有标记时先按严格的 UTF-8 解，解不开再按 GBK。
 * 表格软件存的 .xlsx 是压缩包，直接报错让用户另存为 CSV。
 */
export function decodeImportBytes(bytes: Uint8Array): { text: string; encoding: ImportEncoding } {
  if (bytes.length === 0) throw new ImportFileError("文件是空的");
  if (startsWith(bytes, [0x50, 0x4b, 0x03, 0x04])) {
    throw new ImportFileError("这是 Excel 文件，请另存为 CSV 或直接复制表格粘贴");
  }
  const decode = (encoding: ImportEncoding) => new TextDecoder(encoding, { fatal: true }).decode(bytes);
  try {
    if (startsWith(bytes, [0xef, 0xbb, 0xbf])) return { text: decode("utf-8"), encoding: "utf-8" };
    if (startsWith(bytes, [0xff, 0xfe])) return { text: decode("utf-16le"), encoding: "utf-16le" };
    if (startsWith(bytes, [0xfe, 0xff])) return { text: decode("utf-16be"), encoding: "utf-16be" };
  } catch {
    throw new ImportFileError("文件内容和它的编码标记对不上，无法读取");
  }
  if (bytes.includes(0)) {
    throw new ImportFileError("这不是文本文件；如果是 UTF-16 编码，请另存为 UTF-8");
  }
  try {
    return { text: decode("utf-8"), encoding: "utf-8" };
  } catch {
    // 不是合法的 UTF-8，多半是中文系统上存的 GBK
  }
  const text = new TextDecoder("gbk").decode(bytes);
  if (text.includes("\ufffd")) throw new ImportFileError("无法识别文件编码（支持 UTF-8、GBK、带标记的 UTF-16）");
  return { text, encoding: "gbk" };
}
