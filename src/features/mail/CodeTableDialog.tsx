// 取码表：批量注册时一次在几十个邮箱里取码。每个邮箱一行，列出时间窗口里各自最新的一封验证码或验证链接邮件，
// 收到了的按时间从新到旧排在前面；还没收到的邮箱折叠在下面，可以一键复制它们的地址。
// 只查本机数据库（mail_latest_verifications），开着时每 4 秒重查一次，收取结束时马上再查一次；
// 「收取这些邮箱」走全局收取，和「收取邮件」按钮同一套能不能点的规则。复制验证码沿用列表行尾的标签（RowVerification）：
// 按敏感内容写剪贴板，复制过的变淡。不借用等验证码的机制（那边一次最多 10 个邮箱、等到第一封就停）。
// 只在打开时才加载（App.tsx），打开时的范围固定下来（stores/ui.ts 的 openCodeTable）。

import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { ChevronDown, ChevronRight, Copy, Download, LoaderCircle, Table2, TicketCheck } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { setUsed } from "@/features/accounts/actions";
import { aliasVia } from "@/features/aliases/aliasMatch";
import { useAliases } from "@/features/aliases/useAliases";
import { useAccounts } from "@/hooks/useAccounts";
import { useGroups } from "@/hooks/useGroups";
import { useReturnFocus } from "@/hooks/useReturnFocus";
import { api, type AccountDto, type MailAlias, type MailRow, type MailScope, type VerificationWant } from "@/ipc";
import { accountLabel } from "@/lib/account";
import { copyText } from "@/lib/clipboard";
import { errorMessage } from "@/lib/errors";
import { senderLabel } from "@/lib/mailAddress";
import { ageKey, fullTime, isoTime, mailAge } from "@/lib/mailTime";
import { cn } from "@/lib/utils";
import { RowVerification } from "./MailVerification";
import {
  addressLines, buildCodeTable, CODE_TABLE_CHUNK, CODE_TABLE_DEFAULT_WANT, CODE_TABLE_DEFAULT_WINDOW, CODE_TABLE_POLL_MS,
  CODE_TABLE_SETTLE_MS, CODE_TABLE_WANTS, CODE_TABLE_WINDOWS, codeTableBlock, codeTableSince, pickWant, pickWindow, type CodeTableWindow,
} from "./codeTable";
import { membersOf, useJobStatus, useStartReceive } from "./useMailbox";

export const CODE_TABLE_KEY = ["code-table"] as const;
const NO_ACCOUNTS: AccountDto[] = [];
const NO_ALIASES: MailAlias[] = [];
const NO_ROWS: MailRow[] = [];
/** 「收到多久了」隔这么久重算一次 */
const AGE_TICK_MS = 5000;

/** 每隔 `ms` 毫秒换一次的当前时间 */
function useNow(ms: number): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), ms);
    return () => clearInterval(timer);
  }, [ms]);
  return now;
}

