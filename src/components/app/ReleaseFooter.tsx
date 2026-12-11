import { useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { ArrowUpRight, LoaderCircle, RefreshCw } from "lucide-react";
import { Button } from "@/components/ui/button";
import { api, isTauri, type UpdateCheckResult } from "@/ipc";
import { errorMessage } from "@/lib/errors";

const projectUrl = "https://github.com/lovezm/FreeMail";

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
    : result?.status === "available" ? `发现新版本 v${result.latestVersion}，可手动下载安装。安装或打开新版前先退出正在运行的旧版，留在托盘里的要在托盘菜单里选「退出 FreeMail」。`
    : result?.status === "upToDate" ? (result.latestVersion === version.data ? "已是最新版本。" : "没有比当前版本更新的正式发布。")
    : result?.status === "noRelease" ? "尚未找到公开的正式版本。" : null;

  return <footer aria-label="软件版本与更新" className="shrink-0 border-t border-sidebar-border bg-sidebar px-3 py-1.5">
    <div className="flex min-h-6 items-center justify-between gap-2">
      <div className="flex min-w-0 items-center gap-1">
        <span className="min-w-0 truncate text-[11.5px] text-muted-foreground" title={version.data ? `当前版本 v${version.data}` : undefined}>
          当前版本 <span className="font-mono tabular-nums">{version.data ? `v${version.data}` : version.isError ? "未知" : "…"}</span>
        </span>
        <Button asChild variant="ghost" size="icon-xs" className="text-muted-foreground hover:text-foreground">
          <a href={projectUrl} target="_blank" rel="noopener noreferrer"
            aria-label="打开 GitHub 项目主页" title="打开 GitHub 项目主页"
            onClick={event => {
              if (!isTauri) return;
              event.preventDefault();
              setOpenError("");
              void api.mailOpenLink(projectUrl).catch(() => setOpenError("未能打开项目主页，请检查默认浏览器后重试。"));
            }}>
            {/* GitHub mark: Simple Icons (CC0). */}
            <svg aria-hidden="true" viewBox="0 0 24 24" fill="currentColor" className="size-3.5"><path d="M12 .297c-6.63 0-12 5.373-12 12 0 5.303 3.438 9.8 8.205 11.385.6.113.82-.258.82-.577 0-.285-.01-1.04-.015-2.04-3.338.724-4.042-1.61-4.042-1.61C4.422 18.07 3.633 17.7 3.633 17.7c-1.087-.744.084-.729.084-.729 1.205.084 1.838 1.236 1.838 1.236 1.07 1.835 2.809 1.305 3.495.998.108-.776.417-1.305.76-1.605-2.665-.3-5.466-1.332-5.466-5.93 0-1.31.465-2.38 1.235-3.22-.135-.303-.54-1.523.105-3.176 0 0 1.005-.322 3.3 1.23.96-.267 1.98-.399 3-.405 1.02.006 2.04.138 3 .405 2.28-1.552 3.285-1.23 3.285-1.23.645 1.653.24 2.873.12 3.176.765.84 1.23 1.91 1.23 3.22 0 4.61-2.805 5.625-5.475 5.92.42.36.81 1.096.81 2.22 0 1.606-.015 2.896-.015 3.286 0 .315.21.69.825.57C20.565 22.092 24 17.592 24 12.297c0-6.627-5.373-12-12-12" /></svg>
          </a>
        </Button>
      </div>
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
