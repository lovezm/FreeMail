[简体中文](progress.md) | **English**

# Project status

**As of December 1, 2026, the desktop app can fetch, read, send, and manage mail manually.** The first version focused on connecting accounts; this version covers the full manual send-and-receive workflow. Automatic new-mail notifications are not yet implemented. Maintainers start installer builds manually; published versions appear on the [official Releases page](https://github.com/lovezm/FreeMail/releases). [Back to the user guide](../README.en.md)

## Available in the desktop app

| Area | What works |
| --- | --- |
| Accounts and mail servers | Authorize personal Microsoft accounts and detect the available protocol. Match known domains to server profiles or choose one manually, configure custom IMAP/SMTP endpoints, and test each connection. Link Apple Hide My Email aliases to their receiving account, or add a primary iCloud mailbox. |
| Account editor | Double-click a sidebar account or open its context menu to view the locally stored password and, for Microsoft accounts, the client ID and refresh token. Save or discard changes. Viewing does not sign in again, and unchanged credentials are not rewritten. |
| Microsoft authorization status | See the time of the last exchange and rotation in the account editor, or right-click one or more accounts to verify their grants. The message menu can target the clicked message’s account or the accounts of checked messages without fetching mail. The current access token’s expiry is shown only when reported; the app does not invent a refresh-token deadline. |
| Credential export | Copy a Microsoft account’s four-field record with one click. Select accounts or check messages to copy or save a batch. Export uses each owning local account once and reads the latest saved credentials. If nothing is exportable, the clipboard and destination file stay unchanged. |
| Organizing accounts | Create, collapse, rename, and delete groups; move accounts between them. Search and filter accounts, and edit notes individually or in bulk. |
| Fetching and reading | Fetch message history manually over IMAP or Graph for one account, several selected accounts, a group, or all accounts. Filter Inbox and Junk separately, fetch Sent separately, read cached messages offline, and see unread counts. |
| Message content | View HTML in isolation or switch to plain text or source. Open or copy links from the body or the link list, display embedded images, opt in to remote images per message, and translate English text to Chinese locally. |
| Composing and forwarding | Send via SMTP or Graph after reviewing the message. Forwarding starts with an editable draft. Currently limited to one recipient and plain text. |
| Deletion | Delete locally or permanently on the server. Either action can apply to the right-clicked message or the current selection. Every option requires confirmation. If the server does not confirm a deletion, FreeMail keeps the local copy. |
| Version and updates | The bottom-left corner shows the running version. Check GitHub for a new stable release on demand and open the official download page; no background download or installation. |

## Backend implemented; UI still incomplete

- **Bulk import options:** mixed two-field and four-field records can be parsed and checked before import. The current screen does not yet explain both formats or offer selectors for the mail server and destination group.

## Next steps

1. Finish the bulk import options. Test the complete system-browser sign-in flow with the built-in Microsoft application.
2. Add incremental sync and write read status back to the server. Today, reading a local copy does not change its read flag on the server.
3. Add background monitoring for new mail, recovery after a disconnect or system sleep, notifications, and a tray icon. Full-text search, attachment downloads, and per-account proxies are also planned.
4. Test installation, upgrade, and removal on each platform. Add certificate signing, macOS notarization, and automatic update installation later. No release dates are promised.

## What was tested

- The frontend was built on macOS. The Rust workspace had **252 passing tests and 9 skipped by default**, and **all 8 message-selection and batch-scheduling tests passed**. Skipped cases need an external network connection, service, or test account; they are not counted as passes.
- [v0.1.0](https://github.com/lovezm/FreeMail/releases/tag/v0.1.0) has five installers and a SHA-256 manifest. The [first workflow run](https://github.com/lovezm/FreeMail/actions/runs/46549474067) built the Windows, Linux, and Intel Mac packages. GitHub did not allocate an Apple Silicon runner, so the ARM64 DMG was built locally at the same commit. All uploaded asset digests were checked. The [manual workflow](../.github/workflows/package.yml) now cross-compiles ARM64 on an Intel Mac and verifies the actual version, architecture, and signature inside both DMGs before upload. The new configuration awaits its next hosted run.
- The [update-check browser test](../tests/browser/check-updates.playwright.js) exercises on-demand checks, opening the official release page when an update is available, and retry after failure with simulated responses and no mailbox data.
- Microsoft authorization was tested via the real fetch entry point, a temporary on-disk database, and simulated Microsoft/Graph responses. Tests cover initial exchange, cache reuse, explicit verification, reuse of the rotated token after restart, and no new successful timestamp on a rejected grant. No live user account was tested. The [status test](../tests/browser/token-status.playwright.js) covers the status display, explicit refresh, and network failures; the [context-menu test](../tests/browser/context-token-refresh.playwright.js) covers single and multiple selections, deduplication, mixed outcomes, and stopping queued accounts.
- The [credential export browser test](../tests/browser/account-export.playwright.js) uses synthetic accounts and an in-memory clipboard. It covers the latest saved refresh token, single-account copy, deduplication of selected messages by owner, skipped accounts, and cancellation. Native macOS tests use a separate pasteboard and temporary files, not real credentials.
- The account editor was exercised using synthetic Microsoft and IMAP accounts, including canceling, saving, reopening, and editing while a token rotated. An isolated desktop instance confirmed that viewing credentials made no mail-server request and saved edits survived a restart.
- Using simulated accounts in a browser, all four deletion combinations were exercised: canceling performed no action, right-clicking an unselected message preserved the selection, permanent deletion required an extra confirmation, and partial failure did not resubmit operations. The [browser test script](../tests/browser/mail-selection.playwright.js) includes instructions for rerunning it.
- An isolated desktop instance connected to a local test mail server. Local deletion made no server-side write and the message stayed hidden after a restart and another fetch. Server-side permanent deletion removed only the specified message; an unrelated message that was already flagged for deletion remained intact. Graph permission failures, rate limits, and uncertain outcomes were checked with mock responses, not live against every provider.
- Apple system translation requires a compatible build, operating system, and installed language packs. LibreTranslate requires a separately prepared local service and models. The browser preview uses simulated translations and is not a translation quality test.
