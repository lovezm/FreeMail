import { useEffect, useRef, useState } from "react";
import { Check, Copy } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { showError } from "@/lib/errors";
import { cn } from "@/lib/utils";

/** 三种写法的示例。全是虚构的地址和凭据，复制时不用走敏感复制。 */
export const IMPORT_EXAMPLES = {
  password: "alice@example.com----app-password-1\ncarol@example.com----app-password-2----工作号",
  microsoft: "bob@example.org----Passw0rd----00000000-0000-0000-0000-000000000000----M.C000_EXAMPLE.0.U.-sample*token!",
  table: "邮箱,密码,备注\ndave@example.net,app-password-3,客服",
} as const;

type ExampleKind = keyof typeof IMPORT_EXAMPLES;

const RULES = ["dashes", "after", "colon", "header", "note", "quote", "strict"] as const;

/** 格式说明：三张示例卡片，加上分隔符的规则。 */
export function ImportFormatHelp({ className }: { className?: string }) {
  const { t } = useTranslation();
  return (
    <section aria-label={t("import.formatHelp.toggle")} data-import-help className={cn("shrink-0 animate-rise rounded-lg border bg-muted/25 px-3 py-2.5", className)}>
      <p className="text-[12px] text-muted-foreground">{t("import.formatIntro")}</p>
      <div className="mt-2 grid grid-cols-3 gap-2">
        {(Object.keys(IMPORT_EXAMPLES) as ExampleKind[]).map((kind) => (
          <ExampleCard key={kind} kind={kind} />
        ))}
      </div>
      <h4 className="mt-2.5 text-[11.5px] font-medium text-foreground/80">{t("import.formatHelp.rulesTitle")}</h4>
      <ul className="mt-1 grid grid-cols-2 gap-x-4 gap-y-0.5 text-[11.5px] leading-relaxed text-muted-foreground">
        {RULES.map((rule) => (
          <li key={rule} className="flex gap-1.5 before:mt-[7px] before:size-1 before:shrink-0 before:rounded-full before:bg-faint before:content-['']">
            {t(`import.formatHelp.rules.${rule}`)}
          </li>
        ))}
      </ul>
    </section>
  );
}

function ExampleCard({ kind }: { kind: ExampleKind }) {
  const { t } = useTranslation();
  const [copied, setCopied] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => () => { if (timer.current) clearTimeout(timer.current); }, []);

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(IMPORT_EXAMPLES[kind]);
      setCopied(true);
      if (timer.current) clearTimeout(timer.current);
      timer.current = setTimeout(() => setCopied(false), 2000);
    } catch (error) {
      showError(error, t("import.formatHelp.copyFailed"));
    }
  };

  return (
    <div data-import-example={kind} className="flex min-w-0 flex-col rounded-md border bg-background px-2.5 py-2 dark:bg-input/20">
      <div className="flex items-baseline gap-1.5">
        <span className="text-[12px] font-medium">{t(`import.formatHelp.${kind}.title`)}</span>
        <span className="truncate text-[11px] text-muted-foreground">{t(`import.formatHelp.${kind}.subtitle`)}</span>
      </div>
      <pre className="scroll-thin mt-1.5 flex-1 overflow-x-auto font-mono text-[10.5px] leading-[1.6] whitespace-pre text-foreground/80">
        {IMPORT_EXAMPLES[kind]}
      </pre>
      <Button variant="ghost" size="sm" className="mt-1 h-6 self-start px-1.5 text-[11.5px]" onClick={() => void copy()}>
        {copied ? <Check data-icon="inline-start" /> : <Copy data-icon="inline-start" />}
        <span aria-live="polite">{copied ? t("import.formatHelp.copied") : t("import.formatHelp.copy")}</span>
      </Button>
    </div>
  );
}
