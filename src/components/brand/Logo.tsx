import { cn } from "@/lib/utils";

const brand = `${import.meta.env.BASE_URL}brand/`;

/** 完整字标，按系统主题选用墨蓝或纸白版本。 */
export function Logo({ className }: { className?: string }) {
  return (
    <picture className={cn("block w-[82px] shrink-0", className)}>
      <source media="(prefers-color-scheme: dark)" srcSet={`${brand}freemail-logo-dark.svg`} />
      <img src={`${brand}freemail-logo.svg`} alt="FreeMail" className="block h-auto w-full" draggable={false} />
    </picture>
  );
}
