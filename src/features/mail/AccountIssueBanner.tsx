import { useId, useRef, useState } from "react";
import { ChevronDown, ChevronRight, TriangleAlert } from "lucide-react";
import { useTranslation } from "react-i18next";
import { AccountActions, focusAfterAccountActions } from "@/features/accounts/AccountActions";
import { stampText } from "@/features/accounts/describe";
import { useFocusRescue } from "@/hooks/useFocusRescue";
import type { AccountDto } from "@/ipc";
import { autoSlowed, type AccountIssue } from "@/lib/account";

/**
 * 列表上方的出错横幅：只看一个邮箱、它的状态灯异常或者最近一次收取失败时显示，写明原因和怎么处理。
 * 默认展开，可以收起；换了错误要重新展开，由使用方用 key 换一个新的。
 * 不加 alert 角色：切换邮箱时不该每次都被朗读。
 * `actions` 为假时只写原因、不给处理按钮：下面的账号状态页已经有同样的按钮。
 * 横幅收起（比如开始检测、收取成功）时焦点还在里面，交给换上来的新横幅或邮件列表。
 */
export function AccountIssueBanner({ account, issue, actions = true }: { account: AccountDto; issue: AccountIssue; actions?: boolean }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(true);
  const bodyId = useId();
  const ref = useRef<HTMLElement>(null);
  useFocusRescue(ref, focusAfterAccountActions);
  const title = issue.source === "state"
    ? t(issue.kind === "auth" ? "list.auth.title" : "list.error.title")
    : t("list.issue.receiveTitle", { time: stampText(t, account.lastReceiveAt) });
  const reason = issue.source === "state"
    ? issue.message ?? t(issue.kind === "auth" ? "list.auth.description" : "list.error.description")
    : issue.message;
  const Chevron = open ? ChevronDown : ChevronRight;

  return <section ref={ref} data-account-issue={issue.source} aria-label={title}
    className="shrink-0 border-b bg-destructive/[0.025] px-3 py-2 text-[11.5px]">
    <button type="button" data-account-issue-toggle aria-expanded={open} aria-controls={bodyId}
      title={t(open ? "list.issue.collapse" : "list.issue.expand")} onClick={() => setOpen((value) => !value)}
      className="flex w-full min-w-0 items-center gap-1.5 rounded text-left font-medium text-destructive outline-none focus-visible:ring-2 focus-visible:ring-ring/50">
      <TriangleAlert className="size-3.5 shrink-0" />
      <span className="min-w-0 flex-1 truncate">{title}</span>
      <Chevron className="size-3.5 shrink-0 text-muted-foreground" />
    </button>
    <div id={bodyId} hidden={!open} className="mt-1.5 space-y-1.5 pl-5">
      <p data-account-issue-reason className="leading-relaxed break-words text-foreground select-text">{reason}</p>
      {issue.source === "state" && issue.receiveError && (
        <p data-account-issue-receive className="leading-relaxed break-words text-muted-foreground select-text">
          {t("list.issue.receiveAlso", { error: issue.receiveError })}
        </p>
      )}
      {issue.source === "state" && issue.kind === "auth" && account.provider === "imap" && (
        <p className="leading-relaxed text-faint">{t("list.auth.customHint")}</p>
      )}
      {issue.source === "state" && issue.kind === "auth" && autoSlowed(account) && (
        <p data-auto-slowed-note className="leading-relaxed text-faint">{t("mail.auto.slowed")}</p>
      )}
      {actions && <div className="flex flex-wrap items-center gap-2 pt-0.5">
        <AccountActions account={account} />
      </div>}
    </div>
  </section>;
}
