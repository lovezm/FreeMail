import { useEffect, useId, useMemo, useState, type MouseEvent } from "react";
import { FileOutput, Loader2, Trash2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  AlertDialog,
  AlertDialogCancel,
  AlertDialogContent,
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

/** 删除后会怎样，按这个顺序分条写 */
const CONSEQUENCES = ["local", "mail", "links", "reimport"] as const;

/**
 * 删除账号前的二次确认。由 useUi.requestRemove(ids) 打开，批量时写明数量。
 * 分条写清删掉以后找不回什么；「先导出凭据」把导出窗口叠在上面打开，确认框不关，导完可以接着删或取消。
 */
export function RemoveAccountsDialog() {
  const { t } = useTranslation();
  const target = useUi((state) => state.removeTarget);
  const clearRemove = useUi((state) => state.clearRemove);
  const { data: accounts } = useAccounts();
  const [busy, setBusy] = useState(false);
  const domId = useId();

  // 关闭动画期间 target 已经清空，这里留住最后一次的内容，避免文字闪掉
  const [shown, setShown] = useState<number[]>([]);
  useEffect(() => {
    if (target) setShown(target);
  }, [target]);

  // 这一批里还在列表中的邮箱：地址预览和「先导出凭据」都只用它们，确认框打开期间被别处删掉的不算
  const present = useMemo(() => {
    const wanted = new Set(shown);
    return (accounts ?? []).filter((account) => wanted.has(account.id));
  }, [accounts, shown]);
  const emails = useMemo(() => present.map((account) => account.email), [present]);

  const count = shown.length;
  // 只多出一个时直接列全，不写“以及另外 1 个”
  const listed = emails.length <= PREVIEW_LIMIT + 1 ? emails : emails.slice(0, PREVIEW_LIMIT);
  // 读屏打开确认框时，标题之后依次读：一句话说明、要删的邮箱、分条的后果、导出说明。
  // 一句话说明不用 AlertDialogDescription：Radix 会把它的编号接在这里给的编号后面，说明就排到最后去了
  const describedBy = [`${domId}-what`, emails.length > 0 && `${domId}-emails`, `${domId}-consequences`, count > 0 && `${domId}-export`]
    .filter(Boolean)
    .join(" ");

  const exportFirst = (event: MouseEvent<HTMLButtonElement>) => {
    // macOS 的 WebKit 点按钮不给它焦点：先聚焦，导出窗口记下的“打开前的位置”才是这个按钮，关掉后焦点回到这里
    event.currentTarget.focus({ preventScroll: true });
    useUi.getState().openAccountAction("export", present.map(({ id, email, provider }) => ({ id, email, provider })));
  };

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
      <AlertDialogContent
        aria-describedby={describedBy}
        className="max-h-[calc(100dvh-2rem)] overflow-y-auto data-[size=default]:sm:max-w-[440px]"
      >
        <AlertDialogHeader>
          <AlertDialogMedia className="bg-destructive/10 text-destructive">
            <Trash2 className="size-5" />
          </AlertDialogMedia>
          <AlertDialogTitle>
            {count === 1 ? t("accounts.remove.titleOne") : t("accounts.remove.titleMany", { count })}
          </AlertDialogTitle>
          <p id={`${domId}-what`} data-slot="alert-dialog-description" className="text-sm text-balance text-muted-foreground md:text-pretty">
            {count === 1 ? t("accounts.remove.descriptionOne") : t("accounts.remove.descriptionMany", { count })}
          </p>
        </AlertDialogHeader>

        <ul
          id={`${domId}-consequences`}
          data-remove-consequences
          aria-label={t("accounts.remove.consequencesLabel")}
          className="grid list-disc gap-1 pl-4 text-[12.5px] leading-relaxed text-muted-foreground marker:text-muted-foreground/60"
        >
          {CONSEQUENCES.map((key) => (
            <li key={key}>{t(`accounts.remove.consequences.${key}`)}</li>
          ))}
        </ul>

        {emails.length > 0 && (
          <ul id={`${domId}-emails`} className="rounded-lg border bg-muted/40 px-3 py-2 font-mono text-[12px] leading-relaxed">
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

        {count > 0 && <p id={`${domId}-export`} className="text-[12px] leading-relaxed text-muted-foreground">{t("accounts.remove.exportNote")}</p>}

        <AlertDialogFooter className="sm:flex-wrap">
          <AlertDialogCancel disabled={busy}>{t("common.cancel")}</AlertDialogCancel>
          {count > 0 && (
            <Button variant="outline" data-remove-export disabled={busy || present.length === 0} onClick={exportFirst}>
              <FileOutput />
              {t("accounts.remove.exportFirst")}
            </Button>
          )}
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
