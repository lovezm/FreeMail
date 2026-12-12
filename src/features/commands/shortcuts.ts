// 快捷键表和按键匹配。纯函数，不碰 DOM，单元测试直接 import，所以运行时不 import 任何东西。
// 分发器（useShortcut.ts）、命令面板和快捷键说明窗口读的都是这一张表。

/** 焦点所在的区域：邮件列表、中栏其他地方、阅读窗格、侧栏、页面本身（body）、其他（弹出层等） */
export type Area = "mailList" | "list" | "reader" | "sidebar" | "none" | "other";

/** 一组按键。`key` 是小写字母、符号或 KeyboardEvent.key 里的键名；`mod` 在 macOS 上是 ⌘，其他平台是 Ctrl */
export interface Combo {
  key: string;
  mod?: boolean;
  shift?: boolean;
  /** 只在这些区域里生效；不写表示不限区域 */
  areas?: readonly Area[];
}

export type ShortcutGroup = "general" | "mail" | "accounts" | "palette";

export type ShortcutId =
  | "palette" | "help" | "focusSearch" | "accountSearch" | "receive" | "mailWatch"
  | "mailNext" | "mailPrev" | "mailOpen" | "mailToggleSeen" | "mailCopyCode" | "mailCopyLatestCode" | "mailCopyLatestLink" | "mailDelete" | "mailSelectPage" | "mailMenu"
  | "accountTakeNext" | "accountMove" | "accountExtend" | "accountSelectAll" | "accountCopy" | "accountEdit" | "accountRemove" | "accountCollapse"
  | "paletteMove" | "paletteRun" | "paletteClose";

export interface ShortcutDef {
  id: ShortcutId;
  group: ShortcutGroup;
  combos: readonly Combo[];
  /** false 表示只在说明窗口里列出：这些键由别处处理（账号列表、面板自己）或者是浏览器原生行为 */
  dispatch: boolean;
  /** 焦点在输入框里也生效。只给带修饰键的 */
  typing?: boolean;
  /** 按住不放时重复触发 */
  repeat?: boolean;
}

/** 键盘事件里用得到的几项，单元测试可以直接传普通对象 */
export interface KeyInput {
  key: string;
  code?: string;
  metaKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
}

export interface KeyContext {
  /** 输入法正在组字 */
  composing: boolean;
  /** 有对话框、确认框或菜单开着 */
  overlay: boolean;
  /** 焦点在可以打字的地方 */
  typing: boolean;
  area: Area;
  /** 按住不放产生的重复事件 */
  repeat: boolean;
}

export interface ShortcutMatch {
  def: ShortcutDef;
  combo: Combo;
}

/** 邮件的单键操作在这些地方生效：邮件列表、中栏、阅读窗格和页面本身。侧栏里不生效，免得 Delete 误删邮件 */
export const MAIL_AREAS: readonly Area[] = ["mailList", "list", "reader", "none"];
const SIDEBAR: readonly Area[] = ["sidebar"];
const MAIL_LIST: readonly Area[] = ["mailList"];
const OTHER: readonly Area[] = ["other"];

