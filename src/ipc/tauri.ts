// Api 的真实实现：通过 Tauri 调用 Rust 后端。

import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { isMac } from "@/lib/platform";
import type { ExportText } from "./types";
import type { Api } from "./api";

export const tauriApi: Api = {
  appVersion: getVersion,
  checkAppUpdate: () => invoke("check_app_update"),
  openAppReleases: () => invoke("open_app_releases"),
  startupFailure: () => invoke("startup_failure"),
  startupRestart: () => invoke("startup_restart"),
  startupRevealDataDir: () => invoke("startup_reveal_data_dir"),
  startupQuit: () => invoke("startup_quit"),
  backupEstimate: () => invoke("backup_estimate"),
  backupCreate: (password, includeMail) => invoke("backup_create", { password, includeMail }),
  backupCancel: () => invoke("backup_cancel"),
  backupPick: () => invoke("backup_pick"),
  backupInspect: (id, password) => invoke("backup_inspect", { id, password }),
  backupRestore: (id, password, expectedCreatedAt) => invoke("backup_restore", { id, password, expectedCreatedAt }),
  appRestart: () => invoke("app_restart"),
  localCopies: () => invoke("local_copies"),
  dataDirReveal: () => invoke("data_dir_reveal"),
  aliasList: () => invoke("alias_list"),
  aliasSave: (input, allowMove = false) => invoke("alias_save", { input, allowMove }),
  aliasRemove: (address) => invoke("alias_remove", { address }),
  aliasDiscover: (accountId, show) => invoke("alias_discover", { accountId, show }),
  aliasDismiss: (accountId, address, dismissed) => invoke("alias_dismiss", { accountId, address, dismissed }),

  receiveStart: (scope, folders, mode) => invoke("receive_start", { scope, folders, mode: mode ?? null }),
  receiveStatus: () => invoke("receive_status"),
  receiveCancel: (jobId) => invoke("receive_cancel", { jobId }),
  receiveSettings: () => invoke("receive_settings"),
  receiveSettingsSave: (settings) => invoke("receive_settings_save", { settings }),
  async copySensitive(text) {
    // macOS 的网页视图只在点击的当下允许写剪贴板，等过后端就写不进去了，所以交给原生代码写
    if (isMac) return invoke("copy_sensitive_text", { text: await text });
    const clipboard = navigator.clipboard;
    if (!clipboard) throw new Error("当前网页视图未开放系统剪贴板");
    if (typeof text !== "string" && typeof ClipboardItem !== "undefined" && clipboard.write) {
      // 在点击处理期间就调用 write，内容算出来之后再交付
      const content = text.then((value) => new Blob([value], { type: "text/plain" }));
      const [value, written] = await Promise.allSettled([text, clipboard.write([new ClipboardItem({ "text/plain": content })])] as const);
      if (value.status === "rejected") throw value.reason;
      if (written.status === "rejected") throw written.reason;
      return;
    }
    await clipboard.writeText(await text);
  },
  localApiState: () => invoke("local_api_state"),
  localApiSave: (settings) => invoke("local_api_save", { settings }),
  localApiNewKey: () => invoke("local_api_new_key"),
  localApiToken: (key, email) => invoke("local_api_token", { key, email }),
  mailList: (scope, folder, offset, limit, recipient, query) => invoke("mail_list", { scope, folder, offset, limit, recipient: recipient ?? null, query: query ?? null }),
  mailLatestVerifications: (ids, since, want) => invoke("mail_latest_verifications", { ids, since, want }),
  mailSend: (draft) => invoke("mail_send", { ...draft }),
  mailContent: (id) => invoke("mail_content", { id }),
  mailImage: (url, publicDns = false, mailId) => invoke("mail_image", { url, publicDns, mailId: mailId ?? null }),
  mailTranslate: (id) => invoke("mail_translate", { id }),
  mailTranslateLocal: (id) => invoke("mail_translate_local", { id }),
  mailTranslationSettings: () => invoke("mail_translation_settings"),
  mailCopyLink: (url) => invoke("mail_copy_link", { url }),
  mailOpenLink: (url) => invoke("mail_open_link", { url }),
  mailSetSeen: (ids, seen) => invoke("mail_set_seen", { ids, seen }),
  mailMarkAllRead: (scope, folder) => invoke("mail_mark_all_read", { scope, folder }),
  accountMarkViewed: (ids) => invoke("account_mark_viewed", { ids }),
  mailDeleteLocal: (id) => invoke("mail_delete_local", { id }),
  mailWatchStart: (ids, seconds, recipient, skip, want) => invoke("mail_watch_start", { ids, seconds, recipient, skip, want }),
  mailWatchCancel: (id) => invoke("mail_watch_cancel", { id }),
  mailWatchStatus: () => invoke("mail_watch_status"),
  mailPurge: (id) => invoke("mail_purge", { id }),
  mailBody: (id) => invoke("mail_body", { id }),
  mailAttachments: (id) => invoke("mail_attachments", { id }),
  attachmentSave: (mailId, part, jobId, confirmLarge = false) => invoke("attachment_save", { mailId, part, jobId, confirmLarge }),
  attachmentSaveAll: (mailId, jobId, confirmLarge = false) => invoke("attachment_save_all", { mailId, jobId, confirmLarge }),
  attachmentCancel: (jobId) => invoke("attachment_cancel", { jobId }),
  attachmentReveal: (revealId) => invoke("attachment_reveal", { revealId }),
  mailInlineImages: (id, cids) => invoke("mail_inline_images", { id, cids }),

  accountList: () => invoke("account_list"),
  accountRemove: (ids) => invoke("account_remove", { ids }),
  accountReprobe: (ids) => invoke("account_reprobe", { ids }),
  probeCancel: (jobId) => invoke("probe_cancel", { jobId }),
  accountUpdate: (id, edit) => invoke("account_update", { id, edit }),
  accountSecrets: (id) => invoke("account_secrets", { id }),
  accountTokenStatus: (id) => invoke("account_token_status", { id }),
  accountTokenRefresh: (id) => invoke("account_token_refresh", { id }),
  accountSetNote: (ids, note) => invoke("account_set_note", { ids, note }),
  accountSetAutoReceive: (ids, on) => invoke("account_set_auto_receive", { ids, on }),
  accountSetUsed: (ids, used) => invoke("account_set_used", { ids, used }),
  accountTake: (id) => invoke("account_take", { id }),
  accountSetGroup: (ids, groupId) => invoke("account_set_group", { ids, groupId }),
  accountSetProxy: (ids, route) => invoke("account_set_proxy", { ids, route }),
  accountExport: (ids) => invoke("account_export", { ids }),
  async accountExportCopy(ids) {
    if (!ids.length) return { exported: 0, skipped: [] };
    if (isMac) return invoke("account_export_copy", { ids });

    const clipboard = navigator.clipboard;
    if (!clipboard) throw new Error("当前网页视图未开放系统剪贴板");
    const result = invoke<ExportText>("account_export", { ids });
    if (typeof ClipboardItem !== "undefined" && clipboard.write) {
      // 某些 WebView 要求在点击处理期间调用 write；等本机数据库读取后再交付内容。
      const content = result.then(({ exported, text }) => {
        if (!exported) throw new Error("没有可复制的凭据");
        return new Blob([text.replace(/\n$/, "")], { type: "text/plain" });
      });
      const [data, written] = await Promise.allSettled([
        result, clipboard.write([new ClipboardItem({ "text/plain": content })]),
      ] as const);
      if (data.status === "rejected") throw data.reason;
      const { exported, skipped } = data.value;
      if (exported && written.status === "rejected") throw written.reason;
      return { exported, skipped };
    }
    const { text, exported, skipped } = await result;
    if (exported) await clipboard.writeText(text.replace(/\n$/, ""));
    return { exported, skipped };
  },
  accountExportSave: (ids) => invoke("account_export_save", { ids }),

  groupList: () => invoke("group_list"),
  groupCreate: (name) => invoke("group_create", { name }),
  groupRename: (id, name) => invoke("group_rename", { id, name }),
  groupRemove: (id) => invoke("group_remove", { id }),
  groupSetProxy: (id, route) => invoke("group_set_proxy", { id, route }),

  proxyList: () => invoke("proxy_list"),
  proxyImport: (text, scheme, inPool) => invoke("proxy_import", { text, scheme, inPool }),
  proxyUpdate: (id, note, inPool) => invoke("proxy_update", { id, note, inPool }),
  proxyRemove: (ids) => invoke("proxy_remove", { ids }),
  proxyPoolReset: () => invoke("proxy_pool_reset"),
  proxyTest: (id) => invoke("proxy_test", { id }),

  forwardRuleList: () => invoke("forward_rule_list"),
  forwardRuleSave: (id, input) => invoke("forward_rule_save", { id, input }),
  forwardRuleRemove: (ids) => invoke("forward_rule_remove", { ids }),
  forwardRuleSetEnabled: (id, enabled) => invoke("forward_rule_set_enabled", { id, enabled }),
  forwardRuleTest: (id, input) => invoke("forward_rule_test", { id, input }),

  serverList: () => invoke("server_list"),
  serverSave: (input) => invoke("server_save", { input }),
  serverRemove: (id) => invoke("server_remove", { id }),
  serverTest: (input, protocol = "imap") => invoke("server_test", { input, protocol }),

  importPreview: (text, options) => invoke("import_preview", { text, options: options ?? {} }),
  importRun: (text, options, choice) => invoke("import_run", { text, options: options ?? {}, choice: choice ?? {} }),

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
