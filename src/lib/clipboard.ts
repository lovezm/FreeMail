// 把一段不算敏感的文字写进剪贴板并提示结果。账号地址、发件地址都用它；令牌、密码这类走 copySensitive。

import { toast } from "sonner";
import { showError } from "@/lib/errors";

/** 写进剪贴板：成功时提示 `success`，失败时以 `failure` 为标题说明原因 */
export async function copyText(text: string, success: string, failure: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
    toast.success(success);
  } catch (error) {
    showError(error, failure);
  }
}
