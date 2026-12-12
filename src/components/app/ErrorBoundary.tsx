import { Component, useEffect, useId, useMemo, useRef, useState, type ErrorInfo, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { TriangleAlert } from "lucide-react";
import { Button } from "@/components/ui/button";
import { buildReport, maskSummary } from "@/lib/diagnostics";
import { appOrigin, recentErrors, recordError } from "@/lib/errorLog";
import { isMac, TRAFFIC_LIGHT_WIDTH } from "@/lib/platform";
import { cn } from "@/lib/utils";
import { PaneHeader } from "./PaneHeader";

/** 出错的是哪一块：三栏、对话框那一层，或者最外层 */
export type CrashArea = "sidebar" | "list" | "reader" | "dialogs" | "root";
/** 出错提示的样式：栏内、浮动卡片、全窗口 */
export type CrashVariant = "pane" | "floating" | "window";

interface Props {
  area: CrashArea;
  variant: CrashVariant;
  /** 已经在出错状态时这个键变了，就自动复位（不调 cleanup）；出错和换键发生在同一次更新里时不复位 */
  resetKey?: string;
  /**
   * 清掉这一层自己画的窗口的开关，别的层开着的窗口不动。出错的那一刻调一次：这一层的窗口已经跟着卸掉了，
   * 开关还开着的话，快捷键以为还有窗口开着而一概不响应，拖进来的文件也会被当成是给那个窗口的。
   * 点「重试」「关闭」复位前再调一次：出错期间又从命令面板打开的也关掉，免得复位后马上又画出同一个出错的窗口
   */
  cleanup?(): void;
  children: ReactNode;
}

interface Failure {
  error: unknown;
  componentStack: string;
  /** 这次出错在错误记录里的编号；复制详情时「最近的全局错误」不再列它 */
  logId: number | null;
}

/**
 * 错误边界：里面的组件渲染、生命周期或 effect 出错时，只把这一块换成出错提示，别的照常能用。
 * 事件处理器和 Promise 里的错接不住，那些由 src/lib/errorLog.ts 记下来。没出错时原样返回子元素，不加任何包装。
 * 出错提示本身要尽量简单：它再出错就交给上一层，最外层的提示出错才会真的白屏。
 */
export class ErrorBoundary extends Component<Props, { failure: Failure | null }> {
  state: { failure: Failure | null } = { failure: null };

  static getDerivedStateFromError(error: unknown) {
    return { failure: { error, componentStack: "", logId: null } };
  }

  componentDidCatch(error: unknown, info: ErrorInfo) {
    // React 19 接住的错不触发 window 的 error 事件，这里自己记一条
    const logId = recordError("render", error, this.props.area);
    this.setState({ failure: { error, componentStack: info.componentStack ?? "", logId } });
    this.runCleanup();
  }

  componentDidUpdate(prevProps: Props, prevState: { failure: Failure | null }) {
    if (this.state.failure && prevState.failure && prevProps.resetKey !== this.props.resetKey) this.setState({ failure: null });
  }

  /** 清理本身出错时只记一条，不往外抛：在 componentDidCatch 里抛出会让上一层也跟着出错 */
  private runCleanup() {
    try {
      this.props.cleanup?.();
    } catch (error) {
      recordError("error", error, this.props.area);
    }
  }

  private reset = () => {
    this.runCleanup();
    this.setState({ failure: null });
  };

  render() {
    const { failure } = this.state;
    if (!failure) return this.props.children;
    return <CrashPanel area={this.props.area} variant={this.props.variant} failure={failure} onReset={this.reset} />;
  }
}

type CopyState = "idle" | "done" | "manual";

/**
 * 出错提示。最外层出错时 Tooltip、React Query、各个状态仓库和提示条都已不在，所以这里只用文案和按钮。
 * 焦点只在已经掉到 body 时才交给第一个按钮，不从用户正在打字的别的栏抢走。
 */
function CrashPanel({ area, variant, failure, onReset }: { area: CrashArea; variant: CrashVariant; failure: Failure; onReset(): void }) {
  const { t } = useTranslation();
  const titleId = useId();
  const first = useRef<HTMLButtonElement>(null);
  const manualBox = useRef<HTMLTextAreaElement>(null);
  const [copyState, setCopyState] = useState<CopyState>("idle");
  const [report, setReport] = useState("");
  const { error, componentStack, logId } = failure;
  // 打码的耗时和长度有关，按错误对象缓存，点复制等引起的重渲染不再重算
  const summary = useMemo(() => maskSummary(error, appOrigin), [error]);

  useEffect(() => {
    if (!document.activeElement || document.activeElement === document.body) first.current?.focus();
  }, []);

  useEffect(() => {
    if (copyState !== "manual") return;
    manualBox.current?.focus();
    manualBox.current?.select();
  }, [copyState]);

  // macOS、Linux 的网页视图只在处理点击的当下允许写剪贴板，前面不能等任何异步调用：
  // 版本号用编译时的常量，不调 api.appVersion()。也不走 api.copySensitive：报告不是机密，全窗口出错时也不该依赖后端。
  const copy = () => {
    const text = buildReport({
      area, error, componentStack, version: __APP_VERSION__, platform: navigator.userAgent, origin: appOrigin,
      recent: recentErrors().filter((entry) => entry.id !== logId), now: Date.now(),
    });
    const manual = () => {
      setReport(text);
      setCopyState("manual");
    };
    try {
      if (!navigator.clipboard) {
        manual();
        return;
      }
      navigator.clipboard.writeText(text).then(() => setCopyState("done"), manual);
    } catch {
      manual();
    }
  };

  const pane = variant === "pane";
  const floating = variant === "floating";
  const title = t(pane ? "crash.title" : floating ? "crash.dialogTitle" : "crash.windowTitle");
  const hint = pane ? t("crash.paneHint") + t("crash.backgroundSafe")
    : floating ? t("crash.dialogHint") : t("crash.windowHint") + t("crash.backgroundSafe");

  const buttons = (
    <div className={cn("flex flex-wrap items-center gap-2", !floating && "justify-center")}>
      {pane && <Button ref={first} size="sm" onClick={onReset}>{t("common.retry")}</Button>}
      {floating && <Button ref={first} size="sm" onClick={onReset}>{t("common.close")}</Button>}
      <Button ref={variant === "window" ? first : undefined} size="sm" variant="outline" onClick={copy}>{t("crash.copy")}</Button>
      <Button size="sm" variant="outline" onClick={() => location.reload()}>{t("crash.reload")}</Button>
      <span role="status" aria-live="polite" className="text-[12px] text-ok">{copyState === "done" ? t("crash.copied") : ""}</span>
    </div>
  );
  const manual = copyState === "manual" && (
    <div className="grid w-full max-w-[420px] gap-1.5 text-left">
      <p className="text-[12px] text-muted-foreground">{t("crash.copyFailed")}</p>
      <textarea
        ref={manualBox}
        data-crash-manual
        readOnly
        value={report}
        aria-label={t("crash.details")}
        rows={6}
        onFocus={(event) => event.currentTarget.select()}
        className="w-full resize-none rounded-md border bg-muted/30 px-2 py-1.5 font-mono text-[11px] leading-4 select-text"
      />
    </div>
  );
  const summaryLine = (
    <p data-crash-summary className="max-w-[420px] font-mono text-[11.5px] leading-relaxed break-all text-muted-foreground select-text line-clamp-3">
      {summary}
    </p>
  );

  if (floating) {
    return (
      <section
        data-crash={area}
        aria-labelledby={titleId}
        className="pointer-events-auto fixed top-14 left-1/2 z-[60] grid w-[min(420px,calc(100vw-2rem))] -translate-x-1/2 gap-3 rounded-lg border bg-popover p-4 text-popover-foreground shadow-lg"
      >
        <div className="flex items-center gap-2">
          <TriangleAlert className="size-4 shrink-0 text-warn" />
          <p id={titleId} role="alert" className="text-[14px] font-semibold">{title}</p>
        </div>
        {summaryLine}
        <p className="text-[12px] text-muted-foreground">{hint}</p>
        {buttons}
        {manual}
      </section>
    );
  }

  // 滚动容器本身不能拖动窗口：Windows、Linux 上点它的滚动条时，按下的就是它自己。里面那层撑满可见高度，空白处照样能拖；
  // 内容比窗口高时从顶上排起，不会因为上下居中被裁掉开头
  const body = (
    <div className="grid min-h-0 flex-1 overflow-auto">
      <div data-tauri-drag-region className="flex flex-col items-center justify-center gap-3 px-6 pb-10 text-center">
        <div data-tauri-drag-region className="grid size-11 place-items-center rounded-xl border border-dashed border-warn/50 bg-background text-warn [&_svg]:size-5">
          <TriangleAlert className="pointer-events-none" />
        </div>
        <p id={titleId} role="alert" data-tauri-drag-region className="text-[14px] font-semibold">{title}</p>
        {summaryLine}
        {buttons}
        {manual}
        <p data-tauri-drag-region className="max-w-[300px] text-[12px] leading-relaxed text-faint">{hint}</p>
      </div>
    </div>
  );

  if (pane) {
    return (
      <section data-crash={area} aria-labelledby={titleId} className="flex h-full min-h-0 flex-col">
        <PaneHeader className="border-b pr-3" style={{ paddingLeft: area === "sidebar" && isMac ? TRAFFIC_LIGHT_WIDTH : 16 }}>
          <span data-tauri-drag-region className="text-[11.5px] font-medium text-muted-foreground">{t("crash.area." + area)}</span>
        </PaneHeader>
        {body}
      </section>
    );
  }

  return (
    <section data-crash={area} aria-labelledby={titleId} className="flex h-full flex-col bg-background text-foreground">
      <PaneHeader style={{ paddingLeft: isMac ? TRAFFIC_LIGHT_WIDTH : 16 }} />
      {body}
    </section>
  );
}
