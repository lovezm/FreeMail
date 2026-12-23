import { useAccounts } from "@/hooks/useAccounts";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useMarkAllRead, useReader, useStartReceive } from "@/features/mail/useMailbox";
import { useMemo } from "react";
import { api, type MailScope } from "@/ipc";
import { Download, MailCheck, MailOpen, Check, Clock, Copy, FileOutput, FolderInput, FolderMinus, FolderPlus, KeyRound, ListChecks, ListTodo, LogIn, Network, PencilLine, Plug, Plus, RefreshCw, Table2, TicketCheck, TicketX, Trash2, Waypoints } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  ContextMenuItem,
  ContextMenuLabel,
  ContextMenuSeparator,
  ContextMenuSub,
  ContextMenuSubContent,
  ContextMenuSubTrigger,
} from "@/components/ui/context-menu";
import type { AccountDto, GroupDto } from "@/ipc";
import { canRelogin, canSwitchToGraph } from "@/lib/account";
import { cn } from "@/lib/utils";
import { useUi } from "@/stores/ui";
import { copyEmails, moveToGroup, reloginAccount, reprobeAccounts, setAutoReceive, setUsed, switchAccountToGraph } from "./actions";
import { copyFourPart } from "./accountExport";
import { copyLocalApiUrl } from "@/features/local-api/localApi";

interface AccountMenuItemsProps {
  /** 这次操作针对的账号（单个或多个） */
  targets: AccountDto[];
  groups: GroupDto[];
}

/** 在账号行上点右键时的菜单内容。 */
export function AccountMenuItems({ targets, groups }: AccountMenuItemsProps) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const ids = targets.map((account) => account.id);
  const single = targets.length === 1 ? targets[0] : null;
  const allProbing = targets.every((account) => account.probing);
  /** 所有目标账号都在同一个分组时，这就是那个分组（null 表示都未分组）；否则为 undefined */
  const commonGroupId = targets.length && targets.every((account) => account.groupId === targets[0].groupId)
    ? targets[0].groupId
    : undefined;
  // 所选邮箱都开着时这一项是关闭，否则是把没开的也打开
  const allAuto = targets.length > 0 && targets.every((account) => account.autoReceive);
  // 所选邮箱都已用时这一项是取消，否则是把没标的也标上（已标的保留第一次的时刻）
  const allUsed = targets.length > 0 && targets.every((account) => account.usedAt !== null);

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

      {single && <ContextMenuItem onSelect={() => useUi.getState().openAccountEditor(single.id)}>
        <PencilLine />{t("accounts.menu.edit")}
      </ContextMenuItem>}
      <MailMenu scope={{ kind: "accounts", ids }} />
      <ContextMenuItem data-auto-receive onSelect={() => void setAutoReceive(ids, !allAuto)}>
        <Clock />
        {t(allAuto ? "mail.auto.menuOff" : "mail.auto.menuOn")}
      </ContextMenuItem>
      <ContextMenuItem data-proxy-menu onSelect={() => useUi.getState().openProxyRoute({ kind: "accounts", accounts: targets })}>
        <Network />
        {t("proxy.menu")}
      </ContextMenuItem>
      <ContextMenuItem disabled={allProbing} onSelect={() => void reprobeAccounts(ids)}>
        <RefreshCw />
        {t("accounts.menu.reprobe")}
      </ContextMenuItem>
      <ContextMenuItem disabled={!targets.some(a => a.provider === "microsoft")}
        title="验证所选微软邮箱的刷新令牌；使用密码或授权码的邮箱无需刷新"
        onSelect={() => useUi.getState().openAccountAction("refresh", targets)}>
        <KeyRound />{single ? "刷新令牌" : "刷新所选账号令牌"}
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

      <ContextMenuSeparator />
      <ContextMenuSub>
        <ContextMenuSubTrigger>
          <FolderInput />
          {t("accounts.menu.moveToGroup")}
        </ContextMenuSubTrigger>
        <ContextMenuSubContent className="max-h-72 min-w-44 overflow-y-auto">
          {groups.map((group) => (
            <ContextMenuItem
              key={group.id}
              disabled={commonGroupId === group.id}
              onSelect={() => void moveToGroup(ids, group.id, group.name)}
            >
              <span className="min-w-0 flex-1 truncate">{group.name}</span>
              {commonGroupId === group.id && <Check className="text-primary" />}
            </ContextMenuItem>
          ))}
          {groups.length > 0 && <ContextMenuSeparator />}
          <ContextMenuItem onSelect={() => useUi.getState().openGroupCreate(ids)}>
            <FolderPlus />
            {t("accounts.menu.moveToNewGroup")}
          </ContextMenuItem>
          <ContextMenuItem disabled={commonGroupId === null} onSelect={() => void moveToGroup(ids, null)}>
            <FolderMinus />
            {t("accounts.menu.moveOutOfGroup")}
          </ContextMenuItem>
        </ContextMenuSubContent>
      </ContextMenuSub>
      <ContextMenuItem onSelect={() => useUi.getState().openNoteDialog(targets)}>
        <PencilLine />
        {t(single ? "notes.edit" : "notes.editMany")}
      </ContextMenuItem>
      <ContextMenuItem onSelect={() => void copyEmails(targets)}>
        <Copy />
        {t("accounts.menu.copy")}
      </ContextMenuItem>
      <ContextMenuItem data-used-menu={allUsed ? "unmark" : "mark"} onSelect={() => void setUsed(qc, ids, !allUsed)}>
        {allUsed ? <TicketX /> : <TicketCheck />}
        {t(allUsed ? "accounts.used.unmark" : "accounts.used.mark")}
      </ContextMenuItem>
      {single && <ContextMenuItem onSelect={() => void copyLocalApiUrl(single.email)}>
        <Plug />
        {t("localApi.menuCopy")}
      </ContextMenuItem>}
      {single?.provider === "microsoft" && <ContextMenuItem onSelect={() => void copyFourPart(single)}
        title="将本机最新保存的四段式明文凭据复制到系统剪贴板">
        <KeyRound />复制四段式
      </ContextMenuItem>}
      <ContextMenuItem disabled={!targets.length} onSelect={() => useUi.getState().openAccountAction("export", targets)}>
        <FileOutput />导出所选账号凭据
      </ContextMenuItem>

      <ContextMenuSeparator />
      <ContextMenuItem variant="destructive" onSelect={() => useUi.getState().requestRemove(ids)}>
        <Trash2 />
        {single ? t("accounts.menu.remove") : t("accounts.menu.removeMany", { count: targets.length })}
      </ContextMenuItem>
    </>
  );
}