// 顺序有讲究：同一组按键在不同区域有不同含义时，由分发器处理的排在前面
export const SHORTCUTS: readonly ShortcutDef[] = [
  { id: "palette", group: "general", combos: [{ key: "k", mod: true }], dispatch: true, typing: true },
  { id: "help", group: "general", combos: [{ key: "?" }], dispatch: true },
  { id: "focusSearch", group: "general", combos: [{ key: "/" }], dispatch: true },
  { id: "accountSearch", group: "general", combos: [{ key: "f", mod: true }], dispatch: true, typing: true },
  { id: "receive", group: "general", combos: [{ key: "r" }], dispatch: true },
  { id: "mailWatch", group: "general", combos: [{ key: "r", shift: true }], dispatch: true },

  { id: "mailNext", group: "mail", combos: [{ key: "j" }, { key: "ArrowDown", areas: MAIL_LIST }], dispatch: true, repeat: true },
  { id: "mailPrev", group: "mail", combos: [{ key: "k" }, { key: "ArrowUp", areas: MAIL_LIST }], dispatch: true, repeat: true },
  { id: "mailOpen", group: "mail", combos: [{ key: "Enter", areas: MAIL_LIST }], dispatch: false },
  { id: "mailToggleSeen", group: "mail", combos: [{ key: "u", areas: MAIL_AREAS }], dispatch: true },
  { id: "mailCopyCode", group: "mail", combos: [{ key: "c", areas: MAIL_AREAS }], dispatch: true },
  // 复制最新验证码作用于整个范围、不是当前这封：和 R 一样不限区域，在侧栏点了邮箱就能按
  { id: "mailCopyLatestCode", group: "mail", combos: [{ key: "c", shift: true }], dispatch: true },
  // 复制最新验证链接：和 Shift+C 同一条规则，不限区域
  { id: "mailCopyLatestLink", group: "mail", combos: [{ key: "l", shift: true }], dispatch: true },
  { id: "mailDelete", group: "mail", combos: [{ key: "Delete", areas: MAIL_AREAS }, { key: "Backspace", areas: MAIL_AREAS }], dispatch: true },
  { id: "mailSelectPage", group: "mail", combos: [{ key: "a", mod: true, areas: MAIL_LIST }], dispatch: false },
  { id: "mailMenu", group: "mail", combos: [{ key: "F10", shift: true, areas: MAIL_LIST }, { key: "ContextMenu", areas: MAIL_LIST }], dispatch: false },

  // 取下一个未用邮箱：复制地址并标为已用。和 R 一样不限区域，侧栏里、中栏里、页面上都能按
  { id: "accountTakeNext", group: "accounts", combos: [{ key: "n" }], dispatch: true },
  { id: "accountMove", group: "accounts", combos: [{ key: "ArrowUp", areas: SIDEBAR }, { key: "ArrowDown", areas: SIDEBAR }], dispatch: false },
  { id: "accountExtend", group: "accounts", combos: [{ key: "ArrowUp", shift: true, areas: SIDEBAR }, { key: "ArrowDown", shift: true, areas: SIDEBAR }], dispatch: false },
  { id: "accountSelectAll", group: "accounts", combos: [{ key: "a", mod: true, areas: SIDEBAR }], dispatch: false },
  // 账号列表自己处理：选中的文字落在列表里时才让浏览器照常复制，列表外面留着的选区不算
  { id: "accountCopy", group: "accounts", combos: [{ key: "c", mod: true, areas: SIDEBAR }], dispatch: false },
  { id: "accountEdit", group: "accounts", combos: [{ key: "Enter", areas: SIDEBAR }, { key: "F2", areas: SIDEBAR }], dispatch: false },
  { id: "accountRemove", group: "accounts", combos: [{ key: "Delete", areas: SIDEBAR }, { key: "Backspace", mod: true, areas: SIDEBAR }], dispatch: false },
  { id: "accountCollapse", group: "accounts", combos: [{ key: "Escape", areas: SIDEBAR }], dispatch: false },

  { id: "paletteMove", group: "palette", combos: [{ key: "ArrowUp", areas: OTHER }, { key: "ArrowDown", areas: OTHER }], dispatch: false },
  { id: "paletteRun", group: "palette", combos: [{ key: "Enter", areas: OTHER }], dispatch: false },
  { id: "paletteClose", group: "palette", combos: [{ key: "Escape", areas: OTHER }], dispatch: false },
];

export const SHORTCUT_GROUPS: readonly ShortcutGroup[] = ["general", "mail", "accounts", "palette"];

export function shortcutDef(id: ShortcutId): ShortcutDef {
  const def = SHORTCUTS.find((item) => item.id === id);
  if (!def) throw Error("未知的快捷键：" + id);
  return def;
}

/** 不看 Shift 的符号键：不同键盘布局上要不要按 Shift 不一样 */
const SYMBOLS = new Set(["?", "/"]);

/** 把事件换成表里的键名：字母一律小写；非拉丁布局（俄文等）按物理键位退回字母 */
export function keyName(e: Pick<KeyInput, "key" | "code">): string {
  const { key } = e;
  if (key.length !== 1) return key;
  if (/^[a-z]$/i.test(key)) return key.toLowerCase();
  if (key.charCodeAt(0) > 0x7f && e.code && /^Key[A-Z]$/.test(e.code)) return e.code.slice(3).toLowerCase();
  return key;
}

