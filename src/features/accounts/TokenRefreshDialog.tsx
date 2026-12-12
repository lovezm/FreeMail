import { useEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Copy, ListChecks, Loader2, RefreshCw } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { failuresText } from "@/features/mail/receiveFailures";
import { ACCOUNTS_KEY, useAccounts } from "@/hooks/useAccounts";
import { useReturnFocus } from "@/hooks/useReturnFocus";
import { api, type AccountDto, type TokenStatus } from "@/ipc";
import { useUi } from "@/stores/ui";
import { tokenTime, verificationError } from "./tokenFeedback";

type Target = Pick<AccountDto, "id" | "email" | "provider">;
type Outcome = { ok: true; status: TokenStatus } | { ok: false; reason: string };

export function TokenRefreshDialog({ targets, onClose }: { targets: readonly Target[]; onClose(): void }) {
  // 打开确认框只冻结公开的账号信息；选区变化、列表排序都不会扩大这次操作。
  const [accounts] = useState(() => Array.from(new Map(targets
    .filter(a => Number.isSafeInteger(a.id) && a.id > 0)
    .map(({ id, email, provider }) => [id, { id, email, provider }])).values()));
  const [phase, setPhase] = useState<"ready" | "running" | "done">("ready");
  const [active, setActive] = useState<number | null>(null);
  const [stopping, setStopping] = useState(false);
  const [outcomes, setOutcomes] = useState<ReadonlyMap<number, Outcome>>(() => new Map());
  const title = useRef<HTMLHeadingElement>(null);
  const qc = useQueryClient();
  const list = useAccounts().data;
  const [copyNote, setCopyNote] = useState<{ ok: boolean; text: string } | null>(null);
  // 点了「在侧栏选中失败的」才关的：焦点交给侧栏的账号列表，不还给打开前的位置
  const revealing = useRef(false);
  const returnFocus = useReturnFocus(true);
  const locked = useRef(false);
  const started = useRef(false);
  const stop = useRef(false);
  const mounted = useRef(false);
  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);

  const eligible = accounts.filter(a => a.provider === "microsoft");
  const skipped = accounts.length - eligible.length;
  const succeeded = [...outcomes.values()].filter(result => result.ok).length;
  const failed = outcomes.size - succeeded;
  const remaining = eligible.length - outcomes.size;
  // 失败的按列表顺序；停止后没执行的不算失败。原因是固定文案，不带服务端原文
  const failures = eligible.flatMap(a => {
    const result = outcomes.get(a.id);
    return result && !result.ok ? [{ id: a.id, email: a.email, message: result.reason }] : [];
  });
  // 还在侧栏里的才能选中（编号和地址都对得上）；已删的复制时照样带上。账号清单还没读到时先当它们都在
  const known = list && new Map(list.map(a => [a.id, a.email.toLowerCase()]));
  const revealable = failures.filter(f => !known || known.get(f.id) === f.email.toLowerCase()).map(f => f.id);

  async function start() {
    if (started.current || !eligible.length) return;
    started.current = locked.current = true;
    setPhase("running");
    try {
      // 串行且每个编号只提交一次；停止后等待当前调用落定，不再发后续请求。
      for (const account of eligible) {
        if (stop.current || !mounted.current) break;
        setActive(account.id);
        let result: Outcome;
        try { result = { ok: true, status: await api.accountTokenRefresh(account.id) }; }
        catch (err) { result = { ok: false, reason: verificationError(err) }; }
        if (!mounted.current) break;
        setOutcomes(prev => new Map(prev).set(account.id, result));
      }
    } finally {
      locked.current = false;
      if (mounted.current) { setActive(null); setPhase("done"); }
      // 刷新令牌不发 accounts://changed：侧栏的「令牌上次刷新」和「留意」计数靠这里重读，失败的也可能已经写下了刷新时间
      void qc.invalidateQueries({ queryKey: ACCOUNTS_KEY });
    }
  }

  // 在点击的当下同步写剪贴板，前面不能有 await：Linux 的 WebKitGTK 只在处理用户操作时允许写
  const copyFailures = () => {
    const count = failures.length;
    navigator.clipboard.writeText(failuresText(failures)).then(
      () => setCopyNote({ ok: true, text: `已复制 ${count} 个失败的邮箱：每行地址和原因` }),
      () => setCopyNote({ ok: false, text: "复制没有完成，请重试" }));
  };
  const revealFailures = () => {
    revealing.current = true;
    onClose();
    useUi.getState().revealAccounts(revealable);
  };

  const close = () => { if (!locked.current) onClose(); };
  return <Dialog open onOpenChange={open => { if (!open) close(); }}>
    <DialogContent showCloseButton={false} className="flex max-h-[90dvh] flex-col gap-0 overflow-hidden p-0 sm:max-w-[490px]"
      onOpenAutoFocus={e => { e.preventDefault(); title.current?.focus(); }}
      onCloseAutoFocus={e => {
        if (!revealing.current) { returnFocus(e); return; }
        // 清掉筛选时侧栏列表会重新挂载，等下一帧再找
        e.preventDefault();
        requestAnimationFrame(() => {
          document.querySelector<HTMLElement>("[data-shortcut-area=sidebar] [role=listbox]")?.focus({ preventScroll: true });
        });
      }}>
      <div className="airmail-stripe h-[3px] shrink-0" aria-hidden="true" />
      <DialogHeader className="shrink-0 gap-1 border-b px-5 py-3">
        <DialogTitle ref={title} tabIndex={-1} className="flex items-center gap-2 text-[15px] font-semibold outline-none"><RefreshCw className="size-4 text-primary" />刷新微软令牌</DialogTitle>
        <DialogDescription className="text-xs">逐个向微软验证所列邮箱的授权，返回新令牌时加密保存。不收取或修改邮件。</DialogDescription>
      </DialogHeader>
      <div className="scroll-thin min-h-0 overflow-y-auto px-5 py-4">
        <div role="status" className="pb-2 text-xs font-medium tabular-nums">
          {phase === "ready" ? `已选 ${accounts.length} 个邮箱，可刷新 ${eligible.length} 个`
            : phase === "running" ? `${stopping ? "正在停止，等待当前请求完成" : "正在刷新"} · ${outcomes.size} / ${eligible.length}`
            : `已结束 · 成功 ${succeeded} 个，失败 ${failed} 个${remaining ? `，未执行 ${remaining} 个` : ""}`}
          {skipped > 0 && `，跳过 ${skipped} 个密码邮箱`}
        </div>
        <ul aria-label="本次刷新的邮箱" className="divide-y overflow-hidden rounded-lg border">
          {accounts.map(a => {
            const result = outcomes.get(a.id);
            const label = a.provider !== "microsoft" ? "已跳过 · 密码登录" : result ? (result.ok ? "刷新成功" : "刷新失败")
              : a.id === active ? "正在刷新…" : phase === "done" || stopping ? "未执行" : "待刷新";
            return <li key={a.id} className="grid gap-1 px-3 py-2 text-xs">
              <div className="flex items-baseline justify-between gap-2">
                <bdi className="min-w-0 break-all font-mono select-text">{a.email}</bdi>
                <span className={`shrink-0 text-[11px] ${result ? result.ok ? "text-primary" : "text-destructive" : "text-muted-foreground"}`}>{label}</span>
              </div>
              {result?.ok && <dl className="grid grid-cols-[max-content_1fr] gap-x-2 text-[11px] text-muted-foreground">
                <dt>上次成功刷新</dt><dd>{tokenTime(result.status.lastRefreshedAt, "尚无本机记录")}</dd>
                <dt>上次保存新刷新令牌</dt><dd>{tokenTime(result.status.lastRotatedAt, "尚无轮换记录")}</dd>
              </dl>}
              {result && !result.ok && <p className="text-[11.5px] leading-relaxed">{result.reason}</p>}
            </li>;
          })}
        </ul>
      </div>
      {copyNote && <p role="status" data-refresh-copy-note
        className={`shrink-0 border-t px-5 pt-2 text-[11.5px] ${copyNote.ok ? "text-muted-foreground" : "text-destructive"}`}>{copyNote.text}</p>}
      <DialogFooter className="mx-0 mb-0 shrink-0 px-5 py-3">
        <Button type="button" variant="outline" disabled={phase === "running"} onClick={close}
          className={phase === "done" && failures.length ? "sm:mr-auto" : undefined}>关闭</Button>
        {phase === "done" && failures.length > 0 && <>
          <Button type="button" variant="outline" data-refresh-copy-failed onClick={copyFailures}><Copy />复制失败名单</Button>
          <Button type="button" data-refresh-reveal-failed disabled={!revealable.length} onClick={revealFailures}>
            <ListChecks />在侧栏选中失败的（{revealable.length}）
          </Button>
        </>}
        {phase === "ready" && <Button type="button" disabled={!eligible.length} onClick={() => void start()}><RefreshCw />开始刷新</Button>}
        {phase === "running" && eligible.length > 1 && <Button type="button" variant="secondary"
          disabled={stopping || remaining <= 1} onClick={() => { stop.current = true; setStopping(true); }}>停止后续刷新</Button>}
        {phase === "running" && eligible.length === 1 && <Button type="button" disabled><Loader2 className="animate-spin" />正在刷新…</Button>}
      </DialogFooter>
    </DialogContent>
  </Dialog>;
}
