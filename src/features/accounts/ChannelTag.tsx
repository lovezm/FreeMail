import { useTranslation } from "react-i18next";
import type { AccountDto } from "@/ipc";
import { serverFamily } from "@/lib/account";
import { cn } from "@/lib/utils";

const BASE =
  "inline-flex h-4 shrink-0 items-center rounded-[4px] px-1 font-mono text-[10px] leading-none font-medium tracking-wide uppercase";

/**
 * 通道标记。微软账号显示实际通道（IMAP / Graph，实心底）；
 * 自定义服务器显示服务器类型（QQ、163、Gmail……认不出来的显示“自定义”，描边样式）。
 */
export function ChannelTag({ account, className }: { account: AccountDto; className?: string }) {
  const { t } = useTranslation();

  if (account.provider === "imap") {
    return (
      <span className={cn(BASE, "border border-foreground/15 text-muted-foreground", className)}>
        {serverFamily(account.imapHost) ?? t("channel.custom")}
      </span>
    );
  }
  if (account.channel === "graph") {
    return <span className={cn(BASE, "bg-primary/12 text-primary", className)}>Graph</span>;
  }
  if (account.channel === "imap") {
    return <span className={cn(BASE, "bg-foreground/[0.07] text-muted-foreground", className)}>IMAP</span>;
  }
  return null;
}
