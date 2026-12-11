import { useEffect, useId, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { CircleCheck, FileArchive, RotateCcw, TriangleAlert } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { api, type AppError, type BackupInspect, type PickedBackup, type RestoreResult } from "@/ipc";
import { toAppError } from "@/lib/errors";
import { BACKUP_ESTIMATE_KEY, formatBytes } from "./backup";
import type { JobProps } from "./BackupDialog";
import { formatTime, JobProgress, PasswordInput } from "./BackupTab";

/** 恢复的几步：选文件、输密码、读取（校验）、看概要、确认、替换、完成。 */
type Step =
  | { kind: "pick" }
  | { kind: "password"; file: PickedBackup }
  | { kind: "reading"; file: PickedBackup }
  | { kind: "summary"; file: PickedBackup; inspect: BackupInspect }
  | { kind: "confirm"; file: PickedBackup; inspect: BackupInspect }
  | { kind: "restoring"; file: PickedBackup; inspect: BackupInspect }
  | { kind: "done"; result: RestoreResult };

/** 报错分三种：密码不对、文件坏了或被改过，其余照后端的说明（不是备份、要先升级程序等） */
function ErrorNote({ error }: { error: AppError }) {
  const { t } = useTranslation();
  const kind = error.code === "backup_password" ? "password" : error.code === "backup_corrupt" ? "corrupt" : "other";
  const text = kind === "other" ? error.message : t(`backup.restore.errors.${kind}`);
  return <p role="alert" data-backup-error={kind} className="flex items-start gap-2 rounded-lg border border-destructive/30 bg-destructive/5 px-3 py-2 text-xs leading-relaxed text-destructive">
    <TriangleAlert className="mt-px size-4 shrink-0" />{text}</p>;
}

/** 取消以后的说明：读取取消了，或者恢复取消了（替换之前取消，当前数据一定没动过） */
function CancelledNote({ kind }: { kind: "read" | "restore" }) {
  const { t } = useTranslation();
  return <p role="status" data-backup-cancelled={kind} className="text-xs text-muted-foreground">
    {t(kind === "read" ? "backup.restore.readCancelled" : "backup.restore.cancelled")}</p>;
}

function FileLine({ file, onChange, disabled }: { file: PickedBackup; onChange(): void; disabled?: boolean }) {
  const { t } = useTranslation();
  return <div data-backup-file className="flex items-center gap-3 rounded-lg border px-3 py-2">
    <FileArchive className="size-4 shrink-0 text-muted-foreground" />
    <div className="grid min-w-0 flex-1">
      <span data-backup-file-name className="truncate text-[13px] font-medium" title={file.name}>{file.name}</span>
      <span className="text-xs text-muted-foreground">{formatBytes(file.bytes)}</span>
    </div>
    <Button type="button" variant="outline" size="sm" disabled={disabled} onClick={onChange}>{t("backup.restore.change")}</Button>
  </div>;
}

function SummaryCard({ inspect }: { inspect: BackupInspect }) {
  const { t } = useTranslation();
  const { summary, currentDbVersion } = inspect;
  const rows: [string, string][] = [
    ["createdAt", formatTime(summary.createdAt)],
    ["appVersion", summary.appVersion],
    ["dbVersion", summary.dbVersion < currentDbVersion
      ? t("backup.restore.willUpgrade", { version: summary.dbVersion, current: currentDbVersion })
      : t("backup.restore.dbVersionValue", { version: summary.dbVersion })],
    ["accounts", summary.accounts.toLocaleString("zh-CN")],
    ["groups", summary.groups.toLocaleString("zh-CN")],
    ["servers", summary.servers.toLocaleString("zh-CN")],
    ["proxies", summary.proxies.toLocaleString("zh-CN")],
    ["aliases", summary.aliases.toLocaleString("zh-CN")],
    ["forwardRules", summary.forwardRules.toLocaleString("zh-CN")],
    ["mails", summary.includesMail ? t("backup.restore.mailsIncluded", { count: summary.mails.toLocaleString("zh-CN") }) : t("backup.restore.mailsExcluded")],
  ];
  return <section data-backup-summary aria-label={t("backup.restore.summary")} className="rounded-lg border">
    <h3 className="border-b px-3 py-2 text-[13px] font-medium">{t("backup.restore.summary")}</h3>
    <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1.5 px-3 py-2.5 text-[13px]">
      {rows.map(([key, value]) => <div key={key} className="contents" data-field={key}>
        <dt className="text-muted-foreground">{t(`backup.restore.${key}`)}</dt>
        <dd className="min-w-0 break-words">{value}</dd>
      </div>)}
    </dl>
  </section>;
}

/** 「恢复」栏：一步一步来，确认之前先把整份备份读一遍校验；替换开始以后不能再取消。 */
export function RestoreTab({ progress, onStart, onBusy }: JobProps) {
  const { t } = useTranslation();
  const ids = useId();
  const qc = useQueryClient();
  const [step, setStep] = useState<Step>({ kind: "pick" });
  const [password, setPassword] = useState("");
  const [error, setError] = useState<AppError | null>(null);
  const [agreed, setAgreed] = useState(false);
  const [cancelling, setCancelling] = useState(false);
  const [cancelled, setCancelled] = useState<"read" | "restore" | null>(null);
  const [picking, setPicking] = useState(false);
  const [restarting, setRestarting] = useState(false);
  // 任务结束回到上一步时焦点放回哪里。进行中的控件被禁用或换掉了，不放回去焦点就落在对话框本身上
  const [refocus, setRefocus] = useState<{ id: string } | null>(null);

  useEffect(() => {
    if (!refocus) return;
    const target = document.getElementById(refocus.id);
    target?.focus();
    // 密码不对时选中原来的密码，直接重新输入
    if (target instanceof HTMLInputElement && target.type !== "checkbox") target.select();
  }, [refocus]);

  async function pick() {
    setPicking(true);
    setError(null);
    try {
      const file = await api.backupPick();
      if (!file) return;
      setCancelled(null);
      setPassword("");
      setAgreed(false);
      setStep({ kind: "password", file });
    } catch (e) {
      setError(toAppError(e));
    } finally {
      setPicking(false);
    }
  }

  async function read(file: PickedBackup) {
    if (!password) return;
    setError(null);
    setCancelled(null);
    setCancelling(false);
    onStart();
    onBusy(true);
    setStep({ kind: "reading", file });
    try {
      const inspect = await api.backupInspect(file.id, password);
      setStep({ kind: "summary", file, inspect });
    } catch (e) {
      const failure = toAppError(e);
      if (failure.code === "cancelled") setCancelled("read");
      else setError(failure);
      setStep({ kind: "password", file });
      setRefocus({ id: ids + "pw" });
    } finally {
      onBusy(false);
    }
  }

  async function restore(file: PickedBackup, inspect: BackupInspect) {
    setError(null);
    setCancelled(null);
    setCancelling(false);
    onStart();
    onBusy(true);
    setStep({ kind: "restoring", file, inspect });
    try {
      const result = await api.backupRestore(file.id, password, inspect.summary.createdAt);
      setPassword("");
      setStep({ kind: "done", result });
      void qc.invalidateQueries({ queryKey: BACKUP_ESTIMATE_KEY });
      // 恢复完成后窗口一直锁着，只能重启
    } catch (e) {
      const failure = toAppError(e);
      if (failure.code === "cancelled") setCancelled("restore");
      else setError(failure);
      setAgreed(false);
      setStep({ kind: "confirm", file, inspect });
      setRefocus({ id: ids + "agree" });
      onBusy(false);
    }
  }

  async function cancel() {
    setCancelling(true);
    try { await api.backupCancel(); } catch { setCancelling(false); }
  }

  async function restart() {
    setRestarting(true);
    try { await api.appRestart(); } catch (e) { setError(toAppError(e)); setRestarting(false); }
  }

  if (step.kind === "pick") {
    return <div className="grid gap-3">
      <p className="text-xs leading-relaxed text-muted-foreground">{t("backup.restore.intro")}</p>
      <div><Button type="button" size="sm" disabled={picking} onClick={() => void pick()}><FileArchive />{t("backup.restore.pick")}</Button></div>
      {error && <ErrorNote error={error} />}
    </div>;
  }

  if (step.kind === "password" || step.kind === "reading") {
    const reading = step.kind === "reading";
    return <form className="grid gap-3" onSubmit={(event) => { event.preventDefault(); void read(step.file); }}>
      <FileLine file={step.file} disabled={reading || picking} onChange={() => void pick()} />
      <PasswordInput id={ids + "pw"} label={t("backup.restore.password")} value={password} disabled={reading} autoFocus
        invalid={error?.code === "backup_password"} onChange={(value) => { setPassword(value); setError(null); }} />
      {error && <ErrorNote error={error} />}
      {cancelled === "read" && <CancelledNote kind="read" />}
      {reading ? <JobProgress progress={progress} canCancel cancelling={cancelling} onCancel={() => void cancel()} />
        : <div><Button type="submit" size="sm" disabled={!password}>{t("backup.restore.read")}</Button></div>}
    </form>;
  }

  if (step.kind === "summary") {
    return <div className="grid gap-3">
      <FileLine file={step.file} disabled={picking} onChange={() => void pick()} />
      <SummaryCard inspect={step.inspect} />
      {error && <ErrorNote error={error} />}
      <div className="flex justify-end">
        <Button type="button" size="sm" variant="destructive" onClick={() => { setAgreed(false); setCancelled(null); setStep({ kind: "confirm", file: step.file, inspect: step.inspect }); }}>
          <RotateCcw />{t("backup.restore.next")}</Button>
      </div>
    </div>;
  }

  if (step.kind === "confirm" || step.kind === "restoring") {
    const restoring = step.kind === "restoring";
    return <div className="grid gap-3" data-backup-confirm>
      <div role="group" aria-labelledby={ids + "confirm-title"} className="grid gap-2 rounded-lg border border-destructive/40 bg-destructive/5 px-3 py-3">
        <h3 id={ids + "confirm-title"} className="flex items-center gap-2 text-[13px] font-semibold text-destructive">
          <TriangleAlert className="size-4" />{t("backup.restore.confirmTitle")}</h3>
        <p className="text-xs leading-relaxed">{t("backup.restore.confirmText", { current: step.inspect.currentAccounts })}</p>
        <label className="flex cursor-pointer items-center gap-2 text-[13px] font-medium">
          <input id={ids + "agree"} type="checkbox" className="accent-destructive" checked={agreed} disabled={restoring}
            onChange={(event) => setAgreed(event.target.checked)} />{t("backup.restore.confirmCheck")}</label>
      </div>
      {error && <ErrorNote error={error} />}
      {cancelled === "restore" && <CancelledNote kind="restore" />}
      {restoring ? <>
        <JobProgress progress={progress} canCancel={progress?.phase !== "replace"} cancelling={cancelling} onCancel={() => void cancel()} />
        {progress?.phase === "replace" && <p className="text-xs text-muted-foreground">{t("backup.restore.noCancel")}</p>}
      </> : <div className="flex justify-end gap-2">
        <Button type="button" size="sm" variant="outline" onClick={() => { setCancelled(null); setStep({ kind: "summary", file: step.file, inspect: step.inspect }); }}>{t("common.back")}</Button>
        <Button type="button" size="sm" variant="destructive" disabled={!agreed} onClick={() => void restore(step.file, step.inspect)}>
          {t("backup.restore.confirm")}</Button>
      </div>}
    </div>;
  }

  const { result } = step;
  return <div data-backup-restored className="grid gap-3">
    <div className="flex items-start gap-2 rounded-lg border border-emerald-500/30 bg-emerald-500/5 px-3 py-3 text-[13px]">
      <CircleCheck className="mt-0.5 size-4 shrink-0 text-emerald-600" />
      <div className="grid min-w-0 gap-1">
        <span className="font-medium">{t("backup.restore.done")}</span>
        <span className="text-xs text-muted-foreground">{t("backup.restore.preRestore")}</span>
        <code data-backup-pre-restore className="break-all rounded border bg-background px-1.5 py-1 font-mono text-[11px] select-text">{result.preRestoreDir}</code>
      </div>
    </div>
    {result.localApiDisabled && <p data-backup-local-api-off className="text-xs leading-relaxed">{t("backup.restore.localApiOff")}</p>}
    {result.unreadable > 0 && <p className="text-xs leading-relaxed text-amber-700 dark:text-amber-500">{t("backup.restore.unreadable", { count: result.unreadable })}</p>}
    <p className="text-xs text-muted-foreground">{t("backup.restore.restartHint")}</p>
    {error && <ErrorNote error={error} />}
    <div className="flex justify-end">
      <Button type="button" size="sm" disabled={restarting} autoFocus onClick={() => void restart()}>
        {t(restarting ? "backup.restore.restarting" : "backup.restore.restart")}</Button>
    </div>
  </div>;
}
