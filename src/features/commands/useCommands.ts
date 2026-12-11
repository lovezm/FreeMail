// 命令面板里的命令清单。只在面板打开时调用；状态（禁用原因、开关）随数据实时变化。

import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { useAccounts } from "@/hooks/useAccounts";
import { useGroups } from "@/hooks/useGroups";
import { accountLabel } from "@/lib/account";
import { useUi } from "@/stores/ui";
import { searching, type MailSearch } from "@/features/mail/mailSearch";
import { useMarkAllRead, useReader, useReceiveCurrent, useStartReceive } from "@/features/mail/useMailbox";
import type { ShortcutId } from "./shortcuts";
import { triggerShortcut } from "./useShortcut";

export type CommandId =
  | "receiveCurrent" | "receiveAll" | "readAll"
  | "allInboxes" | "folderAll" | "folderInbox" | "folderJunk" | "folderSent"
  | "filterUnread" | "filterToday" | "filterVerification" | "filterAttachments" | "filterClear" | "focusMailSearch" | "focusAccountSearch"
  | "addAccount" | "addMicrosoft" | "importAccounts" | "createGroup"
  | "openServers" | "openAliases" | "openLocalApi" | "openForward" | "openProxyPool" | "openReceiveSettings" | "openBackup"
  | "showShortcuts";

export interface Command {
  id: CommandId;
  section: "mail" | "view" | "manage";
  title: string;
  /** 检索词：同义词和常用英文，不显示 */
  keywords: string;
  /** 旁边显示的快捷键 */
  shortcut?: ShortcutId;
  /** 开关类命令现在开没开着 */
  checked?: boolean;
  /** 几选一的命令（切文件夹）：现在就在这一项上 */
  current?: boolean;
  /** 不能用时写明原因 */
  disabled?: string | null;
  /** 执行前要在面板里再确认一次 */
  confirm?: { text: string; button: string; detail: string };
  /** 执行完以后把焦点放到哪里 */
  focusAfter?: "mailList";
  run(): void;
}

const FOLDERS = [["folderAll", "all"], ["folderInbox", "inbox"], ["folderJunk", "junk"], ["folderSent", "sent"]] as const;
const FILTERS = [["filterUnread", "unread"], ["filterToday", "today"], ["filterVerification", "verification"], ["filterAttachments", "attachments"]] as const;

export function useCommands(): Command[] {
  const { t } = useTranslation();
  const { scope, folder, folders, members, running } = useReceiveCurrent();
  const { start } = useStartReceive();
  const { markAllRead } = useMarkAllRead();
  const accounts = useAccounts().data;
  const groups = useGroups().data;
  const search = useReader((s) => s.search);
  const recipient = useReader((s) => s.recipient);

  return useMemo(() => {
    const ui = useUi.getState();
    const reader = useReader.getState();
    const item = (id: CommandId) => ({ id, title: t(`commands.items.${id}.title`), keywords: t(`commands.items.${id}.keywords`) });
    const single = scope.kind === "accounts" && members.length === 1 ? members[0] : null;
    const scopeName = scope.kind === "group" ? (groups?.find((g) => g.id === scope.groupId)?.name ?? t("groups.ungrouped"))
      : scope.kind === "accounts" ? (single ? accountLabel(single) : t("list.multiTitle", { count: members.length })) : t("accounts.allInboxes");
    const receiveBlocked = running ? t("commands.disabled.running") : !members.length ? t("commands.disabled.noScope") : null;
    // 「收取当前范围」只在范围不是全部、或者看的是已发送时单独列出；否则它和「收取全部邮箱」是同一件事
    const ownScope = scope.kind !== "all" || folder === "sent";
    const filtering = searching(search) || (!!single && recipient?.accountId === single.id);

    const list: Command[] = [];
    // 标题换成和「收取邮件」按钮提示一样的说法；原来的标题（也是快捷键说明里的叫法）留在检索词里，照样搜得到
    const receiveCurrent = item("receiveCurrent");
    if (ownScope) list.push({
      ...receiveCurrent, section: "mail", shortcut: "receive", disabled: receiveBlocked,
      title: t(folder === "sent" ? "mail.fetchSent" : "mail.fetch." + scope.kind), keywords: receiveCurrent.title + " " + receiveCurrent.keywords,
      run: () => start({ scope, folders, mode: "sync" }),
    });
    list.push({
      ...item("receiveAll"), section: "mail", shortcut: ownScope ? undefined : "receive",
      disabled: running ? t("commands.disabled.running") : !accounts?.length ? t("commands.disabled.noAccounts") : null,
      run: () => start({ scope: { kind: "all" }, folders: "incoming", mode: "sync" }),
    });
    list.push({
      ...item("readAll"), section: "mail",
      disabled: folder === "sent" ? t("commands.disabled.sentFolder") : filtering ? t("commands.disabled.filtering")
        : !members.length ? t("commands.disabled.noScope") : null,
      confirm: { text: t("mail.readAll.confirm"), button: t("mail.readAll.confirmButton"),
        detail: t("commands.scope", { scope: `${scopeName} · ${t("mail.folder." + folder)}` }) },
      run: () => markAllRead({ scope, folder }),
    });

    list.push({ ...item("allInboxes"), section: "view", run: () => ui.showAllInboxes() });
    for (const [id, value] of FOLDERS) list.push({ ...item(id), section: "view", current: folder === value, run: () => reader.setFolder(value) });
    for (const [id, key] of FILTERS) {
      list.push({ ...item(id), section: "view", checked: search[key], run: () => reader.setSearch({ [key]: !search[key] } as Partial<MailSearch>) });
    }
    if (searching(search)) list.push({ ...item("filterClear"), section: "view", run: () => reader.clearSearch() });
    list.push({ ...item("focusMailSearch"), section: "view", shortcut: "focusSearch", run: () => { triggerShortcut("focusSearch"); } });
    list.push({ ...item("focusAccountSearch"), section: "view", shortcut: "accountSearch", run: () => { triggerShortcut("accountSearch"); } });

    list.push(
      { ...item("addAccount"), section: "manage", run: () => ui.openAddDialog("imap") },
      { ...item("addMicrosoft"), section: "manage", run: () => ui.openAddDialog("microsoft") },
      { ...item("importAccounts"), section: "manage", run: () => ui.openAddDialog("import") },
      { ...item("createGroup"), section: "manage", run: () => ui.openGroupCreate() },
      { ...item("openServers"), section: "manage", run: () => ui.openServerManager() },
      { ...item("openAliases"), section: "manage", run: () => ui.openAliasBook() },
      { ...item("openLocalApi"), section: "manage", run: () => ui.openLocalApi() },
      { ...item("openForward"), section: "manage", run: () => ui.openForward() },
      { ...item("openProxyPool"), section: "manage", run: () => ui.openProxyPool() },
      { ...item("openReceiveSettings"), section: "manage", run: () => ui.openReceiveSettings() },
      { ...item("openBackup"), section: "manage", run: () => ui.openBackup() },
      { ...item("showShortcuts"), section: "manage", shortcut: "help", run: () => ui.openShortcutHelp() },
    );
    return list;
  }, [t, scope, folder, folders, members, running, start, markAllRead, accounts, groups, search, recipient]);
}
