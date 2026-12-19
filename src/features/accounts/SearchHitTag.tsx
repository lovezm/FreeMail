// 侧栏搜索的命中原因：账号行和组头行尾的小标记。行高固定（虚拟滚动靠它排布），标记和通道标记一样高，不占新的一行。

import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import type { SearchReason } from "@/lib/account";
import { cn } from "@/lib/utils";

/** 标记上的两个字和鼠标停留时的完整原因 */
export function searchHitText(t: TFunction, reason: SearchReason): { tag: string; title: string } {
  switch (reason.kind) {
    case "alias":
      return reason.alias.kind === "domain"
        ? { tag: t("accounts.searchHit.domain"), title: t("accounts.searchHit.domainTitle", { rule: reason.alias.address }) }
        : { tag: t("accounts.searchHit.alias"), title: t("accounts.searchHit.aliasTitle", { address: reason.alias.address }) };
    case "plus":
      return { tag: t("accounts.searchHit.plus"), title: t("accounts.searchHit.plusTitle", { address: reason.address }) };
    case "domain":
      return { tag: t("accounts.searchHit.domain"), title: t("accounts.searchHit.domainVia", { rule: reason.rule, address: reason.address }) };
    case "group":
      return { tag: t("accounts.searchHit.group"), title: t("accounts.searchHit.groupTitle") };
  }
}

/** 读屏读完整原因，不读两个字的简写 */
export function SearchHitTag({ reason, className }: { reason: SearchReason; className?: string }) {
  const { t } = useTranslation();
  const { tag, title } = searchHitText(t, reason);
  return (
    <span data-search-hit={reason.kind} role="img" aria-label={title} title={title}
      className={cn("inline-flex h-4 shrink-0 items-center rounded-[4px] bg-primary/10 px-1 text-[10px] leading-none font-medium text-primary", className)}>
      {tag}
    </span>
  );
}