function modifiersMatch(e: KeyInput, combo: Combo, mac: boolean): boolean {
  if (e.altKey) return false;
  const mod = !!combo.mod;
  // macOS 上 Ctrl+K 在输入框里是删到行尾，Windows 上 Win+K 是系统的：都不截走
  return mac ? e.metaKey === mod && !e.ctrlKey : e.ctrlKey === mod && !e.metaKey;
}

/**
 * 找出这次按键对应的快捷键。给了 `area` 时跳过不在这个区域生效的按键组合，
 * 同一组按键在不同区域含义不同（方向键、Delete）时据此挑对。
 */
export function matchShortcut(e: KeyInput, mac: boolean, area?: Area): ShortcutMatch | null {
  const key = keyName(e);
  const symbol = SYMBOLS.has(key);
  for (const def of SHORTCUTS) {
    for (const combo of def.combos) {
      if (combo.key !== key) continue;
      if (!symbol && e.shiftKey !== !!combo.shift) continue;
      if (!modifiersMatch(e, combo, mac)) continue;
      if (area && combo.areas && !combo.areas.includes(area)) continue;
      return { def, combo };
    }
  }
  return null;
}

/** 这次按键能不能交给分发器处理 */
export function allowShortcut(m: ShortcutMatch, ctx: KeyContext): boolean {
  if (ctx.composing || ctx.overlay) return false;
  if (ctx.typing && !m.def.typing) return false;
  if (ctx.repeat && !m.def.repeat) return false;
  if (m.combo.areas && !m.combo.areas.includes(ctx.area)) return false;
  return m.def.dispatch;
}

/** 不算打字的 input 类型 */
const NOT_TYPING = new Set(["checkbox", "radio", "button", "submit", "reset", "range", "color", "file", "image", "hidden"]);

/** 焦点所在的元素能不能打字：文本框、多行文本、下拉框、可编辑区域都算 */
export function isTypingTarget(tag: string, type: string, editable: boolean): boolean {
  if (editable) return true;
  const name = tag.toLowerCase();
  if (name === "textarea" || name === "select") return true;
  if (name === "input") return !NOT_TYPING.has(type.toLowerCase());
  return false;
}

const MAC_KEYS: Record<string, string> = { Enter: "↩", Backspace: "⌫", Delete: "⌦" };
const SHARED_KEYS: Record<string, string> = { Escape: "Esc", ArrowUp: "↑", ArrowDown: "↓", ContextMenu: "菜单键" };

/** 按平台显示的一串按键，例如 ["⌘","K"] 或 ["Ctrl","K"] */
export function formatCombo(combo: Combo, mac: boolean): string[] {
  const key = (mac ? MAC_KEYS[combo.key] : undefined) ?? SHARED_KEYS[combo.key] ?? (combo.key.length === 1 ? combo.key.toUpperCase() : combo.key);
  const parts: string[] = [];
  // macOS 的习惯是 ⇧ 在 ⌘ 前面
  if (mac) {
    if (combo.shift) parts.push("⇧");
    if (combo.mod) parts.push("⌘");
  } else {
    if (combo.mod) parts.push("Ctrl");
    if (combo.shift) parts.push("Shift");
  }
  parts.push(key);
  return parts;
}

/** 一段文字，例如 "⌘K" 或 "Ctrl+K"，用于提示和文案插值 */
export function comboText(combo: Combo, mac: boolean): string {
  return formatCombo(combo, mac).join(mac ? "" : "+");
}

/** aria-keyshortcuts 的写法，例如 "Meta+K" 或 "Control+K"；多组按键之间用空格隔开 */
export function ariaShortcut(def: ShortcutDef, mac: boolean): string {
  return def.combos.map((combo) => {
    const parts: string[] = [];
    if (combo.mod) parts.push(mac ? "Meta" : "Control");
    if (combo.shift) parts.push("Shift");
    parts.push(combo.key.length === 1 ? combo.key.toUpperCase() : combo.key);
    return parts.join("+");
  }).join(" ");
}
