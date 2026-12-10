// 账号文本的解析，给浏览器模拟数据用。逐字对应 crates/core/src/import.rs：
// 两边共用 tests/fixtures/import-cases.json 里的样例，表头关键词共用 shared/import-columns.json。
// 纯函数，单元测试直接 import，所以运行时只读那份 JSON，不 import 别的东西。

import columnsTable from "../../shared/import-columns.json" with { type: "json" };
import type { ImportColumn, ImportDelimiter, ImportHeader } from "./types";

export const SEPARATOR = "----";
/** 一次最多导入的非空行数 */
export const MAX_LINES = 20_000;
const NOTE_MAX_CHARS = 128;
const PREVIEW_CHARS = 40;

export interface ParsedMicrosoft {
  lineNo: number;
  email: string;
  password: string;
  clientId: string;
  refreshToken: string;
  note: string | null;
  delimiter: ImportDelimiter;
}

export interface ParsedPassword {
  lineNo: number;
  email: string;
  password: string;
  note: string | null;
  delimiter: ImportDelimiter;
}

export interface ParsedInvalid {
  lineNo: number;
  reason: string;
  preview: string;
  delimiter: ImportDelimiter | null;
}

export interface ParsedDuplicate {
  lineNo: number;
  email: string;
  firstLine: number;
  delimiter: ImportDelimiter;
}

export interface ParsedImport {
  /** 非空行总数，不含认出来的表头 */
  total: number;
  microsoft: ParsedMicrosoft[];
  password: ParsedPassword[];
  invalid: ParsedInvalid[];
  duplicates: number;
  duplicateLines: ParsedDuplicate[];
  header: ImportHeader | null;
}

export interface ParseContext {
  /** 微软个人邮箱：不能用密码登录 */
  isMicrosoft(email: string): boolean;
  /** 别名簿里登记的完整地址给出提示；不是别名时为 null */
  aliasHint?(email: string): string | null;
  /** 苹果转发域名给出提示；不是时为 null */
  relayHint?(domain: string): string | null;
}

const LABELS: Record<ImportDelimiter, string> = {
  dashes: "----",
  tab: "制表符",
  pipe: "竖线",
  comma: "英文逗号",
  fullComma: "中文逗号",
  spaces: "多个空格",
  colon: "冒号",
  space: "空格",
};

/** 分隔符给用户看的名称 */
export function delimiterLabel(delimiter: ImportDelimiter): string {
  return LABELS[delimiter];
}

const COLUMN_LABELS: Record<ImportColumn, string> = {
  email: "邮箱",
  password: "密码",
  clientId: "client_id",
  refreshToken: "refresh_token",
  note: "备注",
  ignored: "不认识的列",
};

/** 和 Rust 的 char::is_whitespace 一致；JS 自带的 trim 多去掉 \ufeff、少去掉 \u0085 */
const WHITESPACE = /[\t\n\v\f\r \u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]/;
const CONTROL = /[\u0000-\u001f\u007f-\u009f]/;
const isWhitespace = (c: string) => WHITESPACE.test(c);
const isBlank = (c: string | undefined) => c === " " || c === "\u3000";
const charCount = (text: string) => Array.from(text).length;

function trimWhitespace(text: string): string {
  let start = 0;
  let end = text.length;
  while (start < end && isWhitespace(text[start])) start += 1;
  while (end > start && isWhitespace(text[end - 1])) end -= 1;
  return text.slice(start, end);
}

/** 一行解析失败的原因，在行内用异常带出来，和 Rust 的 `?` 一样一路返回 */
class Reject {
  readonly reason: string;
  constructor(reason: string) {
    this.reason = reason;
  }
}

type Line =
  | { kind: "microsoft"; entry: ParsedMicrosoft }
  | { kind: "password"; entry: ParsedPassword };

interface Row {
  lineNo: number;
  result: Line | Reject;
  delimiter: ImportDelimiter | null;
  cells: number;
  prefix: string;
  more: boolean;
}

