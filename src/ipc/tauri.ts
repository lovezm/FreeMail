// Api 的真实实现：通过 Tauri 调用 Rust 后端。

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { Api } from "./api";

export const tauriApi: Api = {
  appleAliasList: () => invoke("apple_alias_list"),
  appleAliasSave: (address, accountId) => invoke("apple_alias_save", { address, accountId }),
  appleAliasRemove: (address) => invoke("apple_alias_remove", { address }),

  receiveStart: (scope, folders) => invoke("receive_start", { scope, folders }),
  receiveStatus: () => invoke("receive_status"),
  receiveSettings: () => invoke("receive_settings"),
  receiveSettingsSave: (settings) => invoke("receive_settings_save", { settings }),
  mailList: (scope, folder, offset, limit) => invoke("mail_list", { scope, folder, offset, limit }),
  mailSend: (draft) => invoke("mail_send", { ...draft }),
  mailContent: (id) => invoke("mail_content", { id }),
  mailImage: (url, publicDns = false) => invoke("mail_image", { url, publicDns }),
  mailTranslate: (id) => invoke("mail_translate", { id }),
  mailTranslateLocal: (id) => invoke("mail_translate_local", { id }),
  mailTranslationSettings: () => invoke("mail_translation_settings"),
  mailCopyLink: (url) => invoke("mail_copy_link", { url }),
  mailOpenLink: (url) => invoke("mail_open_link", { url }),
  mailDeleteLocal: (id) => invoke("mail_delete_local", { id }),
  mailPurge: (id) => invoke("mail_purge", { id }),
  mailBody: (id) => invoke("mail_body", { id }),

  accountList: () => invoke("account_list"),
  accountRemove: (ids) => invoke("account_remove", { ids }),
  accountReprobe: (ids) => invoke("account_reprobe", { ids }),
  accountUpdate: (id, edit) => invoke("account_update", { id, edit }),
  accountSecrets: (id) => invoke("account_secrets", { id }),
  accountSetNote: (ids, note) => invoke("account_set_note", { ids, note }),
  accountSetGroup: (ids, groupId) => invoke("account_set_group", { ids, groupId }),
  accountExport: (ids) => invoke("account_export", { ids }),
  accountExportSave: (ids) => invoke("account_export_save", { ids }),

  groupList: () => invoke("group_list"),
  groupCreate: (name) => invoke("group_create", { name }),
  groupRename: (id, name) => invoke("group_rename", { id, name }),
  groupRemove: (id) => invoke("group_remove", { id }),

  serverList: () => invoke("server_list"),
  serverSave: (input) => invoke("server_save", { input }),
  serverRemove: (id) => invoke("server_remove", { id }),
  serverTest: (input, protocol = "imap") => invoke("server_test", { input, protocol }),

  importPreview: (text, options) => invoke("import_preview", { text, options: options ?? {} }),
  importRun: (text, options) => invoke("import_run", { text, options: options ?? {} }),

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
