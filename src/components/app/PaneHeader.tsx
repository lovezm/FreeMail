import type { ComponentProps } from "react";
import { cn } from "@/lib/utils";

/** 每一栏顶部的条带的统一高度；同时也是可以拖动窗口的区域。 */
export const PANE_HEADER_HEIGHT = 44;

/**
 * 栏顶条带。带 data-tauri-drag-region，按住空白处可以拖动窗口。
 * 注意：Tauri 只认带这个属性的元素本身，所以里面不可点击的文字也要各自加上该属性，
 * 可点击的控件则不要加。
 */
export function PaneHeader({ className, style, ...props }: ComponentProps<"header">) {
  return (
    <header
      data-tauri-drag-region
      className={cn("flex shrink-0 items-center gap-2", className)}
      style={{ height: PANE_HEADER_HEIGHT, ...style }}
      {...props}
    />
  );
}
