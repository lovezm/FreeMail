import type { StatusKind } from "@/lib/account";
import { cn } from "@/lib/utils";

/**
 * 状态灯。除了颜色，五种状态的形状也各不相同，方便在几百行里快速扫视，
 * 也照顾到不易分辨红绿的用户：
 * 可用＝实心圆，需重新授权＝粗空心环，出错＝菱形，未探测＝细空心环，探测中＝转圈。
 */
export function StatusDot({ kind, className }: { kind: StatusKind; className?: string }) {
  return (
    <span className={cn("grid size-3 shrink-0 place-items-center", className)} aria-hidden="true">
      {kind === "ok" && <span className="size-[7px] rounded-full bg-ok" />}
      {kind === "auth" && <span className="size-2 rounded-full border-2 border-warn" />}
      {kind === "error" && <span className="size-[7px] rotate-45 rounded-[1.5px] bg-danger" />}
      {kind === "new" && <span className="size-2 rounded-full border-[1.5px] border-idle" />}
      {kind === "probing" && (
        <span className="size-2.5 animate-spin rounded-full border-[1.5px] border-primary/25 border-t-primary" />
      )}
    </span>
  );
}
