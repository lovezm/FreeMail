// 按账号状态给出的处理按钮。中栏的账号状态页和列表上方的出错横幅共用，保证两处一致。

import { useRef, type ReactNode } from "react";
import { KeyRound, LogIn, RefreshCw, Waypoints } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { useFocusRescue } from "@/hooks/useFocusRescue";
import type { AccountDto } from "@/ipc";
import { canRelogin, canSwitchToGraph, statusOf } from "@/lib/account";
import { useUi } from "@/stores/ui";
import { reloginAccount, reprobeAccounts, switchAccountToGraph } from "./actions";

/**
 * 处理按钮或出错横幅收起以后焦点去哪：换上来的新横幅的标题按钮；没有就是邮件列表（账号状态页也在它里面）。
 */
export function focusAfterAccountActions(): HTMLElement | null {
  return document.querySelector<HTMLElement>("[data-account-issue-toggle]") ?? document.querySelector<HTMLElement>("[data-mail-list]");
}

/**
 * 需要重新授权：微软账号重新登录；密码账号改密码（主按钮），也可以重新检测。
 * 出错：重新检测，微软账号的 IMAP 通道不通时还可以改用 Graph。未检测：检测通道。
 * 可用：重新检测（只有横幅会用到，收取失败以后确认问题是否已经排除）。检测中不给按钮。
 * 开始检测以后这些按钮由使用方整个拿掉；焦点在按钮上时交给 focusAfterAccountActions，不让它掉到页面最外层。
 */
export function AccountActions({ account }: { account: AccountDto }) {
  const ref = useRef<HTMLSpanElement>(null);
  useFocusRescue(ref, focusAfterAccountActions);
  // 外面这层不占版面：按钮仍按使用方的排版排列
  return <span ref={ref} data-account-actions className="contents"><ActionButtons account={account} /></span>;
}

function ActionButtons({ account }: { account: AccountDto }): ReactNode {
  const { t } = useTranslation();
  const kind = statusOf(account);
  const reprobe = (label: string) => (
    <Button variant="outline" size="sm" data-account-reprobe onClick={() => void reprobeAccounts([account.id])}>
      <RefreshCw data-icon="inline-start" />
      {label}
    </Button>
  );

  switch (kind) {
    case "auth":
      if (account.provider === "imap") {
        return (
          <>
            <Button size="sm" data-account-edit-password onClick={() => useUi.getState().openAccountEditor(account.id, "password")}>
              <KeyRound data-icon="inline-start" />
              {t("accounts.menu.editPassword")}
            </Button>
            {reprobe(t("accounts.menu.reprobe"))}
          </>
        );
      }
      return canRelogin(account) ? (
        <Button size="sm" data-account-relogin onClick={() => reloginAccount(account)}>
          <LogIn data-icon="inline-start" />
          {t("accounts.menu.relogin")}
        </Button>
      ) : (
        reprobe(t("accounts.menu.reprobe"))
      );
    case "error":
      return (
        <>
          {reprobe(t("accounts.menu.reprobe"))}
          {canSwitchToGraph(account) && (
            <Button variant="outline" size="sm" onClick={() => switchAccountToGraph(account)}>
              <Waypoints data-icon="inline-start" />
              {t("accounts.menu.switchToGraph")}
            </Button>
          )}
        </>
      );
    case "new":
      return reprobe(t("list.new.action"));
    case "ok":
      return reprobe(t("accounts.menu.reprobe"));
    case "probing":
      return null;
  }
}
