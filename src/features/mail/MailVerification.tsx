// 从邮件里认出的验证码和验证链接：邮件列表每行右侧的小标签，和阅读窗格邮件头里的一栏；
// 还有一键复制当前范围最新的验证码或验证链接，以及它们和「等验证码」共用的提示。
// 识别在后端收信时完成，这里只管显示和复制。复制或打开过验证链接的邮件记进跳过名单（markLinkUsed），
// 下次等验证码时不会把它当成刚到的；等到链接以后点了「接着等验证码」的也记（见 useCodeWatch）；正文里的普通链接不记。

import type { MouseEvent as ReactMouseEvent } from "react";
import { Copy, ExternalLink, Link2 } from "lucide-react";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";
import i18n from "@/i18n";
import { api, type MailAlias, type MailRow } from "@/ipc";
import { showError } from "@/lib/errors";
import { ageKey, isStaleCode, mailAge } from "@/lib/mailTime";
import { cn } from "@/lib/utils";
import { copyMailLink, openMailLink } from "./MailLinks";
import { isCodeCopied, markCodeCopied, markLinkUsed, useCopiedCodes } from "./copiedCodes";
import { codeSource, findLatestCode, findLatestLink, NoRecentCode, NoRecentLink, type LatestCodeArgs } from "./latestCode";

type Found = Pick<MailRow, "id" | "code" | "link">;

/** 复制验证码。按敏感内容写剪贴板：剪贴板历史一类的工具不会把它记下来。复制成了记进「已复制」 */
export async function copyMailCode(code: string, mailId: number) {
  try {
    await api.copySensitive(code);
    markCodeCopied(mailId);
    toast.success(i18n.t("mail.codeCopied", { code }), { position: "top-center", duration: 1600 });
  } catch (e) { showError(e, i18n.t("accounts.copyFailed")); }
}

/** 复制验证链接（等到链接时提示里的「复制链接」）。按敏感内容写剪贴板；复制成了记进跳过名单 */
export async function copyVerifyLink(link: string, mailId: number) {
  try {
    await api.copySensitive(link);
    markLinkUsed(mailId);
    toast.success(i18n.t("mail.latestLink.copied"), { position: "top-center", duration: 1600 });
  } catch (e) { showError(e, i18n.t("mail.linkCopyFailed")); }
}

/** 一键复制和等验证码的提示共用一个位置：连着按时替换上一条，不叠加 */
const CODE_TOAST = "latest-code";

export type ToastButton = { label: string; onClick: (event: ReactMouseEvent<HTMLButtonElement>) => void };

/** 验证码和验证链接两种提示共用的版式：标题，来自哪个地址、收到多久，开始前就到了的说明，需要核对时的提醒 */
function showVerifyToast({ title, row, aliases, earlier, warning, action, cancel, duration }: {
  title: string;
  row: MailRow;
  aliases: readonly MailAlias[];
  earlier: boolean;
  /** 需要核对时的提醒（之前复制过、较早的）；有它时用警告样式 */
  warning: string | null;
  action?: ToastButton;
  cancel?: ToastButton;
  duration: number;
}) {
  const t = i18n.t.bind(i18n);
  const { mailbox, via } = codeSource(row, aliases);
  const [ageText, ageOptions] = ageKey(mailAge(row.receivedAt, Date.now()));
  const age = t(ageText, ageOptions);
  const lines = [via ? t("mail.latestCode.fromAlias", { address: via, email: mailbox, age }) : t("mail.latestCode.from", { address: mailbox, age })];
  if (earlier) lines.push(t("mail.watch.earlier"));
  if (warning) lines.push(warning);
  const show = warning ? toast.warning : toast.success;
  show(title, {
    id: CODE_TOAST,
    position: "top-center",
    description: <span data-code-toast className="grid gap-0.5">{lines.map((line) => <span key={line}>{line}</span>)}</span>,
    action,
    cancel,
    duration,
  });
}

export interface CodeToast {
  row: MailRow;
  aliases: readonly MailAlias[];
  /** 已经复制好了 */
  copied: boolean;
  /** 这封之前复制过 */
  repeat?: boolean;
  /** 等验证码时，这封是开始等待前就到了的 */
  earlier?: boolean;
  /** 还没复制时提示里的「复制」按钮 */
  onCopy?: () => void;
  /** 提醒核对时提示里的「收取」按钮：收一次当前范围的来信 */
  onReceive?: () => void;
}

/**
 * 找到验证码以后的提示：验证码、来自哪个地址、收到多久了。这封之前复制过、或者超过 10 分钟时提醒一句，
 * 并给一个「收取」按钮：新邮件可能还没收下来。
 */
