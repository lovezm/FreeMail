import { toast } from "sonner";
import { api, type AccountDto } from "@/ipc";
import { toAppError } from "@/lib/errors";

/** 仅展示操作状态；凭据和原始系统错误都不写入日志、提示或全局状态。 */
export function exportError(error: unknown, action: "copy" | "save") {
  const code = toAppError(error).code;
  if (code === "invalid" || code === "not_found") return "没有可导出的账号，请检查所选账号及其凭据。";
  if (code === "io" && action === "save") return "文件写入失败，请检查保存位置的写入权限。";
  if (code === "clipboard" || action === "copy") return "复制未完成，请检查本机凭据和剪贴板权限后重试。";
  return "导出未完成，请检查本机凭据和保存位置后重试。";
}

export async function copyFourPart(account: Pick<AccountDto, "id" | "provider">) {
  if (account.provider !== "microsoft" || !Number.isSafeInteger(account.id) || account.id <= 0) return;
  try {
    // 在用户点击的这一刻，由后端取最新保存的令牌，不拼接编辑器里可能已过时的值。
    const { exported, skipped } = await api.accountExportCopy([account.id]);
    if (!exported) {
      toast.error("未复制四段式凭据", { description: skipped[0]?.reason ?? "该账号可能已移除。" });
      return;
    }
    toast.success("已复制微软四段式凭据", { description: "剪贴板含明文凭据，用完后请清空。" });
  } catch (e) {
    toast.error(exportError(e, "copy"));
  }
}
