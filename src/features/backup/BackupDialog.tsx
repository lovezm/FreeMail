import { useEffect, useState } from "react";
import { DatabaseBackup, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { useReturnFocus } from "@/hooks/useReturnFocus";
import { api, type BackupProgress } from "@/ipc";
import { BackupTab } from "./BackupTab";
import { RestoreTab } from "./RestoreTab";

/** 两栏共用：订阅到的最新进度，开始新任务前清掉，以及有任务在跑时把窗口锁住。 */
export interface JobProps {
  progress: BackupProgress | null;
  /** 开始一个任务：清掉上一次的进度 */
  onStart(): void;
  /** 有任务在跑（或者恢复已完成、等重启）时为真：窗口不能关、不能切换 */
  onBusy(busy: boolean): void;
}

/**
 * 「备份与恢复」窗口：备份和恢复两栏。有任务在跑、或者恢复已经完成时，Esc、点外面和关闭按钮都不起作用，
 * 两栏也不能切换；恢复完成后只剩「立即重启」。
 */
export function BackupDialog({ onClose, onReturnFocus }: { onClose(): void; onReturnFocus(): void }) {
  const { t } = useTranslation();
  const returnFocus = useReturnFocus(true, onReturnFocus);
  const [tab, setTab] = useState<"backup" | "restore">("backup");
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState<BackupProgress | null>(null);

  useEffect(() => {
    let live = true;
    let unlisten: (() => void) | null = null;
    void api.on("backup://progress", (payload) => { if (live) setProgress(payload); }).then((stop) => {
      if (live) unlisten = stop;
      else stop();
    });
    return () => {
      live = false;
      unlisten?.();
    };
  }, []);

  const job: JobProps = { progress, onStart: () => setProgress(null), onBusy: setBusy };

  return <Dialog open onOpenChange={(open) => { if (!open && !busy) onClose(); }}>
    <DialogContent showCloseButton={false} data-backup-dialog data-backup-busy={busy || undefined}
      className="flex max-h-[min(92dvh,720px)] flex-col gap-0 overflow-hidden p-0 sm:max-w-[560px]"
      onCloseAutoFocus={returnFocus}
      onEscapeKeyDown={(event) => { if (busy) event.preventDefault(); }}
      onInteractOutside={(event) => { if (busy) event.preventDefault(); }}>
      <header className="flex shrink-0 items-start gap-3 border-b px-5 py-4">
        <div className="grid size-9 shrink-0 place-items-center rounded-lg border border-primary/20 bg-primary/8 text-primary"><DatabaseBackup className="size-[18px]" /></div>
        <div className="min-w-0 flex-1">
          <DialogTitle className="text-[16px] font-semibold leading-5">{t("backup.title")}</DialogTitle>
          <DialogDescription className="mt-1 text-xs leading-snug">{t("backup.intro")}</DialogDescription>
        </div>
        {!busy && <Button variant="ghost" size="icon-sm" aria-label={t("common.close")} onClick={onClose}><X /></Button>}
      </header>
      <Tabs value={tab} onValueChange={(value) => { if (!busy) setTab(value as typeof tab); }} className="min-h-0 flex-1 gap-0">
        <div className="shrink-0 px-5 pt-3">
          <TabsList aria-label={t("backup.tabsLabel")}>
            <TabsTrigger value="backup" disabled={busy && tab !== "backup"}>{t("backup.tabs.backup")}</TabsTrigger>
            <TabsTrigger value="restore" disabled={busy && tab !== "restore"}>{t("backup.tabs.restore")}</TabsTrigger>
          </TabsList>
        </div>
        {/* 两栏一直挂着、只把没选中的藏起来：切过去再切回来，填好的密码、读完的概要都还在（读一份大备份要很久） */}
        <TabsContent value="backup" forceMount className="scroll-thin min-h-0 overflow-y-auto px-5 pt-3 pb-5 data-[state=inactive]:hidden">
          <BackupTab {...job} />
        </TabsContent>
        <TabsContent value="restore" forceMount className="scroll-thin min-h-0 overflow-y-auto px-5 pt-3 pb-5 data-[state=inactive]:hidden">
          <RestoreTab {...job} />
        </TabsContent>
      </Tabs>
    </DialogContent>
  </Dialog>;
}
