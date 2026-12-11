// 对账号的操作。右键菜单、键盘快捷键和中栏的按钮都从这里调用，保证行为一致。

import type { QueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import i18n from "@/i18n";
import { ACCOUNTS_KEY } from "@/hooks/useAccounts";
import { api } from "@/ipc";
import type { AccountDto } from "@/ipc";
import { showError } from "@/lib/errors";
import { useMsLogin } from "@/stores/msLogin";
import { useTasks } from "@/stores/tasks";

/** 重新检测通道。进度通过 probe:// 事件进入任务仓库，侧栏底部会显示。 */
export async function reprobeAccounts(ids: number[]): Promise<void> {
  if (ids.length === 0) return;
  try {
    const { jobId } = await api.accountReprobe(ids);
    useTasks.getState().registerJob(jobId, ids.length);
  } catch (error) {
    showError(error, i18n.t("accounts.reprobeFailed"));
  }
}

/** 删除账号。调用前必须已经过二次确认。成功返回 true。 */
export async function removeAccounts(ids: number[]): Promise<boolean> {
  try {
    await api.accountRemove(ids);
    toast.success(i18n.t("accounts.removed", { count: ids.length }));
    return true;
  } catch (error) {
    showError(error, i18n.t("accounts.removeFailed"));
    return false;
  }
}

/** 给授权失效的微软账号重新登录 */
export function reloginAccount(account: AccountDto): void {
  void useMsLogin.getState().start({ origin: "menu", mode: "imap", loginHint: account.email });
}

/** 通道探测失败的微软账号：改为申请 Graph 权限 */
export function switchAccountToGraph(account: AccountDto): void {
  void useMsLogin.getState().start({ origin: "menu", mode: "graph", loginHint: account.email });
}

export async function copyEmails(accounts: AccountDto[]): Promise<void> {
  const text = accounts.map((account) => account.email).join("\n");
  try {
    await navigator.clipboard.writeText(text);
    toast.success(i18n.t("accounts.copied", { count: accounts.length }));
  } catch (error) {
    showError(error, i18n.t("accounts.copyFailed"));
  }
}

/** 给一批邮箱打开或关掉后台自动收取。 */
export async function setAutoReceive(ids: number[], on: boolean): Promise<void> {
  if (ids.length === 0) return;
  try {
    const count = await api.accountSetAutoReceive(ids, on);
    if (!on) { toast.success(i18n.t("mail.auto.turnedOff", { count })); return; }
    // 总开关关着的话邮箱开了也不会收，这时候说清楚
    const paused = await api.receiveSettings().then((settings) => !settings.autoReceive, () => false);
    toast.success(i18n.t("mail.auto.turnedOn", { count }), { description: i18n.t(paused ? "mail.auto.turnedOnPaused" : "mail.auto.turnedOnHint") });
  } catch (error) {
    showError(error, i18n.t("mail.auto.failed"));
  }
}

/**
 * 把一批邮箱标为已用或取消已用。标为已用时保留第一次的时刻。
 * 先在缓存里改掉再写库：刚标为已用、清单还没拉回来就按 N，也不会把它们再取出来；写库失败时重拉清单撤回
 */
export async function setUsed(cache: QueryClient, ids: number[], used: boolean): Promise<void> {
  if (ids.length === 0) return;
  const picked = new Set(ids);
  const now = Date.now();
  cache.setQueryData<AccountDto[]>(ACCOUNTS_KEY, (list) => list?.map((account) =>
    picked.has(account.id) ? { ...account, usedAt: used ? account.usedAt ?? now : null } : account));
  try {
    const count = await api.accountSetUsed(ids, used);
    toast.success(i18n.t(used ? "accounts.used.marked" : "accounts.used.unmarked", { count }));
  } catch (error) {
    void cache.refetchQueries({ queryKey: ACCOUNTS_KEY });
    showError(error, i18n.t("accounts.used.failed"));
  }
}

/** 把一批账号移到某个分组；groupId 为 null 表示移出分组。groupName 只用于提示文字。 */
export async function moveToGroup(ids: number[], groupId: number | null, groupName?: string): Promise<boolean> {
  if (ids.length === 0) return false;
  try {
    await api.accountSetGroup(ids, groupId);
    toast.success(
      groupId === null
        ? i18n.t("groups.movedOut", { count: ids.length })
        : i18n.t("groups.moved", { count: ids.length, name: groupName ?? "" }),
    );
    return true;
  } catch (error) {
    showError(error, i18n.t("groups.moveFailed"));
    return false;
  }
}
