import type { ReactNode } from "react";
import { cn } from "@/lib/utils";

/** 标签页的主体区域：占满剩余高度，内容过长时自己滚动。 */
export function TabBody({ children, className }: { children: ReactNode; className?: string }) {
  return <div className={cn("scroll-thin min-h-0 flex-1 overflow-y-auto px-5 py-4", className)}>{children}</div>;
}

/** 标签页的底栏：左边一句说明，右边是操作按钮。 */
export function TabFooter({ note, children }: { note?: ReactNode; children?: ReactNode }) {
  return (
    <div className="flex min-h-[52px] shrink-0 items-center gap-4 border-t bg-muted/40 px-5 py-2.5">
      <div className="flex min-w-0 flex-1 items-center gap-1.5 text-[12px] leading-snug text-muted-foreground [&_svg]:size-3.5 [&_svg]:shrink-0">
        {note}
      </div>
      {children && <div className="flex shrink-0 items-center gap-2">{children}</div>}
    </div>
  );
}

/** 就地显示的提示块：错误、警告或普通说明。 */
export function Callout({
  tone,
  icon,
  children,
  className,
}: {
  tone: "danger" | "warn" | "info";
  icon?: ReactNode;
  children: ReactNode;
  className?: string;
}) {
  return (
    <div
      role={tone === "danger" ? "alert" : undefined}
      className={cn(
        "flex animate-rise items-start gap-2 rounded-lg border px-2.5 py-2 text-[12px] leading-relaxed [&_svg]:mt-[3px] [&_svg]:size-3.5 [&_svg]:shrink-0",
        tone === "danger" && "border-danger/25 bg-danger/[0.07] text-danger",
        tone === "warn" && "border-warn/35 bg-warn/10 text-foreground [&_svg]:text-warn",
        tone === "info" && "border-primary/20 bg-primary/[0.06] text-foreground [&_svg]:text-primary",
        className,
      )}
    >
      {icon}
      <div className="min-w-0 flex-1 select-text">{children}</div>
    </div>
  );
}
