// 统一的错误处理：后端命令失败时抛出 AppError（{ code, message }），
// message 是可以直接展示的中文。这里负责把任何抛出值规整成 AppError 并展示出来。

import { toast } from "sonner";
import i18n from "@/i18n";
import type { AppError } from "@/ipc";

export function toAppError(error: unknown): AppError {
  if (typeof error === "object" && error !== null) {
    const { code, message } = error as { code?: unknown; message?: unknown };
    if (typeof message === "string" && message.trim() !== "") {
      return { code: typeof code === "string" ? code : "unknown", message };
    }
  }
  if (typeof error === "string" && error.trim() !== "") {
    return { code: "unknown", message: error };
  }
  return { code: "unknown", message: i18n.t("error.unknown") };
}

export function errorMessage(error: unknown): string {
  return toAppError(error).message;
}

/** 用提示条展示错误。给了 title 时，错误原文作为说明文字显示在标题下方。 */
export function showError(error: unknown, title?: string): void {
  const { message } = toAppError(error);
  if (import.meta.env.DEV) console.error(error);
  if (title) toast.error(title, { description: message });
  else toast.error(message);
}
