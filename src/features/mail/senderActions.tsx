// 按发件人操作：复制发件地址、只看这个发件人的邮件。邮件列表的右键菜单和阅读窗格的发件人那一行共用。
// 地址一律用 senderAddress 取：只认真实地址、不看名字，取不到（只有名字或写法不规范）时两个入口都不可用。

import { Copy, UserRoundSearch } from "lucide-react";
import { useTranslation } from "react-i18next";
import i18n from "@/i18n";
import type { MailRow } from "@/ipc";
import { Button } from "@/components/ui/button";
import { copyText } from "@/lib/clipboard";
import { senderAddress } from "@/lib/mailAddress";
import { useReader } from "./useMailbox";

/** 复制发件地址。发件地址不算敏感数据，不走 copySensitive */
export function copySenderAddress(address: string): void {
  void copyText(address, i18n.t("mail.senderMenu.copied", { address }), i18n.t("mail.senderMenu.copyFailed"));
}

/** 只看这个发件地址发来的邮件，和现有的搜索与筛选同时生效 */
export function showOnlySender(address: string): void {
  useReader.getState().setSearch({ from: address });
}

/** 阅读窗格发件人那一行后面的两个小按钮。已发送的邮件只给复制 */
export function SenderActions({ row }: { row: MailRow }) {
  const { t } = useTranslation();
  const address = senderAddress(row.sender);
  // 取不到地址时不用 disabled：鼠标停留时说明仍然看得到
  const blocked = address === null;
  const note = t("mail.senderMenu.noAddress");
  return <span data-sender-actions className="-my-1 flex shrink-0 items-center">
    <Button type="button" variant="ghost" size="icon-xs" data-sender-copy aria-disabled={blocked || undefined}
      aria-label={address ? t("mail.senderMenu.copyHint", { address }) : t("mail.senderMenu.copy")} title={address ? t("mail.senderMenu.copyHint", { address }) : note}
      className="text-muted-foreground aria-disabled:opacity-45" onClick={() => { if (address) copySenderAddress(address); }}><Copy /></Button>
    {row.kind !== "sent" && <Button type="button" variant="ghost" size="icon-xs" data-sender-only aria-disabled={blocked || undefined}
      aria-label={address ? t("mail.senderMenu.onlyHint", { address }) : t("mail.senderMenu.only")} title={address ? t("mail.senderMenu.onlyHint", { address }) : note}
      className="text-muted-foreground aria-disabled:opacity-45" onClick={() => { if (address) showOnlySender(address); }}><UserRoundSearch /></Button>}
  </span>;
}
