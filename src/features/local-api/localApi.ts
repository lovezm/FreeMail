// 本地 API 服务在界面上要用到的地址拼接，以及账号右键的“复制本地 API 地址”。

import { toast } from "sonner";
import i18n from "@/i18n";
import { api, type LocalApiSettings } from "@/ipc";
import { showError } from "@/lib/errors";
import { useUi } from "@/stores/ui";

export const LOCAL_API_KEY = ["local-api"] as const;

/**
 * 本机访问这个服务用的地址前缀。监听所有网卡时写成回环地址：
 * 0.0.0.0 不能当目标地址用，别的设备要换成这台电脑的局域网 IP。
 */
export function localApiBase({ host, port }: Pick<LocalApiSettings, "host" | "port">): string {
  const target = host === "0.0.0.0" ? "127.0.0.1" : host === "::" ? "::1" : host;
  return `http://${target.includes(":") ? `[${target}]` : target}:${port}`;
}

/** 拼一个接口地址。邮箱里的 @ 保持原样，方便阅读；token 为 null 表示不验证，不带令牌。 */
export function localApiUrl(base: string, path: string, email: string, token: string | null, extra = ""): string {
  const mailbox = encodeURIComponent(email).replace(/%40/g, "@");
  return `${base}${path}?email=${mailbox}${extra}${token === null ? "" : `&token=${token}`}`;
}

class NotRunning extends Error {}

/** 复制“读取这个邮箱最新一封邮件”的完整地址；验证令牌时带上它的单独令牌。服务没运行时提示去开启。 */
export async function copyLocalApiUrl(email: string): Promise<void> {
  // 地址要问过后端才拼得出来；整个过程交给 copySensitive 去等，它知道怎样不错过点击的时机
  const url = (async () => {
    const { settings, status } = await api.localApiState();
    if (!status.running) throw new NotRunning();
    const mailbox = email.trim().toLowerCase();
    const token = settings.auth === "token" ? await api.localApiToken(settings.key, mailbox) : null;
    return localApiUrl(localApiBase(settings), "/api/mails/latest", mailbox, token);
  })();
  try {
    await api.copySensitive(url);
    toast.success(i18n.t("localApi.menuCopied"));
  } catch (error) {
    if (error instanceof NotRunning) {
      toast.info(i18n.t("localApi.menuOff"), { action: { label: i18n.t("localApi.menuOpen"), onClick: () => useUi.getState().openLocalApi() } });
    } else {
      showError(error, i18n.t("accounts.copyFailed"));
    }
  }
}
