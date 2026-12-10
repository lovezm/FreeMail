// 命令面板：⌘K（其他平台 Ctrl+K）打开。这里常驻挂载，只登记快捷键；面板本身单独分块，启动后空闲时提前加载。

import { Suspense, useEffect } from "react";
import { preloadable, whenIdle } from "@/lib/preload";
import { useUi } from "@/stores/ui";
import { useShortcut } from "./useShortcut";

const palette = preloadable(() => import("./PaletteDialog"));

export function CommandPalette() {
  const open = useUi((s) => s.paletteOpen);
  useShortcut("palette", () => useUi.getState().openPalette());
  // 空闲时先加载好：第一次按 ⌘K 面板也马上出来，紧接着打的字能进输入框。加载失败不要紧，打开时会再试
  useEffect(() => whenIdle(() => { palette.preload().catch(() => {}); }), []);
  if (!open) return null;
  const Palette = palette.component();
  return <Suspense fallback={null}><Palette /></Suspense>;
}
