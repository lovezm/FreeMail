import { useEffect, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { FolderX, Loader2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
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
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { useAccounts } from "@/hooks/useAccounts";
import { GROUPS_KEY } from "@/hooks/useGroups";
import { useReturnFocus } from "@/hooks/useReturnFocus";
import { api } from "@/ipc";
import type { GroupDto } from "@/ipc";
import { errorMessage, showError } from "@/lib/errors";
import { groupKey, useUi, type GroupDialogState } from "@/stores/ui";

/** 分组名称的长度上限 */
const NAME_MAX_LENGTH = 40;

/**
 * 新建分组 / 重命名分组。由 useUi.openGroupCreate / openGroupRename 打开。
 * 新建时可以带上一批账号，建好后直接移进去。
 */
export function GroupNameDialog() {
  const state = useUi((ui) => ui.groupDialog);
  const closeGroupDialog = useUi((ui) => ui.closeGroupDialog);
  const [busy, setBusy] = useState(false);
  // 这个对话框没有触发按钮，关掉以后自己把焦点还给打开前的位置；那里已经不在了，回到侧栏顶部的「新建分组」
  const returnFocus = useReturnFocus(state !== null, () => document.querySelector<HTMLElement>("[data-group-create-entry]")?.focus());

  // 关闭动画期间状态已经清空，这里留住最后一次的内容，避免文字闪掉
  const [shown, setShown] = useState<GroupDialogState | null>(null);
  useEffect(() => {
    if (state) setShown(state);
  }, [state]);
  const form = state ?? shown;

  return (
    <Dialog
      open={state !== null}
      onOpenChange={(open) => {
        if (!open && !busy) closeGroupDialog();
      }}
    >
      <DialogContent showCloseButton={false} className="sm:max-w-[380px]" onCloseAutoFocus={returnFocus}>
        {form && <GroupNameForm key={form.mode === "rename" ? `r${form.group.id}` : "create"}
          state={form} busy={busy} setBusy={setBusy} onClose={closeGroupDialog} />}
      </DialogContent>
    </Dialog>
  );
}

function GroupNameForm({ state, onClose, busy, setBusy }: {
  state: GroupDialogState; busy: boolean; setBusy(value: boolean): void; onClose(): void;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [name, setName] = useState(state.mode === "rename" ? state.group.name : "");
  const [error, setError] = useState<string | null>(null);

  const trimmed = name.trim();
  const unchanged = state.mode === "rename" && trimmed === state.group.name;

  const submit = async () => {
    if (trimmed === "" || busy) return;
    if (unchanged) {
      onClose();
      return;
    }
    setBusy(true);
    setError(null);
    try {
      if (state.mode === "rename") {
        await api.groupRename(state.group.id, trimmed);
        toast.success(t("groups.renamed", { name: trimmed }));
      } else {
        const group = await api.groupCreate(trimmed);
        // 先把新分组放进缓存，发起方的下拉框立刻就能选中它；随后的事件会再拉一次完整列表
        queryClient.setQueryData<GroupDto[]>(GROUPS_KEY, (old) =>
          old?.some((item) => item.id === group.id) ? old : [...(old ?? []), group],
        );
        if (state.moveIds.length > 0) {
          try {
            await api.accountSetGroup(state.moveIds, group.id);
            toast.success(t("groups.createdAndMoved", { name: group.name, count: state.moveIds.length }));
          } catch (moveError) {
            showError(moveError, t("groups.moveFailed"));
          }
        } else {
          toast.success(t("groups.created", { name: group.name }));
        }
        state.onCreated?.(group);
      }
      onClose();
    } catch (submitError) {
      setError(errorMessage(submitError));
    } finally {
      setBusy(false);
    }
  };

  return (
    <form
      className="grid gap-4"
      onSubmit={(event) => {
        event.preventDefault();
        void submit();
      }}
    >
      <DialogHeader>
        <DialogTitle>{state.mode === "rename" ? t("groups.renameTitle") : t("groups.createTitle")}</DialogTitle>
        <DialogDescription className="text-[12.5px]">
          {state.mode === "create" && state.moveIds.length > 0
            ? t("groups.createAndMoveHint", { count: state.moveIds.length })
            : t("groups.nameHint")}
        </DialogDescription>
      </DialogHeader>

      <div>
        <Input
          autoFocus
          disabled={busy}
          value={name}
          maxLength={NAME_MAX_LENGTH}
          onChange={(event) => {
            setName(event.target.value);
            setError(null);
          }}
          onFocus={(event) => event.target.select()}
          placeholder={t("groups.namePlaceholder")}
          aria-label={t("groups.nameLabel")}
          aria-invalid={error !== null}
          autoComplete="off"
          spellCheck={false}
        />
        {error && (
          <p role="alert" className="mt-1.5 text-[12px] text-danger select-text">
            {error}
          </p>
        )}
      </div>

      <DialogFooter>
        <Button type="button" variant="outline" disabled={busy} onClick={onClose}>
          {t("common.cancel")}
        </Button>
        <Button type="submit" disabled={trimmed === "" || busy}>
          {busy && <Loader2 data-icon="inline-start" className="animate-spin" />}
          {state.mode === "rename" ? t("common.save") : t("groups.createConfirm")}
        </Button>
      </DialogFooter>
    </form>
  );
}

/** 删除分组前的二次确认。账号不会被删除，只是回到未分组。 */
export function RemoveGroupDialog() {
  const { t } = useTranslation();
  const target = useUi((ui) => ui.removeGroupTarget);
  const clearRemoveGroup = useUi((ui) => ui.clearRemoveGroup);
  const { data: accounts } = useAccounts();
  const [busy, setBusy] = useState(false);

  const [shown, setShown] = useState<GroupDto | null>(null);
  useEffect(() => {
    if (target) setShown(target);
  }, [target]);

  const count = shown ? (accounts ?? []).filter((account) => account.groupId === shown.id).length : 0;

  const confirm = async () => {
    if (!target) return;
    setBusy(true);
    try {
      await api.groupRemove(target.id);
      // 数据库可以复用已删除的编号；新建分组不应继承旧分组的折叠状态。
      useUi.getState().setGroupCollapsed(groupKey(target.id), false);
      toast.success(t("groups.removed", { name: target.name }));
      clearRemoveGroup();
    } catch (error) {
      showError(error, t("groups.removeFailed"));
    } finally {
      setBusy(false);
    }
  };

  return (
    <AlertDialog
      open={target !== null}
      onOpenChange={(open) => {
        if (!open && !busy) clearRemoveGroup();
      }}
    >
      <AlertDialogContent className="data-[size=default]:sm:max-w-[400px]">
        <AlertDialogHeader>
          <AlertDialogMedia className="bg-destructive/10 text-destructive">
            <FolderX className="size-5" />
          </AlertDialogMedia>
          <AlertDialogTitle>{t("groups.removeTitle", { name: shown?.name ?? "" })}</AlertDialogTitle>
          <AlertDialogDescription>
            {count > 0 ? t("groups.removeDescription", { count }) : t("groups.removeDescriptionEmpty")}
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel disabled={busy}>{t("common.cancel")}</AlertDialogCancel>
          <Button
            variant="destructive"
            className="bg-destructive text-background hover:bg-destructive/85 dark:bg-destructive dark:hover:bg-destructive/85"
            disabled={busy}
            onClick={() => void confirm()}
          >
            {busy && <Loader2 className="animate-spin" />}
            {t("groups.removeConfirm")}
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
