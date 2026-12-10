import { lazy, type ComponentType } from "react";

/**
 * 按需加载、也可以提前加载的组件。React.lazy 第一次渲染总要先挂起，React 还会把挂起之后的显示推迟三百毫秒左右，
 * 这段时间里按的键就丢了。提前加载好以后直接渲染加载好的组件，打开时不用等。
 * 只在要渲染时调用 component()；一旦用过 React.lazy 的版本就一直用它（它加载好以后同样是直接渲染），
 * 免得窗口开着的时候换了组件、整个重新挂载。
 */
export function preloadable<P extends object>(load: () => Promise<{ default: ComponentType<P> }>) {
  let loaded: ComponentType<P> | null = null;
  let pending: Promise<{ default: ComponentType<P> }> | null = null;
  let usedLazy = false;
  const preload = () => {
    pending ??= load().then(
      (module) => { loaded = module.default; return module; },
      (error: unknown) => { pending = null; throw error; },
    );
    return pending;
  };
  const Lazy = lazy(preload);
  return {
    preload,
    component(): ComponentType<P> {
      if (loaded && !usedLazy) return loaded;
      usedLazy = true;
      return Lazy;
    },
  };
}

/** 空闲时做一件事；WebKit 没有 requestIdleCallback，退回到过一会儿再做。返回取消函数，给 useEffect 用 */
export function whenIdle(task: () => void): () => void {
  if (typeof window.requestIdleCallback === "function") {
    const id = window.requestIdleCallback(task, { timeout: 5000 });
    return () => window.cancelIdleCallback(id);
  }
  const id = window.setTimeout(task, 1500);
  return () => window.clearTimeout(id);
}
