import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { Check, ChevronRight, CircleAlert, Eye, EyeOff, Info, Loader2, Minus, PlugZap, TriangleAlert, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectGroup, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { AliasLink } from "@/features/aliases/AliasLink";
import { openReceivingAccount, useAliases } from "@/features/aliases/useAliases";
import { useAccounts } from "@/hooks/useAccounts";
import { isApplePrivateDomain } from "@/lib/applePrivateMail";
import { useServers } from "@/hooks/useServers";
import { usesMicrosoftMail } from "@/lib/microsoftMail";
import { api } from "@/ipc";
import type { ConnTestReport, ConnTestStepName, ImapConfigInput, ImapSecurity } from "@/ipc";
import { errorMessage } from "@/lib/errors";
import { cn } from "@/lib/utils";
import { useUi } from "@/stores/ui";
import { Callout, TabFooter } from "./TabFrame";

const EMAIL_RE = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;
const emailDomain = (email: string) =>
  EMAIL_RE.test(email.trim()) ? email.trim().split("@")[1].toLowerCase() : "";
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

type TestState =
  | { status: "idle" }
  | { status: "running" }
  | { status: "done"; report: ConnTestReport }
  | { status: "failed"; message: string };

/** 账号密码添加：先按已登记域名匹配；显式选择邮局或手填主机时才改用其他目的地。 */
export function ImapTab({ onDone }: { onDone(): void }) {
  const { t } = useTranslation();
  const ids = useId();
  const [form, setForm] = useState<FormState>(INITIAL_FORM);
  const servers = useServers();
  const [serverChoice, setServerChoice] = useState("auto");
  const domain = emailDomain(form.email);
  const isIcloud = domain === "icloud.com";
  const exclusiveRelayDomain = isApplePrivateDomain(domain);
  // 别名簿里登记过的完整地址不能作为登录账号添加：苹果隐藏地址进入关联模式，其他类型提示去收信邮箱里看
  const aliases = useAliases();
  const accounts = useAccounts().data;
  const address = form.email.trim().toLowerCase();
  const [chosenAlias, setChosenAlias] = useState("");
  const emailInput = useRef<HTMLInputElement>(null);
  const registered = aliases.data?.find((a) => a.address === address && a.kind !== "domain");
  const linked = registered?.kind === "apple";
  const relayMode = exclusiveRelayDomain || linked || (isIcloud && chosenAlias === address);
  const aliasMode = !relayMode && !!registered;
  const receiver = registered && accounts?.find((a) => a.id === registered.accountId);
  const directory = servers.data ?? [];
  const matched = domain ? directory.find((s) => s.domains.includes(domain)) : undefined;
  const selected = serverChoice === "auto" ? matched : directory.find((s) => String(s.id) === serverChoice);
  const manual = serverChoice === "manual";
  const microsoft = usesMicrosoftMail(domain, selected?.host ?? (manual ? form.host : ""));
  const [showPassword, setShowPassword] = useState(false);
  const [customLogin, setCustomLogin] = useState(false);
  const [test, setTest] = useState<TestState>({ status: "idle" });
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const testSeq = useRef(0);
  // 允许先选邮局再逐字填写邮箱；地址确认后改域名则恢复自动匹配。
  const confirmedDomain = useRef("");

  /** 改动任何会影响连接的字段后，旧的测试结果和保存错误就作废 */
  const update = (patch: Partial<FormState>) => {
    setForm((previous) => ({ ...previous, ...patch }));
    testSeq.current += 1;
    setTest({ status: "idle" });
    setSaveError(null);
  };

  const updateEmail = (email: string) => {
    if (chosenAlias && email.trim().toLowerCase() !== chosenAlias) setChosenAlias("");
    // 原地址已有完整域名时，改域名必须重新匹配，避免沿用上一账号的邮局或专用登录名。
    if (confirmedDomain.current && emailDomain(email) !== confirmedDomain.current) {
      confirmedDomain.current = "";
      setServerChoice("auto");
      setCustomLogin(false);
      update({ ...INITIAL_FORM, email, password: form.password });
      return;
    }
    update({ email });
  };

  // 用户换邮局或目录被编辑后，旧的连接诊断失效。仅输入地址不会发出网络登录请求。
  useEffect(() => {
    testSeq.current += 1;
    setTest({ status: "idle" });
    setSaveError(null);
  }, [serverChoice, selected?.id, selected?.host, selected?.port, selected?.security, selected?.acceptInvalidCerts]);

  const portText = form.port.trim();
  const portNumber = Number(portText);
  const portValid = /^\d{1,5}$/.test(portText) && portNumber >= 1 && portNumber <= 65535;
  const emailValid = EMAIL_RE.test(form.email.trim());
  const ready = !relayMode && !aliasMode && (!isIcloud || aliases.isSuccess) && !microsoft && emailValid && form.password !== "" && ((!!selected && !servers.isError) || (manual && form.host.trim() !== "" && portValid));

  const config: ImapConfigInput = {
    email: form.email.trim(),
    loginName: customLogin ? form.loginName.trim() || null : null,
    password: form.password,
    ...(manual
      ? { host: form.host.trim(), port: portNumber, security: form.security, acceptInvalidCerts: form.acceptInvalidCerts }
      : { serverId: selected?.id }),
  };

  const runTest = async () => {
    if (!ready) return;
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
    if (!ready || saving || test.status === "running") return;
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
          className="scroll-thin min-w-0 flex-1 overflow-y-auto px-5 py-4"
          onSubmit={(event) => {
            event.preventDefault();
            void save();
          }}
        >
          <fieldset disabled={saving} className="flex min-w-0 flex-col gap-3.5">
          <Field id={`${ids}-email`} label={t("imap.email")}>
            <Input
              id={`${ids}-email`}
              ref={emailInput}
              type="email"
              value={form.email}
              onChange={(event) => updateEmail(event.target.value)}
              onBlur={() => { confirmedDomain.current = domain; }}
              placeholder="name@example.com"
              autoComplete="off"
              spellCheck={false}
              className="font-mono text-[12.5px]!"
            />
          </Field>

          {isIcloud && <fieldset className="grid gap-1.5">
            <legend className="mb-1 text-xs font-medium">{t("appleMail.addressKind")}</legend>
            <div className="flex gap-1 rounded-lg border bg-muted/40 p-1">
              {[false, true].map((alias) => <button key={String(alias)} type="button" aria-pressed={relayMode === alias}
                disabled={!alias && linked} className="flex-1 rounded-md px-2 py-1 text-xs aria-pressed:bg-background aria-pressed:font-semibold aria-pressed:shadow-sm disabled:opacity-60"
                onClick={() => { setChosenAlias(alias ? address : ""); update({ password: "", loginName: "" }); setShowPassword(false); setCustomLogin(false); }}>
                {t(alias ? "appleMail.hidden" : "appleMail.primary")}</button>)}
            </div>
          </fieldset>}
          {relayMode ? <>
            <Callout tone="info" icon={<Info />}><p className="font-semibold">{t("appleMail.title")}</p><p className="mt-1">{t("appleMail.explain")}</p></Callout>
            <AliasLink key={address} address={address} kind="apple" onOpen={onDone} onAddMailbox={() => {
              setForm(INITIAL_FORM); setChosenAlias(""); setServerChoice("auto"); setCustomLogin(false);
              setShowPassword(false); setSaveError(null); setTest({ status: "idle" }); confirmedDomain.current = "";
              emailInput.current?.focus();
            }} />
          </> : aliasMode && registered ? <Callout tone="info" icon={<Info />}>
            <p data-imap-alias>{t("aliases.isAlias", { email: receiver?.email ?? "…" })}</p>
            <div className="mt-2 flex flex-wrap gap-2">
              <Button type="button" size="xs" variant="outline" disabled={!receiver}
                onClick={() => openReceivingAccount(registered.accountId, registered.address, onDone)}>{t("aliases.open")}</Button>
              {/* 其实是给这个地址开了独立邮箱：去别名簿里移除它，再回来添加 */}
              <Button type="button" size="xs" variant="outline"
                onClick={() => { onDone(); useUi.getState().openAliasBook({ accountId: registered.accountId, search: registered.address }); }}>{t("aliases.openBook")}</Button>
            </div>
          </Callout> : <>
          {isIcloud && !microsoft && <p className="text-xs leading-relaxed text-muted-foreground">{t("appleMail.primaryHint")}</p>}
          {isIcloud && aliases.isError && <p role="alert" className="text-xs text-danger">{t("aliases.readError")} <button type="button" className="underline" onClick={() => void aliases.refetch()}>{t("common.retry")}</button></p>}
          {microsoft ? (
            <Callout tone="info" icon={<Info />}>
              <p>{t("imap.microsoftAuth")}</p>
              <Button type="button" size="xs" variant="outline" className="mt-2"
                onClick={() => useUi.getState().setAddDialogTab("microsoft")}>{t("imap.toMicrosoft")}</Button>
            </Callout>
          ) : <>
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
            <div className="-mt-1.5 space-y-2">
              <button type="button" aria-expanded={customLogin} aria-controls={`${ids}-advanced`}
                className="inline-flex items-center gap-1 text-xs text-muted-foreground hover:text-foreground"
                onClick={() => { setCustomLogin(!customLogin); update({ loginName: "" }); }}>
                <ChevronRight className={cn("size-3 transition-transform", customLogin && "rotate-90")} />
                {t("imap.otherLogin")}
              </button>
              {customLogin && <div id={`${ids}-advanced`}>
                <Field id={`${ids}-login`} label={t("imap.loginName")} optional={t("common.optional")}>
                  <Input id={`${ids}-login`} value={form.loginName}
                    onChange={(event) => update({ loginName: event.target.value })}
                    placeholder={t("imap.loginNamePlaceholder")} autoComplete="off" spellCheck={false}
                    className="font-mono text-[12.5px]! placeholder:font-sans" />
                </Field>
              </div>}
            </div>
          </>}

          <Field id={`${ids}-postoffice`} label={t("imap.postOffice")}>
            <Select value={serverChoice} onValueChange={setServerChoice}>
              <SelectTrigger id={`${ids}-postoffice`} className="w-full">
                <SelectValue>{serverChoice === "auto" && matched
                  ? t("imap.matchedOffice", { name: matched.name })
                  : manual ? t("imap.manualOffice") : selected?.name ?? t("imap.autoOffice")}</SelectValue>
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="auto">{t("imap.autoOffice")}</SelectItem>
                {(servers.data ?? []).map((s) => <SelectItem key={s.id} value={String(s.id)}>{s.name}</SelectItem>)}
                <SelectItem value="manual">{t("imap.manualOffice")}</SelectItem>
              </SelectContent>
            </Select>
          </Field>
          {servers.isError && !manual ? (
            <div role="alert" className="text-xs text-danger">{t("imap.officeUnavailable")}{" "}
              <button type="button" className="underline" onClick={() => void servers.refetch()}>{t("common.retry")}</button>
            </div>
          ) : selected ? (
            <div role="status" className="-mt-1 space-y-1 rounded-lg border bg-muted/30 px-3 py-2 text-xs">
              <p className="font-medium">{serverChoice === "auto"
                ? t("imap.domainMatched", { domain })
                : t("imap.officeForAccount")}</p>
              <p className="break-all text-muted-foreground">IMAP · {selected.host}:{selected.port} · {t(`security.${selected.security}`)}</p>
              <p className="break-all text-muted-foreground">{selected.smtp
                ? `SMTP · ${selected.smtp.host}:${selected.smtp.port} · ${t(`security.${selected.smtp.security}`)}`
                : t("imap.noSmtp")}</p>
              {!microsoft && selected.security === "none" && <p className="text-danger">{t("imap.plainWarning")}</p>}
              {!microsoft && selected.security !== "none" && selected.acceptInvalidCerts && <p className="text-danger">{t("imap.unverifiedOffice")}</p>}
            </div>
          ) : !manual ? (
            <p role="status" className="-mt-1 text-xs leading-relaxed text-muted-foreground">
              {servers.isPending ? t("imap.loadingOffices") : serverChoice !== "auto" ? t("imap.officeRemoved") :
                domain ? t("imap.noMatchingOffice", { domain }) : t("imap.autoOfficeHint")}
            </p>
          ) : (<>
          <div className="grid grid-cols-[minmax(0,1fr)_76px_124px] gap-3">
            <Field id={`${ids}-host`} label={t("imap.host")}>
              <Input
                id={`${ids}-host`}
                value={form.host}
                onChange={(event) => {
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
          </>)}
          </>}

          </fieldset>
          {/* 让回车键可以提交表单 */}
          <button type="submit" className="hidden" tabIndex={-1} aria-hidden="true" />
        </form>

        {!relayMode && !aliasMode && <aside className="scroll-thin w-[256px] shrink-0 overflow-y-auto border-l bg-muted/30 px-4 py-4">
          <Diagnostics test={test} security={selected?.security ?? form.security} />
        </aside>}
      </div>

      {relayMode ? <TabFooter note={<><Info />{t("appleMail.localOnly")}</>} /> : aliasMode ? <TabFooter note={<><Info />{t("aliases.localOnly")}</>} /> : <TabFooter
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
        <Button disabled={!ready || testing || saving} onClick={() => void save()}>
          {saving && <Loader2 data-icon="inline-start" className="animate-spin" />}
          {saving ? t("imap.saving") : t("common.save")}
        </Button>
      </TabFooter>}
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
