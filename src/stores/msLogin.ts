// 微软登录流程的状态机。登录在系统浏览器里进行，结果通过 auth://ms-finished 事件回来。
// “添加账号”对话框和右键菜单（重新登录 / 改用 Graph 授权）共用这一份状态，
// 同一时间只允许一个登录流程。

import { toast } from "sonner";
import { create } from "zustand";
import i18n from "@/i18n";
import { api } from "@/ipc";
import type { AccountDto, MsLoginFinishedEvent, MsLoginMode } from "@/ipc";
import { errorMessage, showError } from "@/lib/errors";
import { useUi } from "./ui";

export type MsLoginPhase = "idle" | "starting" | "waiting" | "success" | "error";
/** 从哪里发起的：对话框里就地显示结果，右键菜单发起的用提示条显示 */
export type MsLoginOrigin = "dialog" | "menu";

interface StartOptions {
  origin: MsLoginOrigin;
  mode?: MsLoginMode;
  loginHint?: string;
}

interface MsLoginState {
  phase: MsLoginPhase;
  flowId: string | null;
  origin: MsLoginOrigin;
  mode: MsLoginMode;
  loginHint: string | null;
  account: AccountDto | null;
  error: string | null;

  start(options: StartOptions): Promise<void>;
  cancel(): Promise<void>;
  reset(): void;
  handleFinished(event: MsLoginFinishedEvent): void;
}

const TOAST_ID = "ms-login";

/** 事件理论上可能比 msLoginStart 的返回值先到，先存起来等任务号对上 */
const earlyEvents = new Map<string, MsLoginFinishedEvent>();

/** 结果是否能在对话框里被直接看到；看不到就用提示条补一条 */
function visibleInDialog(origin: MsLoginOrigin): boolean {
  const { addDialog } = useUi.getState();
  return origin === "dialog" && addDialog.open && addDialog.tab === "microsoft";
}

const IDLE = {
  phase: "idle" as const,
  flowId: null,
  account: null,
  error: null,
  loginHint: null,
};

export const useMsLogin = create<MsLoginState>()((set, get) => ({
  ...IDLE,
  origin: "dialog",
  mode: "imap",

  start: async ({ origin, mode = "imap", loginHint }) => {
    const previous = get();
    if (previous.phase === "starting") return;
    if (previous.phase === "waiting" && previous.flowId) {
      // 已有一个登录在等待：先取消旧的，再开始新的
      try {
        await api.msLoginCancel(previous.flowId);
      } catch {
        // 旧流程可能已经自行结束，取消失败不影响开始新的
      }
    }

    earlyEvents.clear();
    set({ ...IDLE, phase: "starting", origin, mode, loginHint: loginHint ?? null });
    try {
      const { flowId } = await api.msLoginStart(loginHint ? { mode, loginHint } : { mode });
      set({ phase: "waiting", flowId });
      const early = earlyEvents.get(flowId);
      if (early) {
        earlyEvents.delete(flowId);
        get().handleFinished(early);
        return;
      }
      if (!visibleInDialog(origin)) {
        toast.loading(i18n.t("msLogin.toastWaiting"), {
          id: TOAST_ID,
          description: loginHint ?? undefined,
          duration: Infinity,
          action: { label: i18n.t("common.cancel"), onClick: () => void get().cancel() },
        });
      }
    } catch (error) {
      set({ phase: "error", error: errorMessage(error) });
      if (!visibleInDialog(origin)) showError(error, i18n.t("msLogin.toastFailed"));
    }
  },

  cancel: async () => {
    const { flowId, phase } = get();
    if (phase !== "waiting" || !flowId) return;
    try {
      await api.msLoginCancel(flowId);
    } catch (error) {
      showError(error);
    }
    // 正常情况下后端会回一条 cancelled 事件；这里兜底，避免界面卡在等待态
    if (get().flowId === flowId && get().phase === "waiting") {
      toast.dismiss(TOAST_ID);
      set({ ...IDLE });
    }
  },

  reset: () => {
    if (get().phase === "waiting" || get().phase === "starting") return;
    set({ ...IDLE });
  },

  handleFinished: (event) => {
    const state = get();
    if (event.flowId !== state.flowId) {
      if (state.phase === "starting") earlyEvents.set(event.flowId, event);
      return;
    }
    const inDialog = visibleInDialog(state.origin);

    if (event.cancelled) {
      toast.dismiss(TOAST_ID);
      set({ ...IDLE });
      return;
    }

    if (event.ok && event.account) {
      const account = event.account;
      set({ phase: "success", account, error: null });
      useUi.getState().reveal(account.id);
      if (inDialog) {
        toast.dismiss(TOAST_ID);
      } else {
        toast.success(i18n.t(state.loginHint ? "msLogin.toastReauthorized" : "msLogin.toastAdded"), {
          id: TOAST_ID,
          description: account.email,
          duration: 5000,
          action: undefined,
        });
      }
      return;
    }

    const message = event.error ?? i18n.t("error.unknown");
    set({ phase: "error", error: message, account: null });
    if (inDialog) {
      toast.dismiss(TOAST_ID);
    } else {
      toast.error(i18n.t("msLogin.toastFailed"), {
        id: TOAST_ID,
        description: message,
        duration: 8000,
        action: undefined,
      });
    }
  },
}));