interface GroupMenuItemsProps {
  group: GroupDto | null;
  /** 组里当前列出了几个邮箱（搜索、筛选时只算列出的） */
  listed: number;
  /** 侧栏正在搜索或筛选：菜单写「列出的」而不是「全部」 */
  filtering: boolean;
  onSelectMembers(): void;
}

/** 在分组的组头上点右键时的菜单内容。group 为 null 表示“未分组”。 */
export function GroupMenuItems({ group, listed, filtering, onSelectMembers }: GroupMenuItemsProps) {
  const { t } = useTranslation();
  const members = useAccounts().data?.filter((account) => account.groupId === (group?.id ?? null)) ?? [];
  const allAuto = members.length > 0 && members.every((account) => account.autoReceive);
  return (
    <>
      <ContextMenuLabel className="max-w-64 truncate text-[11.5px] font-normal text-muted-foreground">
        {group ? group.name : t("groups.ungrouped")}
      </ContextMenuLabel>
      <ContextMenuSeparator />
      <MailMenu scope={{ kind: "group", groupId: group?.id ?? null }} />
      <ContextMenuItem data-group-select-all disabled={!listed} onSelect={onSelectMembers}>
        <ListChecks />
        {t(filtering ? "groups.menu.selectListed" : "groups.menu.selectAll", { count: listed })}
      </ContextMenuItem>
      <ContextMenuItem data-auto-receive disabled={!members.length} onSelect={() => void setAutoReceive(members.map((account) => account.id), !allAuto)}>
        <Clock />
        {t(allAuto ? "mail.auto.groupOff" : "mail.auto.groupOn")}
      </ContextMenuItem>
      {group && (
        <ContextMenuItem data-proxy-menu onSelect={() => useUi.getState().openProxyRoute({ kind: "group", group })}>
          <Network />
          {t("proxy.menuGroup")}
        </ContextMenuItem>
      )}
      {group && (
        <ContextMenuItem onSelect={() => useUi.getState().openGroupRename(group)}>
          <PencilLine />
          {t("groups.menu.rename")}
        </ContextMenuItem>
      )}
      <ContextMenuItem onSelect={() => useUi.getState().openGroupCreate()}>
        <FolderPlus />
        {t("groups.menu.create")}
      </ContextMenuItem>
      {group && (
        <>
          <ContextMenuSeparator />
          <ContextMenuItem variant="destructive" onSelect={() => useUi.getState().requestRemoveGroup(group)}>
            <Trash2 />
            {t("groups.menu.remove")}
          </ContextMenuItem>
        </>
      )}
    </>
  );
}

