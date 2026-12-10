import { cn } from "@/lib/utils";
import { isMac } from "@/lib/platform";
import { formatCombo, type Combo } from "./shortcuts";

/**
 * 按平台显示一组按键，例如 ⌘ K 或 Ctrl K。只给眼睛看：读屏读的是外层元素上的 aria-keyshortcuts。
 */
export function Keys({ combo, className }: { combo: Combo; className?: string }) {
  return <span data-keys aria-hidden className={cn("inline-flex shrink-0 items-center gap-0.5", className)}>
    {formatCombo(combo, isMac).map((key, index) => <kbd key={index}
      className="inline-flex h-[18px] min-w-[18px] items-center justify-center rounded border border-border bg-muted/60 px-1 font-sans text-[10.5px] leading-none font-medium text-muted-foreground">{key}</kbd>)}
  </span>;
}
