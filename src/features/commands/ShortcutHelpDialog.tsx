// 键盘快捷键说明：按 ? 打开。这里常驻挂载，只登记快捷键；窗口本身单独分块，启动后空闲时提前加载。

import { Suspense, useEffect } from "react";
import { preloadable, whenIdle } from "@/lib/preload";
import { useUi } from "@/stores/ui";
import { useShortcut } from "./useShortcut";

const panel = preloadable(() => import("./ShortcutHelpPanel"));

export function ShortcutHelpDialog() {
  const open = useUi((s) => s.shortcutHelpOpen);
  useShortcut("help", () => useUi.getState().openShortcutHelp());
  useEffect(() => whenIdle(() => { panel.preload().catch(() => {}); }), []);
  if (!open) return null;
  const Panel = panel.component();
  return <Suspense fallback={null}><Panel /></Suspense>;
}
