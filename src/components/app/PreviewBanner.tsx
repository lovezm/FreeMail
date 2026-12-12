import { useTranslation } from "react-i18next";
import { isTauri } from "@/ipc";

/**
 * 在普通浏览器里运行时用的是模拟数据，必须让人一眼看出来，免得当成真实程序去操作。
 * 主界面和启动失败的说明页都放它；浏览器验收脚本也靠这句话确认是在预览里运行。
 */
export function PreviewBanner() {
  const { t } = useTranslation();
  if (isTauri) return null;
  return (
    <div
      role="status"
      className="shrink-0 border-b border-amber-500/40 bg-amber-500/15 px-4 py-1.5 text-center text-xs font-medium text-amber-900 dark:text-amber-200"
    >
      {t("shell.previewBanner")}
    </div>
  );
}
