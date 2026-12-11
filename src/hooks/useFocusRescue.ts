import { useLayoutEffect, type RefObject } from "react";

/**
 * 这块界面从页面上拿掉、而焦点还在里面时（比如用键盘点了「重新检测通道」，检测期间横幅和按钮收起），
 * 等这次更新做完把焦点交给 `next` 给出的位置，不让它掉到页面最外层。
 * 卸载时的清理在节点移出页面之前执行，这时还看得出焦点在不在里面；更新做完以后焦点已经被别处接走（比如打开了窗口）就不动。
 * `next` 要是稳定的函数（模块里定义的），不然每次渲染都会重新挂一遍。
 */
export function useFocusRescue(ref: RefObject<HTMLElement | null>, next: () => HTMLElement | null) {
  useLayoutEffect(() => {
    const node = ref.current;
    return () => {
      if (!node?.contains(document.activeElement)) return;
      queueMicrotask(() => {
        const active = document.activeElement;
        if (active && active !== document.body) return;
        next()?.focus({ preventScroll: true });
      });
    };
  }, [ref, next]);
}
