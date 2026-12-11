// 从邮件里认出的验证码和验证链接：邮件列表每行右侧的小标签，和阅读窗格邮件头里的一栏；
// 还有一键复制当前范围最新的验证码，以及它和「等验证码」共用的提示。
// 识别在后端收信时完成，这里只管显示和复制。

import { Copy, ExternalLink, Link2 } from "lucide-react";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";
import i18n from "@/i18n";
import { api, type MailAlias, type MailRow } from "@/ipc";
import { showError } from "@/lib/errors";
import { ageKey, isStaleCode, mailAge } from "@/lib/mailTime";
import { cn } from "@/lib/utils";
import { copyMailLink, openMailLink } from "./MailLinks";
import { isCodeCopied, markCodeCopied, useCopiedCodes } from "./copiedCodes";
import { codeSource, findLatestCode, NoRecentCode, type LatestCodeArgs } from "./latestCode";

type Found = Pick<MailRow, "id" | "code" | "link">;

/** 复制验证码。按敏感内容写剪贴板：剪贴板历史一类的工具不会把它记下来。复制成了记进「已复制」 */
export async function copyMailCode(code: string, mailId: number) {
  try {
    await api.copySensitive(code);
    markCodeCopied(mailId);
    toast.success(i18n.t("mail.codeCopied", { code }), { position: "top-center", duration: 1600 });
  } catch (e) { showError(e, i18n.t("accounts.copyFailed")); }
}

/** 一键复制和等验证码的提示共用一个位置：连着按时替换上一条，不叠加 */
const CODE_TOAST = "latest-code";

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
  const now = Date.now();
  const { mailbox, via } = codeSource(row, aliases);
  const [ageText, ageOptions] = ageKey(mailAge(row.receivedAt, now));
  const age = t(ageText, ageOptions);
  const stale = !repeat && isStaleCode(row.receivedAt, now);
  const lines = [via ? t("mail.latestCode.fromAlias", { address: via, email: mailbox, age }) : t("mail.latestCode.from", { address: mailbox, age })];
  if (earlier) lines.push(t("mail.watch.earlier"));
  if (repeat) lines.push(t("mail.latestCode.repeat"));
  else if (stale) lines.push(t("mail.latestCode.stale"));
  const warn = repeat || stale;
  const copyAction = !copied && onCopy ? { label: t("mail.watch.copy"), onClick: onCopy } : undefined;
  const action = copyAction ?? (warn && onReceive ? { label: t("mail.latestCode.receive"), onClick: onReceive } : undefined);
  const show = warn ? toast.warning : toast.success;
  show(t(copied ? "mail.codeCopied" : "mail.watch.found", { code: row.code }), {
    id: CODE_TOAST,
    position: "top-center",
    description: <span data-code-toast className="grid gap-0.5">{lines.map((line) => <span key={line}>{line}</span>)}</span>,
    action,
    // 等到了还没复制：留久一点等人点「复制」
    duration: copyAction ? 20_000 : action ? 4000 : 3500,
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
      toast.info(i18n.t("mail.latestCode.none"), { id: CODE_TOAST, position: "top-center", description: i18n.t("mail.latestCode.noneHint"),
        action: { label: i18n.t("mail.latestCode.receive"), onClick: args.onReceive } });
      return;
    }
    showError(e, i18n.t("accounts.copyFailed"));
  }
}

/** 邮件列表一行右侧的标签：点验证码就复制，不用打开邮件；只有验证链接时点一下复制链接。复制过的验证码标签变淡 */
export function RowVerification({ row }: { row: Found }) {
  const { t } = useTranslation();
  const { id, code, link } = row;
  const copied = useCopiedCodes((s) => s.ids.has(id));
  if (!code && !link) return null;
  return <span className="flex shrink-0 flex-col items-end justify-center gap-1 pr-2.5">
    {code && <button type="button" data-mail-code={code} data-copied={copied || undefined} title={t(copied ? "mail.codeCopiedBefore" : "mail.codeCopy")}
      aria-label={t(copied ? "mail.codeCopyNamedAgain" : "mail.codeCopyNamed", { code })}
      onClick={() => void copyMailCode(code, id)}
      className={cn("rounded-md border border-primary/25 bg-primary/[0.07] px-1.5 py-0.5 font-mono text-[12px] leading-4 font-semibold tracking-wide text-primary tabular-nums outline-none hover:bg-primary/15 focus-visible:ring-2 focus-visible:ring-ring/50",
        copied && "border-dashed opacity-60")}>{code}</button>}
    {link && <button type="button" data-mail-link title={link} aria-label={t("mail.verifyLinkCopy")} onClick={() => void copyMailLink(link)}
      className="flex items-center gap-1 rounded-md border px-1.5 py-0.5 text-[10.5px] leading-4 font-medium text-muted-foreground outline-none hover:bg-foreground/5 focus-visible:ring-2 focus-visible:ring-ring/50"><Link2 className="size-3" />{t("mail.verifyLink")}</button>}
  </span>;
}

/** 阅读窗格邮件头里的一栏：验证码可以复制，验证链接可以复制或用浏览器打开。 */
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
      <button type="button" title={link} className={action} onClick={() => void copyMailLink(link)}><Copy className="size-3" />{t("mail.copyLink")}</button>
      <button type="button" title={link} className={action} onClick={() => openMailLink(link)}><ExternalLink className="size-3" />{t("mail.openLink")}</button></p>}
  </div>;
}
