import { ArrowUpRight, Check, Loader2, ShieldCheck, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { ChannelTag } from "@/features/accounts/ChannelTag";
import { describeRoute } from "@/features/accounts/describe";
import { cn } from "@/lib/utils";
import { useMsLogin, type MsLoginPhase } from "@/stores/msLogin";
import { TabBody, TabFooter } from "./TabFrame";

/**
 * 微软登录：点按钮后在系统浏览器里完成登录，这里只负责显示进度和结果。
 * 状态来自 useMsLogin，所以对话框关掉再打开，等待中的登录仍然接得上。
 */
export function MsLoginTab({ onDone }: { onDone(): void }) {
  const { t } = useTranslation();
  const phase = useMsLogin((state) => state.phase);
  const account = useMsLogin((state) => state.account);
  const error = useMsLogin((state) => state.error);
  const loginHint = useMsLogin((state) => state.loginHint);
  const mode = useMsLogin((state) => state.mode);

  const start = () => void useMsLogin.getState().start({ origin: "dialog" });
  const retry = () =>
    void useMsLogin.getState().start({ origin: "dialog", mode, loginHint: loginHint ?? undefined });

  return (
    <>
      <TabBody className="flex flex-col items-center">
        <FlowSteps phase={phase} />

        <div className="flex w-full flex-1 flex-col items-center justify-center pb-2 text-center">
          {(phase === "idle" || phase === "starting") && (
            <div key="idle" className="flex animate-rise flex-col items-center">
              <MicrosoftLogo className="size-9" />
              <h3 className="mt-4 text-[15px] font-semibold">{t("msLogin.idleTitle")}</h3>
              <p className="mt-1.5 max-w-[340px] text-[12.5px] leading-relaxed text-muted-foreground">
                {t("msLogin.idleDescription")}
              </p>
              <Button size="lg" className="mt-5 px-4" disabled={phase === "starting"} onClick={start}>
                {phase === "starting" ? (
                  <Loader2 data-icon="inline-start" className="animate-spin" />
                ) : (
                  <ArrowUpRight data-icon="inline-start" />
                )}
                {phase === "starting" ? t("msLogin.starting") : t("msLogin.start")}
              </Button>
            </div>
          )}

          {phase === "waiting" && (
            <div key="waiting" className="flex animate-rise flex-col items-center">
              <span className="relative grid size-9 place-items-center">
                <span className="absolute size-4 animate-beacon rounded-full bg-primary/40" />
                <span className="absolute size-4 animate-beacon rounded-full bg-primary/40 [animation-delay:0.9s]" />
                <span className="relative size-2.5 rounded-full bg-primary" />
              </span>
              <h3 className="mt-4 text-[15px] font-semibold">{t("msLogin.waitingTitle")}</h3>
              {loginHint && (
                <p className="mt-1.5 font-mono text-[12px] text-muted-foreground select-text">{loginHint}</p>
              )}
              <p className="mt-1.5 max-w-[360px] text-[12.5px] leading-relaxed text-muted-foreground">
                {t("msLogin.waitingDescription")}
              </p>
              <div className="mt-5 h-[3px] w-44 overflow-hidden rounded-full bg-foreground/[0.08]">
                <div className="h-full w-1/2 origin-left animate-indeterminate rounded-full bg-primary" />
              </div>
              <Button variant="outline" className="mt-5" onClick={() => void useMsLogin.getState().cancel()}>
                {t("common.cancel")}
              </Button>
            </div>
          )}

          {phase === "success" && account && (
            <div key="success" className="flex animate-rise flex-col items-center">
              <span className="grid size-9 place-items-center rounded-full bg-ok/15 text-ok">
                <Check className="size-5" strokeWidth={2.5} />
              </span>
              <h3 className="mt-4 text-[15px] font-semibold">
                {loginHint ? t("msLogin.successReauthorized") : t("msLogin.successAdded")}
              </h3>
              <p className="mt-1.5 font-mono text-[12.5px] select-text">{account.email}</p>
              <p className="mt-2.5 flex items-center gap-1.5 text-[12.5px] text-muted-foreground">
                <ChannelTag account={account} />
                {describeRoute(t, account)}
              </p>
              <div className="mt-5 flex items-center gap-2">
                <Button variant="outline" onClick={() => useMsLogin.getState().reset()}>
                  {t("msLogin.addAnother")}
                </Button>
                <Button onClick={onDone}>{t("common.done")}</Button>
              </div>
            </div>
          )}

          {phase === "error" && (
            <div key="error" className="flex animate-rise flex-col items-center">
              <span className="grid size-9 place-items-center rounded-full bg-danger/12 text-danger">
                <X className="size-5" strokeWidth={2.5} />
              </span>
              <h3 className="mt-4 text-[15px] font-semibold">{t("msLogin.errorTitle")}</h3>
              <p className="mt-1.5 max-w-[380px] text-[12.5px] leading-relaxed text-danger select-text">{error}</p>
              <div className="mt-5 flex items-center gap-2">
                <Button variant="outline" onClick={() => useMsLogin.getState().reset()}>
                  {t("common.back")}
                </Button>
                <Button onClick={retry}>{t("common.retry")}</Button>
              </div>
            </div>
          )}
        </div>
      </TabBody>

      <TabFooter
        note={
          <>
            <ShieldCheck className="text-ok" />
            {t("msLogin.privacyNote")}
          </>
        }
      />
    </>
  );
}

type StepState = "todo" | "current" | "done" | "failed";

function stepStates(phase: MsLoginPhase): [StepState, StepState, StepState] {
  switch (phase) {
    case "idle":
      return ["current", "todo", "todo"];
    case "starting":
      return ["current", "todo", "todo"];
    case "waiting":
      return ["done", "current", "todo"];
    case "success":
      return ["done", "done", "done"];
    case "error":
      return ["done", "failed", "todo"];
  }
}

/** 顶部的三步示意：打开浏览器 → 在微软页面登录 → 自动回到 FreeMail。 */
function FlowSteps({ phase }: { phase: MsLoginPhase }) {
  const { t } = useTranslation();
  const states = stepStates(phase);
  const labels = [t("msLogin.steps.open"), t("msLogin.steps.signIn"), t("msLogin.steps.back")];

  return (
    <ol className="flex w-full max-w-[520px] items-center pt-1">
      {labels.map((label, index) => {
        const state = states[index];
        return (
          <li key={label} className={cn("flex items-center", index > 0 && "flex-1")}>
            {index > 0 && (
              <span
                className={cn(
                  "mx-2.5 h-px flex-1 transition-colors duration-300",
                  states[index - 1] === "done" ? "bg-primary/50" : "bg-border",
                )}
              />
            )}
            <span className="flex items-center gap-1.5">
              <span
                className={cn(
                  "grid size-[18px] shrink-0 place-items-center rounded-full font-mono text-[10px] font-medium transition-colors duration-300",
                  state === "todo" && "border border-foreground/20 text-faint",
                  state === "current" && "bg-primary text-primary-foreground",
                  state === "done" && "bg-primary/15 text-primary",
                  state === "failed" && "bg-danger/15 text-danger",
                )}
              >
                {state === "done" ? (
                  <Check className="size-2.5" strokeWidth={3} />
                ) : state === "failed" ? (
                  <X className="size-2.5" strokeWidth={3} />
                ) : (
                  index + 1
                )}
              </span>
              <span
                className={cn(
                  "text-[12px] whitespace-nowrap transition-colors duration-300",
                  state === "todo" ? "text-faint" : "text-foreground",
                  state === "current" && "font-medium",
                )}
              >
                {label}
              </span>
            </span>
          </li>
        );
      })}
    </ol>
  );
}

function MicrosoftLogo({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 23 23" className={className} aria-hidden="true">
      <path fill="#f25022" d="M1 1h10v10H1z" />
      <path fill="#7fba00" d="M12 1h10v10H12z" />
      <path fill="#00a4ef" d="M1 12h10v10H1z" />
      <path fill="#ffb900" d="M12 12h10v10H12z" />
    </svg>
  );
}