/** 在列表空白处点右键时的菜单内容。 */
export function ListMenuItems({ onSelectAll, canSelectAll, hasAccounts }: { onSelectAll(): void; canSelectAll: boolean; hasAccounts: boolean }) {
  const { t } = useTranslation();
  return (
    <>
      <MailMenu scope={{ kind: "all" }} />
      <ContextMenuItem onSelect={() => useUi.getState().openAddDialog()}>
        <Plus />
        {t("accounts.menu.add")}
      </ContextMenuItem>
      <ContextMenuItem onSelect={() => useUi.getState().openGroupCreate()}>
        <FolderPlus />
        {t("groups.menu.create")}
      </ContextMenuItem>
      <ContextMenuItem disabled={!canSelectAll} onSelect={onSelectAll}>
        <ListChecks />
        {t("accounts.menu.selectAll")}
      </ContextMenuItem>
      <ContextMenuItem data-select-list-menu disabled={!hasAccounts} onSelect={() => useUi.getState().openSelectByList()}>
        <ListTodo />
        {t("accounts.menu.selectByList")}
      </ContextMenuItem>
    </>
  );
}

function MailMenu({ scope }: { scope: MailScope }) {
  const { t } = useTranslation();
  const { start, pending } = useStartReceive();
  const accounts = useAccounts().data;
  const hasAccounts = scope.kind === "accounts" ? scope.ids.length > 0
    : scope.kind === "all" ? !!accounts?.length : accounts?.some((a) => a.groupId === scope.groupId);
  const status = useQuery({ queryKey: ["receive-status"], queryFn: api.receiveStatus, enabled: false });
  const { markAllRead, pending: marking } = useMarkAllRead();
  // 选中几千个时逐个 includes 太慢，先建成集合
  const picked = useMemo(() => new Set(scope.kind === "accounts" ? scope.ids : []), [scope]);
  const unread = (accounts ?? []).some((a) => a.unread > 0 && (scope.kind === "all"
    || (scope.kind === "group" ? a.groupId === scope.groupId : picked.has(a.id))));
  const select = () => {
    const ui = useUi.getState();
    useReader.getState().setFolder("all");
    if (scope.kind === "group") ui.showGroupMailbox(scope.groupId);
    else if (scope.kind === "accounts") ui.selectMany(scope.ids);
    else ui.showAllInboxes();
  };
  return <>
    <ContextMenuItem onSelect={select}><MailOpen />{t("mail.view." + scope.kind)}</ContextMenuItem>
    <ContextMenuItem disabled={!hasAccounts || pending || status.data?.running} onSelect={() => { select(); start({ scope, folders: "incoming", mode: "sync" }); }}>
      <Download />{t("mail.fetch." + scope.kind)}
    </ContextMenuItem>
    <ContextMenuItem data-read-all-menu disabled={!unread || marking} onSelect={() => markAllRead({ scope, folder: "all" })}>
      <MailCheck />{t("mail.readAll.menu")}
    </ContextMenuItem>
    {/* 每个邮箱一行，看各自最新的验证码；只打开表格，不改中栏在看的范围 */}
    <ContextMenuItem data-code-table-menu disabled={!hasAccounts} onSelect={() => useUi.getState().openCodeTable(scope)}>
      <Table2 />{t("mail.codeTable.menu")}
    </ContextMenuItem>
    <ContextMenuSeparator />
  </>;
}