/** 非空行是否超过了一次能导入的上限 */
export function tooManyLines(text: string): boolean {
  return rawLines(text).filter((raw) => trimWhitespace(raw) !== "").length > MAX_LINES;
}

/** 解析整段文本。空行会被跳过，行号从 1 开始按原文计数。 */
export function parseImportText(text: string, ctx: ParseContext): ParsedImport {
  const parsed: ParsedImport = { total: 0, microsoft: [], password: [], invalid: [], duplicates: 0, duplicateLines: [], header: null };
  let header: { info: ImportHeader; keys: string[] } | null = null;
  /** 有误的表头在第几行 */
  let badHeader: number | null = null;
  let first = true;
  const rows: Row[] = [];

  rawLines(text).forEach((raw, index) => {
    if (trimWhitespace(raw) === "") return;
    const lineNo = index + 1;
    const line = trimLine(raw);
    if (first) {
      first = false;
      const check = detectHeader(line, lineNo);
      if (check.kind === "header") {
        header = { info: check.info, keys: check.keys };
        return;
      }
      if (check.kind === "bad") {
        parsed.total += 1;
        parsed.invalid.push({ lineNo, reason: check.reason, preview: "", delimiter: check.delimiter });
        badHeader = lineNo;
        return;
      }
    }
    parsed.total += 1;
    const current: { info: ImportHeader; keys: string[] } | null = header;
    if (current) {
      rows.push(classifyRow(line, lineNo, current.info, current.keys, ctx));
    } else if (badHeader !== null) {
      // 表头已经写明了各列是什么，只是写错了：不能改按段数去猜。照常拆一遍只为了报错片段和分隔符
      rows.push({ ...classifyPlain(line, lineNo, ctx), result: new Reject(`第 ${badHeader} 行的表头有误，请先改好表头再导入`) });
    } else {
      rows.push(classifyPlain(line, lineNo, ctx));
    }
  });
  if (!header && badHeader === null) rejectMixedNotes(rows);

  const seen = new Map<string, number>();
  for (const row of rows) {
    const result = row.result;
    if (result instanceof Reject) {
      parsed.invalid.push({ lineNo: row.lineNo, reason: result.reason, preview: previewOf(row.prefix, row.more), delimiter: row.delimiter });
      continue;
    }
    const key = result.entry.email.toLowerCase();
    const firstLine = seen.get(key);
    if (firstLine !== undefined) {
      parsed.duplicates += 1;
      parsed.duplicateLines.push({ lineNo: row.lineNo, email: result.entry.email, firstLine, delimiter: result.entry.delimiter });
      continue;
    }
    seen.set(key, row.lineNo);
    if (result.kind === "microsoft") parsed.microsoft.push(result.entry);
    else parsed.password.push(result.entry);
  }
  parsed.header = (header as { info: ImportHeader } | null)?.info ?? null;
  return parsed;
}

/** 按行切开。正文里只有 \r 没有 \n 时是老式 Mac 的换行。 */
function rawLines(text: string): string[] {
  const body = text.startsWith("\ufeff") ? text.slice(1) : text;
  if (body.includes("\r") && !body.includes("\n")) return body.split("\r");
  const lines = body.split("\n");
  if (lines.length > 0 && lines[lines.length - 1] === "") lines.pop();
  return lines;
}

/** 只去掉两端的半角、全角空格和回车；制表符要留着，表格软件行尾的空单元格也算一段 */
function trimLine(raw: string): string {
  let start = 0;
  let end = raw.length;
  const edge = (c: string) => c === " " || c === "\u3000" || c === "\r";
  while (start < end && edge(raw[start])) start += 1;
  while (end > start && edge(raw[end - 1])) end -= 1;
  return raw.slice(start, end);
}

function singleDelimiter(c: string | undefined): ImportDelimiter | null {
  switch (c) {
    case "\t": return "tab";
    case "|": case "｜": return "pipe";
    case ",": return "comma";
    case "，": return "fullComma";
    case ":": return "colon";
    default: return null;
  }
}

