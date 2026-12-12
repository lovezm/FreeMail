// 发件人「显示名 <地址>」的拆分和列表里的显示。纯函数，不 import 任何运行时模块，Node 测试直接引用（tests/mail-time.test.mjs）。
// 后端存的发件人是「显示名 <地址>」，没有显示名或显示名就是地址时只有地址（见 crates/core/src/receive.rs 的 display_address）。
// 后端不清洗显示名，零宽字符、方向控制符都会原样存下来，所以显示前在这里处理。

export interface MailAddress { name: string; address: string }

/**
 * 看不见的字符：Unicode 的默认可忽略字符（零宽字符、方向控制符、软连字符、韩文填充符等），外加看上去是空白的盲文空格。
 * 只用来判断名字里写了什么，不用来改显示，免得拆开带零宽连接符的表情
 */
const INVISIBLE = /[\p{Default_Ignorable_Code_Point}\u2800]/gu;
/** 方向控制符：会让后面的字倒过来显示，看到的和实际的不一样（外面的 bdi 只隔开外部，挡不住里面的），显示前一律去掉 */
const BIDI_CONTROL = /[\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/g;

/** 名字两边成对的 " 或 ' 去掉 */
function unquote(name: string): string {
  const first = name[0];
  if (name.length >= 2 && (first === '"' || first === "'") && name.endsWith(first)) return name.slice(1, -1).trim();
  return name;
}

/** 按最后一个「 <…>」拆出名字和地址，名字两边成对的 " 或 ' 去掉；纯地址或拆不出来时返回 null。以后写回复也用它 */
export function splitSender(sender: string): MailAddress | null {
  const text = sender.trim();
  const at = text.lastIndexOf(" <");
  if (at <= 0 || !text.endsWith(">")) return null;
  const address = text.slice(at + 2, -1);
  if (!address || /[<>\s]/.test(address)) return null;
  const name = unquote(text.slice(0, at).trim());
  return name ? { name, address } : null;
}

// ---------- 按发件人找信用的地址 ----------
// 规则和 crates/core/src/receive.rs 的 normalize_sender_address、sender_address 逐条相同，
// 两边共用 tests/fixtures/sender-address-cases.json。界面据此决定「复制发件地址」「只看这个发件人」能不能点，
// 后端再校验一次，所以两边的判断必须一致。

/** 和 Rust 的 trim、char::is_whitespace 同一个空白字符集。不能用 JS 的 trim：它去掉 U+FEFF、不去掉 U+0085 */
const SPACE = "\\t\\n\\v\\f\\r \\u0085\\u00a0\\u1680\\u2000-\\u200a\\u2028\\u2029\\u202f\\u205f\\u3000";
const EDGE_SPACE = new RegExp(`^[${SPACE}]+|[${SPACE}]+$`, "gu");
const ANY_SPACE = new RegExp(`[${SPACE}]`, "u");
/** 控制字符，和 Rust 的 char::is_control 一样是 Cc 类 */
const CONTROL = /\p{Cc}/u;
/** 格式字符：软连字符、零宽字符、方向控制符、字节序标记、标签字符等。和 Rust 的 is_format_char 是同一张表 */
const FORMAT = /[\u{AD}\u{600}-\u{605}\u{61C}\u{6DD}\u{70F}\u{180E}\u{200B}-\u{200F}\u{202A}-\u{202E}\u{2060}-\u{2064}\u{2066}-\u{206F}\u{FEFF}\u{FFF9}-\u{FFFB}\u{e0001}\u{e0020}-\u{e007f}]/u;
/** 发件地址最多这么多个字（按字符算，和后端一致） */
export const SENDER_ADDRESS_MAX = 320;

/** 按 Rust 的空白规则去掉两边空白 */
function trimSpace(text: string): string {
  return text.replace(EDGE_SPACE, "");
}

/**
 * 按发件人找信时的统一校验：先查原文，有控制字符或格式字符就不认；再去掉两边空白；
 * 超过 320 个字、含空白或尖括号、@ 不是恰好一个、@ 某一边为空，都不认。合格时只把英文字母转成小写
 */
export function normalizeSenderAddress(text: string): string | null {
  if (CONTROL.test(text) || FORMAT.test(text)) return null;
  const address = trimSpace(text);
  if ([...address].length > SENDER_ADDRESS_MAX || ANY_SPACE.test(address) || /[<>]/.test(address)) return null;
  const at = address.indexOf("@");
  if (at <= 0 || at === address.length - 1 || address.indexOf("@", at + 1) >= 0) return null;
  return asciiLower(address);
}

/** 只把英文字母转成小写，别的字原样：和 Rust 的 to_ascii_lowercase、数据库自带的 lower 一样 */
function asciiLower(text: string): string {
  return text.replace(/[A-Z]+/g, (letters) => letters.toLowerCase());
}

/** 原文本身就是合格地址（不用去空白，只差英文字母大小写）时给出它 */
function exactAddress(text: string): string | null {
  const address = normalizeSenderAddress(text);
  return address !== null && address === asciiLower(text) ? address : null;
}

/**
 * 存下来的发件人里能用来按发件人找信的地址：判定和查询条件逐字对应，只看原文、不去空白。
 * 整段本身就是合格地址，或者以「 <合格地址>」结尾（< 前面正好一个半角空格，尖括号里不带空白）；
 * 所以凡是取得到地址的，按它找信一定找得到这封。只有名字或写法不规范时为 null。冒充写法（名字写成别的地址）取到的是真实地址
 */
export function senderAddress(sender: string): string | null {
  const whole = exactAddress(sender);
  if (whole !== null || !sender.endsWith(">")) return whole;
  const open = sender.lastIndexOf(" <");
  return open < 0 ? null : exactAddress(sender.slice(open + 2, -1));
}

/** 去掉方向控制符和两边空白，显示出来的字序和实际一致。鼠标停留提示里的完整发件人也用它 */
export function visibleText(text: string): string {
  return text.replace(BIDI_CONTROL, "").trim();
}

/**
 * 列表里显示什么：名字。名字先做 NFKC 规范化（全角「＠」、小号「﹫」、长 s 都会变成普通写法），再去掉看不见的字符，然后才判断：
 * - 只剩空白（名字全是看不见的字符）：等于没写名字，写地址；
 * - 带 @ 而且就是真实地址（只差大小写、全角、夹着看不见的字符）：直接写真实地址，不写名字的原样；
 * - 带 @ 而且和真实地址不同（冒充写法）：写完整原文。
 * 纯地址、拆不出来的也写完整原文。所有返回值都去掉方向控制符
 */
export function senderLabel(sender: string): string {
  const parts = splitSender(sender);
  if (!parts) return visibleText(sender);
  const plain = parts.name.normalize("NFKC").replace(INVISIBLE, "").toLowerCase();
  if (!plain.trim()) return visibleText(parts.address);
  if (plain.includes("@")) return plain === parts.address.toLowerCase() ? parts.address : visibleText(sender);
  return visibleText(parts.name);
}
