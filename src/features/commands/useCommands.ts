// 命令面板里的命令清单。只在面板打开时调用；状态（禁用原因、开关）随数据实时变化。

import { useMemo } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { useAccounts } from "@/hooks/useAccounts";
import { useGroups } from "@/hooks/useGroups";
import { accountLabel } from "@/lib/account";
import { useUi } from "@/stores/ui";
import { searching, type MailSearch } from "@/features/mail/mailSearch";
import { stopReceive, useMarkAllRead, useReader, useReceiveCurrent, useStartReceive } from "@/features/mail/useMailbox";
import { watchBlock } from "@/features/mail/codeWatch";
import { cancelWatch, useWatchStatus } from "@/features/mail/useCodeWatch";
import { setUsed } from "@/features/accounts/actions";
import type { ShortcutId } from "./shortcuts";
import { triggerShortcut } from "./useShortcut";

export type CommandId =
  | "receiveCurrent" | "receiveAll" | "stopReceive" | "readAll" | "copyLatestCode" | "copyLatestLink" | "codeTable" | "watchCode" | "watchCancel" | "takeNextUnused"
  | "allInboxes" | "folderAll" | "folderInbox" | "folderJunk" | "folderSent"
  | "filterUnread" | "filterToday" | "filterLast15m" | "filterLast1h" | "filterLast7d" | "filterVerification" | "filterAttachments" | "filterClear"
  | "focusMailSearch" | "focusAccountSearch"
  | "addAccount" | "addMicrosoft" | "importAccounts" | "createGroup" | "selectByList" | "markUsed" | "unmarkUsed"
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
  /**
   * 选中后先执行再关面板，不等关闭动画。要在按键或点击的当下写剪贴板的命令用它：
   * Linux 的 WebKitGTK 只在正在处理用户操作时允许写剪贴板
   */
  immediate?: boolean;
  run(): void;
}

const FOLDERS = [["folderAll", "all"], ["folderInbox", "inbox"], ["folderJunk", "junk"], ["folderSent", "sent"]] as const;
const FILTERS = [["filterUnread", "unread"], ["filterVerification", "verification"], ["filterAttachments", "attachments"]] as const;
/** 按时间筛选的几条，放在「未读」和「验证码」之间；最近 30 天只在搜索栏的下拉里 */
const PERIOD_COMMANDS = [["filterToday", "today"], ["filterLast15m", "15m"], ["filterLast1h", "1h"], ["filterLast7d", "7d"]] as const;

