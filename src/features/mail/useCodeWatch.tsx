// 等验证码在界面这一侧：开始、取消、记住时长，以及收到 mail://watch 事件以后怎么办。
// 等待状态放在 react-query 缓存里（WATCH_KEY）：界面刷新后先用 mailWatchStatus 恢复，之后靠每秒一次的事件更新。
// 等到的可能是验证码，也可能是只有验证链接的邮件；只等到链接时提示里另给「接着等验证码」。

import { useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import i18n from "@/i18n";
import { api, type AccountDto, type MailAlias, type MailRow, type WatchEvent, type WatchStatus, type WatchWant } from "@/ipc";
import { ACCOUNTS_KEY } from "@/hooks/useAccounts";
import { ALIASES_KEY } from "@/features/aliases/useAliases";
import { showError, toAppError } from "@/lib/errors";
import { useUi } from "@/stores/ui";
import { pickSeconds, WATCH_DEFAULT } from "./codeWatch";
import { markCodeCopied, markLinkUsed, recentCopiedIds } from "./copiedCodes";
import { openMailLink } from "./MailLinks";
import { copyMailCode, copyVerifyLink, showCodeToast, showLinkToast } from "./MailVerification";
import { NO_SEARCH } from "./mailSearch";
import { membersOf, openMailFromNotice, scopeOf, useReader } from "./useMailbox";

export const WATCH_KEY = ["mail-watch"] as const;
/** 上次选的等待时长（秒）存在这里 */
const SECONDS_KEY = "freemail.watch.seconds-v1";

export function rememberedSeconds(): number {
  try { return pickSeconds(localStorage.getItem(SECONDS_KEY)); } catch { return WATCH_DEFAULT; }
}

function rememberSeconds(seconds: number) {
  try { localStorage.setItem(SECONDS_KEY, String(seconds)); } catch { /* 存不下就只在这次用 */ }
}

interface WatchRequest { ids: number[]; seconds: number; recipient: string | null; want: WatchWant }
/** 上一次等的是什么，「重新等待」按它再来一次。界面没发起的（刷新前开始的）从进度事件里补上 */
let lastRequest: WatchRequest | null = null;
/** 开始命令还没回来：连按两次 Shift+R 不发两次 */
let starting = false;
/**
 * 已经结束的编号。开始前就到了的验证码一开始就能等到，结束事件可能比开始命令的结果先到，
 * 这时不能再把开始命令返回的状态写回缓存，否则等待条会一直挂着
 */
const ended = new Set<string>();

function markEnded(id: string) {
  ended.add(id);
  if (ended.size > 50) ended.delete(ended.values().next().value!);
}

/** 等待状态。`select` 只取需要的一部分（比如是不是在等），每秒的进度不会让整个列表重渲染 */
export function useWatchStatus<T = WatchStatus | null>(select?: (status: WatchStatus | null) => T) {
  return useQuery({ queryKey: WATCH_KEY, queryFn: api.mailWatchStatus, staleTime: Infinity, refetchOnWindowFocus: "always", select });
}

export async function startWatch(qc: QueryClient, request: WatchRequest) {
  if (starting) return;
  starting = true;
  rememberSeconds(request.seconds);
  // 先记下这一次：开始前就到了的邮件一开始就能等到，等到的事件可能比开始命令的结果先到，
  // 那时「接着等验证码」「重新等待」要拿到的是这一次的参数。没能开始就退回去
  const previous = lastRequest;
  lastRequest = request;
  try {
    const status = await api.mailWatchStart(request.ids, request.seconds, request.recipient, recentCopiedIds(), request.want);
    if (!ended.has(status.id)) {
      // 还在路上的状态查询可能比开始命令更晚返回：丢掉它的结果
      void qc.cancelQueries({ queryKey: WATCH_KEY });
      qc.setQueryData(WATCH_KEY, status);
    }
  } catch (e) {
    lastRequest = previous;
    showError(e, i18n.t("mail.watch.startFailed"));
    // 已经在等（比如刷新界面前开始的）：把等待条找回来
    if (toAppError(e).code === "busy") void qc.invalidateQueries({ queryKey: WATCH_KEY });
  } finally {
    starting = false;
  }
}

/** 组件里用：返回 start(邮箱, 秒数, 收件地址, 等什么)，不给等什么时验证码或验证链接都算 */
export function useStartWatch() {
  const qc = useQueryClient();
  return (ids: number[], seconds: number, recipient: string | null, want: WatchWant = "any") =>
    void startWatch(qc, { ids, seconds, recipient, want });
}

export function cancelWatch(qc: QueryClient) {
  const status = qc.getQueryData<WatchStatus | null>(WATCH_KEY);
  if (status) void api.mailWatchCancel(status.id).catch((e) => showError(e));
}

/**
 * 打开等到的那封邮件。它在当前范围里时留在这个范围，清掉搜索条件和收件地址筛选、切到「全部邮件」
 * （等的时候没限定收件地址，等到的可能不是寄给筛选里那个地址的）；
 * 不在时（等待期间换了范围）回到全部收件箱，和点了新邮件通知一样。
 */
export function openFoundMail(qc: QueryClient, mail: MailRow) {
  const ui = useUi.getState();
  const scope = scopeOf(ui.selectedIds, ui.groupMailbox);
  const accounts = qc.getQueryData<AccountDto[]>(ACCOUNTS_KEY) ?? [];
  if (!membersOf(accounts, scope).some((account) => account.id === mail.accountId)) {
    openMailFromNotice(qc, mail);
    return;
  }
  // 等到以后打开的算点开：照旧立刻标已读
  useReader.setState((s) => ({ folder: "all", recipient: null, search: NO_SEARCH, cleared: s.cleared + 1, jumps: s.jumps + 1,
    selected: { scope: JSON.stringify([scope, "all"]), row: mail, by: "pointer" } }));
  // 列表要重新取：手里的旧结果还没有这封新邮件
  void qc.resetQueries({ queryKey: ["mail-list"] });
  void qc.invalidateQueries({ queryKey: ACCOUNTS_KEY });
}

/** 「重新等待」按钮：照上一次的邮箱、时长、收件地址和等待目标再等一次 */
function retryAction(qc: QueryClient) {
  const again = lastRequest;
  return again ? { label: i18n.t("mail.watch.retry"), onClick: () => void startWatch(qc, again) } : undefined;
}

/**
 * 等待条要收起了：焦点还在条里（比如用键盘按了「取消」）时交给旁边的「更多收取方式」按钮，不让它掉到页面最外层。
 * 要在清空缓存之前看：条一卸载就看不出焦点原来在不在里面了
 */
function moveFocusOffStrip() {
  if (!(document.activeElement instanceof Element) || !document.activeElement.closest("[data-code-watch]")) return;
  const next = document.querySelector<HTMLElement>("[data-receive-more]:not(:disabled)") ?? document.querySelector<HTMLElement>("[data-mail-list]");
  next?.focus();
}

/** mail://watch 事件，在 useApiEvents 里订阅 */
export function handleWatchEvent(qc: QueryClient, event: WatchEvent) {
  const t = i18n.t.bind(i18n);
  // 事件比还在路上的状态查询新：丢掉查询的结果，免得把已经结束的等待写回来
  void qc.cancelQueries({ queryKey: WATCH_KEY });
  if (event.state === "running") {
    if (ended.has(event.id)) return;
    const { id, ids, recipient, seconds, left, want, dropped } = event;
    const status: WatchStatus = { id, ids, recipient, seconds, left, want, dropped };
    qc.setQueryData(WATCH_KEY, status);
    lastRequest = { ids, seconds, recipient, want };
    return;
  }
  markEnded(event.id);
  // 缓存里已经是下一次了就不动它
  const current = qc.getQueryData<WatchStatus | null>(WATCH_KEY);
  if (!current || current.id === event.id) {
    moveFocusOffStrip();
    qc.setQueryData(WATCH_KEY, null);
  }
  // 等的过程中每次收取都会记到账号上；外壳只在界面看得到的几项变了时通知，这里结束时再取一次账号兜底（等到了的在 openFoundMail 里取）
  if (event.state !== "found") void qc.invalidateQueries({ queryKey: ACCOUNTS_KEY });
  switch (event.state) {
    case "found": {
      const { mail, code, copied, earlier } = event;
      openFoundMail(qc, mail);
      const aliases = qc.getQueryData<MailAlias[]>(ALIASES_KEY) ?? [];
      if (code) {
        if (copied) markCodeCopied(mail.id);
        // 别的平台没有在后台复制：提示里的「复制」本身就是一次点击，有的网页视图只在这时允许写剪贴板
        showCodeToast({ row: mail, aliases, copied, earlier, onCopy: copied ? undefined : () => void copyMailCode(code, mail.id) });
        return;
      }
      const link = mail.link;
      if (!link) return;
      if (copied) markLinkUsed(mail.id);
      // 只等到验证链接：macOS 上已经在后台复制好，主按钮用浏览器打开；别的平台主按钮复制，靠这次点击写剪贴板。
      // 副按钮照上一次的邮箱、时长、收件地址接着等，只是这回只等验证码。这封也记进跳过名单：
      // 关了「打开邮件时标为已读」时它还是未读，不记的话之后再等验证码或验证链接，会马上又把它当成刚到的
      const request = lastRequest;
      showLinkToast({
        row: mail, aliases, copied, earlier,
        action: copied
          ? { label: t("mail.openLink"), onClick: () => { markLinkUsed(mail.id); openMailLink(link); } }
          : { label: t("mail.watch.copyLink"), onClick: () => void copyVerifyLink(link, mail.id) },
        cancel: request ? {
          label: t("mail.watch.waitCode"),
          onClick: () => { markLinkUsed(mail.id); void startWatch(qc, { ...request, want: "code" }); },
        } : undefined,
      });
      return;
    }
    case "timeout": {
      // 按这次等的是什么来写。lastRequest 随每秒的进度事件更新，超时这时就是刚结束的这一次
      const codeOnly = lastRequest?.want === "code";
      toast.info(t(codeOnly ? "mail.watch.timeout" : "mail.watch.timeoutAny"), {
        id: "code-watch", duration: 10_000,
        description: event.skipped > 0
          ? t(codeOnly ? "mail.watch.clockHintCode" : "mail.watch.clockHint", { count: event.skipped })
          : t(codeOnly ? "mail.watch.timeoutHint" : "mail.watch.timeoutAnyHint"),
        action: retryAction(qc),
      });
      return;
    }
    case "failed":
      toast.error(t("mail.watch.failed"), {
        id: "code-watch", duration: 15_000,
        description: <span data-watch-failed className="grid gap-0.5">
          <span>{event.reason}</span>
          {event.errors.map((error) => <span key={error.accountId} className="break-words"><bdi>{error.email}</bdi>：{error.message}</span>)}
        </span>,
        action: retryAction(qc),
      });
      return;
    case "cancelled":
      return;
  }
}
