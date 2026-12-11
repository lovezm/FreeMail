import { useId, useRef, type RefObject } from "react";
import { useQuery } from "@tanstack/react-query";
import { AtSign, Command, DatabaseBackup, Ellipsis, Keyboard, ListTodo, Network, Plug, Send, Server } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuShortcut, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { Keys } from "@/features/commands/Keys";
import { ariaShortcut, shortcutDef } from "@/features/commands/shortcuts";
import { hasFailure, useForwardRules } from "@/features/forward/forward";
import { LOCAL_API_KEY } from "@/features/local-api/localApi";
import { useAccounts } from "@/hooks/useAccounts";
import { api } from "@/ipc";
import { isMac } from "@/lib/platform";
import { cn } from "@/lib/utils";
import { useUi } from "@/stores/ui";

const PALETTE = shortcutDef("palette");
const HELP = shortcutDef("help");

/**
 * 侧栏顶部的「更多」：按清单选中账号、邮局服务器管理、别名簿、本地 API 服务、转发规则、代理池、备份与恢复，以及命令面板和快捷键说明。
 * 本地 API 的运行记号和转发失败的红点合到按钮上一个圆点里，不打开菜单也看得到；本地 API 没运行的原因写在菜单项下面，
 * 转发那一项下面只提示有规则没发成，具体原因在转发规则窗口里每条规则的结果上。
 */
export function SidebarMoreMenu({ triggerRef }: { triggerRef: RefObject<HTMLButtonElement | null> }) {
  const { t } = useTranslation();
  const ids = useId();
  const localApi = useQuery({ queryKey: LOCAL_API_KEY, queryFn: () => api.localApiState() }).data?.status;
  // 有规则最近一次没发成时标红点
  const forwardFailed = hasFailure(useForwardRules().data);
  const hasAccounts = !!useAccounts().data?.length;
  // 选中的菜单项等菜单把焦点交还给按钮以后再执行：打开的窗口关掉时，焦点就回到这个按钮上
  const pending = useRef<(() => void) | null>(null);
  const later = (action: () => void) => () => { pending.current = action; };

  const apiNote = localApi?.running ? t("accounts.moreStatus.localApiRunning", { address: localApi.address ?? "" })
    : localApi?.error ? t("accounts.moreStatus.localApiFailed", { reason: localApi.error }) : null;
  const apiFailed = !localApi?.running && !!localApi?.error;
  const dot = forwardFailed || apiFailed ? "bg-destructive" : localApi?.running ? "bg-emerald-500" : null;
  const title = [
    t("accounts.more"),
    localApi?.running ? t("localApi.entryRunning", { address: localApi.address ?? "" }) : localApi?.error ? t("localApi.entryFailed", { reason: localApi.error }) : null,
    forwardFailed ? t("forward.entryFailed") : null,
  ].filter(Boolean).join("\n");
  const note = "grid min-w-0 gap-0.5";
  const hint = "text-[11px] leading-snug text-muted-foreground";

  return <DropdownMenu>
    <DropdownMenuTrigger asChild>
      <Button ref={triggerRef} variant="ghost" size="icon-sm" className="relative" aria-label={t("accounts.more")} title={title}
        data-more-entry data-local-api-entry={localApi?.running ? "running" : localApi?.error ? "error" : "stopped"}
        data-forward-entry={forwardFailed ? "error" : "ok"}>
        <Ellipsis />
        {dot && <span aria-hidden data-more-dot className={cn("absolute right-1 top-1 size-1.5 rounded-full", dot)} />}
      </Button>
    </DropdownMenuTrigger>
    <DropdownMenuContent align="end" className="w-64" onCloseAutoFocus={(e) => {
      const action = pending.current;
      if (!action) return;
      e.preventDefault();
      pending.current = null;
      triggerRef.current?.focus();
      action();
    }}>
      <DropdownMenuItem data-more-item="selectByList" disabled={!hasAccounts} onSelect={later(() => useUi.getState().openSelectByList())}>
        <ListTodo />{t("accounts.selectByList.menu")}
      </DropdownMenuItem>
      <DropdownMenuSeparator />
      <DropdownMenuItem data-more-item="servers" onSelect={later(() => useUi.getState().openServerManager())}>
        <Server />{t("serverManager.title")}
      </DropdownMenuItem>
      <DropdownMenuItem data-more-item="aliases" onSelect={later(() => useUi.getState().openAliasBook())}>
        <AtSign />{t("aliases.title")}
      </DropdownMenuItem>
      <DropdownMenuItem data-more-item="localApi" className="items-start" aria-label={t("localApi.title")}
        aria-describedby={apiNote ? `${ids}-api` : undefined} onSelect={later(() => useUi.getState().openLocalApi())}>
        <Plug className="mt-0.5" />
        <span className={note}><span>{t("localApi.title")}</span>
          {apiNote && <span id={`${ids}-api`} className={cn(hint, apiFailed && "text-destructive")}>{apiNote}</span>}</span>
      </DropdownMenuItem>
      <DropdownMenuItem data-more-item="forward" className="items-start" aria-label={t("forward.title")}
        aria-describedby={forwardFailed ? `${ids}-forward` : undefined} onSelect={later(() => useUi.getState().openForward())}>
        <Send className="mt-0.5" />
        <span className={note}><span>{t("forward.title")}</span>
          {forwardFailed && <span id={`${ids}-forward`} className={cn(hint, "text-destructive")}>{t("accounts.moreStatus.forwardFailed")}</span>}</span>
      </DropdownMenuItem>
      <DropdownMenuItem data-more-item="proxyPool" onSelect={later(() => useUi.getState().openProxyPool())}>
        <Network />{t("proxy.pool.title")}
      </DropdownMenuItem>
      <DropdownMenuItem data-more-item="backup" onSelect={later(() => useUi.getState().openBackup())}>
        <DatabaseBackup />{t("backup.title")}
      </DropdownMenuItem>
      <DropdownMenuSeparator />
      <DropdownMenuItem data-more-item="palette" aria-keyshortcuts={ariaShortcut(PALETTE, isMac)} onSelect={later(() => useUi.getState().openPalette())}>
        <Command />{t("commands.title")}<DropdownMenuShortcut className="tracking-normal"><Keys combo={PALETTE.combos[0]} /></DropdownMenuShortcut>
      </DropdownMenuItem>
      <DropdownMenuItem data-more-item="shortcuts" aria-keyshortcuts={ariaShortcut(HELP, isMac)} onSelect={later(() => useUi.getState().openShortcutHelp())}>
        <Keyboard />{t("shortcuts.title")}<DropdownMenuShortcut className="tracking-normal"><Keys combo={HELP.combos[0]} /></DropdownMenuShortcut>
      </DropdownMenuItem>
    </DropdownMenuContent>
  </DropdownMenu>;
}
