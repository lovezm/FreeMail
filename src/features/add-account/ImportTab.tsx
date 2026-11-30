import { useEffect, useMemo, useRef, useState, type DragEvent } from "react";
import { Check, CircleAlert, FileUp, Info, Loader2, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Progress } from "@/components/ui/progress";
import { useDebouncedValue } from "@/hooks/useDebouncedValue";
import { api } from "@/ipc";
import type { ImportPreview, ImportRunResult, ProbeProgressEvent } from "@/ipc";
import { errorMessage, showError } from "@/lib/errors";
import { cn } from "@/lib/utils";
import { useTasks } from "@/stores/tasks";
import { Callout, TabBody, TabFooter } from "./TabFrame";

/** 选择的文件超过这个大小就不读了，避免误选大文件把界面卡住 */
const MAX_FILE_BYTES = 20 * 1024 * 1024;

/**
 * 批量导入：粘贴或读入四段式文本 → 实时预检 → 导入 → 显示通道探测进度。
 * 文本和导入结果放在 useTasks 里，关掉对话框再打开仍然接得上。
 */
export function ImportTab({ onDone }: { onDone(): void }) {
  const result = useTasks((state) => state.importResult);
  return result ? <ImportProgress result={result} onDone={onDone} /> : <ImportEditor />;
}

// ---------- 第一步：编辑与预检 ----------

function ImportEditor() {
  const { t } = useTranslation();
  const text = useTasks((state) => state.importText);
  const setText = useTasks((state) => state.setImportText);
  const debounced = useDebouncedValue(text, 300);

  const [preview, setPreview] = useState<ImportPreview | null>(null);
  const [previewError, setPreviewError] = useState<string | null>(null);
  const [analyzing, setAnalyzing] = useState(false);
  const [running, setRunning] = useState(false);
  const [runError, setRunError] = useState<string | null>(null);
  const [dragOver, setDragOver] = useState(false);
  const fileRef = useRef<HTMLInputElement>(null);

  const hasText = text.trim() !== "";
  /** 文本改了但预检还没跟上 */
  const stale = debounced !== text;

  useEffect(() => {
    if (debounced.trim() === "") {
      setPreview(null);
      setPreviewError(null);
      setAnalyzing(false);
      return;
    }
    let cancelled = false;
    setAnalyzing(true);
    api.importPreview(debounced).then(
      (next) => {
        if (cancelled) return;
        setPreview(next);
        setPreviewError(null);
        setAnalyzing(false);
      },
      (error: unknown) => {
        if (cancelled) return;
        setPreview(null);
        setPreviewError(errorMessage(error));
        setAnalyzing(false);
      },
    );
    return () => {
      cancelled = true;
    };
  }, [debounced]);

  const loadFile = async (file: File) => {
    if (file.size > MAX_FILE_BYTES) {
      showError(t("import.fileTooLarge"));
      return;
    }
    try {
      setText(await file.text());
      setRunError(null);
    } catch (error) {
      showError(error, t("import.readFailed"));
    }
  };

  const onDrop = (event: DragEvent) => {
    event.preventDefault();
    setDragOver(false);
    const file = event.dataTransfer.files[0];
    if (file) void loadFile(file);
  };

  const run = async () => {
    setRunning(true);
    setRunError(null);
    try {
      const result = await api.importRun(text);
      const tasks = useTasks.getState();
      if (result.jobId) tasks.registerJob(result.jobId, result.added.length);
      tasks.setImportResult(result);
      tasks.setImportText("");
    } catch (error) {
      setRunError(errorMessage(error));
    } finally {
      setRunning(false);
    }
  };

  const busy = analyzing || stale;
  const valid = preview?.valid ?? 0;
  const canRun = hasText && !busy && !running && preview !== null && valid > 0;

  return (
    <>
      <TabBody className="flex flex-col gap-3">
        <div className="flex items-end gap-3">
          <div className="min-w-0 flex-1">
            <p className="text-[12.5px] text-muted-foreground">{t("import.formatIntro")}</p>
            <FormatSample />
          </div>
          <Button variant="outline" size="sm" disabled={running} onClick={() => fileRef.current?.click()}>
            <FileUp data-icon="inline-start" />
            {t("import.chooseFile")}
          </Button>
          <input
            ref={fileRef}
            type="file"
            accept=".txt,.csv,.log,text/plain"
            className="hidden"
            onChange={(event) => {
              const file = event.target.files?.[0];
              // 清空 value，这样再次选择同一个文件也会触发 change
              event.target.value = "";
              if (file) void loadFile(file);
            }}
          />
        </div>

        <div
          className="relative min-h-[120px] flex-1"
          onDragOver={(event) => {
            if (!event.dataTransfer.types.includes("Files")) return;
            event.preventDefault();
            setDragOver(true);
          }}
          onDragLeave={() => setDragOver(false)}
          onDrop={onDrop}
        >
          <textarea
            value={text}
            onChange={(event) => {
              setText(event.target.value);
              setRunError(null);
            }}
            placeholder={t("import.placeholder")}
            aria-label={t("import.textLabel")}
            spellCheck={false}
            autoCorrect="off"
            autoCapitalize="off"
            wrap="off"
            disabled={running}
            className="scroll-thin absolute inset-0 resize-none rounded-lg border border-input bg-background px-3 py-2.5 font-mono text-[12px] leading-[1.7] whitespace-pre outline-none transition-[border-color,box-shadow] placeholder:text-faint/80 focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/30 disabled:opacity-60 dark:bg-input/20"
          />
          {dragOver && (
            <div className="pointer-events-none absolute inset-0 grid place-items-center rounded-lg border-2 border-dashed border-primary bg-primary/[0.08] text-[13px] font-medium text-primary">
              {t("import.dropHere")}
            </div>
          )}
        </div>

        <PreviewPanel preview={preview} busy={busy && hasText} hasText={hasText} />

        {previewError && (
          <Callout tone="danger" icon={<CircleAlert />}>
            {previewError}
          </Callout>
        )}
        {runError && (
          <Callout tone="danger" icon={<CircleAlert />}>
            {runError}
          </Callout>
        )}
      </TabBody>

      <TabFooter
        note={
          preview && preview.sample.length > 0 && !busy ? (
            <span className="truncate">
              {t("import.sample")}
              <span className="font-mono text-[11.5px] text-foreground/80">{preview.sample.slice(0, 2).join("、")}</span>
              {preview.valid > 2 && t("import.sampleMore", { count: preview.valid })}
            </span>
          ) : (
            <>
              <Info />
              {t("import.footerNote")}
            </>
          )
        }
      >
        <Button variant="ghost" disabled={!hasText || running} onClick={() => setText("")}>
          {t("import.clear")}
        </Button>
        <Button disabled={!canRun} onClick={() => void run()}>
          {running && <Loader2 data-icon="inline-start" className="animate-spin" />}
          {running
            ? t("import.running")
            : valid > 0
              ? t("import.runCount", { count: valid })
              : t("import.run")}
        </Button>
      </TabFooter>
    </>
  );
}

