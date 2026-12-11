import { useEffect, useId, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { CircleCheck, Eye, EyeOff, TriangleAlert } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Progress } from "@/components/ui/progress";
import { Switch } from "@/components/ui/switch";
import { api, type BackupProgress, type BackupSaveResult } from "@/ipc";
import { toAppError } from "@/lib/errors";
import { cn } from "@/lib/utils";
import { BACKUP_ESTIMATE_KEY, formatBytes, phaseKey, progressCounts, progressPercent } from "./backup";
import type { JobProps } from "./BackupDialog";
import { passwordStrength } from "./passwordStrength";

const timeFormat = new Intl.DateTimeFormat("zh-CN", { dateStyle: "medium", timeStyle: "short" });
export const formatTime = (at: number) => timeFormat.format(new Date(at));

/** 密码输入框，带显示和隐藏的切换。 */
export function PasswordInput({ id, label, value, onChange, disabled, invalid, describedBy, autoFocus }: {
  id: string;
  label: string;
  value: string;
  onChange(value: string): void;
  disabled?: boolean;
  invalid?: boolean;
  describedBy?: string;
  autoFocus?: boolean;
}) {
  const { t } = useTranslation();
  const [shown, setShown] = useState(false);
  const toggle = t(shown ? "backup.hidePassword" : "backup.showPassword") + "：" + label;
  return <div className="space-y-1.5">
    <Label htmlFor={id}>{label}</Label>
    <div className="flex items-center gap-1.5">
      <Input id={id} type={shown ? "text" : "password"} value={value} disabled={disabled} autoComplete="new-password" spellCheck={false}
        autoFocus={autoFocus} aria-invalid={invalid || undefined} aria-describedby={describedBy} className="min-w-0 flex-1"
        onChange={(event) => onChange(event.target.value)} />
      <Button type="button" variant="outline" size="icon-sm" disabled={disabled} aria-label={toggle} title={toggle} aria-pressed={shown}
        onClick={() => setShown(!shown)}>{shown ? <EyeOff /> : <Eye />}</Button>
    </div>
  </div>;
}

/** 正在跑的任务：阶段、进度条、已处理多少，以及取消按钮（canCancel 为假时不显示）。 */
export function JobProgress({ progress, canCancel, cancelling, onCancel }: {
  progress: BackupProgress | null;
  canCancel: boolean;
  cancelling: boolean;
  onCancel(): void;
}) {
  const { t } = useTranslation();
  const counts = progress ? progressCounts(progress) : null;
  return <div role="status" data-backup-progress={progress?.phase ?? "waiting"} className="grid gap-2 rounded-lg border bg-muted/30 px-3 py-3">
    <div className="flex items-center justify-between gap-3 text-[13px]">
      <span data-backup-phase className="font-medium">{progress ? t(phaseKey(progress.phase)) : t("backup.preparing")}</span>
      {canCancel && <Button type="button" variant="outline" size="sm" disabled={cancelling} onClick={onCancel}>
        {t(cancelling ? "backup.cancelling" : "backup.cancel")}</Button>}
    </div>
    <Progress value={progressPercent(progress)} className="h-1.5" />
    {counts && <span className="text-xs text-muted-foreground tabular-nums">{t("backup.progressCount", counts)}</span>}
  </div>;
}

type State = { kind: "idle" } | { kind: "running" } | { kind: "done"; result: BackupSaveResult };

