// 全局错误记录，外加拖放的兜底。src/main.tsx 第一个 import 的就是这个模块：ES 模块的 import 先于正文执行，
// 写在 main.tsx 正文里的话，App 那一整串模块（包括 src/ipc 的顶层 await）早就跑完了，监听注册得太晚。
//
// · 监听 window 的 error 和 unhandledrejection，只在内存里留最近 20 条，记录前先打码；「复制错误详情」带上它们。
//   不调用 preventDefault，控制台照常输出；也不弹提示条，免得被 void 掉的请求失败变成新的打扰。不落盘、不上报。
// · 错误边界接住的渲染错误不触发 window 的 error 事件，由边界自己调 recordError 记一条。
// · 模块加载阶段就失败的白屏不归这里管，留给「启动失败」那一项。
//
// 记录和「监听已注册」的标记放在全局对象上：开发时热更新不会重复注册监听；验收脚本 import 到另一份模块实例时，
// 读到的也是同一份记录。

import { logText, RECENT_LIMIT, type ErrorSource, type LoggedError } from "./diagnostics";

interface ErrorStore {
  entries: LoggedError[];
  seq: number;
  installed: boolean;
}

const shared = globalThis as { __freemailErrors?: ErrorStore };
const store: ErrorStore = shared.__freemailErrors ??= { entries: [], seq: 0, installed: false };

/** 程序页面的地址前缀。不用 location.origin：macOS 和 Linux 上是 tauri://localhost，这种协议的 origin 可能是 "null" */
export const appOrigin = location.protocol + "//" + location.host;

/**
 * 记一条错误，返回它的编号。和最后一条的来源、区域、文字都相同时只把次数加一（编号不变），免得同一个错刷满 20 条。
 * 绝不往外抛；出了意外返回 -1。
 */
export function recordError(source: ErrorSource, value: unknown, area?: string): number {
  try {
    const text = logText(value, appOrigin);
    const now = Date.now();
    const last = store.entries[store.entries.length - 1];
    if (last && last.source === source && last.area === area && last.text === text) {
      last.repeat += 1;
      last.at = now;
      return last.id;
    }
    const entry: LoggedError = { id: ++store.seq, at: now, source, area, text, repeat: 1 };
    store.entries.push(entry);
    if (store.entries.length > RECENT_LIMIT) store.entries.splice(0, store.entries.length - RECENT_LIMIT);
    return entry.id;
  } catch {
    return -1;
  }
}

/** 最近的错误，从旧到新 */
export function recentErrors(): readonly LoggedError[] {
  return store.entries.slice();
}

// 下面两个判断照 src/features/add-account/ImportFileDrop.tsx 的写法，规则要和它保持一致
const hasFiles = (event: DragEvent) => Array.from(event.dataTransfer?.types ?? []).includes("Files");

function editable(target: EventTarget | null): boolean {
  return target instanceof HTMLElement && (target.isContentEditable || target.closest("input, textarea, [contenteditable]") !== null);
}

/**
 * 拖放兜底：带文件的，或者带链接、又不落在输入框或可编辑区上的拖放，没被别处拦下时阻止默认行为，
 * 不然网页视图会被导航到那个文件或链接（桌面程序关掉了 Tauri 自带的拖放）。
 * 平时 ImportFileDrop 挂在 window 的捕获阶段，带文件的事件它都先拦下了；落在按清单选中窗口上的由那个窗口自己拦。
 * 所以这里在冒泡阶段只看 defaultPrevented，现有行为不变；只有 ImportFileDrop 跟着最外层出错被卸掉以后才起作用。
 */
function blockStrayDrop(event: DragEvent) {
  if (event.defaultPrevented) return;
  const link = Array.from(event.dataTransfer?.types ?? []).includes("text/uri-list") && !editable(event.target);
  if (!hasFiles(event) && !link) return;
  event.preventDefault();
  if (event.type === "dragover" && event.dataTransfer) event.dataTransfer.dropEffect = "none";
}

if (!store.installed) {
  store.installed = true;
  window.addEventListener("error", (event) => { recordError("error", event.error ?? event.message); });
  window.addEventListener("unhandledrejection", (event) => { recordError("rejection", event.reason); });
  window.addEventListener("dragover", blockStrayDrop);
  window.addEventListener("drop", blockStrayDrop);
}