/** 格式示意：四段用不同的底色块标出，中间是四个连字符。 */
function FormatSample() {
  const { t } = useTranslation();
  const parts = [t("import.parts.email"), t("import.parts.password"), "client_id", "refresh_token"];
  return (
    <div className="mt-1.5 flex flex-wrap items-center font-mono text-[12px]">
      {parts.map((part, index) => (
        <span key={part} className="flex items-center">
          {index > 0 && <span className="px-1 tracking-[-0.08em] text-faint">----</span>}
          <span className="rounded-[4px] bg-foreground/[0.06] px-1.5 py-px text-foreground/85">{part}</span>
        </span>
      ))}
    </div>
  );
}

interface PreviewPanelProps {
  preview: ImportPreview | null;
  busy: boolean;
  hasText: boolean;
}

/** 预检结果：五个数字，加上格式错误的行（行号 + 原因）。 */
function PreviewPanel({ preview, busy, hasText }: PreviewPanelProps) {
  const { t } = useTranslation();
  const stats: { key: string; value: number | null; tone?: string }[] = [
    { key: "total", value: preview?.total ?? null },
    { key: "valid", value: preview?.valid ?? null, tone: "text-ok" },
    { key: "invalid", value: preview ? preview.invalid.length : null, tone: "text-danger" },
    { key: "duplicates", value: preview?.duplicates ?? null, tone: "text-warn" },
    { key: "existing", value: preview?.existing ?? null, tone: "text-warn" },
  ];
  const invalid = preview?.invalid ?? [];

  return (
    <div className="shrink-0">
      <div
        className={cn(
          "grid grid-cols-5 divide-x rounded-lg border bg-muted/30 transition-opacity duration-200",
          busy && "opacity-55",
        )}
        aria-busy={busy}
      >
        {stats.map((stat) => (
          <div key={stat.key} className="px-3 py-2">
            <div className="text-[11px] text-muted-foreground">{t(`import.stats.${stat.key}`)}</div>
            <div
              className={cn(
                "mt-0.5 font-mono text-[17px] leading-tight font-medium tabular-nums",
                stat.value === null || stat.value === 0 ? "text-faint" : (stat.tone ?? "text-foreground"),
              )}
            >
              {hasText && stat.value !== null ? stat.value : "–"}
            </div>
          </div>
        ))}
      </div>

      {hasText && invalid.length > 0 && (
        <div className="mt-2 animate-rise overflow-hidden rounded-lg border border-danger/25">
          <div className="border-b border-danger/20 bg-danger/[0.06] px-3 py-1 text-[11.5px] font-medium text-danger">
            {t("import.invalidTitle", { count: invalid.length })}
          </div>
          <ul className="scroll-thin max-h-[76px] overflow-y-auto py-1 text-[12px]">
            {invalid.map((line) => (
              <li key={line.lineNo} className="flex items-baseline gap-2.5 px-3 py-[3px]">
                <span className="w-[52px] shrink-0 text-[11.5px] text-faint tabular-nums">
                  {t("import.lineNo", { line: line.lineNo })}
                </span>
                <span className="shrink-0 text-foreground">{line.reason}</span>
                <span className="min-w-0 flex-1 truncate text-right font-mono text-[11px] text-faint">
                  {line.preview}
                </span>
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
}

// ---------- 第二步：导入结果与探测进度 ----------

type ResultFilter = "all" | "failed";

function ImportProgress({ result, onDone }: { result: ImportRunResult; onDone(): void }) {
  const { t } = useTranslation();
  const job = useTasks((state) => (result.jobId ? state.jobs[result.jobId] : undefined));
  const [filter, setFilter] = useState<ResultFilter>("all");
  const listRef = useRef<HTMLDivElement>(null);
  /** 用户没有往上翻时，新结果到来就跟着滚到底 */
  const stickRef = useRef(true);

  const nothingAdded = result.jobId === null;
  const finished = nothingAdded || job?.finished === true;
  const total = job?.total ?? result.added.length;
  const done = job?.done ?? 0;
  const ok = job?.ok ?? 0;
  const failed = job?.failed ?? 0;
  const results = job?.results;

  const shown = useMemo(() => {
    const all = results ?? [];
    return filter === "failed" ? all.filter((item) => !item.ok) : all;
  }, [results, filter]);

  useEffect(() => {
    const list = listRef.current;
    if (list && stickRef.current) list.scrollTop = list.scrollHeight;
  }, [shown.length]);

  const skipped = [
    result.skippedExisting > 0 ? t("import.progress.skippedExisting", { count: result.skippedExisting }) : null,
    result.invalid > 0 ? t("import.progress.skippedInvalid", { count: result.invalid }) : null,
  ].filter(Boolean);

  return (
    <>
      <TabBody className="flex flex-col gap-3">
        <div className="flex items-start gap-3">
          <span
            className={cn(
              "mt-0.5 grid size-8 shrink-0 place-items-center rounded-full",
              nothingAdded
                ? "bg-foreground/[0.07] text-muted-foreground"
                : finished
                  ? failed > 0
                    ? "bg-warn/15 text-warn"
                    : "bg-ok/15 text-ok"
                  : "bg-primary/10 text-primary",
            )}
          >
            {nothingAdded ? (
              <Info className="size-4" />
            ) : finished ? (
              <Check className="size-4" strokeWidth={2.5} />
            ) : (
              <Loader2 className="size-4 animate-spin" />
            )}
          </span>
          <div className="min-w-0 flex-1">
            <h3 className="text-[14px] font-semibold">
              {nothingAdded
                ? t("import.progress.nothingAdded")
                : finished
                  ? t("import.progress.finished")
                  : t("import.progress.running")}
            </h3>
            <p className="mt-0.5 text-[12.5px] text-muted-foreground">
              {[t("import.progress.added", { count: result.added.length }), ...skipped].join(t("common.comma"))}
            </p>
          </div>
        </div>

        {!nothingAdded && (
          <>
            <div>
              <Progress
                value={total > 0 ? (done / total) * 100 : 0}
                className="h-1.5 bg-foreground/[0.08]"
                aria-label={t("import.progress.barLabel")}
              />
              <div className="mt-2 flex items-center gap-4 text-[12px]">
                <span className="font-mono text-[13px] font-medium tabular-nums">
                  {done}
                  <span className="text-faint"> / {total}</span>
                </span>
                <span className="flex items-center gap-1.5 text-muted-foreground">
                  <span className="size-1.5 rounded-full bg-ok" />
                  {t("import.progress.ok")}
                  <span className="font-mono font-medium text-foreground tabular-nums">{ok}</span>
                </span>
                <span className="flex items-center gap-1.5 text-muted-foreground">
                  <span className="size-1.5 rotate-45 rounded-[1px] bg-danger" />
                  {t("import.progress.failed")}
                  <span className="font-mono font-medium text-foreground tabular-nums">{failed}</span>
                </span>

                <div className="ml-auto flex items-center gap-0.5 rounded-md bg-foreground/[0.06] p-0.5">
                  {(["all", "failed"] as const).map((key) => (
                    <button
                      key={key}
                      type="button"
                      onClick={() => setFilter(key)}
                      className={cn(
                        "h-5 rounded-[4px] px-2 text-[11.5px] transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring/50",
                        filter === key
                          ? "bg-background font-medium text-foreground shadow-xs"
                          : "text-muted-foreground hover:text-foreground",
                      )}
                    >
                      {t(`import.progress.filter.${key}`)}
                    </button>
                  ))}
                </div>
              </div>
            </div>

            <div
              ref={listRef}
              onScroll={(event) => {
                const el = event.currentTarget;
                stickRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 32;
              }}
              className="scroll-thin min-h-[96px] flex-1 overflow-y-auto rounded-lg border bg-background dark:bg-input/20"
            >
              {shown.length === 0 ? (
                <div className="grid h-full place-items-center px-4 text-center text-[12.5px] text-faint">
                  {filter === "failed" ? t("import.progress.noFailures") : t("import.progress.waitingFirst")}
                </div>
              ) : (
                <ul className="divide-y divide-border/60">
                  {shown.map((item) => (
                    <ResultRow key={`${item.accountId}-${item.done}`} item={item} />
                  ))}
                </ul>
              )}
            </div>
          </>
        )}
      </TabBody>

      <TabFooter
        note={
          finished ? null : (
            <>
              <Info />
              {t("import.progress.backgroundNote")}
            </>
          )
        }
      >
        <Button
          variant="outline"
          disabled={!finished}
          onClick={() => useTasks.getState().setImportResult(null)}
        >
          {t("import.progress.again")}
        </Button>
        <Button onClick={onDone}>{finished ? t("common.done") : t("import.progress.runInBackground")}</Button>
      </TabFooter>
    </>
  );
}

function ResultRow({ item }: { item: ProbeProgressEvent }) {
  const { t } = useTranslation();
  return (
    <li className="flex items-start gap-2.5 px-3 py-[7px] [contain-intrinsic-size:auto_32px] [content-visibility:auto]">
      <span
        className={cn(
          "mt-[2px] grid size-4 shrink-0 place-items-center rounded-full",
          item.ok ? "bg-ok/15 text-ok" : "bg-danger/12 text-danger",
        )}
      >
        {item.ok ? <Check className="size-2.5" strokeWidth={3} /> : <X className="size-2.5" strokeWidth={3} />}
      </span>
      <div className="min-w-0 flex-1">
        <div className="truncate font-mono text-[12px] select-text">{item.email || `#${item.accountId}`}</div>
        {!item.ok && (
          <div className="mt-0.5 text-[11.5px] leading-snug text-danger select-text">
            {item.error ?? t("error.unknown")}
          </div>
        )}
      </div>
      {item.ok && item.channel && (
        <span
          className={cn(
            "mt-px inline-flex h-4 shrink-0 items-center rounded-[4px] px-1 font-mono text-[10px] leading-none font-medium tracking-wide uppercase",
            item.channel === "graph" ? "bg-primary/12 text-primary" : "bg-foreground/[0.07] text-muted-foreground",
          )}
        >
          {item.channel === "graph" ? "Graph" : "IMAP"}
        </span>
      )}
    </li>
  );
}