/** 「备份」栏：写明包含什么、要不要带上邮件、设备份密码，然后选位置生成。 */
export function BackupTab({ progress, onStart, onBusy }: JobProps) {
  const { t } = useTranslation();
  const ids = useId();
  const qc = useQueryClient();
  const estimate = useQuery({ queryKey: BACKUP_ESTIMATE_KEY, queryFn: () => api.backupEstimate(), staleTime: 0 });
  const [includeMail, setIncludeMail] = useState(true);
  const [password, setPassword] = useState("");
  const [again, setAgain] = useState("");
  const [state, setState] = useState<State>({ kind: "idle" });
  const [notice, setNotice] = useState<{ tone: "error" | "info"; text: string } | null>(null);
  const [cancelling, setCancelling] = useState(false);
  // 没生成成（出错、取消、保存对话框里点了取消）时把焦点放回生成按钮：运行中整组控件被禁用，焦点落在了对话框本身上
  const [refocus, setRefocus] = useState<object | null>(null);

  useEffect(() => {
    if (refocus) document.getElementById(ids + "create")?.focus();
  }, [refocus, ids]);

  const strength = passwordStrength(password);
  const blank = !strength.tooShort && password.trim() === "";
  const mismatch = again !== "" && again !== password;
  const ready = !strength.tooShort && !blank && password === again;
  const passwordNote = password === "" ? null : strength.tooShort ? t("backup.tooShort") : blank ? t("backup.blank") : null;
  const data = estimate.data;
  const smallBytes = data ? Math.max(0, data.totalBytes - data.mailBytes) : 0;
  const shownBytes = data ? (includeMail ? data.totalBytes : smallBytes) : 0;
  const running = state.kind === "running";

  async function create() {
    if (!ready || running) return;
    setNotice(null);
    setCancelling(false);
    onStart();
    onBusy(true);
    setState({ kind: "running" });
    try {
      const result = await api.backupCreate(password, includeMail);
      if (!result.saved) {
        // 保存对话框里点了取消：回到原样，什么都不提示
        setState({ kind: "idle" });
        setRefocus({});
        return;
      }
      setState({ kind: "done", result });
      setPassword("");
      setAgain("");
      void qc.invalidateQueries({ queryKey: BACKUP_ESTIMATE_KEY });
    } catch (error) {
      const failure = toAppError(error);
      setState({ kind: "idle" });
      setNotice(failure.code === "cancelled" ? { tone: "info", text: t("backup.cancelled") } : { tone: "error", text: failure.message });
      setRefocus({});
    } finally {
      onBusy(false);
    }
  }

  async function cancel() {
    setCancelling(true);
    try { await api.backupCancel(); } catch { setCancelling(false); }
  }

  const lastBackup = <p data-backup-last className="text-xs text-muted-foreground">
    {data?.lastBackupAt ? t("backup.lastBackup", { time: formatTime(data.lastBackupAt) }) : data ? t("backup.neverBackedUp") : ""}
  </p>;

  if (state.kind === "done") {
    const { result } = state;
    return <div data-backup-done className="grid gap-3">
      <div className="flex items-start gap-2 rounded-lg border border-emerald-500/30 bg-emerald-500/5 px-3 py-3 text-[13px]">
        <CircleCheck className="mt-0.5 size-4 shrink-0 text-emerald-600" />
        <div className="grid min-w-0 gap-1">
          <span className="font-medium">{t("backup.done")}</span>
          <span data-backup-path className="break-all text-xs text-muted-foreground select-text">
            {t("backup.savedTo", { path: result.path ?? "", size: formatBytes(result.bytes) })}</span>
        </div>
      </div>
      {result.unreadable > 0 && <p role="alert" className="flex items-start gap-2 rounded-lg border border-amber-500/30 bg-amber-500/5 px-3 py-2 text-xs leading-relaxed">
        <TriangleAlert className="mt-px size-4 shrink-0 text-amber-600" />{t("backup.unreadable", { count: result.unreadable })}</p>}
      {lastBackup}
      <div><Button type="button" variant="outline" size="sm" onClick={() => setState({ kind: "idle" })}>{t("backup.again")}</Button></div>
    </div>;
  }

  return <form className="grid gap-4" onSubmit={(event) => { event.preventDefault(); void create(); }}>
    <p className="text-xs leading-relaxed text-muted-foreground">{t("backup.includes")}</p>

    <div className="flex items-start justify-between gap-3 rounded-lg border px-3 py-3">
      <div className="grid min-w-0 gap-1">
        <Label htmlFor={ids + "mail"}>{t("backup.includeMail")}</Label>
        <p data-backup-estimate className="text-xs leading-relaxed text-muted-foreground">
          {estimate.isError ? t("backup.estimateFailed", { reason: toAppError(estimate.error).message })
            : !data ? t("backup.estimating")
            : t("backup.includeMailHint", { size: formatBytes(data.totalBytes), count: data.mails.toLocaleString("zh-CN"), small: formatBytes(smallBytes) })}
        </p>
        {data && <p data-backup-size={shownBytes} className="text-xs font-medium">{t("backup.estimate", { size: formatBytes(shownBytes) })}</p>}
      </div>
      <Switch id={ids + "mail"} checked={includeMail} disabled={running} onCheckedChange={setIncludeMail} />
    </div>

    <fieldset disabled={running} className="grid min-w-0 gap-3">
      <PasswordInput id={ids + "pw"} label={t("backup.password")} value={password} onChange={(value) => { setPassword(value); setNotice(null); }}
        invalid={!!passwordNote} describedBy={ids + "pw-note"} />
      <div id={ids + "pw-note"} className="grid gap-1.5">
        <div className="flex items-center gap-2">
          <div data-strength={strength.level} aria-hidden className="grid flex-1 grid-cols-3 gap-1">
            {[1, 2, 3].map((step) => <span key={step} className={cn("h-1 rounded-full bg-muted",
              strength.level >= step && (strength.level === 1 ? "bg-destructive" : strength.level === 2 ? "bg-amber-500" : "bg-emerald-500"))} />)}
          </div>
          <span data-strength-label className="text-xs text-muted-foreground">{t("backup.strengthLabel", { level: t(`backup.strength.${strength.level}`) })}</span>
        </div>
        {passwordNote && <p data-backup-password-note className="text-xs text-destructive">{passwordNote}</p>}
        {!passwordNote && strength.level === 1 && <p className="text-xs text-muted-foreground">{t("backup.weakHint")}</p>}
        {password !== password.trim() && <p className="text-xs text-muted-foreground">{t("backup.spaceHint")}</p>}
      </div>
      <PasswordInput id={ids + "again"} label={t("backup.passwordAgain")} value={again} onChange={setAgain} invalid={mismatch}
        describedBy={mismatch ? ids + "again-note" : undefined} />
      {mismatch && <p id={ids + "again-note"} data-backup-mismatch className="-mt-1.5 text-xs text-destructive">{t("backup.mismatch")}</p>}
    </fieldset>

    <p className="flex items-start gap-2 rounded-lg border border-amber-500/40 bg-amber-500/8 px-3 py-2 text-xs font-medium leading-relaxed">
      <TriangleAlert className="mt-px size-4 shrink-0 text-amber-600" />{t("backup.forgetWarning")}</p>

    {running ? <JobProgress progress={progress} canCancel cancelling={cancelling} onCancel={() => void cancel()} />
      : <div className="flex items-center justify-between gap-3">
        {lastBackup}
        <Button id={ids + "create"} type="submit" size="sm" disabled={!ready}>{t("backup.create")}</Button>
      </div>}
    {notice && <p role={notice.tone === "error" ? "alert" : "status"} data-backup-notice={notice.tone}
      className={cn("text-xs", notice.tone === "error" ? "text-destructive" : "text-muted-foreground")}>{notice.text}</p>}
  </form>;
}