export function useCommands(): Command[] {
  const { t } = useTranslation();
  const { scope, folder, folders, members, running, job } = useReceiveCurrent();
  const { start } = useStartReceive();
  const { markAllRead } = useMarkAllRead();
  const accounts = useAccounts().data;
  const groups = useGroups().data;
  const search = useReader((s) => s.search);
  const recipient = useReader((s) => s.recipient);
  const qc = useQueryClient();
  const watching = useWatchStatus((s) => s !== null).data ?? false;
  const selectedIds = useUi((s) => s.selectedIds);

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
    // 正在收取、还没叫停时才列出：还没开始的邮箱不再收，正在收的收完
    if (job?.running && !job.stopping) list.push({ ...item("stopReceive"), section: "mail", run: () => stopReceive(qc, job.id) });
    list.push({
      ...item("readAll"), section: "mail",
      disabled: folder === "sent" ? t("commands.disabled.sentFolder") : filtering ? t("commands.disabled.filtering")
        : !members.length ? t("commands.disabled.noScope") : null,
      confirm: { text: t("mail.readAll.confirm"), button: t("mail.readAll.confirmButton"),
        detail: t("commands.scope", { scope: `${scopeName} · ${t("mail.folder." + folder)}` }) },
      run: () => markAllRead({ scope, folder }),
    });
    // 这三条交给邮件列表上登记的快捷键处理：范围、搜索条件、收件地址都在那里
    list.push({
      ...item("copyLatestCode"), section: "mail", shortcut: "mailCopyLatestCode", immediate: true,
      disabled: !members.length ? t("commands.disabled.noScope") : null,
      run: () => { triggerShortcut("mailCopyLatestCode"); },
    });
    list.push({
      ...item("copyLatestLink"), section: "mail", shortcut: "mailCopyLatestLink", immediate: true,
      disabled: !members.length ? t("commands.disabled.noScope") : null,
      run: () => { triggerShortcut("mailCopyLatestLink"); },
    });
    // 取码表看的是当前范围（和中栏工具条上的按钮一样），打开时固定下来
    list.push({
      ...item("codeTable"), section: "mail", disabled: !members.length ? t("commands.disabled.noScope") : null,
      run: () => ui.openCodeTable(scope),
    });
    const block = watchBlock(members.length, watching);
    list.push({
      ...item("watchCode"), section: "mail", shortcut: "mailWatch",
      disabled: !block ? null : block.key === "noScope" ? t("commands.disabled.noScope")
        : block.key === "busy" ? t("commands.disabled.watching") : t("commands.disabled.tooManyForWatch", { count: block.count }),
      run: () => { triggerShortcut("mailWatch"); },
    });
    if (watching) list.push({ ...item("watchCancel"), section: "mail", run: () => cancelWatch(qc) });
    // 接在等验证码后面：取号、等验证码、复制验证码是一条流程。面板拿不到侧栏的筛选，不预判能不能取，交给侧栏登记的处理函数说明原因
    const noAccounts = !accounts?.length ? t("commands.disabled.noAccounts") : null;
    list.push({
      ...item("takeNextUnused"), section: "mail", shortcut: "accountTakeNext", immediate: true, disabled: noAccounts,
      run: () => { triggerShortcut("accountTakeNext"); },
    });

    list.push({ ...item("allInboxes"), section: "view", run: () => ui.showAllInboxes() });
    for (const [id, value] of FOLDERS) list.push({ ...item(id), section: "view", current: folder === value, run: () => reader.setFolder(value) });
    for (const [id, key] of FILTERS) {
      list.push({ ...item(id), section: "view", checked: search[key], run: () => reader.setSearch({ [key]: !search[key] } as Partial<MailSearch>) });
      // 按时间筛选的几条紧跟在「未读」后面；再选一次同一个时段就是不按时间筛选
      if (key === "unread") for (const [periodId, period] of PERIOD_COMMANDS) list.push({ ...item(periodId), section: "view", checked: search.period === period,
        run: () => reader.setSearch({ period: search.period === period ? null : period }) });
    }
    if (searching(search)) list.push({ ...item("filterClear"), section: "view", run: () => reader.clearSearch() });
    list.push({ ...item("focusMailSearch"), section: "view", shortcut: "focusSearch", run: () => { triggerShortcut("focusSearch"); } });
    list.push({ ...item("focusAccountSearch"), section: "view", shortcut: "accountSearch", run: () => { triggerShortcut("accountSearch"); } });

    list.push(
      { ...item("addAccount"), section: "manage", run: () => ui.openAddDialog("imap") },
      { ...item("addMicrosoft"), section: "manage", run: () => ui.openAddDialog("microsoft") },
      { ...item("importAccounts"), section: "manage", run: () => ui.openAddDialog("import") },
      { ...item("createGroup"), section: "manage", run: () => ui.openGroupCreate() },
      { ...item("selectByList"), section: "manage", disabled: noAccounts, run: () => ui.openSelectByList() },
    );
    // 作用于侧栏选中的邮箱：都已用时只列取消，否则只列标为已用
    const picked = (accounts ?? []).filter((account) => selectedIds.has(account.id));
    const pickedIds = picked.map((account) => account.id);
    const allUsed = picked.length > 0 && picked.every((account) => account.usedAt !== null);
    list.push({
      ...item(allUsed ? "unmarkUsed" : "markUsed"), section: "manage",
      disabled: !picked.length ? t("commands.disabled.noSelection") : null,
      run: () => void setUsed(qc, pickedIds, !allUsed),
    });
    list.push(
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
  }, [t, scope, folder, folders, members, running, job, start, markAllRead, accounts, groups, search, recipient, qc, watching, selectedIds]);
}