export function showCodeToast({ row, aliases, copied, repeat = false, earlier = false, onCopy, onReceive }: CodeToast) {
  const t = i18n.t.bind(i18n);
  const stale = !repeat && isStaleCode(row.receivedAt, Date.now());
  const warning = repeat ? t("mail.latestCode.repeat") : stale ? t("mail.latestCode.stale") : null;
  const copyAction = !copied && onCopy ? { label: t("mail.watch.copy"), onClick: onCopy } : undefined;
  const action = copyAction ?? (warning && onReceive ? { label: t("mail.latestCode.receive"), onClick: onReceive } : undefined);
  showVerifyToast({
    title: t(copied ? "mail.codeCopied" : "mail.watch.found", { code: row.code }),
    row, aliases, earlier, warning, action,
    // 等到了还没复制：留久一点等人点「复制」
    duration: copyAction ? 20_000 : action ? 4000 : 3500,
  });
}

export interface LinkToast {
  row: MailRow;
  aliases: readonly MailAlias[];
  /** 已经复制好了 */
  copied: boolean;
  /** 等验证码时，这封是开始等待前就到了的 */
  earlier?: boolean;
  /** 较早时提示里的「收取」按钮：收一次当前范围的来信。给了 action 时不用它 */
  onReceive?: () => void;
  /** 等到链接时的主按钮（用浏览器打开或复制链接） */
  action?: ToastButton;
  /** 等到链接时的副按钮（接着等验证码） */
  cancel?: ToastButton;
}

/**
 * 找到验证链接以后的提示：来自哪个地址、收到多久了；超过 10 分钟时提醒核对。
 * 不给「之前复制过」的提醒：那份记录是验证码的，链接复制过没有不影响要不要用它。
 */
export function showLinkToast({ row, aliases, copied, earlier = false, onReceive, action, cancel }: LinkToast) {
  const t = i18n.t.bind(i18n);
  const warning = isStaleCode(row.receivedAt, Date.now()) ? t("mail.latestLink.stale") : null;
  const receive = !action && warning && onReceive ? { label: t("mail.latestCode.receive"), onClick: onReceive } : undefined;
  showVerifyToast({
    title: t(copied ? "mail.latestLink.copied" : "mail.watch.foundLink"),
    row, aliases, earlier, warning, action: action ?? receive, cancel,
    // 等到了：留久一点等人点按钮
    duration: action || cancel ? 20_000 : receive ? 4000 : 3500,
  });
}

/**
 * 当前范围最近的邮件里没有验证码或验证链接：提示并给「收取」。
 * 和等到验证链接的提示共用一个编号，旧提示还在时提示条库把新内容合并进去，没写的键沿用旧值，
 * 所以副按钮（接着等验证码）和停留时间要明写成空，不然会留在这条提示上
 */
function showNoneToast(title: string, hint: string, onReceive: () => void) {
  toast.info(title, {
    id: CODE_TOAST, position: "top-center", description: hint,
    action: { label: i18n.t("mail.latestCode.receive"), onClick: onReceive },
    cancel: undefined, duration: undefined,
  });
}

/**
 * 复制当前范围最新的验证码。第一句就调用写剪贴板，中间不能有 await：
 * 有的网页视图只在按键或点击的当下允许写剪贴板，内容等查出来再交付。
 * `onReceive` 是提示里「收取」按钮做的事：收一次来信。验证码只在来信里，看着已发送时也不能借用 R（R 收的是已发送）。
 */
export async function copyLatestCode(args: LatestCodeArgs & { aliases: readonly MailAlias[]; onReceive: () => void }) {
  const found = findLatestCode((...request) => api.mailList(...request), args);
  try {
    await api.copySensitive(found.then((row) => row.code));
    const row = await found;
    const repeat = isCodeCopied(row.id);
    markCodeCopied(row.id);
    showCodeToast({ row, aliases: args.aliases, copied: true, repeat, onReceive: args.onReceive });
  } catch (e) {
    if (e instanceof NoRecentCode) {
      showNoneToast(i18n.t("mail.latestCode.none"), i18n.t("mail.latestCode.noneHint"), args.onReceive);
      return;
    }
    showError(e, i18n.t("accounts.copyFailed"));
  }
}

/**
 * 复制当前范围最新的验证链接（Shift+L、命令面板）。和 copyLatestCode 一样，第一句就调用写剪贴板，中间不能有 await。
 * 链接按敏感内容写剪贴板；复制成了记进跳过名单。
 */