const unclosedQuote = (segment: number) => `第 ${segment} 段的英文双引号没有闭合`;

/** 判断一行用什么分隔；null 表示整行只有一段 */
function lineDelimiter(line: string): ImportDelimiter | null {
  if (line.includes(SEPARATOR)) return "dashes";
  let i = 0;
  if (line[0] === '"') {
    i = 1;
    for (;;) {
      if (i >= line.length) throw new Reject(unclosedQuote(1));
      if (line[i] === '"' && line[i + 1] === '"') i += 2;
      else if (line[i] === '"') { i += 1; break; }
      else i += 1;
    }
  }
  while (i < line.length) {
    const c = line[i];
    const single = singleDelimiter(c);
    if (single) return single;
    if (isBlank(c)) {
      const start = i;
      while (isBlank(line[i])) i += 1;
      const next = singleDelimiter(line[i]);
      if (next) return next;
      const run = line.slice(start, i);
      return run.length >= 2 || run.includes("\u3000") ? "spaces" : "space";
    }
    i += 1;
  }
  return null;
}

function delimiterLen(rest: string, delimiter: ImportDelimiter): number | null {
  if (rest === "") return null;
  const c = rest[0];
  switch (delimiter) {
    case "dashes": return rest.startsWith(SEPARATOR) ? SEPARATOR.length : null;
    case "tab": return c === "\t" ? 1 : null;
    case "pipe": return c === "|" || c === "｜" ? 1 : null;
    case "comma": return c === "," ? 1 : null;
    case "fullComma": return c === "，" ? 1 : null;
    case "colon": return c === ":" ? 1 : null;
    case "space": return c === " " ? 1 : null;
    case "spaces": {
      let n = 0;
      while (isBlank(rest[n])) n += 1;
      const run = rest.slice(0, n);
      return run.length >= 2 || run.includes("\u3000") ? n : null;
    }
  }
}

const quoted = (delimiter: ImportDelimiter) => delimiter === "tab" || delimiter === "comma" || delimiter === "fullComma";

/** 按分隔符拆成各段，每段去掉首尾空白。quotes 为真时认 CSV 的英文双引号（"" 表示一个引号） */
function splitCells(line: string, delimiter: ImportDelimiter, quotes: boolean): string[] {
  const cells: string[] = [];
  let rest: string | null = line;
  while (rest !== null) {
    const [cell, next] = readCell(rest, delimiter, quotes, cells.length + 1);
    cells.push(trimWhitespace(cell));
    rest = next;
  }
  return cells;
}

function readCell(text: string, delimiter: ImportDelimiter, quotes: boolean, segment: number): [string, string | null] {
  let value = "";
  let pos = 0;
  if (quotes) {
    let lead = 0;
    if (delimiter !== "space" && delimiter !== "spaces") while (isBlank(text[lead])) lead += 1;
    if (text[lead] === '"') {
      let i = lead + 1;
      let closed = -1;
      while (i < text.length) {
        if (text[i] !== '"') { value += text[i]; i += 1; }
        else if (text[i + 1] === '"') { value += '"'; i += 2; }
        else { closed = i + 1; break; }
      }
      if (closed < 0) throw new Reject(unclosedQuote(segment));
      pos = closed;
    }
  }
  const tail = text.slice(pos);
  for (let i = 0; i < tail.length; i += 1) {
    const len = delimiterLen(tail.slice(i), delimiter);
    if (len !== null) return [value + tail.slice(0, i), tail.slice(i + len)];
  }
  return [value + tail, null];
}

// ---------- 表头 ----------

/** 整理表头里的一格：去掉空白、下划线、连字符、斜线和括号，转小写 */
function headerKey(cell: string): string {
  return Array.from(cell).filter((c) => !isWhitespace(c) && !"_-/()（）".includes(c)).join("").toLowerCase();
}

