import { cn } from "@/lib/utils";

/** 品牌标记：墨水蓝信封，左下角一小段航空信封的红白斜纹。 */
export function LogoMark({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 24 24" className={cn("size-5 shrink-0", className)} aria-hidden="true">
      <rect x="1.5" y="4" width="21" height="16" rx="3.5" fill="var(--primary)" />
      <path
        d="M5 8.4l7 5.1 7-5.1"
        fill="none"
        stroke="var(--primary-foreground)"
        strokeWidth="1.7"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      <path d="M5.2 15.6h2.4l-1.3 2H3.9z" fill="var(--airmail-red)" />
      <path d="M9 15.6h2.4l-1.3 2H7.7z" fill="var(--primary-foreground)" opacity="0.85" />
    </svg>
  );
}

export function Wordmark({ className }: { className?: string }) {
  return (
    <span className={cn("text-[13px] font-semibold tracking-[-0.01em]", className)}>
      Free<span className="text-primary">Mail</span>
    </span>
  );
}
