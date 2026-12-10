import { memo, useRef, type CSSProperties } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { useTranslation } from "react-i18next";
import type { ImportHeader, ImportRow, ImportRowStatus } from "@/ipc";
import { cn } from "@/lib/utils";
import { useTasks } from "@/stores/tasks";
import { checkKey, isChecked, selectable } from "./importSelection";

const ROW_HEIGHT = 30;
const COLUMNS = "grid-cols-[28px_44px_minmax(150px,1.6fr)_64px_64px_minmax(96px,1fr)_84px_minmax(120px,1.6fr)]";

const STATUS_TONE: Record<ImportRowStatus, string> = {
  new: "bg-ok/12 text-ok",
  changed: "bg-primary/10 text-primary",
  rotated: "bg-warn/15 text-warn",
  same: "bg-foreground/[0.06] text-muted-foreground",
  conflict: "bg-danger/10 text-danger",
  invalid: "bg-danger/10 text-danger",
  unmatched: "bg-danger/10 text-danger",
  duplicate: "bg-warn/15 text-warn",
};

interface Props {
  rows: ImportRow[];
  checks: Record<string, boolean>;
  updateExisting: boolean;
  busy: boolean;
  /** 第一次预检还没出结果：表格里说正在预检，不说"没有行" */
  loading: boolean;
}

