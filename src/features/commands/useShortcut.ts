// 快捷键分发器：组件用 useShortcut 往一张表里登记处理函数，窗口上只挂一个 keydown 监听。
// 同一个快捷键有好几个处理者时，后登记的优先；命令面板用 triggerShortcut 直接调用。
// 以「HTML 排版」显示的正文在框架里，那里的按键到不了窗口：正文自己监听，交给 dispatchShortcut 并说明区域是阅读窗格。

import { useEffect, useRef } from "react";
import { isMac } from "@/lib/platform";
import { useUi } from "@/stores/ui";
import { allowShortcut, isTypingTarget, matchShortcut, type Area, type KeyContext, type ShortcutId } from "./shortcuts";

/** 处理函数收到触发它的按键事件，从命令面板调用时是 null。返回 false 表示没处理，按键照常交给浏览器 */
export type ShortcutHandler = (event: KeyboardEvent | null) => void | false;
type Slot = { current: ShortcutHandler };

const registry = new Map<ShortcutId, Slot[]>();
let listening = false;

function top(id: ShortcutId): Slot | undefined {
  const stack = registry.get(id);
  return stack?.[stack.length - 1];
}

/** 判断焦点在哪个区域：页面本身、邮件列表、各栏（AppShell 上的 data-shortcut-area），其他都算 other */
function areaOf(target: Element | null): Area {
  if (!target || target === document.body || target === document.documentElement) return "none";
  const holder = target.closest("[data-mail-list],[data-shortcut-area]");
  if (!holder) return "other";
  if (holder.hasAttribute("data-mail-list")) return "mailList";
  return holder.getAttribute("data-shortcut-area") as Area;
}

/**
 * 按需加载的窗口（命令面板、快捷键说明、邮局服务器管理、本地 API、转发规则、别名簿、备份与恢复、按清单选中账号、取码表）已经打开、界面可能还在加载。
 * 分块还没到时 React 还会把显示推迟三百毫秒左右，这段时间按的键也是给它们的，不能落到邮件列表上
 */
function lazyWindowOpen(): boolean {
  const ui = useUi.getState();
  return ui.paletteOpen || ui.shortcutHelpOpen || ui.serverManagerOpen || ui.localApiOpen || ui.forwardOpen || ui.aliasBook !== null
    || ui.backupOpen || ui.selectByListOpen || ui.codeTable !== null;
}

/**
 * 这次按键的情形。给了 `area` 时直接用它，而且不算打字：正文框架里的元素属于另一个页面环境，
 * instanceof Element 判断恒为假；正文的白名单里也没有能打字的元素。对话框和菜单照旧看主页面
 */
function contextOf(event: KeyboardEvent, area?: Area): KeyContext {
  const target = !area && event.target instanceof Element ? event.target : null;
  return {
    composing: event.isComposing || event.keyCode === 229,
    // 有对话框、确认框或菜单开着时一概不管：按键是给它们的
    overlay: lazyWindowOpen() || !!document.querySelector("[role=dialog],[role=alertdialog],[role=menu]"),
    typing: !!target && isTypingTarget(target.tagName, target instanceof HTMLInputElement ? target.type : "", target instanceof HTMLElement && target.isContentEditable),
    area: area ?? areaOf(target),
    repeat: event.repeat,
  };
}

/**
 * 把一次按键交给登记的处理函数。窗口上的监听和 HTML 正文框架里的监听都走这里；
 * 正文里的按键给出 `area`（阅读窗格），因为框架里的焦点从主页面看不出在哪个区域
 */
export function dispatchShortcut(event: KeyboardEvent, area?: Area): void {
  // 已经被处理过的按键不再管。React 根节点上的处理先于这里执行，账号列表处理过的方向键、Delete 都在这里跳过
  if (event.defaultPrevented) return;
  const ctx = contextOf(event, area);
  const match = matchShortcut(event, isMac, ctx.area);
  if (!match) return;
  // 面板还在加载时再按 ⌘K：把它关掉，和面板出来以后再按一次一样（面板出来以后由它自己处理，到不了这里）
  if (match.def.id === "palette" && !ctx.composing && useUi.getState().paletteOpen) {
    event.preventDefault();
    useUi.getState().closePalette();
    return;
  }
  if (!allowShortcut(match, ctx)) return;
  const slot = top(match.def.id);
  if (!slot) return;
  if (slot.current(event) !== false) event.preventDefault();
}

/** 登记一个快捷键的处理函数。handler 每次渲染都可以换，不会重新登记 */
export function useShortcut(id: ShortcutId, handler: ShortcutHandler, enabled = true) {
  const ref = useRef(handler);
  useEffect(() => { ref.current = handler; });
  useEffect(() => {
    if (!enabled) return;
    const slot: Slot = { current: (event) => ref.current(event) };
    const stack = registry.get(id) ?? [];
    stack.push(slot);
    registry.set(id, stack);
    if (!listening) {
      listening = true;
      window.addEventListener("keydown", (event) => dispatchShortcut(event));
    }
    return () => {
      const current = registry.get(id);
      if (!current) return;
      const at = current.lastIndexOf(slot);
      if (at >= 0) current.splice(at, 1);
      if (!current.length) registry.delete(id);
    };
  }, [id, enabled]);
}

/** 从命令面板执行一个快捷键对应的动作。没有处理者，或处理者说没处理时返回 false */
export function triggerShortcut(id: ShortcutId): boolean {
  const slot = top(id);
  return !!slot && slot.current(null) !== false;
}
