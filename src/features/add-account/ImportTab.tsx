import { useEffect, useId, useMemo, useRef, useState } from "react";
import { Check, ChevronDown, CircleAlert, FileUp, Info, ListChecks, Loader2, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Progress } from "@/components/ui/progress";
import { useAccounts } from "@/hooks/useAccounts";
import { useDebouncedValue } from "@/hooks/useDebouncedValue";
import { api } from "@/ipc";
import type { ImportPreview, ImportRunResult, ProbeProgressEvent } from "@/ipc";
import { failedAccountIds } from "@/lib/account";
import { errorMessage, showError } from "@/lib/errors";
import { cn } from "@/lib/utils";
import { useTasks } from "@/stores/tasks";
import { useUi } from "@/stores/ui";
import { loadImportFile } from "./importActions";
import { IMPORT_FILE_EXTENSIONS } from "./importFile";
import { ImportFormatHelp } from "./ImportFormatHelp";
import { ImportOptionsBar } from "./ImportOptionsBar";
import { ImportHeaderNote, ImportPreviewTable } from "./ImportPreviewTable";
import { countChecked, filterCounts, matchesFilter, picksFor, type ImportFilter } from "./importSelection";
import { Callout, TabBody, TabFooter } from "./TabFrame";

/** 文本超过这个长度时预检的防抖拉长，免得边打字边解析一大段 */
const LARGE_TEXT = 200_000;

/**
 * 批量导入：粘贴、选择或拖入文件 → 逐行预检（可勾选、可筛选） → 导入 → 显示通道探测进度。
 * 文本、勾选和选项放在 useTasks 里，关掉对话框再打开仍然接得上。
 */
export function ImportTab({ onDone, onDoneToSidebar }: ImportTabProps) {
  const result = useTasks((state) => state.importResult);
  return result ? <ImportProgress result={result} onDone={onDone} onDoneToSidebar={onDoneToSidebar} /> : <ImportEditor />;
}

interface ImportTabProps {
  /** 关掉添加账号窗口 */
  onDone(): void;
  /** 关掉窗口，焦点交给侧栏的账号列表：接着要在侧栏里操作刚选中的邮箱 */
  onDoneToSidebar(): void;
}

// ---------- 第一步：编辑与预检 ----------