export function CodeTableDialog({ scope, onClose }: { scope: MailScope; onClose(): void }) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const accountQuery = useAccounts();
  const accounts = accountQuery.data ?? NO_ACCOUNTS;
  const groups = useGroups().data;
  const aliases = useAliases().data ?? NO_ALIASES;
  // 打开前的位置不在了（比如第二次从侧栏右键菜单打开时，记下的是已经收起的菜单项）就回到侧栏的账号列表
  const returnFocus = useReturnFocus(true, () =>
    document.querySelector<HTMLElement>("[data-shortcut-area=sidebar] [role=listbox]")?.focus({ preventScroll: true }));
  // 分组和全部按现在的邮箱清单算，开着时加进来、删掉的邮箱跟着变
  const members = useMemo(() => membersOf(accounts, scope), [accounts, scope]);
  const ids = useMemo(() => members.map((account) => account.id), [members]);
  const idsKey = useMemo(() => ids.join(","), [ids]);
  const block = accountQuery.isPending ? null : codeTableBlock(ids.length);
  const [minutes, setMinutes] = useState<CodeTableWindow>(CODE_TABLE_DEFAULT_WINDOW);
  const [want, setWant] = useState<VerificationWant>(CODE_TABLE_DEFAULT_WANT);
  const query = useQuery({
    queryKey: [...CODE_TABLE_KEY, idsKey, minutes, want],
    // 起点在每次查的时候现算，窗口跟着时间往后挪
    queryFn: () => api.mailLatestVerifications(ids, codeTableSince(minutes, Date.now()), want),
    enabled: !accountQuery.isPending && !block,
    // 一次都没读出来过、又出错时不再自动重查（不然报错每 4 秒闪一次），留「重试」；读出来过以后再出错照旧重查
    refetchInterval: (q) => (q.state.status === "error" && q.state.data === undefined ? false : CODE_TABLE_POLL_MS),
    // 窗口在后台时不重查，回到前台马上查一次（全局默认关掉了聚焦时重查）
    refetchOnWindowFocus: "always",
    staleTime: 0,
    gcTime: 0,
    // 邮箱有增减时先接着显示上一份，查好再换；换了时间窗口或种类时显示正在读取，不把旧条件的结果当成新的
    placeholderData: (previous, previousQuery) =>
      previousQuery?.queryKey[2] === minutes && previousQuery.queryKey[3] === want ? previous : undefined,
  });
  const table = useMemo(() => buildCodeTable(members, query.data ?? NO_ROWS), [members, query.data]);
  // 收到了的行换了顺序（收取中新行插到上面）以后约半秒内表格不接指针点击：指针下原来那一行的按钮已经换成相邻一行的，
  // 这时点下去会复制到别的邮箱的验证码、把别的邮箱标为已用。键盘照常；不因为指针停在表格上就停止重查。
  // 在绘制之前定下来，新的行画出来时就已经不接点击
  const order = useMemo(() => table.found.map((entry) => entry.account.id).join(","), [table.found]);
  const shownOrder = useRef(order);
  const [settling, setSettling] = useState(false);
  useLayoutEffect(() => {
    if (order === shownOrder.current) return;
    shownOrder.current = order;
    setSettling(true);
    const timer = setTimeout(() => setSettling(false), CODE_TABLE_SETTLE_MS);
    return () => clearTimeout(timer);
  }, [order]);
  const aliasesByAccount = useMemo(() => {
    const byAccount = new Map<number, MailAlias[]>();
    for (const alias of aliases) byAccount.set(alias.accountId, [...(byAccount.get(alias.accountId) ?? []), alias]);
    return byAccount;
  }, [aliases]);
  // 新查到的行马上按查到的时刻算「收到多久了」，之后每 5 秒重算
  const now = Math.max(useNow(AGE_TICK_MS), query.dataUpdatedAt);
  const [foundShown, setFoundShown] = useState(CODE_TABLE_CHUNK);
  const [waitingOpen, setWaitingOpen] = useState(false);
  const [waitingShown, setWaitingShown] = useState(CODE_TABLE_CHUNK);

  // 「收取这些邮箱」：正在收取（不管是谁发起的）、状态还没读到、范围里没有邮箱时不能点
  const status = useJobStatus();
  const { pending, start } = useStartReceive();
  const running = pending || !!status.data?.running;
  const receiveDisabled = !ids.length || running || status.isPending;
  // 选中的邮箱只收还在的那些
  const receiveScope: MailScope = scope.kind === "accounts" ? { kind: "accounts", ids } : scope;
  // 收取结束时马上再查一次，不等下一轮。打开以前就结束了的那次不算
  const completedId = status.data && !status.data.running ? status.data.id : null;
  const seenCompleted = useRef(completedId);
  useEffect(() => {
    if (completedId === seenCompleted.current) return;
    seenCompleted.current = completedId;
    if (completedId) void qc.invalidateQueries({ queryKey: CODE_TABLE_KEY });
  }, [completedId, qc]);

  const single = scope.kind === "accounts" && members.length === 1 ? members[0] : null;
  const scopeName = scope.kind === "group" ? (groups?.find((g) => g.id === scope.groupId)?.name ?? t("groups.ungrouped"))
    : scope.kind === "all" ? t("mail.codeTable.scopeAll")
    : single ? accountLabel(single) : t("mail.codeTable.scopeMany", { count: members.length });
  const summary = accountQuery.isPending || (query.isPending && !block) ? t("mail.codeTable.loading")
    : block?.key === "noScope" ? t("mail.codeTable.noScope")
    : block ? t("mail.codeTable.tooMany", { count: block.count })
    : query.data ? t("mail.codeTable.summary", { total: members.length, found: table.found.length })
    : t("mail.codeTable.error");

  // 写剪贴板放在点击的当下，前面不能有 await
  const copyWaiting = () => void copyText(addressLines(table.waiting), t("mail.codeTable.waitingCopied", { count: table.waiting.length }), t("accounts.copyFailed"));

  return <Dialog open onOpenChange={(open) => { if (!open) onClose(); }}>
    <DialogContent data-code-table showCloseButton={false} onCloseAutoFocus={returnFocus}
      className="flex max-h-[88dvh] flex-col gap-0 overflow-hidden p-0 sm:max-w-[800px]">
      <div className="airmail-stripe h-[3px] shrink-0" aria-hidden="true" />
      <DialogHeader className="shrink-0 gap-1 border-b px-5 py-3">
        <DialogTitle className="flex min-w-0 items-center gap-2 text-[15px] font-semibold">
          <Table2 className="size-4 shrink-0 text-primary" />{t("mail.codeTable.title")}
          <span data-code-scope className="min-w-0 truncate font-normal text-muted-foreground">· {scopeName}</span>
        </DialogTitle>
        <DialogDescription className="text-xs leading-relaxed">{t("mail.codeTable.description")}</DialogDescription>
      </DialogHeader>
      <div className="flex shrink-0 flex-wrap items-center gap-x-3 gap-y-2 border-b px-5 py-2 text-[12px]">
        <label className="flex items-center gap-1.5 text-muted-foreground">{t("mail.codeTable.window")}
          <select data-code-window value={minutes} onChange={(e) => setMinutes(pickWindow(e.target.value))}
            className="h-7 rounded-md border border-input bg-background px-1.5 text-[12px] text-foreground">
            {CODE_TABLE_WINDOWS.map((value) => <option key={value} value={value}>{t(`mail.codeTable.windows.${value}`)}</option>)}
          </select>
        </label>
        <label className="flex items-center gap-1.5 text-muted-foreground">{t("mail.codeTable.want")}
          <select data-code-want value={want} onChange={(e) => setWant(pickWant(e.target.value))}
            className="h-7 rounded-md border border-input bg-background px-1.5 text-[12px] text-foreground">
            {CODE_TABLE_WANTS.map((value) => <option key={value} value={value}>{t(`mail.codeTable.wants.${value}`)}</option>)}
          </select>
        </label>
        <span role="status" data-code-summary className="min-w-0 flex-1 truncate text-muted-foreground tabular-nums">{summary}</span>
        <Button type="button" size="sm" variant="outline" data-code-receive disabled={receiveDisabled} title={t("mail.codeTable.receiveHint")}
          onClick={() => start({ scope: receiveScope, folders: "incoming", mode: "sync" })}>
          {running ? <LoaderCircle className="animate-spin" /> : <Download />}{t(running ? "mail.codeTable.receiving" : "mail.codeTable.receive")}
        </Button>
      </div>
      <div className="scroll-thin min-h-0 flex-1 overflow-y-auto px-5 py-3">
        {query.isError && <p role="alert" data-code-error className="mb-2 text-[12px] text-destructive">
          {t("mail.codeTable.error")}：{errorMessage(query.error)}{" "}
          <button type="button" className="underline" onClick={() => void query.refetch()}>{t("common.retry")}</button>
        </p>}
        {query.data && !block && <>
          {table.found.length > 0 ? <table data-code-found className="w-full table-fixed border-collapse text-[12px]">
            <thead>
              <tr className="text-left text-[11px] text-muted-foreground">
                <th scope="col" className="w-[32%] pb-1 font-medium">{t("mail.codeTable.columns.mailbox")}</th>
                <th scope="col" className="w-[24%] pb-1 font-medium">{t("mail.codeTable.columns.via")}</th>
                <th scope="col" className="w-[20%] pb-1 font-medium">{t("mail.codeTable.columns.code")}</th>
                <th scope="col" className="w-[11%] pb-1 font-medium">{t("mail.codeTable.columns.age")}</th>
                <th scope="col" className="w-[13%] pb-1 font-medium"><span className="sr-only">{t("mail.codeTable.columns.used")}</span></th>
              </tr>
            </thead>
            <tbody data-settling={settling || undefined} className={cn(settling && "pointer-events-none")}>
              {table.found.slice(0, foundShown).map(({ account, row }) =>
                <FoundRow key={account.id} account={account} row={row} aliases={aliasesByAccount.get(account.id) ?? NO_ALIASES} now={now} />)}
            </tbody>
          </table> : <p data-code-none className="py-3 text-center text-[12px] text-muted-foreground">{t("mail.codeTable.none")}</p>}
          {table.found.length > foundShown && <MoreButton hidden={table.found.length - foundShown} onClick={() => setFoundShown((n) => n + CODE_TABLE_CHUNK)} />}
          {table.waiting.length > 0 ? <section data-code-waiting className="mt-3 rounded-lg border">
            <div className="flex items-center gap-2 px-3 py-1.5">
              <button type="button" data-code-waiting-toggle aria-expanded={waitingOpen} onClick={() => setWaitingOpen((open) => !open)}
                className="flex min-w-0 flex-1 items-center gap-1 text-left text-[12px] font-medium outline-none hover:text-primary focus-visible:ring-2 focus-visible:ring-ring/50">
                {waitingOpen ? <ChevronDown className="size-3.5 shrink-0" /> : <ChevronRight className="size-3.5 shrink-0" />}
                {t("mail.codeTable.waiting", { count: table.waiting.length })}
              </button>
              <Button type="button" size="xs" variant="ghost" data-code-copy-waiting onClick={copyWaiting}><Copy />{t("mail.codeTable.copyWaiting")}</Button>
            </div>
            {waitingOpen && <>
              <ul data-code-waiting-list className="grid grid-cols-[repeat(auto-fill,minmax(220px,1fr))] gap-x-4 gap-y-0.5 border-t px-3 py-2">
                {table.waiting.slice(0, waitingShown).map((account) =>
                  <li key={account.id} data-code-waiting-row={account.id} className="truncate font-mono text-[11.5px] text-muted-foreground"><bdi>{account.email}</bdi></li>)}
              </ul>
              {table.waiting.length > waitingShown && <div className="px-3 pb-2">
                <MoreButton hidden={table.waiting.length - waitingShown} onClick={() => setWaitingShown((n) => n + CODE_TABLE_CHUNK)} />
              </div>}
            </>}
          </section> : table.found.length > 0 && <p data-code-all-found className="mt-3 text-[12px] text-muted-foreground">{t("mail.codeTable.allFound")}</p>}
        </>}
        {block && <p data-code-block className="py-3 text-center text-[12px] text-muted-foreground">{summary}</p>}
      </div>
      <p data-code-clock-hint className="shrink-0 border-t px-5 py-2 text-[11px] leading-snug text-faint">{t("mail.codeTable.clockHint")}</p>
      <DialogFooter className="mx-0 mb-0 shrink-0 px-5 py-3">
        <Button type="button" variant="outline" onClick={onClose}>{t("common.close")}</Button>
      </DialogFooter>
    </DialogContent>
  </Dialog>;
}

