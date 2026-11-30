import { useEffect, useMemo, useState } from "react";
import { Loader2, Trash2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  AlertDialog,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogMedia,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { useAccounts } from "@/hooks/useAccounts";
import { useUi } from "@/stores/ui";
import { removeAccounts } from "./actions";

/** 最多列出几个待删除的邮箱地址，其余用“等 N 个”概括 */
const PREVIEW_LIMIT = 4;

/** 删除账号前的二次确认。由 useUi.requestRemove(ids) 打开，批量时写明数量。 */
export function RemoveAccountsDialog() {
  const { t } = useTranslation();
  const target = useUi((state) => state.removeTarget);
  const clearRemove = useUi((state) => state.clearRemove);
  const { data: accounts } = useAccounts();
  const [busy, setBusy] = useState(false);

  // 关闭动画期间 target 已经清空，这里留住最后一次的内容，避免文字闪掉
  const [shown, setShown] = useState<number[]>([]);
  useEffect(() => {
    if (target) setShown(target);
  }, [target]);

  const emails = useMemo(() => {
    const wanted = new Set(shown);
    return (accounts ?? []).filter((account) => wanted.has(account.id)).map((account) => account.email);
  }, [accounts, shown]);

  const count = shown.length;
  // 只多出一个时直接列全，不写“以及另外 1 个”
  const listed = emails.length <= PREVIEW_LIMIT + 1 ? emails : emails.slice(0, PREVIEW_LIMIT);

  const confirm = async () => {
    if (!target) return;
    setBusy(true);
    await removeAccounts(target);
    setBusy(false);
    clearRemove();
  };

  return (
    <AlertDialog
      open={target !== null}
      onOpenChange={(open) => {
        if (!open && !busy) clearRemove();
      }}
    >
      <AlertDialogContent className="data-[size=default]:sm:max-w-[400px]">
        <AlertDialogHeader>
          <AlertDialogMedia className="bg-destructive/10 text-destructive">
            <Trash2 className="size-5" />
          </AlertDialogMedia>
          <AlertDialogTitle>
            {count === 1 ? t("accounts.remove.titleOne") : t("accounts.remove.titleMany", { count })}
          </AlertDialogTitle>
          <AlertDialogDescription>
            {count === 1 ? t("accounts.remove.descriptionOne") : t("accounts.remove.descriptionMany", { count })}
          </AlertDialogDescription>
        </AlertDialogHeader>

        {emails.length > 0 && (
          <ul className="rounded-lg border bg-muted/40 px-3 py-2 font-mono text-[12px] leading-relaxed">
            {listed.map((email) => (
              <li key={email} className="truncate">
                {email}
              </li>
            ))}
            {emails.length > listed.length && (
              <li className="font-sans text-muted-foreground">
                {t("accounts.remove.more", { count: emails.length - listed.length })}
              </li>
            )}
          </ul>
        )}

        <AlertDialogFooter>
          <AlertDialogCancel disabled={busy}>{t("common.cancel")}</AlertDialogCancel>
          <Button
            variant="destructive"
            className="bg-destructive text-background hover:bg-destructive/85 dark:bg-destructive dark:hover:bg-destructive/85"
            disabled={busy}
            onClick={() => void confirm()}
          >
            {busy && <Loader2 className="animate-spin" />}
            {count === 1 ? t("accounts.remove.confirmOne") : t("accounts.remove.confirmMany", { count })}
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
