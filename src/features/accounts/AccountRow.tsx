import { memo, type MouseEvent } from "react";
import { Clock, ClockAlert, Network, TicketCheck, TriangleAlert } from "lucide-react";
import { Tooltip as TooltipPrimitive } from "radix-ui";
import { useTranslation } from "react-i18next";
import type { AccountDto } from "@/ipc";
import { autoSlowed, formatUnread, receiveBadge, receiveFailed, splitEmail, statusOf, TOKEN_STALE_DAYS, tokenAgeDays, type SearchReason, type StatusKind } from "@/lib/account";
import { cn } from "@/lib/utils";
import { useAttentionNow } from "./attentionNow";
import { ChannelTag } from "./ChannelTag";
import { routeNote } from "@/features/proxy/proxy";
import { describeRoute, stampText } from "./describe";
import { searchHitText, SearchHitTag } from "./SearchHitTag";
import { StatusDot } from "./StatusDot";

/** 每一行占用的高度（像素），虚拟滚动按这个值排布 */
export const ACCOUNT_ROW_HEIGHT = 30;
export const accountRowHeight = (account: AccountDto) => account.note ? 44 : ACCOUNT_ROW_HEIGHT;

interface AccountRowProps {
  account: AccountDto;
  selected: boolean;
  /** 这一行在列表里的纵向偏移（像素），由虚拟滚动给出 */
  start: number;
  onClick(event: MouseEvent, account: AccountDto): void;
  onEdit(id: number): void;
  onContextMenu(account: AccountDto): void;
  /** 侧栏搜索靠别名、加号地址或整域登记找到它时的原因；地址、备注、服务器直接对上时没有 */
  hit?: SearchReason | null;
}

export const AccountRow = memo(function AccountRow({
  account,
  selected,
  start,
  onClick,
  onEdit,
  onContextMenu,
  hit = null,
}: AccountRowProps) {
  const { t } = useTranslation();
  const kind = statusOf(account);
  const [local, domain] = splitEmail(account.email);
  const dimmed = kind === "new" || kind === "probing";
  const used = account.usedAt !== null;

  return (
    <div
      className="absolute inset-x-0 top-0 py-px"
      style={{ height: accountRowHeight(account), transform: `translateY(${start}px)` }}
    >
      <TooltipPrimitive.Root>
        <TooltipPrimitive.Trigger asChild>
          <div
            role="option"
            aria-selected={selected}
            data-selected={selected}
            data-account-id={account.id}
            onClick={(event) => onClick(event, account)}
            onDoubleClick={(event) => {
              if (event.button === 0 && !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey) {
                onEdit(account.id);
              }
            }}
            onContextMenu={() => onContextMenu(account)}
            className={cn(
              "flex h-full items-center gap-2 rounded-md px-2 transition-colors duration-100",
              "hover:bg-sidebar-accent",
              "data-[selected=true]:bg-primary/[0.11] dark:data-[selected=true]:bg-primary/[0.17]",
            )}
          >
            <StatusDot kind={kind} />
            <span className="min-w-0 flex-1">
              {account.note && <span className="block truncate text-[12.5px] leading-4 font-medium">{account.note}</span>}
              {/* 已用的划掉地址；和待检测的变淡区分开，两者可以叠加 */}
              <span className={cn("block truncate font-mono tracking-[-0.01em]", account.note ? "text-[10.5px] leading-4 text-muted-foreground" : "text-[12px]",
                used && "line-through decoration-foreground/40")}>
                <span className={dimmed ? "opacity-70" : undefined}>{local}</span>
                {domain && <span className={account.note ? undefined : "text-faint"}>@{domain}</span>}
              </span>
            </span>
            {/* 凭据失效的换成放慢的样子；两种都带 data-auto-receive，验收脚本按它数开着的邮箱 */}
            {account.autoReceive && (autoSlowed(account)
              ? <ClockAlert data-auto-receive data-auto-slowed role="img" aria-label={t("mail.auto.slowedBadge")} className="size-3 shrink-0 text-warn" />
              : <Clock data-auto-receive aria-label={t("mail.auto.badge")} className="size-3 shrink-0 text-primary/70" />)}
            {account.proxy.mode !== "inherit" && (
              <Network data-proxy-mode={account.proxy.mode} aria-label={routeNote(t, account.proxy) ?? undefined} className="size-3 shrink-0 text-primary/70" />
            )}
            {account.fresh > 0 && (
              <span data-fresh className="shrink-0 font-mono text-[11px] font-medium text-primary tabular-nums"
                title={t("accounts.freshTitle", { fresh: account.fresh, unread: account.unread })}>
                {formatUnread(account.fresh)}
              </span>
            )}
            {/* 最近一次收取失败、原因又不是状态灯已经说明的那个：旁边加个小标记 */}
            {receiveBadge(account) && (
              <TriangleAlert data-receive-failed role="img" aria-label={t("accounts.receiveFailed.badge")} className="size-3 shrink-0 text-warn" />
            )}
            {used && <TicketCheck data-used role="img" aria-label={t("accounts.used.badge")} className="size-3 shrink-0 text-muted-foreground" />}
            {hit && <SearchHitTag reason={hit} />}
            <ChannelTag account={account} />
          </div>
        </TooltipPrimitive.Trigger>
        <AccountTooltip account={account} kind={kind} hit={hit} />
      </TooltipPrimitive.Root>
    </div>
  );
});

