// Api 的真实实现：通过 Tauri 调用 Rust 后端。

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { Api } from "./api";

export const tauriApi: Api = {
  accountList: () => invoke("account_list"),
  accountRemove: (ids) => invoke("account_remove", { ids }),
  accountReprobe: (ids) => invoke("account_reprobe", { ids }),

  importPreview: (text) => invoke("import_preview", { text }),
  importRun: (text) => invoke("import_run", { text }),

  msLoginStart: (options) => invoke("ms_login_start", { options: options ?? {} }),
  msLoginCancel: (flowId) => invoke("ms_login_cancel", { flowId }),

  imapPreset: (email) => invoke("imap_preset", { email }),
  imapTest: (config) => invoke("imap_test", { config }),
  imapAdd: (config) => invoke("imap_add", { config }),

  on: async (event, handler) => {
    const unlisten = await listen(event, (e) => handler(e.payload as never));
    return unlisten;
  },
};