export async function copyLatestLink(args: LatestCodeArgs & { aliases: readonly MailAlias[]; onReceive: () => void }) {
  const found = findLatestLink((...request) => api.mailList(...request), args);
  try {
    await api.copySensitive(found.then((row) => row.link));
    const row = await found;
    markLinkUsed(row.id);
    showLinkToast({ row, aliases: args.aliases, copied: true, onReceive: args.onReceive });
  } catch (e) {
    if (e instanceof NoRecentLink) {
      showNoneToast(i18n.t("mail.latestLink.none"), i18n.t("mail.latestLink.noneHint"), args.onReceive);
      return;
    }
    // 和 Shift+C 一样只说复制失败，原因写在说明里。不能借用「请在邮件链接列表中选择」那句：
    // 这里没有打开邮件，看不到链接列表；查本机邮件出错也走到这里
    showError(e, i18n.t("accounts.copyFailed"));
  }
}

/**
 * 邮件列表一行右侧的标签：点验证码就复制，不用打开邮件；只有验证链接时点一下复制链接。复制过的验证码标签变淡。
 * 点了链接标签的邮件记进跳过名单，下次等验证码时不算。取码表里也用它，`className` 调整排版
 */
export function RowVerification({ row, className }: { row: Found; className?: string }) {
  const { t } = useTranslation();
  const { id, code, link } = row;
  const copied = useCopiedCodes((s) => s.ids.has(id));
  if (!code && !link) return null;
  return <span className={cn("flex shrink-0 flex-col items-end justify-center gap-1 pr-2.5", className)}>
    {code && <button type="button" data-mail-code={code} data-copied={copied || undefined} title={t(copied ? "mail.codeCopiedBefore" : "mail.codeCopy")}
      aria-label={t(copied ? "mail.codeCopyNamedAgain" : "mail.codeCopyNamed", { code })}
      onClick={() => void copyMailCode(code, id)}
      className={cn("rounded-md border border-primary/25 bg-primary/[0.07] px-1.5 py-0.5 font-mono text-[12px] leading-4 font-semibold tracking-wide text-primary tabular-nums outline-none hover:bg-primary/15 focus-visible:ring-2 focus-visible:ring-ring/50",
        copied && "border-dashed opacity-60")}>{code}</button>}
    {link && <button type="button" data-mail-link title={link} aria-label={t("mail.verifyLinkCopy")} onClick={() => { markLinkUsed(id); void copyMailLink(link); }}
      className="flex items-center gap-1 rounded-md border px-1.5 py-0.5 text-[10.5px] leading-4 font-medium text-muted-foreground outline-none hover:bg-foreground/5 focus-visible:ring-2 focus-visible:ring-ring/50"><Link2 className="size-3" />{t("mail.verifyLink")}</button>}
  </span>;
}

/** 阅读窗格邮件头里的一栏：验证码可以复制，验证链接可以复制或用浏览器打开（复制或打开过的记进跳过名单）。 */
export function VerificationPanel({ row }: { row: Found }) {
  const { t } = useTranslation();
  const { id, code, link } = row;
  if (!code && !link) return null;
  const action = "flex shrink-0 items-center gap-1 rounded px-1.5 py-0.5 text-[11px] font-medium text-primary hover:bg-primary/10";
  return <div data-mail-verification className="flex flex-wrap items-center gap-x-5 gap-y-1.5 rounded-lg border border-primary/20 bg-primary/[0.045] px-3 py-2 text-[12px]">
    {code && <p className="flex items-center gap-2"><span className="text-faint">{t("mail.code")}</span>
      <bdi dir="ltr" data-mail-code={code} className="font-mono text-[17px] leading-6 font-semibold tracking-[0.12em] text-primary tabular-nums">{code}</bdi>
      <button type="button" className={action} onClick={() => void copyMailCode(code, id)}><Copy className="size-3" />{t("mail.codeCopy")}</button></p>}
    {link && <p className="flex min-w-0 flex-[1_1_380px] items-center gap-2"><span className="shrink-0 text-faint">{t("mail.verifyLink")}</span>
      <bdi dir="ltr" title={link} className="min-w-0 flex-1 truncate font-mono text-[11px]">{link}</bdi>
      <button type="button" title={link} className={action} onClick={() => { markLinkUsed(id); void copyMailLink(link); }}><Copy className="size-3" />{t("mail.copyLink")}</button>
      <button type="button" title={link} className={action} onClick={() => { markLinkUsed(id); openMailLink(link); }}><ExternalLink className="size-3" />{t("mail.openLink")}</button></p>}
  </div>;
}