const COLUMN_WORDS: Map<string, ImportColumn> = (() => {
  const words = new Map<string, ImportColumn>();
  const table = columnsTable as Record<string, string[]>;
  for (const column of ["email", "password", "clientId", "refreshToken", "note"] as const) {
    for (const word of table[column] ?? []) words.set(headerKey(word), column);
  }
  return words;
})();

const headerColumn = (key: string): ImportColumn => COLUMN_WORDS.get(key) ?? "ignored";

type HeaderCheck =
  | { kind: "none" }
  | { kind: "header"; info: ImportHeader; keys: string[] }
  | { kind: "bad"; reason: string; delimiter: ImportDelimiter };

function detectHeader(line: string, lineNo: number): HeaderCheck {
  if (line.includes("@")) return { kind: "none" };
  let delimiter: ImportDelimiter | null;
  let cells: string[];
  try {
    delimiter = lineDelimiter(line);
    if (!delimiter) return { kind: "none" };
    cells = splitCells(line, delimiter, true);
  } catch (error) {
    if (error instanceof Reject) return { kind: "none" };
    throw error;
  }
  const keys = cells.map(headerKey);
  const columns = keys.map(headerColumn);
  const known = columns.filter((c) => c !== "ignored").length;
  if (known < 2 || !columns.includes("email")) return { kind: "none" };
  for (const column of ["email", "password", "clientId", "refreshToken", "note"] as const) {
    if (columns.filter((c) => c === column).length > 1) {
      return { kind: "bad", reason: `表头里有两列都是${COLUMN_LABELS[column]}`, delimiter };
    }
  }
  const has = (column: ImportColumn) => columns.includes(column);
  if (!has("password") && !(has("clientId") && has("refreshToken"))) {
    const reason = has("clientId") && !has("refreshToken")
      ? "表头缺少密码列或 refresh_token 列"
      : !has("clientId") && has("refreshToken")
        ? "表头缺少密码列或 client_id 列"
        : "表头缺少密码列（微软账号可以用 client_id 和 refresh_token 两列代替）";
    return { kind: "bad", reason, delimiter };
  }
  return { kind: "header", info: { lineNo, delimiter, columns }, keys };
}

function classifyRow(line: string, lineNo: number, header: ImportHeader, keys: string[], ctx: ParseContext): Row {
  const delimiter = header.delimiter;
  const row: Row = { lineNo, result: new Reject(""), delimiter, cells: 0, prefix: "", more: true };
  if (delimiter !== "dashes" && line.includes(SEPARATOR)) {
    row.result = new Reject(`这一行有 ----，和表头的分隔方式（${LABELS[delimiter]}）不一致`);
    return row;
  }
  let cells: string[];
  try {
    cells = splitCells(line, delimiter, true);
  } catch (error) {
    if (!(error instanceof Reject)) throw error;
    row.result = error;
    return row;
  }
  row.cells = cells.length;
  row.prefix = headerCell(header, cells, "email");
  row.result = attempt(() => tableLine(line, lineNo, header, keys, cells, ctx));
  return row;
}

function headerCell(header: ImportHeader, cells: string[], column: ImportColumn): string {
  const index = header.columns.indexOf(column);
  return index < 0 ? "" : (cells[index] ?? "");
}

