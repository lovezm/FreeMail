import type { ReactNode } from "react";
import { cn } from "@/lib/utils";

interface EmptyStateProps {
  /** 图标格子里的内容 */
  icon: ReactNode;
  /** 图标格子的色调 */
  tone?: "neutral" | "ok" | "warn" | "danger" | "primary";
  title: ReactNode;
  description?: ReactNode;
  /** 按钮等操作 */
  actions?: ReactNode;
  /** 说明下方的补充内容，例如账号信息 */
  children?: ReactNode;
  className?: string;
}

const TONES: Record<NonNullable<EmptyStateProps["tone"]>, string> = {
  neutral: "border-foreground/15 text-muted-foreground",
  ok: "border-ok/40 text-ok",
  warn: "border-warn/50 text-warn",
  danger: "border-danger/40 text-danger",
  primary: "border-primary/40 text-primary",
};

/** 中栏通用的空状态版式：虚线图标格、标题、说明、操作。内容自上而下依次浮现。 */
export function EmptyState({ icon, tone = "neutral", title, description, actions, children, className }: EmptyStateProps) {
  return (
    <div className={cn("flex h-full flex-col items-center justify-center px-7 pb-10 text-center", className)}>
      <div
        className={cn(
          "grid size-11 animate-rise place-items-center rounded-xl border border-dashed bg-background [&_svg]:size-5",
          TONES[tone],
        )}
      >
        {icon}
      </div>
      <h2 className="mt-4 animate-rise text-[14px] font-semibold [animation-delay:50ms]">{title}</h2>
      {description && (
        <p className="mt-1.5 max-w-[272px] animate-rise text-[12.5px] leading-relaxed text-balance text-muted-foreground [animation-delay:90ms]">
          {description}
        </p>
      )}
      {actions && (
        <div className="mt-4 flex animate-rise flex-wrap items-center justify-center gap-2 [animation-delay:130ms]">
          {actions}
        </div>
      )}
      {children && <div className="mt-6 w-full max-w-[272px] animate-rise [animation-delay:170ms]">{children}</div>}
    </div>
  );
}
