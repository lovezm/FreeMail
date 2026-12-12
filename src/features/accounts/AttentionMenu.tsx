import { useId } from "react";
import { ListFilter } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { ATTENTION_KINDS, TOKEN_STALE_DAYS, type AttentionCounts, type AttentionKind } from "@/lib/account";
import { cn } from "@/lib/utils";

interface AttentionMenuProps {
  selected: readonly AttentionKind[];
  counts: AttentionCounts;
  onToggle(kind: AttentionKind): void;
  onClear(): void;
}

/**
 * 搜索框右边的「留意」：只看最近一次收取失败、微软令牌久未刷新、微软令牌在本机没有刷新记录的邮箱。
 * 按钮一直在（和搜索框同一行，时隐时现会让输入框宽度跳动），没有命中时图标变淡、不带角标。
 * 菜单里可以连着勾几项，菜单不关；勾了几项时符合任意一项就列出。
 */
export function AttentionMenu({ selected, counts, onToggle, onClear }: AttentionMenuProps) {
  const { t } = useTranslation();
  const active = selected.length > 0;
  const label = t(active ? "accounts.attention.triggerActive" : "accounts.attention.trigger", { count: counts.any });
  const badge = counts.any > 99 ? "99+" : String(counts.any);
  // 菜单底下的说明不是菜单项，方向键停不到它上面：挂到菜单的描述上，读屏打开菜单时就会读到
  const hintId = useId();

  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <button
          type="button"
          data-attention-trigger
          data-active={active || undefined}
          aria-label={label}
          title={label}
          className={cn(
            "relative grid size-[30px] shrink-0 place-items-center rounded-md border transition-colors outline-none focus-visible:ring-3 focus-visible:ring-ring/30",
            active
              ? "border-primary/30 bg-primary/[0.12] text-primary"
              : "border-sidebar-border bg-background/70 hover:bg-sidebar-accent hover:text-foreground",
            !active && (counts.any > 0 ? "text-muted-foreground" : "text-faint/70"),
          )}
        >
          <ListFilter className="size-3.5" />
          {counts.any > 0 && (
            <span
              data-attention-count
              aria-hidden
              className="absolute -top-1.5 -right-1.5 grid h-4 min-w-4 place-items-center rounded-full bg-warn px-1 font-mono text-[10px] leading-none font-semibold text-neutral-900 tabular-nums"
            >
              {badge}
            </span>
          )}
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="w-72" aria-label={t("accounts.attention.label")} aria-describedby={hintId}>
        <DropdownMenuLabel>{t("accounts.attention.title")}</DropdownMenuLabel>
        {ATTENTION_KINDS.map((kind) => {
          const checked = selected.includes(kind);
          return (
            <DropdownMenuCheckboxItem
              key={kind}
              data-attention-item={kind}
              checked={checked}
              disabled={counts[kind] === 0 && !checked}
              // 不关菜单，能连着勾几项
              onSelect={(event) => event.preventDefault()}
              onCheckedChange={() => onToggle(kind)}
              className="text-[13px]"
            >
              {t(`accounts.attention.${kind}`, { count: counts[kind], days: TOKEN_STALE_DAYS })}
            </DropdownMenuCheckboxItem>
          );
        })}
        <DropdownMenuSeparator />
        <p id={hintId} className="px-1.5 py-1 text-[11px] leading-snug text-muted-foreground">{t("accounts.attention.hint")}</p>
        {active && (
          <>
            <DropdownMenuSeparator />
            <DropdownMenuItem data-attention-clear onSelect={onClear} className="text-[13px]">
              {t("accounts.attention.clear")}
            </DropdownMenuItem>
          </>
        )}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
