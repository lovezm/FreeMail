import { useState } from "react";

/**
 * 对话框关掉以后把焦点还给打开前的位置，返回值交给 DialogContent 的 onCloseAutoFocus。
 * 在 open 变成真的那一次渲染里记下当时的焦点，这时对话框还没把焦点挪进去。命令面板和「更多」菜单
 * 都是先把焦点还回去再打开窗口，所以从它们打开时，记下的就是打开它们之前的位置。
 * 记下的元素已经不在页面上、拿不到焦点，或者本来就是页面本身（body）时，交给 fallback，通常是界面上对应的那个按钮。
 * 只在打开时才挂载的对话框传 open = true 即可。
 */
export function useReturnFocus(open: boolean, fallback?: () => void) {
  const [state, setState] = useState(() => ({ open, opener: open ? document.activeElement : null }));
  if (state.open !== open) setState({ open, opener: open ? document.activeElement : state.opener });
  return (event: Event) => {
    event.preventDefault();
    const { opener } = state;
    if (opener instanceof HTMLElement && opener !== document.body && opener.isConnected) {
      opener.focus({ preventScroll: true });
      if (document.activeElement === opener) return;
    }
    fallback?.();
  };
}