function tableLine(line: string, lineNo: number, header: ImportHeader, keys: string[], cells: string[], ctx: ParseContext): Line {
  const delimiter = header.delimiter;
  if (!line.includes("@") && cells.length === keys.length && cells.every((cell, i) => headerKey(cell) === keys[i])) {
    throw new Reject("重复的表头行");
  }
  const rest = cells.slice(header.columns.length);
  let extra = -1;
  rest.forEach((cell, i) => { if (cell !== "") extra = i; });
  if (extra >= 0) throw new Reject(`比表头多出 ${extra + 1} 列，可能是密码里有${LABELS[delimiter]}，请给密码加英文双引号`);
  const cell = (column: ImportColumn) => headerCell(header, cells, column);
  const email = cell("email");
  checkLoginAddress(email, ctx);
  const valid = delimiter === "dashes" ? looksLikeEmail(email) : plausibleEmail(email);
  if (!valid) throw new Reject("邮箱这一列不是邮箱地址");
  const password = cell("password");
  const clientId = cell("clientId");
  const token = cell("refreshToken");
  // 列名已经写明是备注，只查长度
  const note = checkNote(cell("note"), 0, false);
  if (clientId !== "" || token !== "") {
    if (clientId === "") throw new Reject("client_id 为空");
    if (!isGuid(clientId)) throw new Reject("client_id 格式不对，应形如 xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx");
    checkToken(token);
    return { kind: "microsoft", entry: { lineNo, email, password, clientId: asciiLower(clientId), refreshToken: token, note, delimiter } };
  }
  if (ctx.isMicrosoft(email)) throw new Reject("微软邮箱不能用密码登录，需要填写 client_id 和 refresh_token 两列");
  if (password === "") throw new Reject("密码为空");
  return { kind: "password", entry: { lineNo, email, password, note, delimiter } };
}

// ---------- 没有表头 ----------

function classifyPlain(line: string, lineNo: number, ctx: ParseContext): Row {
  const row: Row = { lineNo, result: new Reject(""), delimiter: null, cells: 1, prefix: "", more: false };
  let delimiter: ImportDelimiter | null;
  let cells: string[];
  try {
    delimiter = lineDelimiter(line);
    row.delimiter = delimiter;
    cells = delimiter ? splitCells(line, delimiter, quoted(delimiter)) : [trimWhitespace(line)];
  } catch (error) {
    if (!(error instanceof Reject)) throw error;
    row.result = error;
    return row;
  }
  const guidAt = (list: string[]) => {
    if (list.length < 4) return null;
    for (let i = 2; i < list.length; i += 1) if (isGuid(list[i])) return i;
    return null;
  };
  // 表格软件导出时，后面整列为空的单元格也会带出来：去掉最后一个有内容的格之后的空格，
  // 没有 client_id 的行至少留到第 3 段，有 client_id 的行至少留到第 4 段
  if (delimiter && delimiter !== "dashes") {
    const least = guidAt(cells) === null ? 3 : 4;
    let used = cells.length;
    while (used > 0 && cells[used - 1] === "") used -= 1;
    cells = cells.slice(0, Math.max(used, least));
  }
  row.cells = cells.length;
  row.prefix = cells[0];
  row.more = cells.length > 1;
  const finalCells = cells;
  row.result = attempt(() => classifyCells(finalCells, guidAt(finalCells), delimiter, line, lineNo, ctx));
  return row;
}

