import { LockKeyhole } from "lucide-react";
import { useTranslation } from "react-i18next";
import { PaneHeader } from "@/components/app/PaneHeader";
import { Postmark } from "@/components/brand/Postmark";

/**
 * 右栏：阅读窗格。
 * 这一期只有空状态。下一期接入时：PaneHeader 里放回复、归档等操作，
 * 下面标了“正文区”的容器换成邮件头与正文（HTML 正文先经过 dompurify 清洗）。
 */
export function ReadingPane() {
  const { t } = useTranslation();

  return (
    <div className="flex h-full min-h-0 flex-col">
      <PaneHeader className="px-4" />

      {/* 正文区 */}
      <div className="relative flex min-h-0 flex-1 items-center justify-center overflow-hidden">
        <div className="paper-rules pointer-events-none absolute inset-0" aria-hidden="true" />
        <div className="relative -mt-6 flex flex-col items-center px-8 text-center">
          <Postmark caption={t("reading.postmarkCaption")} className="animate-rise" />
          <h2 className="mt-7 animate-rise text-[14px] font-semibold [animation-delay:80ms]">
            {t("reading.emptyTitle")}
          </h2>
          <p className="mt-1.5 max-w-[300px] animate-rise text-[12.5px] leading-relaxed text-muted-foreground [animation-delay:130ms]">
            {t("reading.emptyDescription")}
          </p>
        </div>
      </div>

      <footer className="flex h-9 shrink-0 items-center justify-center gap-1.5 text-[11px] text-faint">
        <LockKeyhole className="size-3" />
        {t("reading.localOnly")}
      </footer>
    </div>
  );
}
