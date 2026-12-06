// 从邮件里认出的验证码和验证链接：邮件列表每行右侧的小标签，和阅读窗格邮件头里的一栏。
// 识别在后端收信时完成，这里只管显示和复制。

import { Copy, ExternalLink, Link2 } from "lucide-react";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";
import i18n from "@/i18n";
import { api, type MailRow } from "@/ipc";
import { showError } from "@/lib/errors";
import { copyMailLink, openMailLink } from "./MailLinks";

type Found = Pick<MailRow, "code" | "link">;

/** 复制验证码。按敏感内容写剪贴板：剪贴板历史一类的工具不会把它记下来。 */
export async function copyMailCode(code: string) {
  try {
    await api.copySensitive(code);
    toast.success(i18n.t("mail.codeCopied", { code }), { position: "top-center", duration: 1600 });
  } catch (e) { showError(e, i18n.t("accounts.copyFailed")); }
}

/** 邮件列表一行右侧的标签：点验证码就复制，不用打开邮件；只有验证链接时点一下复制链接。 */
export function RowVerification({ row }: { row: Found }) {
  const { t } = useTranslation();
  const { code, link } = row;
  if (!code && !link) return null;
  return <span className="flex shrink-0 flex-col items-end justify-center gap-1 pr-2.5">
    {code && <button type="button" data-mail-code={code} title={t("mail.codeCopy")} aria-label={t("mail.codeCopyNamed", { code })}
      onClick={() => void copyMailCode(code)}
      className="rounded-md border border-primary/25 bg-primary/[0.07] px-1.5 py-0.5 font-mono text-[12px] leading-4 font-semibold tracking-wide text-primary tabular-nums outline-none hover:bg-primary/15 focus-visible:ring-2 focus-visible:ring-ring/50">{code}</button>}
    {link && <button type="button" data-mail-link title={link} aria-label={t("mail.verifyLinkCopy")} onClick={() => void copyMailLink(link)}
      className="flex items-center gap-1 rounded-md border px-1.5 py-0.5 text-[10.5px] leading-4 font-medium text-muted-foreground outline-none hover:bg-foreground/5 focus-visible:ring-2 focus-visible:ring-ring/50"><Link2 className="size-3" />{t("mail.verifyLink")}</button>}
  </span>;
}

/** 阅读窗格邮件头里的一栏：验证码可以复制，验证链接可以复制或用浏览器打开。 */
export function VerificationPanel({ row }: { row: Found }) {
  const { t } = useTranslation();
  const { code, link } = row;
  if (!code && !link) return null;
  const action = "flex shrink-0 items-center gap-1 rounded px-1.5 py-0.5 text-[11px] font-medium text-primary hover:bg-primary/10";
  return <div data-mail-verification className="flex flex-wrap items-center gap-x-5 gap-y-1.5 rounded-lg border border-primary/20 bg-primary/[0.045] px-3 py-2 text-[12px]">
    {code && <p className="flex items-center gap-2"><span className="text-faint">{t("mail.code")}</span>
      <bdi dir="ltr" data-mail-code={code} className="font-mono text-[17px] leading-6 font-semibold tracking-[0.12em] text-primary tabular-nums">{code}</bdi>
      <button type="button" className={action} onClick={() => void copyMailCode(code)}><Copy className="size-3" />{t("mail.codeCopy")}</button></p>}
    {link && <p className="flex min-w-0 flex-[1_1_380px] items-center gap-2"><span className="shrink-0 text-faint">{t("mail.verifyLink")}</span>
      <bdi dir="ltr" title={link} className="min-w-0 flex-1 truncate font-mono text-[11px]">{link}</bdi>
      <button type="button" title={link} className={action} onClick={() => void copyMailLink(link)}><Copy className="size-3" />{t("mail.copyLink")}</button>
      <button type="button" title={link} className={action} onClick={() => openMailLink(link)}><ExternalLink className="size-3" />{t("mail.openLink")}</button></p>}
  </div>;
}
