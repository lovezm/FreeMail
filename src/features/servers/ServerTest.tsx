import { useState } from "react";
import { CheckCircle2, CircleAlert, Loader2, PlugZap } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { api, type ServerInput, type ConnTestReport } from "@/ipc";
import { errorMessage } from "@/lib/errors";
import { cn } from "@/lib/utils";

/** 调用方按连接参数设 key。参数一变立即卸载旧测试，迟到的报告不会标在新地址上。 */
export function EndpointTest({ protocol, input, enabled }: {
  protocol: "imap" | "smtp"; input: ServerInput; enabled: boolean;
}) {
  const { t } = useTranslation();
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<ConnTestReport | null>(null);
  const [error, setError] = useState("");
  const run = async () => {
    if (!enabled || busy) return;
    setBusy(true);
    setResult(null);
    setError("");
    try {
      setResult(await api.serverTest(input, protocol));
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  };
  const failure = error || result?.error || result?.steps.find((step) => !step.ok)?.detail;
  return (
    <div className="min-w-0 border-t pt-2.5">
      <div className="flex flex-wrap items-center gap-2">
        <Button type="button" variant="outline" size="xs" onClick={() => void run()} disabled={!enabled || busy}>
          {busy ? <Loader2 className="animate-spin" /> : <PlugZap />}{t(`serverManager.test_${protocol}`)}
        </Button>
        <span role="status" className={cn("flex items-center gap-1 text-[11.5px]", result?.ok ? "text-ok" : "text-danger")}>
          {busy ? <span className="text-muted-foreground">{t("imap.testing")}</span>
            : error || result ? <>{result?.ok ? <CheckCircle2 className="size-3" /> : <CircleAlert className="size-3" />}
              {t(result?.ok ? "serverManager.testOk" : "serverManager.testFailed")}</> : null}
        </span>
      </div>
      {failure && <p role="alert" className="mt-2 break-words text-[11.5px] text-danger select-text">{failure}</p>}
      {!!result?.steps.length && (
        <details className="mt-2 text-[11.5px] text-muted-foreground">
          <summary className="cursor-pointer">{t("serverManager.steps")}</summary>
          <ul className="mt-1.5 space-y-1.5 border-l pl-2.5">
            {result.steps.map((step, i) => <li key={i}>
              <span>{t(`imap.diag.steps.${step.name}`)} · {t(step.ok ? "imap.diag.passed" : "imap.diag.failed")}</span>
              <span className="ml-2 font-mono text-faint">{step.ms} ms</span>
              {step.detail && <span className="block break-words select-text">{step.detail}</span>}
            </li>)}
          </ul>
        </details>
      )}
    </div>
  );
}
