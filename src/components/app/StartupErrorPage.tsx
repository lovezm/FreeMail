import { useEffect, useId, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Database, DatabaseBackup, FileKey, FileX, HardDrive, KeyRound, ShieldX, TriangleAlert, type LucideIcon } from "lucide-react";
import { Button } from "@/components/ui/button";
import { api, type StartupFailure, type StartupKind } from "@/ipc";
import { buildStartupReport, isUpgradeCopyName, maskSummary } from "@/lib/diagnostics";
import { errorMessage } from "@/lib/errors";
import { isMac, TRAFFIC_LIGHT_WIDTH } from "@/lib/platform";
import { PaneHeader } from "./PaneHeader";
import { PreviewBanner } from "./PreviewBanner";

const KINDS: readonly string[] = [
  "keyring", "key_file", "key_missing", "key_file_missing", "key_mismatch",
  "schema_newer", "upgrade_copy", "upgrade_failed", "db_busy", "db_corrupt", "storage", "other",
] satisfies StartupKind[];
const ICONS: Record<StartupKind, LucideIcon> = {
  keyring: KeyRound,
  key_file: FileKey,
  key_missing: KeyRound,
  key_file_missing: FileX,
  key_mismatch: ShieldX,
  schema_newer: DatabaseBackup,
  upgrade_copy: DatabaseBackup,
  upgrade_failed: DatabaseBackup,
  db_busy: Database,
  db_corrupt: Database,
  storage: HardDrive,
  other: TriangleAlert,
};
/** 钥匙串的说明分系统写；别的系统用通用写法 */
const KEYRING_SYSTEMS = ["macos", "windows", "linux"];
/** 主密钥找不到或对不上：最后都写想从头开始怎么办，以及从头开始以后要留意什么 */
const KEY_LOST: readonly string[] = ["key_missing", "key_file_missing", "key_mismatch"] satisfies StartupKind[];
/** 主密钥在系统的密钥存储里（不在数据目录的 master.key 里）的两类：写主密钥在哪，以及换电脑走备份与恢复 */
const KEY_IN_STORE: readonly string[] = ["key_missing", "key_mismatch"] satisfies StartupKind[];

/** 文案里用反引号括起来的是技术名称：等宽显示，不在连字符处折行。 */
function withCode(text: string) {
  return text.split("`").map((part, index) =>
    index % 2 === 1 ? <code key={index} className="font-mono text-[12px] whitespace-nowrap">{part}</code> : part,
  );
}

/**
 * 启动失败的说明页：打不开数据时主界面不挂，整个窗口只显示这一页。
 * 这时 App 里的提示条、React Query、各个状态仓库都不在，只用文案和按钮；结果写在页面上的状态行里。
 * 数据目录和原始说明在外壳里已把家目录换成 ~，这里再用打码规则兜底一遍。
 */
