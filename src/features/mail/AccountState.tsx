import { useMemo } from "react";
import {
  CircleDashed,
  KeyRound,
  Layers,
  LogIn,
  MailCheck,
  RefreshCw,
  Trash2,
  TriangleAlert,
  Waypoints,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { reloginAccount, reprobeAccounts, switchAccountToGraph } from "@/features/accounts/actions";
import { securityLabel } from "@/features/accounts/describe";
import type { AccountDto } from "@/ipc";
import { canRelogin, canSwitchToGraph, groupOf, statusOf } from "@/lib/account";
import { useUi } from "@/stores/ui";
import { EmptyState } from "./EmptyState";

export function AccountState({ account }: { account: AccountDto }) {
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
          title={t("mail.emptyTitle")}
          description={t("mail.emptyDescription")}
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
  if (account.note) rows.push({ label: t("notes.label"), value: account.note });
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
                : "min-w-0 flex-1 text-right break-words text-muted-foreground select-text"
            }
          >
            {row.value}
          </dd>
        </div>
      ))}
    </dl>
  );
}

export function MultiSelectionState({ accounts }: { accounts: AccountDto[] }) {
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
