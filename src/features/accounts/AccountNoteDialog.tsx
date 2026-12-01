import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { api } from "@/ipc";
import { errorMessage } from "@/lib/errors";
import { useUi, type NoteTarget } from "@/stores/ui";

export function AccountNoteDialog() {
  const targets = useUi((s) => s.noteTargets);
  return targets?.length ? <Editor targets={targets} /> : null;
}

function Editor({ targets }: { targets: NoteTarget[] }) {
  const { t } = useTranslation();
  const count = targets.length;
  const current = targets[0].note ?? "";
  const mixed = targets.some((a) => (a.note ?? "") !== current);
  const [value, setValue] = useState(mixed ? "" : current);
  const [clearing, setClearing] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const pending = useRef(false);
  const close = useUi((s) => s.closeNoteDialog);
  const trimmed = value.trim();
  const length = Array.from(trimmed).length;
  const canSave = length > 0 && length <= 128 && (mixed || trimmed !== current);

  async function submit() {
    if (pending.current || (!clearing && !canSave)) return;
    pending.current = true;
    setBusy(true);
    setError("");
    try {
      // 操作对象固定在打开菜单时的快照，筛选变化不会扩大范围；后端统一提交。
      const updated = await api.accountSetNote(targets.map((a) => a.id), clearing ? null : trimmed);
      toast.success(t(clearing ? "notes.cleared" : "notes.applied", { count: updated }));
      close();
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      pending.current = false;
      setBusy(false);
    }
  }

  return <Dialog open onOpenChange={(open) => { if (!open && !pending.current) close(); }}>
    <DialogContent showCloseButton={false} className="sm:max-w-[410px]">
      <form className="grid gap-4" onSubmit={(e) => { e.preventDefault(); void submit(); }}>
        <DialogHeader>
          <DialogTitle>{t(clearing ? "notes.clear" : count === 1 ? "notes.edit" : "notes.editMany")}</DialogTitle>
          <DialogDescription>{t(clearing ? "notes.clearHint" : count === 1 ? "notes.hint" : "notes.batchHint", { count })}</DialogDescription>
        </DialogHeader>
        <div className="rounded-md border-l-2 border-primary/45 bg-muted/50 px-3 py-2 text-[12px] text-muted-foreground">
          {targets.slice(0, 3).map((a) => <div key={a.id} className="break-all font-mono">{a.email}</div>)}
          {count > 3 && <span>{t("notes.more", { count })}</span>}
        </div>
        {!clearing && <div className="grid gap-1.5">
          <div className="flex items-baseline justify-between"><Label htmlFor="account-note">{t("notes.label")}</Label>
            <span aria-hidden="true" className="text-[11px] text-muted-foreground tabular-nums">{length} / 128</span></div>
          <Input id="account-note" autoFocus disabled={busy} value={value} autoComplete="off"
            aria-invalid={length > 128} onFocus={(e) => e.target.select()} placeholder={t(mixed ? "notes.mixed" : "notes.placeholder")}
            onChange={(e) => { setValue(e.target.value); setError(""); }} />
          {length > 128 && <p role="alert" className="text-xs text-danger">{t("notes.lengthError")}</p>}
        </div>}
        {error && <p role="alert" className="text-xs text-danger select-text">{error}</p>}
        <DialogFooter>
          {!clearing && targets.some((a) => a.note) && <Button className="mr-auto" type="button" variant="ghost" disabled={busy}
            onClick={() => { setError(""); setClearing(true); }}>{t("notes.clear")}</Button>}
          <Button type="button" variant="outline" disabled={busy} onClick={close}>{t("common.cancel")}</Button>
          <Button type="submit" variant={clearing ? "destructive" : "default"} disabled={busy || (!clearing && !canSave)}>
            {t(clearing ? "notes.clearConfirm" : "common.save")}
          </Button>
        </DialogFooter>
      </form>
    </DialogContent>
  </Dialog>;
}