function classifyCells(cells: string[], guidAt: number | null, delimiter: ImportDelimiter | null, line: string, lineNo: number, ctx: ParseContext): Line {
  const n = cells.length;
  const email = cells[0];
  checkLoginAddress(email, ctx);
  if (!delimiter || n <= 1) {
    throw new Reject(`应为 2 段（邮箱、密码）或 4 段（邮箱、密码、client_id、refresh_token），实际是 ${n} 段`);
  }
  checkShape(delimiter, n, guidAt, line);
  const valid = delimiter === "dashes" ? looksLikeEmail(email) : plausibleEmail(email);
  if (!valid) throw new Reject("第 1 段不是邮箱地址");

  if (guidAt === null) {
    if (n > 3) throw new Reject("没有找到 client_id（形如 xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx）");
    if (ctx.isMicrosoft(email)) {
      throw new Reject(n === 2
        ? "微软邮箱不能用密码登录，需要四段式：邮箱----密码----client_id----refresh_token"
        : "应为 4 段（邮箱、密码、client_id、refresh_token），实际是 3 段");
    }
    if (cells[1] === "") throw new Reject("密码为空");
    const note = n === 3 ? checkNote(cells[2], 3, true) : null;
    return { kind: "password", entry: { lineNo, email, password: cells[1], note, delimiter } };
  }

  // client_id 是固定格式的标识，用它来定位
  const k = guidAt;
  let password: string;
  let refreshToken: string;
  let note: string | null = null;
  if (delimiter === "dashes") {
    if (k === n - 1) {
      password = cells.slice(1, k - 1).join(SEPARATOR);
      refreshToken = cells[k - 1];
    } else if (k === n - 2) {
      if (k > 2 && looksLikeToken(cells[k - 1]) && !looksLikeToken(cells[k + 1])) {
        throw new Reject("分不清令牌和备注的位置，请按 邮箱、密码、client_id、refresh_token、备注 的顺序写");
      }
      password = cells.slice(1, k).join(SEPARATOR);
      refreshToken = cells[k + 1];
    } else if (k === n - 3) {
      password = cells.slice(1, k).join(SEPARATOR);
      refreshToken = cells[k + 1];
      note = checkNote(cells[k + 2], n, true);
    } else {
      throw new Reject(`client_id 后面有 ${n - k - 1} 段，只认 refresh_token 和一段备注`);
    }
  } else if (n === 4 && k === 3) {
    password = cells[1];
    refreshToken = cells[2];
  } else {
    password = cells[1];
    refreshToken = cells[3];
    if (n === 5 && k === 2) note = checkNote(cells[4], n, true);
  }
  checkToken(refreshToken);
  return { kind: "microsoft", entry: { lineNo, email, password, clientId: asciiLower(cells[k]), refreshToken, note, delimiter } };
}

function checkShape(delimiter: ImportDelimiter, n: number, guidAt: number | null, line: string): void {
  const label = LABELS[delimiter];
  switch (delimiter) {
    case "dashes":
      return;
    case "space":
      if (n !== 2) {
        throw new Reject(`用单个空格分隔时只认 2 段（邮箱、密码），实际是 ${n} 段；密码里有空格、或者还要写令牌和备注时请改用 ---- 分隔`);
      }
      return;
    case "colon":
      if (line.includes("//")) throw new Reject("这一行有 //（像是网址），用冒号分隔时分不清各段，请改用 ---- 分隔");
      if (guidAt === null ? n === 3 : !(n === 4 && (guidAt === 2 || guidAt === 3))) throw new Reject(colonShape(n));
      return;
    default:
      if (guidAt !== null && !((n === 4 && (guidAt === 2 || guidAt === 3)) || (n === 5 && guidAt === 2))) {
        throw new Reject(
          `用${label}分隔时，client_id 只能在第 3 段（后面是 refresh_token，可再加一段备注）或第 4 段（refresh_token 写在它前面），` +
            `这一行有 ${n} 段、client_id 在第 ${guidAt + 1} 段；密码或令牌里含有${label}时请改用 ---- 分隔`,
        );
      }
  }
}

function colonShape(n: number): string {
  return `用冒号分隔时只认 2 段（邮箱、密码）或 4 段（邮箱、密码、client_id、refresh_token），实际是 ${n} 段；` +
    "密码或令牌里含有冒号、或者要写备注时请改用 ---- 分隔";
}

/** 同一种分隔符的行里有恰好两段的，三段的行的第 3 段就分不清是备注还是密码的一部分 */
function rejectMixedNotes(rows: Row[]): void {
  const two = new Set<ImportDelimiter>();
  for (const row of rows) if (row.cells === 2 && row.delimiter && row.delimiter !== "dashes") two.add(row.delimiter);
  for (const row of rows) {
    const delimiter = row.delimiter;
    if (!delimiter || !two.has(delimiter) || row.cells !== 3) continue;
    const result = row.result;
    if (!(result instanceof Reject) && result.kind === "password" && result.entry.note !== null) {
      const label = LABELS[delimiter];
      row.result = new Reject(`同样用${label}分隔的其他行只有两段，这一行的第 3 段分不清是备注还是密码里的${label}；有备注时请每行都写满三段，或改用 ---- 分隔`);
    }
  }
}