/** 预检表：每行一个账号，虚拟列表，几万行也不卡。表头的勾选框只管当前筛选里能勾的行。 */
export function ImportPreviewTable({ rows, checks, updateExisting, busy, loading }: Props) {
  const { t } = useTranslation();
  const scrollRef = useRef<HTMLDivElement>(null);
  const setChecks = useTasks((state) => state.setImportChecks);
  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => ROW_HEIGHT,
    getItemKey: (index) => rows[index].lineNo,
    overscan: 12,
  });

  const choosable = rows.filter((row) => selectable(row, updateExisting));
  const checkedCount = choosable.filter((row) => isChecked(row, checks, updateExisting)).length;
  const allChecked = choosable.length > 0 && checkedCount === choosable.length;

  return (
    <div
      role="table"
      aria-label={t("import.table.label")}
      aria-busy={busy}
      aria-rowcount={rows.length + 1}
      className={cn("flex min-h-[150px] flex-1 flex-col [@media(max-height:720px)]:min-h-[120px] overflow-hidden rounded-lg border bg-background transition-opacity dark:bg-input/20", busy && "opacity-60")}
    >
      <div role="row" className={cn("grid shrink-0 items-center border-b bg-muted/40 px-2 text-[11px] text-muted-foreground", COLUMNS)} style={{ height: 28 }}>
        <span role="columnheader" className="grid place-items-center">
          <input
            type="checkbox"
            className="accent-primary"
            aria-label={t("import.table.checkAll")}
            checked={allChecked}
            disabled={choosable.length === 0}
            ref={(el) => { if (el) el.indeterminate = checkedCount > 0 && !allChecked; }}
            onChange={() => setChecks(choosable.map(checkKey), !allChecked)}
          />
        </span>
        {(["line", "email", "kind", "delimiter", "server", "status", "detail"] as const).map((key) => (
          <span key={key} role="columnheader" className="truncate px-1">{t(`import.table.columns.${key}`)}</span>
        ))}
      </div>
      <div ref={scrollRef} className="scroll-thin min-h-0 flex-1 overflow-y-auto">
        {rows.length === 0 ? (
          <div data-import-table-placeholder={loading ? "loading" : "empty"} className="grid h-full place-items-center px-4 text-[12px] text-faint">
            {t(loading ? "import.table.loading" : "import.table.empty")}
          </div>
        ) : (
          <div role="rowgroup" style={{ height: virtualizer.getTotalSize(), position: "relative" }}>
            {virtualizer.getVirtualItems().map((item) => {
              const row = rows[item.index];
              return (
                <PreviewRow
                  key={row.lineNo}
                  row={row}
                  checked={isChecked(row, checks, updateExisting)}
                  canCheck={selectable(row, updateExisting)}
                  style={{ transform: `translateY(${item.start}px)`, height: ROW_HEIGHT }}
                />
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
}

const PreviewRow = memo(function PreviewRow({ row, checked, canCheck, style }: { row: ImportRow; checked: boolean; canCheck: boolean; style: CSSProperties }) {
  const { t } = useTranslation();
  const setChecks = useTasks((state) => state.setImportChecks);
  const existing = row.status === "changed" || row.status === "same" || row.status === "rotated" || row.status === "conflict";
  let server = "";
  let pending = false;
  if (existing) server = t("import.table.keepServer");
  else if (row.status === "new" && row.kind === "microsoft") server = t("import.table.microsoftAuth");
  else if (row.status === "new" && row.serverName) {
    server = row.serverName;
    pending = row.serverId === null;
  }
  const detail = row.reason ?? (row.note ? t("import.table.note", { note: row.note }) : "");

  return (
    <div
      role="row"
      data-import-line={row.lineNo}
      data-import-status={row.status}
      data-import-delimiter={row.delimiter ?? ""}
      className={cn("absolute inset-x-0 top-0 grid items-center border-b border-border/50 px-2 text-[12px]", COLUMNS, !canCheck && "text-muted-foreground")}
      style={style}
    >
      <span role="cell" className="grid place-items-center">
        <input
          type="checkbox"
          className="accent-primary"
          aria-label={t("import.table.check", { line: row.lineNo })}
          checked={checked}
          disabled={!canCheck}
          onChange={(event) => setChecks([checkKey(row)], event.target.checked)}
        />
      </span>
      <span role="cell" className="px-1 font-mono text-[11px] text-faint tabular-nums">{row.lineNo}</span>
      <span role="cell" className="truncate px-1 font-mono text-[11.5px] text-foreground/90 select-text" title={row.email ?? undefined}>
        {row.email ?? "—"}
      </span>
      <span role="cell" className="truncate px-1">{row.kind ? t(`import.table.kind.${row.kind}`) : ""}</span>
      <span role="cell" className="truncate px-1 text-muted-foreground">{row.delimiter ? t(`import.table.delimiter.${row.delimiter}`) : ""}</span>
      <span role="cell" className="flex min-w-0 items-baseline gap-1 px-1" title={server}>
        <span className="truncate">{server}</span>
        {pending && <span className="shrink-0 text-[10.5px] text-faint">{t("import.table.saveOnImport")}</span>}
      </span>
      <span role="cell" className="px-1">
        <span className={cn("inline-flex h-[18px] max-w-full items-center truncate rounded-[4px] px-1.5 text-[11px] font-medium", STATUS_TONE[row.status])}>
          {t(`import.table.status.${row.status}`)}
        </span>
      </span>
      <span role="cell" className={cn("truncate px-1 text-[11.5px]", row.reason ? "text-muted-foreground" : "text-foreground/80")} title={detail}>
        {detail}
      </span>
    </div>
  );
});

/** 认出表头时的说明：第几行是表头，各列是什么，哪些列不导入 */
export function ImportHeaderNote({ header }: { header: ImportHeader }) {
  const { t } = useTranslation();
  const columns = header.columns.map((column) => t(`import.table.column.${column}`)).join("、");
  const ignored = header.columns.flatMap((column, index) => (column === "ignored" ? [index + 1] : []));
  return (
    <p role="status" data-import-header className="shrink-0 rounded-md bg-primary/[0.06] px-2.5 py-1.5 text-[11.5px] leading-relaxed text-foreground/85">
      {t("import.table.header", { line: header.lineNo, columns })}
      {ignored.length > 0 && t("import.table.headerIgnored", { columns: ignored.join("、") })}
    </p>
  );
}
