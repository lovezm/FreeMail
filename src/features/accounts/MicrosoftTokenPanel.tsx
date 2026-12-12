import { useEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Loader2, RefreshCw, ShieldCheck } from "lucide-react";
import { Button } from "@/components/ui/button";
import { ACCOUNTS_KEY } from "@/hooks/useAccounts";
import { api, type TokenStatus } from "@/ipc";
import { TOKEN_STALE_DAYS } from "@/lib/account";
import { dateAt, tokenTime, verificationError } from "./tokenFeedback";

interface Props {
  id: number; dirty: boolean; hasToken: boolean | null; verifying: boolean; copying: boolean;
  begin(): boolean;
  syncToken(): Promise<void>;
  end(): void;
}

export function MicrosoftTokenPanel({ id, dirty, hasToken, verifying, copying, begin, syncToken, end }: Props) {
  const [data, setData] = useState<TokenStatus | null>(null);
  const [readFailed, setReadFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const [feedback, setFeedback] = useState<{ text: string; ok: boolean } | null>(null);
  const [now, setNow] = useState(Date.now);
  const current = useRef(0);
  const qc = useQueryClient();
  useEffect(() => {
    const v = ++current.current;
    void (async () => {
      await Promise.resolve();
      if (v !== current.current) return;
      try {
        const local = await api.accountTokenStatus(id);
        if (v === current.current) { setData(local); setReadFailed(false); setNow(Date.now()); }
      } catch {
        if (v === current.current) setReadFailed(true);
      }
    })();
    return () => { current.current++; };
  }, [id, attempt]);

  // 日期随当地时间更新，不为倒计时发查询或读取凭据。
  const expiry = dateAt(data?.accessExpiresAt)?.getTime();
  const lastRefresh = dateAt(data?.lastRefreshedAt)?.getTime();
  const daysSinceRefresh = lastRefresh == null ? 0 : Math.floor((now - lastRefresh) / 86_400_000);
  useEffect(() => {
    if (!expiry || expiry <= now) return;
    const t = window.setTimeout(() => setNow(Date.now()), Math.min(Math.max(0, expiry - Date.now()), 2_147_483_647));
    return () => window.clearTimeout(t);
  }, [expiry, now]);

  async function verify() {
    if (dirty || !hasToken || copying || !begin()) return;
    const v = ++current.current; // 已发出的旧本机查询不得覆盖本次验证。
    setFeedback(null);
    try {
      try {
        const verified = await api.accountTokenRefresh(id);
        if (v !== current.current) return;
        setData(verified); setReadFailed(false); setNow(Date.now());
        setFeedback({ text: "验证成功：微软已接受本次刷新请求。", ok: true });
      } catch (e) {
        if (v !== current.current) return;
        setFeedback({ text: verificationError(e), ok: false });
        // 请求可能在轮换成功后因权限不足而失败，历史仍以本地的实际记录为准。
        try {
          const local = await api.accountTokenStatus(id);
          if (v === current.current) { setData(local); setReadFailed(false); setNow(Date.now()); }
        } catch { if (v === current.current) setReadFailed(true); }
      }
      if (v === current.current) await syncToken();
    } finally {
      if (v === current.current) end();
      // 刷新令牌不发 accounts://changed：侧栏的「令牌上次刷新」和「留意」计数靠这里重读。失败的那次也可能已经写下了刷新时间
      void qc.invalidateQueries({ queryKey: ACCOUNTS_KEY });
    }
  }

  return <section aria-label="微软授权状态" className="overflow-hidden rounded-lg border">
    <div className="flex flex-wrap items-center justify-between gap-2 border-b bg-muted/30 px-3 py-2">
      <h3 className="flex items-center gap-1.5 text-xs font-semibold"><ShieldCheck className="size-3.5 text-primary" />微软授权状态</h3>
      <Button type="button" size="xs" variant="outline" disabled={verifying || dirty || copying || !hasToken}
        onClick={() => void verify()}>
        {verifying ? <Loader2 className="animate-spin" /> : <RefreshCw />}{verifying ? "正在验证…" : "立即验证并刷新"}
      </Button>
    </div>
    <div className="grid gap-2 px-3 py-2.5 text-xs">
      <dl className="grid grid-cols-[max-content_1fr] items-baseline gap-x-3 gap-y-1.5">
        <dt className="text-muted-foreground">刷新令牌到期</dt><dd>微软未提供准确日期</dd>
        {data && <>
          <dt className="text-muted-foreground">上次成功刷新</dt><dd>{tokenTime(data.lastRefreshedAt, "尚无本机记录")}</dd>
          <dt className="text-muted-foreground">上次保存新刷新令牌</dt><dd>{tokenTime(data.lastRotatedAt, "尚无轮换记录")}</dd>
          <dt className="text-muted-foreground">当前收信访问令牌到期</dt>
          <dd>{tokenTime(data.accessExpiresAt, "未缓存或没有已知期限")}{expiry != null && expiry <= now && "（已到期）"}</dd>
        </>}
      </dl>
      {readFailed ? <p role="alert">本机刷新记录读取失败。 <button type="button" className="text-primary underline" onClick={() => { setReadFailed(false); setAttempt(n => n + 1); }}>重读记录</button></p>
        : !data && <p role="status" className="text-muted-foreground">正在读取本机记录…</p>}
      <p className="border-t pt-2 text-[11.5px] leading-relaxed text-muted-foreground">时间按本机时区显示。「成功刷新」指微软接受了令牌兑换请求，不是最近收信时间。访问令牌到期会在收信时按需刷新；程序关闭时不续期。</p>
      {daysSinceRefresh >= TOKEN_STALE_DAYS && <p className="text-[11.5px] font-medium">本机已有 {daysSinceRefresh} 天未记录成功刷新，可以立即验证。这不是到期倒计时。</p>}
      {dirty ? <p className="text-[11.5px]">请先保存或撤销修改，再验证已保存的凭据。</p>
        : hasToken === false && <p className="text-[11.5px]">请先保存刷新令牌或重新登录。</p>}
      {feedback && <p role={feedback.ok ? "status" : "alert"} className={feedback.ok ? "font-medium text-primary" : "text-destructive"}>{feedback.text}</p>}
    </div>
  </section>;
}