/**
 * 微软邮箱的令牌在本机上次成功刷新是几天前（按满 24 小时算）；满门槛天数的提醒可以右键验证。只是本机记录，不是到期日。
 * 时刻用侧栏算「留意」的那一个，和计数、筛选对得上
 */
function TokenNote({ refreshedAt }: { refreshedAt: number | null }) {
  const { t } = useTranslation();
  const now = useAttentionNow();
  const days = tokenAgeDays(refreshedAt, now);
  const stale = days !== null && days >= TOKEN_STALE_DAYS;
  return (
    <div data-token-note data-token-stale={stale || undefined} className={cn("mt-1 text-[12px]", stale ? "text-warn" : "text-muted-foreground")}>
      <div>
        {days === null ? t("accounts.token.noRecord") : days === 0 ? t("accounts.token.refreshedToday") : t("accounts.token.refreshedDays", { count: days })}
      </div>
      {stale && <div>{t("accounts.token.staleHint", { days: TOKEN_STALE_DAYS })}</div>}
    </div>
  );
}

/** 悬停提示：完整地址、状态、通道或服务器、上次成功收取和上次检测，出错时附上 lastError 和收取失败的原因；搜索靠别名这类规则找到它时写明原因。 */
function AccountTooltip({ account, kind, hit }: { account: AccountDto; kind: StatusKind; hit: SearchReason | null }) {
  const { t } = useTranslation();
  const errorShown = !!account.lastError && kind !== "ok";
  // 收取失败的原因和上面已经显示的检测错误一样时不重复
  const receiveError = receiveFailed(account) && !(errorShown && account.lastReceiveError === account.lastError) ? account.lastReceiveError : null;
  return (
    <TooltipPrimitive.Portal>
      <TooltipPrimitive.Content
        data-account-tooltip
        side="right"
        align="start"
        sideOffset={12}
        collisionPadding={8}
        className={cn(
          "z-50 w-max max-w-[320px] rounded-lg bg-popover px-3 py-2.5 text-popover-foreground shadow-lg ring-1 ring-foreground/10",
          "data-[state=delayed-open]:animate-in data-[state=delayed-open]:fade-in-0 data-[state=delayed-open]:slide-in-from-left-1",
          "data-[state=closed]:animate-out data-[state=closed]:fade-out-0",
        )}
      >
        {account.note && <div className="mb-1 text-[12.5px] font-medium break-all">{account.note}</div>}
        <div className="font-mono text-[12px] leading-snug break-all">{account.email}</div>
        {account.displayName && (
          <div className="mt-0.5 text-[12px] text-muted-foreground">{account.displayName}</div>
        )}
        {hit && <div data-search-hit-note className="mt-1 text-[12px] break-all text-primary">{searchHitText(t, hit).title}</div>}
        <div className="mt-2 flex items-center gap-1.5 text-[12px]">
          <StatusDot kind={kind} />
          <span className="font-medium">{t(`status.${kind}`)}</span>
        </div>
        <div className="mt-1 text-[12px] text-muted-foreground">{describeRoute(t, account)}</div>
        {account.autoReceive && (
          <div data-auto-note className={cn("mt-1 text-[12px]", autoSlowed(account) ? "text-warn" : "text-muted-foreground")}>
            {t(autoSlowed(account) ? "mail.auto.slowed" : "mail.auto.badge")}
          </div>
        )}
        {account.usedAt !== null && (
          <div data-used-note className="mt-1 text-[12px] text-muted-foreground">{t("accounts.used.tooltip", { time: stampText(t, account.usedAt) })}</div>
        )}
        {routeNote(t, account.proxy) && <div data-proxy-note className="mt-1 text-[12px] text-muted-foreground">{routeNote(t, account.proxy)}</div>}
        <div data-receive-facts className="mt-1 text-[12px] text-muted-foreground">
          <div>{t("list.facts.lastReceiveOkLine", { time: stampText(t, account.lastReceiveOkAt) })}</div>
          <div>{t("list.facts.lastProbeLine", { time: stampText(t, account.lastProbeAt) })}</div>
        </div>
        {account.provider === "microsoft" && <TokenNote refreshedAt={account.tokenRefreshedAt} />}
        <div className="mt-2 border-t pt-1.5 text-[11px] text-muted-foreground">{t("accounts.editHint")}</div>
        {errorShown && (
          <p className="mt-2 border-t pt-2 text-[12px] leading-relaxed text-danger">{account.lastError}</p>
        )}
        {receiveError && (
          <p data-receive-error className="mt-2 border-t pt-2 text-[12px] leading-relaxed text-danger">
            {t("accounts.receiveFailed.line", { error: receiveError })}
          </p>
        )}
      </TooltipPrimitive.Content>
    </TooltipPrimitive.Portal>
  );
}
