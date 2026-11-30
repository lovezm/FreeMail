import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { Check, CircleAlert, Eye, EyeOff, Info, Lightbulb, Loader2, Minus, PlugZap, TriangleAlert, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectGroup, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { useDebouncedValue } from "@/hooks/useDebouncedValue";
import { api } from "@/ipc";
import type { ConnTestReport, ConnTestStepName, ImapConfigInput, ImapSecurity } from "@/ipc";
import { errorMessage } from "@/lib/errors";
import { cn } from "@/lib/utils";
import { useUi } from "@/stores/ui";
import { Callout, TabFooter } from "./TabFrame";

const EMAIL_RE = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;
const STEP_ORDER: ConnTestStepName[] = ["connect", "tls", "greeting", "login", "list"];
const DEFAULT_PORT: Record<ImapSecurity, string> = { tls: "993", starttls: "143", none: "143" };
/** 诊断面板里最多直接列出几个文件夹名 */
const FOLDER_LIMIT = 8;

interface FormState {
  email: string;
  loginName: string;
  password: string;
  host: string;
  port: string;
  security: ImapSecurity;
  acceptInvalidCerts: boolean;
}

const INITIAL_FORM: FormState = {
  email: "",
  loginName: "",
  password: "",
  host: "",
  port: "993",
  security: "tls",
  acceptInvalidCerts: false,
};

type PresetState =
  | { status: "idle" }
  | { status: "loading" }
  | { status: "found"; hint: string | null }
  | { status: "none" };

type TestState =
  | { status: "idle" }
  | { status: "running" }
  | { status: "done"; report: ConnTestReport }
  | { status: "failed"; message: string };

/**
 * 自定义 IMAP：左边填表，右边是连接诊断。
 * 邮箱地址填完后自动查预设（服务器、端口、加密方式、提示语）；
 * “测试连接”逐步列出结果；“保存”时后端会再测一次，失败原因就地显示。
 */
export function ImapTab({ onDone }: { onDone(): void }) {
  const { t } = useTranslation();
  const ids = useId();
  const [form, setForm] = useState<FormState>(INITIAL_FORM);
  const [showPassword, setShowPassword] = useState(false);
  const [preset, setPreset] = useState<PresetState>({ status: "idle" });
  const [test, setTest] = useState<TestState>({ status: "idle" });
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);

  /** 用户亲手改过的服务器字段，之后预设不再覆盖它们 */
  const touched = useRef({ host: false, port: false, security: false });
  const lookedUpDomain = useRef("");
  const lookupSeq = useRef(0);
  const testSeq = useRef(0);

  /** 改动任何会影响连接的字段后，旧的测试结果和保存错误就作废 */
  const update = (patch: Partial<FormState>) => {
    setForm((previous) => ({ ...previous, ...patch }));
    testSeq.current += 1;
    setTest({ status: "idle" });
    setSaveError(null);
  };

  const lookupPreset = async (rawEmail: string) => {
    const email = rawEmail.trim();
    if (!EMAIL_RE.test(email)) return;
    const domain = email.slice(email.lastIndexOf("@") + 1).toLowerCase();
    if (domain === lookedUpDomain.current) return;
    lookedUpDomain.current = domain;
    const seq = ++lookupSeq.current;
    setPreset({ status: "loading" });
    try {
      const found = await api.imapPreset(email);
      if (seq !== lookupSeq.current) return;
      if (!found) {
        setPreset({ status: "none" });
        return;
      }
      update({
        ...(touched.current.host ? null : { host: found.host }),
        ...(touched.current.port ? null : { port: String(found.port) }),
        ...(touched.current.security ? null : { security: found.security }),
      });
      setPreset({ status: "found", hint: found.hint });
    } catch (error) {
      if (seq !== lookupSeq.current) return;
      // 查预设失败不妨碍手动填写，但要让用户知道原因
      lookedUpDomain.current = "";
      setPreset({ status: "idle" });
      toast.error(t("imap.presetFailed"), { description: errorMessage(error) });
    }
  };

  // 邮箱地址停止输入一小会儿后自动查预设；失焦时也会立即查一次
  const debouncedEmail = useDebouncedValue(form.email, 600);
  useEffect(() => {
    // lookupPreset 只用到 ref 和 setState，不需要列入依赖
    void lookupPreset(debouncedEmail);
  }, [debouncedEmail]);

  const portText = form.port.trim();
  const portNumber = Number(portText);
  const portValid = /^\d{1,5}$/.test(portText) && portNumber >= 1 && portNumber <= 65535;
  const emailValid = EMAIL_RE.test(form.email.trim());
  const ready = emailValid && form.password !== "" && form.host.trim() !== "" && portValid;

  const config: ImapConfigInput = {
    email: form.email.trim(),
    loginName: form.loginName.trim() || null,
    password: form.password,
    host: form.host.trim(),
    port: portNumber,
    security: form.security,
    acceptInvalidCerts: form.acceptInvalidCerts,
  };

  const runTest = async () => {
    const seq = ++testSeq.current;
    setTest({ status: "running" });
    setSaveError(null);
    try {
      const report = await api.imapTest(config);
      if (seq === testSeq.current) setTest({ status: "done", report });
    } catch (error) {
      if (seq === testSeq.current) setTest({ status: "failed", message: errorMessage(error) });
    }
  };

  const save = async () => {
    if (!ready || saving) return;
    setSaving(true);
    setSaveError(null);
    try {
      const account = await api.imapAdd(config);
      toast.success(t("imap.added"), { description: account.email });
      useUi.getState().reveal(account.id);
      onDone();
    } catch (error) {
      setSaveError(errorMessage(error));
    } finally {
      setSaving(false);
    }
  };

  const testing = test.status === "running";

  return (
    <>
      <div className="flex min-h-0 flex-1">
        <form
          className="scroll-thin flex min-w-0 flex-1 flex-col gap-3.5 overflow-y-auto px-5 py-4"
          onSubmit={(event) => {
            event.preventDefault();
            void save();
          }}
        >
          <Field id={`${ids}-email`} label={t("imap.email")}>
            <Input
              id={`${ids}-email`}
              type="email"
              value={form.email}
              onChange={(event) => update({ email: event.target.value })}
              onBlur={() => void lookupPreset(form.email)}
              placeholder="name@example.com"
              autoComplete="off"
              spellCheck={false}
              className="font-mono text-[12.5px]!"
            />
          </Field>

          {preset.status === "found" && preset.hint && (
            <Callout tone="info" icon={<Lightbulb />} className="-mt-1">
              {preset.hint}
            </Callout>
          )}
          {preset.status === "none" && (
            <p className="-mt-2 flex items-center gap-1.5 text-[12px] text-muted-foreground">
              <Info className="size-3.5 shrink-0" />
              {t("imap.presetNone")}
            </p>
          )}

          <div className="grid grid-cols-2 gap-3">
            <Field id={`${ids}-password`} label={t("imap.password")}>
              <div className="relative">
                <Input
                  id={`${ids}-password`}
                  type={showPassword ? "text" : "password"}
                  value={form.password}
                  onChange={(event) => update({ password: event.target.value })}
                  autoComplete="new-password"
                  spellCheck={false}
                  className="pr-8 font-mono text-[12.5px]!"
                />
                <button
                  type="button"
                  onClick={() => setShowPassword((shown) => !shown)}
                  aria-label={showPassword ? t("imap.hidePassword") : t("imap.showPassword")}
                  aria-pressed={showPassword}
                  className="absolute top-1/2 right-1 grid size-6 -translate-y-1/2 place-items-center rounded-md text-muted-foreground outline-none hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50"
                >
                  {showPassword ? <EyeOff className="size-3.5" /> : <Eye className="size-3.5" />}
                </button>
              </div>
            </Field>
            <Field id={`${ids}-login`} label={t("imap.loginName")} optional={t("common.optional")}>
              <Input
                id={`${ids}-login`}
                value={form.loginName}
                onChange={(event) => update({ loginName: event.target.value })}
                placeholder={t("imap.loginNamePlaceholder")}
                autoComplete="off"
                spellCheck={false}
                className="font-mono text-[12.5px]! placeholder:font-sans"
              />
            </Field>
          </div>

          <div className="mt-1 flex items-center gap-2 text-[11px] font-medium tracking-wider text-faint">
            {t("imap.serverSection")}
            {preset.status === "loading" && <Loader2 className="size-3 animate-spin" />}
            {preset.status === "found" && (
              <span className="animate-rise font-normal tracking-normal text-ok">{t("imap.presetApplied")}</span>
            )}
            <span className="h-px flex-1 bg-border" />
          </div>

          <div className="grid grid-cols-[minmax(0,1fr)_76px_124px] gap-3">
            <Field id={`${ids}-host`} label={t("imap.host")}>
              <Input
                id={`${ids}-host`}
                value={form.host}
                onChange={(event) => {
                  touched.current.host = true;
                  update({ host: event.target.value });
                }}
                placeholder="imap.example.com"
                autoComplete="off"
                spellCheck={false}
                className="font-mono text-[12.5px]!"
              />
            </Field>
            <Field id={`${ids}-port`} label={t("imap.port")}>
              <Input
                id={`${ids}-port`}
                value={form.port}
                onChange={(event) => {
                  touched.current.port = true;
                  update({ port: event.target.value.replace(/[^\d]/g, "").slice(0, 5) });
                }}
                inputMode="numeric"
                aria-invalid={!portValid}
                className="font-mono text-[12.5px]!"
              />
            </Field>
            <Field id={`${ids}-security`} label={t("imap.security")}>
              <Select
                value={form.security}
                onValueChange={(value) => {
                  const security = value as ImapSecurity;
                  touched.current.security = true;
                  // 端口还是某种加密方式的默认值时，跟着加密方式一起换
                  const portIsDefault = Object.values(DEFAULT_PORT).includes(form.port.trim());
                  update({ security, ...(portIsDefault ? { port: DEFAULT_PORT[security] } : null) });
                }}
              >
                <SelectTrigger id={`${ids}-security`} className="w-full">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectGroup>
                    <SelectItem value="tls">{t("security.tls")}</SelectItem>
                    <SelectItem value="starttls">{t("security.starttls")}</SelectItem>
                    <SelectItem value="none">{t("security.none")}</SelectItem>
                  </SelectGroup>
                </SelectContent>
              </Select>
            </Field>
          </div>

          {!portValid && <p className="-mt-2 text-[12px] text-danger">{t("imap.portInvalid")}</p>}

          {form.security === "none" ? (
            <Callout tone="warn" icon={<TriangleAlert />}>
              {t("imap.plainWarning")}
            </Callout>
          ) : (
            <label
              htmlFor={`${ids}-certs`}
              className="flex items-center gap-3 rounded-lg border px-3 py-2 transition-colors hover:bg-muted/40"
            >
              <span className="min-w-0 flex-1">
                <span className="block text-[12.5px] font-medium">{t("imap.acceptInvalidCerts")}</span>
                <span className="block text-[11.5px] text-muted-foreground">{t("imap.acceptInvalidCertsHint")}</span>
              </span>
              <Switch
                id={`${ids}-certs`}
                checked={form.acceptInvalidCerts}
                onCheckedChange={(checked) => update({ acceptInvalidCerts: checked })}
              />
            </label>
          )}

          {/* 让回车键可以提交表单 */}
          <button type="submit" className="hidden" tabIndex={-1} aria-hidden="true" />
        </form>

        <aside className="scroll-thin w-[256px] shrink-0 overflow-y-auto border-l bg-muted/30 px-4 py-4">
          <Diagnostics test={test} security={form.security} />
        </aside>
      </div>

      <TabFooter
        note={
          saveError ? (
            // 保存失败的原因紧挨着“保存”按钮显示，不挤占表单的高度
            <span role="alert" className="flex animate-rise items-start gap-1.5 text-danger select-text">
              <CircleAlert className="mt-[2px]" />
              <span className="line-clamp-2">
                <span className="font-medium">{t("imap.saveFailed")}</span>
                {saveError}
              </span>
            </span>
          ) : (
            <>
              <Info />
              {t("imap.footerNote")}
            </>
          )
        }
      >
        <Button variant="outline" disabled={!ready || testing || saving} onClick={() => void runTest()}>
          {testing ? <Loader2 data-icon="inline-start" className="animate-spin" /> : <PlugZap data-icon="inline-start" />}
          {testing ? t("imap.testing") : t("imap.test")}
        </Button>
        <Button disabled={!ready || saving} onClick={() => void save()}>
          {saving && <Loader2 data-icon="inline-start" className="animate-spin" />}
          {saving ? t("imap.saving") : t("common.save")}
        </Button>
      </TabFooter>
    </>
  );
}