/** 还有多少行没列出，点一下再列出一批 */
function MoreButton({ hidden, onClick }: { hidden: number; onClick(): void }) {
  const { t } = useTranslation();
  return <p className="mt-2 flex items-center gap-2 text-[11.5px] text-muted-foreground">
    <span data-code-hidden>{t("mail.codeTable.hidden", { count: hidden })}</span>
    <button type="button" data-code-more className="text-primary underline-offset-2 hover:underline" onClick={onClick}>
      {t("mail.codeTable.showMore", { count: Math.min(hidden, CODE_TABLE_CHUNK) })}
    </button>
  </p>;
}

/** 收到了的一行：邮箱地址（点一下复制）、寄给哪个别名、验证码或链接、收到多久了、标为已用 */
function FoundRow({ account, row, aliases, now }: { account: AccountDto; row: MailRow; aliases: readonly MailAlias[]; now: number }) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const via = aliasVia(row, row.email, aliases);
  const [ageText, ageOptions] = ageKey(mailAge(row.receivedAt, now));
  const copyLabel = t("mail.codeTable.copyAddress", { email: account.email });
  const sender = senderLabel(row.sender);
  return <tr data-code-row={account.id} data-mail-id={row.id} className="border-t align-middle">
    <td className="min-w-0 py-1.5 pr-2">
      <button type="button" data-copy-address title={copyLabel} aria-label={copyLabel}
        onClick={() => void copyText(account.email, t("mail.codeTable.addressCopied", { email: account.email }), t("accounts.copyFailed"))}
        className="-mx-1 block max-w-full truncate rounded px-1 text-left font-mono text-[11.5px] outline-none hover:bg-foreground/5 focus-visible:ring-2 focus-visible:ring-ring/50">
        <bdi>{account.email}</bdi>
      </button>
      <span className="block truncate text-[10.5px] text-faint" title={`${sender} · ${row.subject}`}><bdi>{sender}</bdi> · <bdi>{row.subject || t("mail.noSubject")}</bdi></span>
    </td>
    <td className="min-w-0 py-1.5 pr-2">
      {via ? <bdi data-code-via title={via.alias?.note ?? via.address} className="block truncate font-mono text-[11.5px] text-primary/80">{via.address}</bdi>
        : <span data-code-direct title={t("mail.codeTable.direct")} aria-label={t("mail.codeTable.direct")} className="text-faint">—</span>}
    </td>
    <td className="py-1.5 pr-2"><RowVerification row={row} className="items-start pr-0" /></td>
    <td className="py-1.5 pr-2 text-[11.5px] text-muted-foreground tabular-nums">
      <time data-code-age dateTime={isoTime(row.receivedAt)} title={fullTime(row.receivedAt) || undefined}>{t(ageText, ageOptions)}</time>
    </td>
    <td className="py-1.5 text-right">
      {account.usedAt !== null
        ? <span data-code-used className="rounded border px-1.5 py-0.5 text-[10.5px] text-muted-foreground">{t("mail.codeTable.used")}</span>
        : <Button type="button" size="xs" variant="ghost" data-code-mark-used aria-label={t("mail.codeTable.markUsedNamed", { email: account.email })}
            onClick={() => void setUsed(qc, [account.id], true)}><TicketCheck />{t("mail.codeTable.markUsed")}</Button>}
    </td>
  </tr>;
}
