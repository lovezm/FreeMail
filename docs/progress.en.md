[简体中文](progress.md) | **English**

# Project status

**As of December 1, 2026, the desktop app can fetch, read, send, and manage mail manually.** The first version focused on connecting accounts; this version covers the full manual send-and-receive workflow. Automatic push notifications are not yet implemented, and no installers have been published. [Back to the user guide](../README.en.md)

## Available in the desktop app

| Area | What works |
| --- | --- |
| Accounts and mail servers | Authorize personal Microsoft accounts and detect the available protocol. Match known domains to server profiles or choose one manually, configure custom IMAP/SMTP endpoints, and test each connection. Link Apple Hide My Email aliases to their receiving account, or add a primary iCloud mailbox. |
| Organizing accounts | Create, collapse, rename, and delete groups; move accounts between them. Search and filter accounts, and edit notes individually or in bulk. |
| Fetching and reading | Fetch message history manually over IMAP or Graph for one account, several selected accounts, a group, or all accounts. Filter Inbox and Junk separately, fetch Sent separately, read cached messages offline, and see unread counts. |
| Message content | View HTML in isolation or switch to plain text or source. Open or copy links from the body or the link list, display embedded images, opt in to remote images per message, and translate English text to Chinese locally. |
| Composing and forwarding | Send via SMTP or Graph after reviewing the message. Forwarding starts with an editable draft. Currently limited to one recipient and plain text. |
| Deletion | Delete locally or permanently on the server. Either action can apply to the right-clicked message or the current selection. Every option requires confirmation. If the server does not confirm a deletion, FreeMail keeps the local copy. |

## Backend implemented; UI still incomplete

- **Bulk import options:** mixed two-field and four-field records can be parsed and checked before import. The current screen does not yet explain both formats or offer selectors for the mail server and destination group.
- **Account editing and credential viewing:** the backend can update accounts and retrieve stored credentials. Notes can already be edited in the UI, but there is no full account editor or dialog for viewing passwords and tokens.
- **Account export:** the backend can export text or save it to a file; there is no user-facing export dialog yet. Exports contain plain-text credentials and should not be shared as logs.

## Next steps

1. Finish the bulk import, account editing, and export interfaces. Test the complete system-browser sign-in flow with the built-in Microsoft application.
2. Add incremental sync and write read status back to the server. Today, reading a local copy does not change its read flag on the server.
3. Add background monitoring for new mail, recovery after a disconnect or system sleep, notifications, and a tray icon. Full-text search, attachment downloads, and per-account proxies are also planned.
4. Test platform installers and add signing and automatic updates. No release dates are promised.

## What was tested

- The frontend was built on macOS. The Rust workspace had **235 passing tests and 9 skipped by default**, and **all 7 message-selection and batch-scheduling tests passed**. Skipped cases need an external network connection, service, or test account; they are not counted as passes.
- Using simulated accounts in a browser, all four deletion combinations were exercised: canceling performed no action, right-clicking an unselected message preserved the selection, permanent deletion required an extra confirmation, and partial failure did not resubmit operations. The [browser test script](../tests/browser/mail-selection.playwright.js) includes instructions for rerunning it.
- An isolated desktop instance connected to a local test mail server. Local deletion made no server-side write and the message stayed hidden after a restart and another fetch. Server-side permanent deletion removed only the specified message; an unrelated message that was already flagged for deletion remained intact. Graph permission failures, rate limits, and uncertain outcomes were checked with mock responses, not live against every provider.
- Apple system translation requires a compatible build, operating system, and installed language packs. LibreTranslate requires a separately prepared local service and models. The browser preview uses simulated translations and is not a translation quality test.