function Field({
  id,
  label,
  optional,
  children,
}: {
  id: string;
  label: string;
  optional?: string;
  children: ReactNode;
}) {
  return (
    <div className="flex min-w-0 flex-col gap-1.5">
      <label htmlFor={id} className="flex items-baseline gap-1.5 text-[12px] font-medium text-foreground/85">
        {label}
        {optional && <span className="font-normal text-faint">{optional}</span>}
      </label>
      {children}
    </div>
  );
}

type StepView = "idle" | "running" | "ok" | "fail" | "skipped" | "off";

/** 右侧的连接诊断：把连接、加密、问候、登录、列出文件夹五步的成败与耗时逐一列出。 */
function Diagnostics({ test, security }: { test: TestState; security: ImapSecurity }) {
  const { t } = useTranslation();
  const report = test.status === "done" ? test.report : null;

  const failedAt = report ? report.steps.findIndex((step) => !step.ok) : -1;
  const failedName = failedAt === -1 ? null : report!.steps[failedAt].name;

  const rows = STEP_ORDER.map((name) => {
    const step = report?.steps.find((item) => item.name === name) ?? null;
    let view: StepView;
    if (test.status === "running") view = name === "tls" && security === "none" ? "off" : "running";
    else if (step) view = step.ok ? "ok" : "fail";
    else if (name === "tls" && security === "none") view = "off";
    else if (report) {
      // 报告里没有这一步：排在失败步骤之后的算“未执行”，其余算“已跳过”
      view = failedName && STEP_ORDER.indexOf(name) > STEP_ORDER.indexOf(failedName) ? "skipped" : "off";
    } else view = "idle";
    return { name, step, view };
  });

  return (
    <div className="flex min-h-full flex-col">
      <div className="flex items-center justify-between">
        <h3 className="text-[12.5px] font-semibold">{t("imap.diag.title")}</h3>
        {report && (
          <span
            className={cn(
              "animate-rise rounded-full px-1.5 py-px text-[11px] font-medium",
              report.ok ? "bg-ok/15 text-ok" : "bg-danger/12 text-danger",
            )}
          >
            {report.ok ? t("imap.diag.passed") : t("imap.diag.failed")}
          </span>
        )}
        {test.status === "running" && (
          <span className="flex items-center gap-1 text-[11px] text-primary">
            <Loader2 className="size-3 animate-spin" />
            {t("imap.testing")}
          </span>
        )}
      </div>

      <ol className="mt-3.5">
        {rows.map(({ name, step, view }, index) => (
          <li key={name} className="relative flex gap-2.5 pb-3.5 last:pb-0">
            {index < rows.length - 1 && (
              <span className="absolute top-[18px] bottom-0 left-[7.5px] w-px bg-border" aria-hidden="true" />
            )}
            <StepIcon view={view} index={index} />
            <div
              key={view}
              className={cn("min-w-0 flex-1", (view === "ok" || view === "fail") && "animate-rise")}
              style={view === "ok" || view === "fail" ? { animationDelay: `${index * 70}ms` } : undefined}
            >
              <div className="flex items-baseline justify-between gap-2">
                <span
                  className={cn(
                    "text-[12.5px]",
                    view === "idle" || view === "skipped" || view === "off" ? "text-muted-foreground" : "text-foreground",
                    view === "fail" && "font-medium",
                  )}
                >
                  {t(`imap.diag.steps.${name}`)}
                </span>
                <span className="shrink-0 font-mono text-[11px] text-faint tabular-nums">
                  {step ? t("imap.diag.ms", { ms: step.ms }) : view === "skipped" ? t("imap.diag.notRun") : view === "off" && name === "tls" ? t("imap.diag.off") : ""}
                </span>
              </div>
              {step?.detail && (
                <p
                  className={cn(
                    "mt-0.5 text-[11.5px] leading-snug break-words select-text",
                    step.ok ? "text-muted-foreground" : "text-danger",
                  )}
                >
                  {step.detail}
                </p>
              )}
            </div>
          </li>
        ))}
      </ol>

      <div className="mt-4">
        {test.status === "idle" && (
          <p className="text-[12px] leading-relaxed text-muted-foreground">{t("imap.diag.idleHint")}</p>
        )}
        {test.status === "failed" && (
          <Callout tone="danger" icon={<CircleAlert />}>
            {test.message}
          </Callout>
        )}
        {report && !report.ok && report.error && (
          <Callout tone="danger" icon={<CircleAlert />}>
            {report.error}
          </Callout>
        )}
        {report?.ok && (
          <div className="animate-rise [animation-delay:380ms]">
            <p className="text-[12px] text-muted-foreground">
              {t("imap.diag.folders", { count: report.folders.length })}
            </p>
            <div className="mt-1.5 flex flex-wrap gap-1">
              {report.folders.slice(0, FOLDER_LIMIT).map((folder) => (
                <span
                  key={folder}
                  className="rounded-[4px] border bg-background px-1.5 py-px font-mono text-[11px] text-foreground/80"
                >
                  {folder}
                </span>
              ))}
              {report.folders.length > FOLDER_LIMIT && (
                <span className="px-1 py-px text-[11px] text-faint">
                  {t("imap.diag.moreFolders", { count: report.folders.length - FOLDER_LIMIT })}
                </span>
              )}
            </div>
          </div>
        )}
      </div>
    </div>
  );
}

function StepIcon({ view, index }: { view: StepView; index: number }) {
  const base = "relative z-10 mt-px grid size-4 shrink-0 place-items-center rounded-full";
  switch (view) {
    case "ok":
      return (
        <span className={cn(base, "bg-ok text-white")}>
          <Check className="size-2.5" strokeWidth={3.5} />
        </span>
      );
    case "fail":
      return (
        <span className={cn(base, "bg-danger text-white")}>
          <X className="size-2.5" strokeWidth={3.5} />
        </span>
      );
    case "running":
      return (
        <span className={cn(base, "border-[1.5px] border-primary/60 bg-background")}>
          <span
            className="size-1.5 animate-pulse rounded-full bg-primary"
            style={{ animationDelay: `${index * 160}ms` }}
          />
        </span>
      );
    case "skipped":
    case "off":
      return (
        <span className={cn(base, "border border-foreground/15 bg-background text-faint")}>
          <Minus className="size-2.5" strokeWidth={2.5} />
        </span>
      );
    case "idle":
      return <span className={cn(base, "border-[1.5px] border-foreground/20 bg-background")} />;
  }
}
