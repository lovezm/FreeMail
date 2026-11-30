import { useMemo, type ReactNode } from "react";
import {
  CircleDashed,
  Inbox,
  KeyRound,
  Layers,
  LogIn,
  MailCheck,
  Plus,
  RefreshCw,
  Trash2,
  TriangleAlert,
  Waypoints,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { PaneHeader } from "@/components/app/PaneHeader";
import { Button } from "@/components/ui/button";
import { reloginAccount, reprobeAccounts, switchAccountToGraph } from "@/features/accounts/actions";
import { securityLabel } from "@/features/accounts/describe";
import { StatusDot } from "@/features/accounts/StatusDot";
import { useAccounts } from "@/hooks/useAccounts";
import type { AccountDto } from "@/ipc";
import { canRelogin, canSwitchToGraph, groupOf, statusOf } from "@/lib/account";
import { useUi } from "@/stores/ui";
import { EmptyState } from "./EmptyState";

const NO_ACCOUNTS: AccountDto[] = [];

/**
 * 中栏：邮件列表。
 * 这一期只有空状态，但会根据侧栏的选择给出对应的说明和操作。
 * 下一期接入时：标题栏保留，下面标了“列表区”的容器换成虚拟滚动的邮件列表；
 * 显示范围看 useUi 的 scope（"all" 或账号 id）。
 */
export function MessageListPane() {
  const { t } = useTranslation();
  const { data, isPending } = useAccounts();
  const accounts = data ?? NO_ACCOUNTS;
  const scope = useUi((state) => state.scope);
  const selectedIds = useUi((state) => state.selectedIds);

  const selected = useMemo(
    () => (selectedIds.size > 1 ? accounts.filter((account) => selectedIds.has(account.id)) : NO_ACCOUNTS),
    [accounts, selectedIds],
  );
  const multi = selected.length > 1;
  const account = !multi && scope !== "all" ? (accounts.find((item) => item.id === scope) ?? null) : null;

  let title: ReactNode;
  let meta: ReactNode = null;
  let body: ReactNode;

  if (multi) {
    title = t("list.multiTitle", { count: selected.length });
    body = <MultiSelectionState accounts={selected} />;
  } else if (account) {
    title = <span className="font-mono text-[12.5px] font-medium tracking-[-0.01em]">{account.email}</span>;
    meta = (
      <span className="flex items-center gap-1.5">
        <StatusDot kind={statusOf(account)} />
        {t(`status.${statusOf(account)}`)}
      </span>
    );
    body = <AccountState key={`${account.id}-${statusOf(account)}`} account={account} />;
  } else {
    title = t("accounts.allInboxes");
    meta = isPending ? null : t("list.accountCount", { count: accounts.length });
    body = isPending ? null : <AllInboxesState hasAccounts={accounts.length > 0} />;
  }

  return (
    <div className="flex h-full min-h-0 flex-col">
      <PaneHeader className="border-b px-4">
        <h1 data-tauri-drag-region className="min-w-0 flex-1 truncate text-[13px] font-semibold">
          {title}
        </h1>
        {meta && (
          <div data-tauri-drag-region className="shrink-0 text-[11.5px] text-muted-foreground">
            {meta}
          </div>
        )}
      </PaneHeader>

      {/* 列表区 */}
      <div className="min-h-0 flex-1">{body}</div>
    </div>
  );
}

function AllInboxesState({ hasAccounts }: { hasAccounts: boolean }) {
  const { t } = useTranslation();
  const openAddDialog = useUi((state) => state.openAddDialog);

  if (!hasAccounts) {
    return (
      <EmptyState
        icon={<Inbox />}
        title={t("list.noAccounts.title")}
        description={t("list.noAccounts.description")}
        actions={
          <Button size="sm" onClick={() => openAddDialog()}>
            <Plus data-icon="inline-start" />
            {t("accounts.add")}
          </Button>
        }
      />
    );
  }
  return <EmptyState icon={<Inbox />} title={t("list.comingSoon.title")} description={t("list.comingSoon.all")} />;
}

function AccountState({ account }: { account: AccountDto }) {
  const { t } = useTranslation();
  const kind = statusOf(account);

  const reprobe = (label: string) => (
    <Button variant="outline" size="sm" onClick={() => void reprobeAccounts([account.id])}>
      <RefreshCw data-icon="inline-start" />
      {label}
    </Button>
  );
  const info = <AccountFacts account={account} />;

  switch (kind) {
    case "ok":
      return (
        <EmptyState
          tone="ok"
          icon={<MailCheck />}
          title={t("list.ready.title")}
          description={t("list.comingSoon.account")}
        >
          {info}
        </EmptyState>
      );
    case "auth":
      return (
        <EmptyState
          tone="warn"
          icon={<KeyRound />}
          title={t("list.auth.title")}
          description={
            <span className="select-text">{account.lastError ?? t("list.auth.description")}</span>
          }
          actions={
            canRelogin(account) ? (
              <Button size="sm" onClick={() => reloginAccount(account)}>
                <LogIn data-icon="inline-start" />
                {t("accounts.menu.relogin")}
              </Button>
            ) : (
              reprobe(t("accounts.menu.reprobe"))
            )
          }
        >
          {account.provider === "imap" && (
            <p className="mb-3 text-[11.5px] leading-relaxed text-faint">{t("list.auth.customHint")}</p>
          )}
          {info}
        </EmptyState>
      );
    case "error":
      return (
        <EmptyState
          tone="danger"
          icon={<TriangleAlert />}
          title={t("list.error.title")}
          description={
            <span className="select-text">{account.lastError ?? t("list.error.description")}</span>
          }
          actions={
            <>
              {reprobe(t("accounts.menu.reprobe"))}
              {canSwitchToGraph(account) && (
                <Button variant="outline" size="sm" onClick={() => switchAccountToGraph(account)}>
                  <Waypoints data-icon="inline-start" />
                  {t("accounts.menu.switchToGraph")}
                </Button>
              )}
            </>
          }
        >
          {info}
        </EmptyState>
      );
    case "new":
      return (
        <EmptyState
          icon={<CircleDashed />}
          title={t("list.new.title")}
          description={t("list.new.description")}
          actions={reprobe(t("list.new.action"))}
        >
          {info}
        </EmptyState>
      );
    case "probing":
      return (
        <EmptyState
          tone="primary"
          icon={
            <span className="size-4 animate-spin rounded-full border-2 border-primary/25 border-t-primary" />
          }
          title={t("list.probing.title")}
          description={t("list.probing.description")}
        >
          {info}
        </EmptyState>
      );
  }
}

/** 账号的几项基本信息：类型、通道或服务器、备注、添加时间。 */
function AccountFacts({ account }: { account: AccountDto }) {
  const { t } = useTranslation();
  const added = useMemo(
    () => new Intl.DateTimeFormat("zh-CN", { dateStyle: "medium" }).format(new Date(account.createdAt)),
    [account.createdAt],
  );

  const rows: { label: string; value: string; mono?: boolean }[] = [];
  if (account.provider === "microsoft") {
    rows.push({ label: t("list.facts.type"), value: t("provider.microsoft") });
    rows.push({
      label: t("list.facts.channel"),
      value:
        account.channel === "imap"
          ? t("channel.msImap")
          : account.channel === "graph"
            ? t("channel.msGraph")
            : t("channel.msUnknown"),
    });
  } else {
    rows.push({ label: t("list.facts.type"), value: t("provider.imap") });
    if (account.imapHost) {
      rows.push({
        label: t("list.facts.server"),
        value: account.imapPort ? `${account.imapHost}:${account.imapPort}` : account.imapHost,
        mono: true,
      });
    }
    if (account.imapSecurity) {
      rows.push({ label: t("list.facts.security"), value: securityLabel(t, account.imapSecurity) });
    }
  }
  if (account.displayName) rows.push({ label: t("list.facts.name"), value: account.displayName });
  rows.push({ label: t("list.facts.added"), value: added });

  return (
    <dl className="divide-y rounded-lg border bg-background/60 text-left text-[12px]">
      {rows.map((row) => (
        <div key={row.label} className="flex items-baseline gap-3 px-3 py-1.5">
          <dt className="shrink-0 text-faint">{row.label}</dt>
          <dd
            className={
              row.mono
                ? "min-w-0 flex-1 text-right font-mono text-[11.5px] break-all text-muted-foreground select-text"
                : "min-w-0 flex-1 text-right text-muted-foreground select-text"
            }
          >
            {row.value}
          </dd>
        </div>
      ))}
    </dl>
  );
}

function MultiSelectionState({ accounts }: { accounts: AccountDto[] }) {
  const { t } = useTranslation();
  const requestRemove = useUi((state) => state.requestRemove);
  const ids = accounts.map((account) => account.id);

  const breakdown = useMemo(() => {
    const result = { ok: 0, problem: 0, pending: 0 };
    for (const account of accounts) result[groupOf(account)] += 1;
    return result;
  }, [accounts]);

  return (
    <EmptyState
      tone="primary"
      icon={<Layers />}
      title={t("list.multiTitle", { count: accounts.length })}
      description={(["ok", "problem", "pending"] as const)
        .filter((group) => breakdown[group] > 0)
        .map((group) => t(`list.multi.${group}`, { count: breakdown[group] }))
        .join(" · ")}
      actions={
        <>
          <Button variant="outline" size="sm" onClick={() => void reprobeAccounts(ids)}>
            <RefreshCw data-icon="inline-start" />
            {t("accounts.menu.reprobe")}
          </Button>
          <Button variant="destructive" size="sm" onClick={() => requestRemove(ids)}>
            <Trash2 data-icon="inline-start" />
            {t("accounts.menu.removeMany", { count: accounts.length })}
          </Button>
        </>
      }
    >
      <p className="text-[11.5px] leading-relaxed text-faint">{t("list.multi.hint")}</p>
    </EmptyState>
  );
}