export function StartupErrorPage({ failure }: { failure: StartupFailure }) {
  const { t } = useTranslation();
  const titleId = useId();
  const retryButton = useRef<HTMLButtonElement>(null);
  const manualBox = useRef<HTMLTextAreaElement>(null);
  const [status, setStatus] = useState("");
  const [manual, setManual] = useState<string | null>(null);
  const kind = (KINDS.includes(failure.kind) ? failure.kind : "other") as StartupKind;
  const Icon = ICONS[kind];
  const system = KEYRING_SYSTEMS.includes(failure.os) ? failure.os : "other";
  const versions = { found: failure.foundVersion ?? "?", supported: failure.supportedVersion };
  const steps: unknown = t(`startup.kind.${kind}.steps`, { returnObjects: true });
  const dataDir = useMemo(() => (failure.dataDir ? maskSummary(failure.dataDir, "") : null), [failure.dataDir]);
  const detail = useMemo(() => maskSummary(failure.detail, ""), [failure.detail]);
  const kept = isUpgradeCopyName(failure.keptCopy) ? failure.keptCopy : null;
  const copies = kind === "schema_newer" ? failure.copies.filter((copy) => isUpgradeCopyName(copy.name)) : [];

  // 不跟着焦点滚动：窗口矮、内容长时，焦点落到底部的「重试」上会把标题和原因滚出视野
  useEffect(() => {
    retryButton.current?.focus({ preventScroll: true });
  }, []);

  useEffect(() => {
    if (manual === null) return;
    manualBox.current?.focus();
    manualBox.current?.select();
  }, [manual]);

  const run = (action: () => Promise<void>) => {
    setStatus("");
    action().catch((error: unknown) => setStatus(errorMessage(error)));
  };

  // 网页视图只在处理点击的当下允许写剪贴板，前面不能等任何异步调用；写不进时给全选好的只读文本框
  const copy = () => {
    const text = buildStartupReport({
      version: failure.appVersion, os: failure.os, arch: failure.arch, kind: failure.kind, code: failure.code,
      foundVersion: failure.foundVersion, supportedVersion: failure.supportedVersion, keptCopy: failure.keptCopy,
      detail: failure.detail, now: Date.now(),
    });
    const fallback = () => {
      setStatus("");
      setManual(text);
    };
    try {
      if (!navigator.clipboard) {
        fallback();
        return;
      }
      navigator.clipboard.writeText(text).then(() => {
        setManual(null);
        setStatus(t("startup.copied"));
      }, fallback);
    } catch {
      fallback();
    }
  };

  const label = "text-[12px] font-medium text-muted-foreground";
  const mono = "font-mono text-[12px] leading-relaxed break-all select-text";

  return (
    <section data-startup-error={kind} aria-labelledby={titleId} className="flex h-full flex-col bg-background text-foreground">
      <PreviewBanner />
      <PaneHeader style={{ paddingLeft: isMac ? TRAFFIC_LIGHT_WIDTH : 16 }} />
      {/* 滚动容器本身不能拖动窗口：Windows、Linux 上点它的滚动条时，按下的就是它自己。
          里面那层撑满可见高度，空白处照样能拖 */}
      <div className="grid min-h-0 flex-1 overflow-auto">
        <div data-tauri-drag-region className="flex justify-center px-6 pt-2 pb-10">
          <div data-tauri-drag-region className="grid w-full max-w-[560px] content-start gap-4 text-[13px] leading-relaxed">
            <div data-tauri-drag-region className="flex items-center gap-3">
              <div data-tauri-drag-region className="grid size-11 shrink-0 place-items-center rounded-xl border border-dashed border-warn/50 text-warn [&_svg]:size-5">
                <Icon className="pointer-events-none" />
              </div>
              <h1 id={titleId} data-tauri-drag-region className="text-[16px] font-semibold">
                {t(`startup.kind.${kind}.title`)}
              </h1>
            </div>
            <p data-tauri-drag-region data-startup-reason>{t(`startup.kind.${kind}.reason`, versions)}</p>

            {kept && <p data-tauri-drag-region data-startup-kept>{t("startup.kept", { name: kept })}</p>}

            <div data-tauri-drag-region className="grid gap-1.5">
              <p data-tauri-drag-region className={label}>{t("startup.steps")}</p>
              <ul data-tauri-drag-region data-startup-steps className="grid list-disc gap-1 pl-5">
                {kind === "keyring" && (
                  <>
                    <li data-tauri-drag-region>{t(`startup.keyring.${system}`)}</li>
                    <li data-tauri-drag-region>{t("startup.keyring.onlyWithData")}</li>
                  </>
                )}
                {/* 主密钥在系统的密钥存储里时，先按系统写它放在哪（找不到时还写怎么找回）；在 master.key 里时不提密钥存储 */}
                {KEY_IN_STORE.includes(kind) && (
                  <li data-tauri-drag-region data-startup-key-store>
                    {withCode(t(`startup.keyStore.${system}`))}
                    {kind === "key_missing" && t(`startup.keyStoreMissing.${system}`)}
                  </li>
                )}
                {(Array.isArray(steps) ? steps : []).map((step) => (
                  <li key={String(step)} data-tauri-drag-region>{String(step)}</li>
                ))}
                {/* 主密钥在 master.key 里时它跟着数据目录走，换电脑那一条不适用，那一页自己写只拷了 freemail.db 的情况 */}
                {KEY_IN_STORE.includes(kind) && <li data-tauri-drag-region>{t("startup.keyHelp.migrate")}</li>}
                {KEY_LOST.includes(kind) && (
                  <>
                    <li data-tauri-drag-region>{t("startup.keyHelp.fresh")}</li>
                    <li data-tauri-drag-region>{t(`startup.kind.${kind}.afterFresh`)}</li>
                  </>
                )}
                {/* 退回这一条只在真列出了副本时写，免得和下面的「没找到副本」打架 */}
                {kind === "schema_newer" && copies.length > 0 && <li data-tauri-drag-region>{t("startup.copies.step")}</li>}
              </ul>
            </div>

            {kind === "schema_newer" && (
              <div data-tauri-drag-region data-startup-copies className="grid gap-1.5">
                <p data-tauri-drag-region className={label}>{t("startup.copies.title")}</p>
                {copies.length > 0 ? (
                  <>
                    <ul className="grid gap-1">
                      {copies.map((item) => (
                        <li key={item.name} data-startup-copy={item.name} className="rounded-md border bg-muted/30 px-2.5 py-1.5">
                          <span className={mono}>{item.name}</span>
                          <span className="block text-[12px] text-muted-foreground">
                            {t("startup.copies.item", { version: item.version, createdAt: item.createdAt })}
                            {"，"}
                            {item.sameVersion
                              ? <span className="font-medium text-ok">{t("startup.copies.same")}</span>
                              : t("startup.copies.older", { supported: failure.supportedVersion })}
                          </span>
                        </li>
                      ))}
                    </ul>
                    <p data-tauri-drag-region>{t("startup.copies.howTo")}</p>
                    <p data-tauri-drag-region className="text-warn">{t("startup.copies.loseNewer")}</p>
                  </>
                ) : (
                  <p data-tauri-drag-region>{t("startup.copies.none")}</p>
                )}
              </div>
            )}

            <div className="grid gap-1">
              <p data-tauri-drag-region className={label}>{t("startup.dataDir")}</p>
              <p data-startup-data-dir className={mono}>{dataDir ?? t("startup.dataDirUnknown")}</p>
            </div>
            <div className="grid gap-1">
              <p data-tauri-drag-region className={label}>{t("startup.detail")}</p>
              <p data-startup-detail className={mono + " text-muted-foreground"}>{detail}</p>
            </div>

            <div className="flex flex-wrap items-center gap-2 pt-1">
              <Button ref={retryButton} size="sm" onClick={() => run(() => api.startupRestart())}>{t("startup.retry")}</Button>
              <Button size="sm" variant="outline" disabled={!failure.dataDir} onClick={() => run(() => api.startupRevealDataDir())}>
                {t("startup.reveal")}
              </Button>
              <Button size="sm" variant="outline" onClick={copy}>{t("startup.copy")}</Button>
              <Button size="sm" variant="outline" onClick={() => run(() => api.startupQuit())}>{t("startup.quit")}</Button>
            </div>
            <p role="status" aria-live="polite" data-startup-status className="min-h-5 text-[12px] text-muted-foreground">{status}</p>
            {manual !== null && (
              <div className="grid gap-1.5">
                <p className="text-[12px] text-muted-foreground">{t("startup.copyFailed")}</p>
                <textarea
                  ref={manualBox}
                  data-startup-manual
                  readOnly
                  value={manual}
                  aria-label={t("startup.reportLabel")}
                  rows={8}
                  onFocus={(event) => event.currentTarget.select()}
                  className="w-full resize-none rounded-md border bg-muted/30 px-2 py-1.5 font-mono text-[11px] leading-4 select-text"
                />
              </div>
            )}
            <p data-tauri-drag-region className="text-[12px] text-faint">{t("startup.copyHint")}</p>
          </div>
        </div>
      </div>
    </section>
  );
}
