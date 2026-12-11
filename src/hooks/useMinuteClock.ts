// 整个界面共用的分钟时钟：换了一分钟才通知，订阅的组件按自己选出的值决定要不要重绘。
// 只在有组件订阅时才开定时器、听窗口事件。睡眠唤醒没有标准事件：锁屏再解锁时窗口会被遮住又露出来，
// WKWebView 和 WebView2 会发 visibilitychange；窗口拿到焦点时发 focus；最坏情况等下一次 30 秒检查。
import { useSyncExternalStore } from "react";

/** 多久看一次钟 */
const CHECK_MS = 30_000;
/** 记下的真实时间，不取整。只用 Date.now() 读时间：浏览器验收靠替换它来拨钟 */
let now = Date.now();
const listeners = new Set<() => void>();
let timer: ReturnType<typeof setInterval> | null = null;
const minuteOf = (ms: number) => Math.floor(ms / 60_000);

/** 换了一分钟才记下并通知；用 !== 比较，本机时钟往回调也会校准 */
function sync() {
  const next = Date.now();
  if (minuteOf(next) === minuteOf(now)) return;
  now = next;
  for (const listener of [...listeners]) listener();
}

function onVisible() {
  if (document.visibilityState === "visible") sync();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  if (listeners.size === 1) {
    timer = setInterval(sync, CHECK_MS);
    document.addEventListener("visibilitychange", onVisible);
    window.addEventListener("focus", sync);
    // 没人订阅的这段时间里钟没走：先校准一次
    sync();
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size) return;
    if (timer !== null) clearInterval(timer);
    timer = null;
    document.removeEventListener("visibilitychange", onVisible);
    window.removeEventListener("focus", sync);
  };
}

/** 按选出的值订阅：只有选出的值变了才重绘。只能选字符串、数字这类简单值，选数组或对象会每次都算变 */
export function useClockValue<T extends string | number | boolean | null>(select: (now: number) => T): T {
  return useSyncExternalStore(subscribe, () => select(now));
}
