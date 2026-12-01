import { useEffect, useRef, useState } from "react";
import { Loader2, RefreshCw } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { api, type AccountDto, type TokenStatus } from "@/ipc";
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
    }
  }

  const close = () => { if (!locked.current) onClose(); };
  return <Dialog open onOpenChange={open => { if (!open) close(); }}>
    <DialogContent showCloseButton={false} className="flex max-h-[90dvh] flex-col gap-0 overflow-hidden p-0 sm:max-w-[490px]"
      onOpenAutoFocus={e => { e.preventDefault(); title.current?.focus(); }}>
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
      <DialogFooter className="mx-0 mb-0 shrink-0 px-5 py-3">
        <Button type="button" variant="outline" disabled={phase === "running"} onClick={close}>关闭</Button>
        {phase === "ready" && <Button type="button" disabled={!eligible.length} onClick={() => void start()}><RefreshCw />开始刷新</Button>}
        {phase === "running" && eligible.length > 1 && <Button type="button" variant="secondary"
          disabled={stopping || remaining <= 1} onClick={() => { stop.current = true; setStopping(true); }}>停止后续刷新</Button>}
        {phase === "running" && eligible.length === 1 && <Button type="button" disabled><Loader2 className="animate-spin" />正在刷新…</Button>}
      </DialogFooter>
    </DialogContent>
  </Dialog>;
}
