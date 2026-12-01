import { useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { ArrowUpRight, LoaderCircle, RefreshCw } from "lucide-react";
import { Button } from "@/components/ui/button";
import { api, isTauri, type UpdateCheckResult } from "@/ipc";
import { errorMessage } from "@/lib/errors";

type Check = { kind: "idle" | "checking" } | { kind: "done"; result: UpdateCheckResult } | { kind: "error"; message: string };

/** 版本号读取不联网；只有手动检测才查询公开发行，不下载或执行安装包。 */
export function ReleaseFooter() {
  const version = useQuery({ queryKey: ["app-version"], queryFn: () => api.appVersion(), staleTime: Infinity, retry: false, networkMode: "always" });
  const [check, setCheck] = useState<Check>({ kind: "idle" });
  const [openError, setOpenError] = useState("");
  const [opening, setOpening] = useState(false);
  const locked = useRef(false);

  async function checkNow() {
    if (locked.current) return;
    locked.current = true;
    setOpenError("");
    setCheck({ kind: "checking" });
    if (version.isError) void version.refetch();
    try { setCheck({ kind: "done", result: await api.checkAppUpdate() }); }
    catch (e) { setCheck({ kind: "error", message: errorMessage(e) }); }
    finally { locked.current = false; }
  }

  async function openRelease() {
    if (locked.current) return;
    locked.current = true;
    setOpening(true);
    setOpenError("");
    try { await api.openAppReleases(); }
    catch { setOpenError("未能打开发布页，请检查默认浏览器后重试。"); }
    finally { locked.current = false; setOpening(false); }
  }

  const result = check.kind === "done" ? check.result : null;
  const message = check.kind === "error" ? check.message
    : result?.status === "available" ? `发现新版本 v${result.latestVersion}，可手动下载安装。`
    : result?.status === "upToDate" ? (result.latestVersion === version.data ? "已是最新版本。" : "没有比当前版本更新的正式发布。")
    : result?.status === "noRelease" ? "尚未找到公开的正式版本。" : null;

  return <footer aria-label="软件版本与更新" className="shrink-0 border-t border-sidebar-border bg-sidebar px-3 py-1.5">
    <div className="flex min-h-6 items-center justify-between gap-2">
      <span className="min-w-0 truncate text-[11.5px] text-muted-foreground" title={version.data ? `当前版本 v${version.data}` : undefined}>
        当前版本 <span className="font-mono tabular-nums">{version.data ? `v${version.data}` : version.isError ? "未知" : "…"}</span>
      </span>
      <Button type="button" size="xs" variant="ghost" className="text-primary" disabled={check.kind === "checking" || opening} onClick={() => void checkNow()}>
        {check.kind === "checking" ? <LoaderCircle className="size-3 animate-spin" /> : <RefreshCw className="size-3" />}
        {check.kind === "checking" ? "正在检测…" : check.kind === "error" ? "重新检测" : "检测更新"}
      </Button>
    </div>
    <div role="status" aria-live="polite" aria-atomic="true">
      {message && <p className={`mt-1 text-xs leading-relaxed break-words ${check.kind === "error" ? "text-destructive" : "text-muted-foreground"}`}>
        {!isTauri && <span>模拟结果：</span>}{message}
      </p>}
    </div>
    {result?.status === "available" && <Button type="button" variant="link" size="xs" className="mt-0.5 px-0" disabled={opening} onClick={() => void openRelease()}>
      打开官方发布页<ArrowUpRight className="size-3" />
    </Button>}
    {openError && <p role="alert" className="mt-1 text-xs text-destructive">{openError}</p>}
  </footer>;
}
