import { Copy, ListChecks, LogIn, Plus, RefreshCw, Trash2, Waypoints } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  ContextMenuItem,
  ContextMenuLabel,
  ContextMenuSeparator,
} from "@/components/ui/context-menu";
import type { AccountDto } from "@/ipc";
import { canRelogin, canSwitchToGraph } from "@/lib/account";
import { cn } from "@/lib/utils";
import { useUi } from "@/stores/ui";
import { copyEmails, reloginAccount, reprobeAccounts, switchAccountToGraph } from "./actions";

/** 在账号行上点右键时的菜单内容。targets 是这次操作针对的账号（单个或多个）。 */
export function AccountMenuItems({ targets }: { targets: AccountDto[] }) {
  const { t } = useTranslation();
  const ids = targets.map((account) => account.id);
  const single = targets.length === 1 ? targets[0] : null;
  const allProbing = targets.every((account) => account.probing);

  return (
    <>
      <ContextMenuLabel
        className={cn(
          "max-w-64 truncate text-[11.5px] font-normal text-muted-foreground",
          single && "font-mono text-[11px]",
        )}
      >
        {single ? single.email : t("accounts.selectedCount", { count: targets.length })}
      </ContextMenuLabel>
      <ContextMenuSeparator />

      <ContextMenuItem disabled={allProbing} onSelect={() => void reprobeAccounts(ids)}>
        <RefreshCw />
        {t("accounts.menu.reprobe")}
      </ContextMenuItem>
      {single && canRelogin(single) && (
        <ContextMenuItem onSelect={() => reloginAccount(single)}>
          <LogIn />
          {t("accounts.menu.relogin")}
        </ContextMenuItem>
      )}
      {single && canSwitchToGraph(single) && (
        <ContextMenuItem onSelect={() => switchAccountToGraph(single)}>
          <Waypoints />
          {t("accounts.menu.switchToGraph")}
        </ContextMenuItem>
      )}
      <ContextMenuItem onSelect={() => void copyEmails(targets)}>
        <Copy />
        {t("accounts.menu.copy")}
      </ContextMenuItem>

      <ContextMenuSeparator />
      <ContextMenuItem variant="destructive" onSelect={() => useUi.getState().requestRemove(ids)}>
        <Trash2 />
        {single ? t("accounts.menu.remove") : t("accounts.menu.removeMany", { count: targets.length })}
      </ContextMenuItem>
    </>
  );
}

/** 在列表空白处点右键时的菜单内容。 */
export function ListMenuItems({ onSelectAll, canSelectAll }: { onSelectAll(): void; canSelectAll: boolean }) {
  const { t } = useTranslation();
  return (
    <>
      <ContextMenuItem onSelect={() => useUi.getState().openAddDialog()}>
        <Plus />
        {t("accounts.menu.add")}
      </ContextMenuItem>
      <ContextMenuItem disabled={!canSelectAll} onSelect={onSelectAll}>
        <ListChecks />
        {t("accounts.menu.selectAll")}
      </ContextMenuItem>
    </>
  );
}