// ---------- 各段的检查 ----------

function attempt(run: () => Line): Line | Reject {
  try {
    return run();
  } catch (error) {
    if (error instanceof Reject) return error;
    throw error;
  }
}

function checkLoginAddress(email: string, ctx: ParseContext): void {
  const alias = ctx.aliasHint?.(email);
  if (alias) throw new Reject(alias);
  const domain = domainOf(email);
  if (domain && looksLikeEmail(email)) {
    const relay = ctx.relayHint?.(domain);
    if (relay) throw new Reject(relay);
  }
}

function checkToken(token: string): void {
  if (token === "") throw new Reject("refresh_token 为空");
  if (Array.from(token).some(isWhitespace)) throw new Reject("refresh_token 中间有空白字符，可能是复制时被截断或换行");
}

function checkNote(note: string, segment: number, strict: boolean): string | null {
  if (note === "") return null;
  if (charCount(note) > NOTE_MAX_CHARS) throw new Reject(`备注超过 ${NOTE_MAX_CHARS} 个字`);
  if (strict && isGuid(note)) throw new Reject(`第 ${segment} 段像是 client_id，缺少 refresh_token`);
  if (strict && looksLikeToken(note)) {
    throw new Reject(`第 ${segment} 段像是令牌或密钥，备注是明文保存的，不能写密码或令牌；如果它属于密码或令牌，请检查分隔符和段数`);
  }
  return note;
}

/** 像令牌或密钥：至少 32 个字符，没有空白，只有字母、数字和少数符号，并且字母数字都有 */
export function looksLikeToken(text: string): boolean {
  return charCount(text) >= 32 && /^[A-Za-z0-9._\-*!$~+/=%]+$/.test(text) && /[A-Za-z]/.test(text) && /[0-9]/.test(text);
}

export function looksLikeEmail(text: string): boolean {
  const at = text.indexOf("@");
  if (at < 0) return false;
  const local = text.slice(0, at);
  const domain = text.slice(at + 1);
  return local !== ""
    && domain.includes(".")
    && !domain.startsWith(".")
    && !domain.endsWith(".")
    && !Array.from(text).some((c) => isWhitespace(c) || CONTROL.test(c))
    && !domain.includes("@");
}

/** 用 ---- 以外的分隔符时，邮箱里不能出现这些分隔用的符号 */
function plausibleEmail(text: string): boolean {
  return looksLikeEmail(text) && !Array.from(text).some((c) => isWhitespace(c) || ",|｜，:;\"<>()[]".includes(c));
}

/** 形如 8-4-4-4-12 的十六进制标识 */
export function isGuid(text: string): boolean {
  const groups = text.split("-");
  return groups.length === 5 && groups.every((group, i) => group.length === [8, 4, 4, 4, 12][i] && /^[0-9a-fA-F]*$/.test(group));
}

const asciiLower = (text: string) => text.replace(/[A-Z]/g, (c) => c.toLowerCase());

/** 取邮箱地址里的域名（小写），和 Rust 的 model::domain_of 一致 */
function domainOf(email: string): string | null {
  const trimmed = trimWhitespace(email);
  const at = trimmed.lastIndexOf("@");
  if (at < 0) return null;
  const local = trimmed.slice(0, at);
  const domain = asciiLower(trimWhitespace(trimmed.slice(at + 1)));
  const valid = local !== "" && domain.includes(".") && !domain.startsWith(".") && !domain.endsWith(".") && !Array.from(domain).some(isWhitespace);
  return valid ? domain : null;
}

/** 报错片段：只在邮箱那一格像邮箱地址时展示它，最多 40 字；否则不展示，免得带出密码 */
function previewOf(prefix: string, more: boolean): string {
  if (!plausibleEmail(prefix)) return "";
  const chars = Array.from(prefix);
  const shown = chars.slice(0, PREVIEW_CHARS).join("");
  return chars.length > PREVIEW_CHARS || more ? `${shown}…` : shown;
}
