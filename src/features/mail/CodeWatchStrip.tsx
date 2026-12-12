// 列表上方的等待条：「正在等验证码或验证链接 · 邮箱 · 剩 0:42 · 取消」（只等验证码时写「正在等验证码」）。
// 自己订阅完整的等待状态，每秒更新也只重渲染这一条。

import { useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Timer, TriangleAlert } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useAccounts } from "@/hooks/useAccounts";
import { formatLeft } from "./codeWatch";
import { cancelWatch, useWatchStatus } from "./useCodeWatch";

export function CodeWatchStrip() {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const status = useWatchStatus().data;
  const accounts = useAccounts().data;
  const [show, setShow] = useState(false);
  if (!status) return null;
  const single = status.ids.length === 1 ? accounts?.find((account) => account.id === status.ids[0]) : undefined;
  const target = status.ids.length === 1 ? (status.recipient ?? single?.email ?? "") : t("mail.watch.many", { count: status.ids.length });
  return <div data-code-watch={status.id} className="shrink-0 border-b bg-primary/[0.05] px-3 py-2 text-[11px]">
    <div className="flex items-center justify-between gap-2">
      <span role="status" className="flex min-w-0 items-center gap-1.5 font-medium">
        <Timer aria-hidden className="size-3.5 shrink-0 animate-pulse text-primary" />
        <span className="shrink-0">{t(status.want === "code" ? "mail.watch.waiting" : "mail.watch.waitingAny")}</span>
        {target && <span className="min-w-0 truncate font-normal text-muted-foreground">· <bdi>{target}</bdi></span>}
      </span>
      <span className="flex shrink-0 items-center gap-2">
        {/* 倒计时不进读屏：每秒读一次太吵 */}
        <span aria-hidden data-watch-left className="text-muted-foreground tabular-nums">{t("mail.watch.left", { time: formatLeft(status.left) })}</span>
        <button type="button" data-watch-cancel className="font-medium text-primary underline-offset-2 hover:underline" onClick={() => cancelWatch(qc)}>{t("mail.watch.cancel")}</button>
      </span>
    </div>
    {status.dropped.length > 0 && <div className="mt-1 text-destructive">
      <button type="button" aria-expanded={show} onClick={() => setShow(!show)} className="flex items-center gap-1 underline underline-offset-2">
        <TriangleAlert className="size-3" />{t("mail.watch.dropped", { count: status.dropped.length })}</button>
      {show && <ul className="mt-1 max-h-28 space-y-1 overflow-auto select-text">{status.dropped.map((e) => <li key={e.accountId} className="break-words"><bdi>{e.email}</bdi> · {e.message}</li>)}</ul>}
    </div>}
  </div>;
}
