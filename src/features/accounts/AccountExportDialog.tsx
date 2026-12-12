import { useRef, useState } from "react";
import { Copy, FileOutput, KeyRound, Loader2, Save } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { useReturnFocus } from "@/hooks/useReturnFocus";
import { api, isTauri, type ExportSkipped } from "@/ipc";
import type { AccountActionTarget } from "@/stores/ui";
import { exportError } from "./accountExport";

type Action = "copy" | "save";
type Feedback = { message: string; skipped?: ExportSkipped[]; failed?: boolean };

export function AccountExportDialog({ targets, onClose }: { targets: readonly AccountActionTarget[]; onClose(): void }) {
  // 固定打开时的有序账号清单，不跟随后台同步或焦点变化，也不以「全部账号」兜底。
  const [accounts] = useState(() => Array.from(new Map(targets
    .filter(a => Number.isSafeInteger(a.id) && a.id > 0)
    .map(({ id, email, provider }) => [id, { id, email, provider }])).values()));
  const [busy, setBusy] = useState<Action | null>(null);
  const [feedback, setFeedback] = useState<Feedback | null>(null);
  const pending = useRef(false);
  const title = useRef<HTMLHeadingElement>(null);
  // 这个窗口没有 Dialog.Trigger，Radix 关掉时不会还焦点：自己还给打开前的位置（比如删除确认框里的「先导出凭据」）
  const returnFocus = useReturnFocus(true);

  async function run(action: Action) {
    if (pending.current || !accounts.length) return;
    pending.current = true;
    setBusy(action);
    setFeedback(null);
    try {
      const ids = accounts.map(a => a.id);
      const result = action === "copy" ? await api.accountExportCopy(ids) : await api.accountExportSave(ids);
      const { exported, skipped } = result;
      if ("saved" in result && !result.saved && !skipped.length) {
        setFeedback({ message: "已取消保存，未写入文件。" });
      } else if (!exported) {
        setFeedback({ message: "没有可导出的凭据，" + (action === "copy" ? "剪贴板未更改。" : "未写入文件。"), skipped, failed: true });
      } else {
        const done = action === "copy" ? "已复制" : isTauri ? "已保存" : "已模拟保存";
        setFeedback({ message: done + " " + exported + " 个账号的凭据" + (skipped.length ? "，跳过 " + skipped.length + " 个账号。" : "。")
          + (action === "save" && !isTauri ? "浏览器预览未写入文件。" : ""), skipped });
      }
    } catch (e) {
      setFeedback({ message: exportError(e, action), failed: true });
    } finally {
      pending.current = false;
      setBusy(null);
    }
  }

  return <Dialog open onOpenChange={open => { if (!open && !pending.current) onClose(); }}>
    <DialogContent showCloseButton={false} className="flex max-h-[90dvh] flex-col gap-0 overflow-hidden p-0 sm:max-w-[490px]"
      onOpenAutoFocus={e => { e.preventDefault(); title.current?.focus(); }} onCloseAutoFocus={returnFocus}>
      <div className="airmail-stripe h-[3px] shrink-0" aria-hidden="true" />
      <DialogHeader className="shrink-0 gap-1 border-b px-5 py-3">
        <DialogTitle ref={title} tabIndex={-1} className="flex items-center gap-2 text-[15px] font-semibold outline-none">
          <FileOutput className="size-4 text-primary" />导出账号凭据
        </DialogTitle>
        <DialogDescription className="text-xs">每个邮箱一行，按账号类型使用对应的导入格式。</DialogDescription>
      </DialogHeader>
      <div className="scroll-thin grid min-h-0 gap-3 overflow-y-auto px-5 py-4">
        <section className="overflow-hidden rounded-lg border">
          <h3 className="bg-muted/45 px-3 py-1.5 text-xs font-semibold">本次导出 · {accounts.length} 个账号</h3>
          <ul aria-label="本次导出的账号" className="scroll-thin max-h-40 divide-y overflow-y-auto">
            {accounts.map(a => <li key={a.id} className="flex items-center justify-between gap-2 px-3 py-1.5">
              <bdi className="min-w-0 break-all font-mono text-[12px] select-text">{a.email}</bdi>
              <span className="shrink-0 text-[11px] text-muted-foreground">{a.provider === "microsoft" ? "微软 · 四段式" : "邮局 · 二段式"}</span>
            </li>)}
          </ul>
          {!accounts.length && <p className="px-3 py-2 text-xs">未选中账号。</p>}
        </section>
        <div className="text-[11.5px] leading-relaxed text-muted-foreground">
          {accounts.some(a => a.provider === "microsoft") && <p>微软：邮箱----密码----客户端 ID----刷新令牌。未保存密码时，密码段留空。</p>}
          {accounts.some(a => a.provider === "imap") && <p>邮局：邮箱----密码或授权码。</p>}
        </div>
        <div className="flex items-start gap-2 rounded-lg border bg-muted/30 px-3 py-2 text-xs leading-relaxed">
          <KeyRound aria-hidden="true" className="mt-0.5 size-3.5 shrink-0 text-primary" />
          <p>导出内容含明文凭据。请勿分享文件或粘贴到聊天中，复制后请及时清空剪贴板。</p>
        </div>
        {feedback && <div role={feedback.failed ? "alert" : "status"} className="grid gap-1 text-xs leading-relaxed">
          <p className={feedback.failed ? "font-medium text-destructive" : "font-medium"}>{feedback.message}</p>
          {!!feedback.skipped?.length && <ul aria-label="跳过的账号" className="scroll-thin max-h-24 overflow-y-auto text-muted-foreground">
            {feedback.skipped.map((s, i) => <li key={i} className="break-all"><bdi>{s.email}</bdi>：{s.reason}</li>)}
          </ul>}
        </div>}
      </div>
      <DialogFooter className="mx-0 mb-0 shrink-0 px-5 py-3">
        <Button type="button" variant="ghost" disabled={!!busy} className="sm:mr-auto" onClick={onClose}>关闭</Button>
        <Button type="button" variant="outline" disabled={!accounts.length || !!busy} onClick={() => void run("copy")}>
          {busy === "copy" ? <Loader2 className="animate-spin" /> : <Copy />}复制到剪贴板
        </Button>
        <Button type="button" disabled={!accounts.length || !!busy} onClick={() => void run("save")}>
          {busy === "save" ? <Loader2 className="animate-spin" /> : <Save />}保存为文本文件
        </Button>
      </DialogFooter>
    </DialogContent>
  </Dialog>;
}
