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