function ImportEditor() {
  const { t } = useTranslation();
  const text = useTasks((state) => state.importText);
  const setText = useTasks((state) => state.setImportText);
  const settings = useTasks((state) => state.importSettings);
  const setSettings = useTasks((state) => state.setImportSettings);
  const checks = useTasks((state) => state.importChecks);
  const fileInfo = useTasks((state) => state.importFileInfo);
  // 放在 useTasks 里：拖进窗口的文件也要知道这时不能换掉文本
  const running = useTasks((state) => state.importRunning);
  const debounced = useDebouncedValue(text, text.length > LARGE_TEXT ? 600 : 300);
  const { groupId, serverId, updateExisting, probe } = settings;

  const [preview, setPreview] = useState<{ key: string; data: ImportPreview } | null>(null);
  const [previewError, setPreviewError] = useState<string | null>(null);
  const [analyzing, setAnalyzing] = useState(false);
  const [runError, setRunError] = useState<string | null>(null);
  const [helpOpen, setHelpOpen] = useState(() => text.trim() === "");
  const [filter, setFilter] = useState<ImportFilter>("all");
  const fileRef = useRef<HTMLInputElement>(null);
  const errorRef = useRef<HTMLDivElement>(null);
  const existingName = useId();

  const hasText = text.trim() !== "";
  // 粘贴或读入文件以后收起格式说明，给预检表腾地方；清空后再展开
  const [hadText, setHadText] = useState(hasText);
  if (hadText !== hasText) {
    setHadText(hasText);
    setHelpOpen(!hasText);
  }
  const keyOf = (body: string) => JSON.stringify([body, groupId, serverId]);
  const currentKey = keyOf(text);

  useEffect(() => {
    if (debounced.trim() === "") {
      setPreview(null);
      setPreviewError(null);
      setAnalyzing(false);
      return;
    }
    let cancelled = false;
    const key = JSON.stringify([debounced, groupId, serverId]);
    setAnalyzing(true);
    api.importPreview(debounced, { groupId, serverId }).then(
      (data) => {
        if (cancelled) return;
        setPreview({ key, data });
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
  }, [debounced, groupId, serverId]);

  // 矮窗口里报错可能落在滚动区域下面，出现时滚到能看见
  useEffect(() => {
    if (runError || previewError) errorRef.current?.scrollIntoView({ block: "nearest" });
  }, [runError, previewError]);

  /** 文本或选项改了但预检还没跟上 */
  const stale = analyzing || preview?.key !== currentKey;
  const rows = useMemo(() => preview?.data.rows ?? [], [preview]);
  const counts = useMemo(() => filterCounts(rows), [rows]);
  const shown = useMemo(() => rows.filter((row) => matchesFilter(row, filter)), [rows, filter]);
  const chosen = countChecked(rows, checks, updateExisting);

  const changeText = (next: string) => {
    setText(next);
    setRunError(null);
  };

  const pickFile = async (file: File) => {
    if (await loadImportFile(file)) {
      setRunError(null);
      setFilter("all");
    }
  };

  const clear = () => {
    const tasks = useTasks.getState();
    tasks.setImportText("");
    tasks.resetImportChecks();
    tasks.setImportFileInfo(null);
    setRunError(null);
    setFilter("all");
  };

  const run = async () => {
    if (!preview) return;
    const tasks = useTasks.getState();
    tasks.setImportRunning(true);
    setRunError(null);
    try {
      const picks = picksFor(preview.data.rows, checks, updateExisting);
      const result = await api.importRun(text, { groupId, serverId }, { picks, updateExisting, probe });
      if (result.jobId) tasks.registerJob(result.jobId, result.added.length + result.updated.length);
      tasks.setImportResult(result);
      tasks.setImportText("");
      tasks.resetImportChecks();
      tasks.setImportFileInfo(null);
    } catch (error) {
      setRunError(errorMessage(error));
    } finally {
      tasks.setImportRunning(false);
    }
  };

  const busy = hasText && stale;
  const total = chosen.add + chosen.update;
  const canRun = hasText && !busy && !running && preview !== null && total > 0;
  const runLabel = chosen.add > 0 && chosen.update > 0
    ? t("import.runBoth", { add: chosen.add, update: chosen.update })
    : chosen.add > 0
      ? t("import.runAdd", { count: chosen.add })
      : chosen.update > 0
        ? t("import.runUpdate", { count: chosen.update })
        : t("import.run");
  const showTable = hasText && (preview !== null || analyzing);
  /** 第一次预检还没出结果：统计条显示“–”，表格说正在预检 */
  const loading = preview === null;

  return (
    <>
      <TabBody className="flex flex-col gap-2.5">
        <div className="flex shrink-0 items-center gap-3">
          <button
            type="button"
            aria-expanded={helpOpen}
            onClick={() => setHelpOpen((open) => !open)}
            className="flex items-center gap-1 rounded-md px-1 text-[12.5px] font-medium text-foreground/85 outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50"
          >
            <ChevronDown className={cn("size-3.5 transition-transform", !helpOpen && "-rotate-90")} />
            {t("import.formatHelp.toggle")}
          </button>
          {fileInfo && (
            <span role="status" data-import-file-info className="min-w-0 truncate text-[12px] text-muted-foreground">
              {t("import.file.loaded", { name: fileInfo.name, encoding: t(`import.file.encoding.${fileInfo.encoding}`) })}
            </span>
          )}
          <Button variant="outline" size="sm" className="ml-auto" disabled={running} onClick={() => fileRef.current?.click()}>
            <FileUp data-icon="inline-start" />
            {t("import.chooseFile")}
          </Button>
          <input
            ref={fileRef}
            type="file"
            data-import-file
            accept={`${IMPORT_FILE_EXTENSIONS.join(",")},text/plain,text/csv`}
            className="hidden"
            onChange={(event) => {
              const file = event.target.files?.[0];
              // 清空 value，这样再次选择同一个文件也会触发 change
              event.target.value = "";
              if (file) void pickFile(file);
            }}
          />
        </div>

        {/* 有文本时格式说明限高，给预检表留地方 */}
        {helpOpen && <ImportFormatHelp className={cn(hasText && "scroll-thin max-h-[148px] overflow-y-auto")} />}
        <ImportOptionsBar disabled={running} />

        <div data-import-drop-zone className={cn("relative shrink-0", showTable ? "h-[104px] [@media(max-height:720px)]:h-[64px]" : "min-h-[140px] flex-1")}>
          <textarea
            value={text}
            onChange={(event) => changeText(event.target.value)}
            placeholder={t("import.placeholder")}
            aria-label={t("import.textLabel")}
            spellCheck={false}
            autoCorrect="off"
            autoCapitalize="off"
            wrap="off"
            disabled={running}
            className="scroll-thin absolute inset-0 resize-none rounded-lg border border-input bg-background px-3 py-2 font-mono text-[12px] leading-[1.7] whitespace-pre outline-none transition-[border-color,box-shadow] placeholder:text-faint/80 focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/30 disabled:opacity-60 dark:bg-input/20"
          />
        </div>

        {showTable && (
          <>
            <StatsBar counts={loading ? null : counts} filter={filter} onFilter={setFilter} busy={busy} />
            {preview?.data.header && <ImportHeaderNote header={preview.data.header} />}
            <ImportPreviewTable rows={shown} checks={checks} updateExisting={updateExisting} busy={busy} loading={loading} />
          </>
        )}

        {(previewError || runError) && (
          <div ref={errorRef} className="flex shrink-0 flex-col gap-2">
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
          </div>
        )}
      </TabBody>

      <div className="shrink-0 border-t bg-muted/40 px-5 py-2">
        <div className="flex min-h-9 items-center gap-4">
          <div role="radiogroup" aria-label={t("import.existing.label")} className="flex items-center gap-2 text-[12px] text-muted-foreground">
            <span>{t("import.existing.label")}</span>
            {/* 原生单选框：方向键切换、只有选中的一项在 Tab 顺序里，外观做成分段按钮 */}
            <div className="flex items-center gap-0.5 rounded-md bg-foreground/[0.06] p-0.5">
              {([false, true] as const).map((value) => (
                <label
                  key={String(value)}
                  className={cn(
                    "relative flex h-6 cursor-pointer items-center rounded-[4px] px-2 text-[12px] transition-colors has-focus-visible:ring-2 has-focus-visible:ring-ring/50 has-disabled:cursor-default has-disabled:opacity-60",
                    updateExisting === value ? "bg-background font-medium text-foreground shadow-xs" : "text-muted-foreground hover:text-foreground",
                  )}
                >
                  <input
                    type="radio"
                    name={existingName}
                    checked={updateExisting === value}
                    disabled={running}
                    onChange={() => setSettings({ updateExisting: value })}
                    className="absolute inset-0 cursor-[inherit] appearance-none rounded-[4px] opacity-0"
                  />
                  {t(value ? "import.existing.update" : "import.existing.skip")}
                </label>
              ))}
            </div>
          </div>
          <label className="flex items-center gap-1.5 text-[12px] text-foreground/85">
            <input
              type="checkbox"
              className="accent-primary"
              checked={probe}
              disabled={running}
              onChange={(event) => setSettings({ probe: event.target.checked })}
            />
            {t("import.probe.label")}
          </label>
          <div className="ml-auto flex shrink-0 items-center gap-2">
            <Button variant="ghost" disabled={!hasText || running} onClick={clear}>
              {t("import.clear")}
            </Button>
            <Button data-import-run disabled={!canRun} onClick={() => void run()}>
              {running && <Loader2 data-icon="inline-start" className="animate-spin" />}
              {running ? t("import.running") : runLabel}
            </Button>
          </div>
        </div>
        <p className="mt-0.5 flex items-start gap-1.5 text-[11.5px] leading-snug text-muted-foreground [&_svg]:mt-[2px] [&_svg]:size-3.5 [&_svg]:shrink-0">
          <Info />
          <span>
            {[
              updateExisting ? t("import.existing.hint") : null,
              probe ? null : t("import.probe.offHint"),
            ].filter(Boolean).join("；") || t("import.footerNote")}
          </span>
        </p>
      </div>
    </>
  );
}

const FILTERS: { key: ImportFilter; tone?: string }[] = [
  { key: "all" },
  { key: "new", tone: "text-ok" },
  { key: "updatable", tone: "text-primary" },
  { key: "same" },
  { key: "problem", tone: "text-danger" },
  { key: "duplicate", tone: "text-warn" },
];

/** 统计条：每一类几行，点一下只看这一类。counts 为 null 时还没有预检结果，数字显示“–”。 */
function StatsBar({ counts, filter, onFilter, busy }: { counts: Record<ImportFilter, number> | null; filter: ImportFilter; onFilter(next: ImportFilter): void; busy: boolean }) {
  const { t } = useTranslation();
  return (
    <div role="group" aria-label={t("import.statsLabel")} aria-busy={busy} className={cn("grid shrink-0 grid-cols-6 gap-1.5 transition-opacity", busy && "opacity-55")}>
      {FILTERS.map(({ key, tone }) => {
        const value = counts?.[key] ?? null;
        const pressed = filter === key;
        return (
          <button
            key={key}
            type="button"
            data-import-filter={key}
            aria-pressed={pressed}
            onClick={() => onFilter(pressed && key !== "all" ? "all" : key)}
            className={cn(
              "flex items-baseline justify-between gap-2 rounded-lg border px-2.5 py-1.5 text-left outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring/50",
              pressed ? "border-primary/50 bg-primary/[0.06]" : "bg-muted/30 hover:bg-muted/60",
            )}
          >
            <span className="text-[11.5px] text-muted-foreground">{t(`import.stats.${key}`)}</span>
            <span className={cn("font-mono text-[15px] leading-tight font-medium tabular-nums", !value ? "text-faint" : (tone ?? "text-foreground"))}>
              {value ?? "–"}
            </span>
          </button>
        );
      })}
    </div>
  );
}

// ---------- 第二步：导入结果与探测进度 ----------

type ResultFilter = "all" | "failed";

function ImportProgress({ result, onDone, onDoneToSidebar }: ImportTabProps & { result: ImportRunResult }) {
  const { t } = useTranslation();
  const job = useTasks((state) => (result.jobId ? state.jobs[result.jobId] : undefined));
  const [filter, setFilter] = useState<ResultFilter>("all");
  const [starting, setStarting] = useState(false);
  const listRef = useRef<HTMLDivElement>(null);
  /** 用户没有往上翻时，新结果到来就跟着滚到底 */
  const stickRef = useRef(true);

  /** 要测试连接的账号：新账号和换了登录凭据的账号 */
  const written = [...result.added, ...result.updated];
  const nothing = written.length === 0 && result.archived.length === 0;
  /** 只换了微软账号的存档密码：不用测试 */
  const quiet = written.length === 0 && !nothing;
  /** 选择了不测试：账号标为未检测，可以现在补测 */
  const unprobed = written.length > 0 && result.jobId === null;
  const finished = nothing || quiet || unprobed || job?.finished === true;
  const total = job?.total ?? written.length;
  const done = job?.done ?? 0;
  const ok = job?.ok ?? 0;
  const failed = job?.failed ?? 0;
  const results = job?.results;
  /** 叫停后没有检测的账号数 */
  const stopped = finished ? (job?.stopped ?? 0) : 0;
  const stopping = !finished && job?.stopping === true;

  const shown = useMemo(() => {
    const all = results ?? [];
    return filter === "failed" ? all.filter((item) => !item.ok) : all;
  }, [results, filter]);
  // 检测失败、现在还在账号清单里的（编号和地址都对得上）：导入页开着的时候也可能在侧栏删掉了几个
  const accounts = useAccounts().data;
  const failedIds = useMemo(() => failedAccountIds(results ?? [], accounts), [results, accounts]);
  // 关掉添加账号窗口，在侧栏选中检测失败的那几个，焦点交给侧栏的账号列表，方向键、删除这些快捷键接着能用。
  // 挡住它们的搜索和筛选清掉、分组展开，都由定位的现有逻辑做
  const selectFailed = () => {
    onDoneToSidebar();
    useUi.getState().revealAccounts(failedIds);
  };

  useEffect(() => {
    const list = listRef.current;
    if (list && stickRef.current) list.scrollTop = list.scrollHeight;
  }, [shown.length]);

  const probeNow = async () => {
    setStarting(true);
    try {
      const { jobId } = await api.accountReprobe(written);
      const tasks = useTasks.getState();
      tasks.registerJob(jobId, written.length);
      tasks.setImportResult({ ...result, jobId });
    } catch (error) {
      showError(error, t("import.progress.probeFailed"));
    } finally {
      setStarting(false);
    }
  };

  const summary = [
    t("import.progress.summary", { added: result.added.length, updated: result.updated.length + result.archived.length }),
    result.archived.length > 0 ? t("import.progress.archived", { count: result.archived.length }) : null,
    result.skippedExisting > 0 ? t("import.progress.skippedExisting", { count: result.skippedExisting }) : null,
    result.skippedSame > 0 ? t("import.progress.skippedSame", { count: result.skippedSame }) : null,
    result.unselected > 0 ? t("import.progress.unselected", { count: result.unselected }) : null,
    result.invalid > 0 ? t("import.progress.skippedInvalid", { count: result.invalid }) : null,
    result.unmatched > 0 ? t("import.progress.unmatched", { count: result.unmatched }) : null,
  ].filter(Boolean);

  return (
    <>
      <TabBody className="flex flex-col gap-3">
        <div className="flex items-start gap-3">
          <span
            className={cn(
              "mt-0.5 grid size-8 shrink-0 place-items-center rounded-full",
              nothing || unprobed || stopped > 0
                ? "bg-foreground/[0.07] text-muted-foreground"
                : finished
                  ? failed > 0
                    ? "bg-warn/15 text-warn"
                    : "bg-ok/15 text-ok"
                  : "bg-primary/10 text-primary",
            )}
          >
            {nothing || unprobed || stopped > 0 ? (
              <Info className="size-4" />
            ) : finished ? (
              <Check className="size-4" strokeWidth={2.5} />
            ) : (
              <Loader2 className="size-4 animate-spin" />
            )}
          </span>
          <div className="min-w-0 flex-1">
            <h3 className="text-[14px] font-semibold" data-import-result-title>
              {nothing
                ? t("import.progress.nothingAdded")
                : quiet
                  ? t("import.progress.archivedOnly")
                  : unprobed
                    ? t("import.progress.notProbed")
                    : finished
                      ? t(stopped > 0 ? "import.progress.stopped" : "import.progress.finished")
                      : t("import.progress.running")}
            </h3>
            <p className="mt-0.5 text-[12.5px] text-muted-foreground" data-import-summary>
              {summary.join(t("common.comma"))}
            </p>
          </div>
          {unprobed && (
            <Button size="sm" disabled={starting} onClick={() => void probeNow()}>
              {starting && <Loader2 data-icon="inline-start" className="animate-spin" />}
              {t("import.progress.probeNow")}
            </Button>
          )}
          {/* 只停还没开始测的；正在测的测完，没测的仍是未检测 */}
          {!finished && job && (
            <Button size="sm" variant="outline" data-import-stop disabled={stopping}
              title={t("probe.stopTitle")} onClick={() => useTasks.getState().stopJob(job.jobId)}>
              {stopping && <Loader2 data-icon="inline-start" className="animate-spin" />}
              {t(stopping ? "import.progress.stopping" : "import.progress.stop")}
            </Button>
          )}
        </div>

        {!nothing && !quiet && !unprobed && (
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
                  <span className="font-mono font-medium text-foreground tabular-nums" data-import-ok>{ok}</span>
                </span>
                <span className="flex items-center gap-1.5 text-muted-foreground">
                  <span className="size-1.5 rotate-45 rounded-[1px] bg-danger" />
                  {t("import.progress.failed")}
                  <span className="font-mono font-medium text-foreground tabular-nums">{failed}</span>
                </span>
                {stopped > 0 && (
                  <span className="flex items-center gap-1.5 text-muted-foreground">
                    <span className="size-1.5 rounded-full bg-foreground/30" />
                    {t("import.progress.stoppedCount")}
                    <span className="font-mono font-medium text-foreground tabular-nums" data-import-stopped>{stopped}</span>
                  </span>
                )}

                {finished && failedIds.length > 0 && (
                  <Button size="xs" variant="ghost" data-import-select-failed className="ml-auto" onClick={selectFailed}>
                    <ListChecks />
                    {t("import.progress.selectFailed", { count: failedIds.length })}
                  </Button>
                )}
                <div className={cn("flex items-center gap-0.5 rounded-md bg-foreground/[0.06] p-0.5", !(finished && failedIds.length > 0) && "ml-auto")}>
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
              {stopped > 0 && (
                <p className="mt-2 text-[12px] leading-relaxed text-muted-foreground" data-import-stopped-hint>
                  {t("import.progress.stoppedHint", { count: stopped })}
                </p>
              )}
            </div>

            <div
              ref={listRef}
              data-import-results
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
    <li data-import-result={item.ok ? "ok" : "failed"} className="flex items-start gap-2.5 px-3 py-[7px] [contain-intrinsic-size:auto_32px] [content-visibility:auto]">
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
