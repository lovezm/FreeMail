[简体中文](README.md) | **English** · [Official website](https://mail.cqq.si/)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="public/brand/freemail-logo-dark.svg">
  <img src="public/brand/freemail-logo.svg" width="228" alt="FreeMail">
</picture>

# FreeMail — a desktop client for multiple email accounts

FreeMail brings your mailboxes into one view: choose accounts or groups on the left, filter messages in the middle, and read the original HTML layout on the right. The app connects to your mail providers directly. There is no FreeMail account to create, and your messages do not pass through a FreeMail server.

[Downloads](https://github.com/lovezm/FreeMail/releases) · [Install and check for updates](#install-and-check-for-updates) · [Run from source](#run-from-source) · [Project status](docs/progress.en.md) · [Noncommercial license](LICENSE)

Download installers only from this repository’s Releases. If no stable release is listed yet, run from source or try the preview with sample accounts.

![FreeMail’s three-pane layout with grouped accounts on the left, a message list in the middle, and an HTML email on the right. All data shown is fictional.](docs/images/mailbox-preview.png)

<details>
<summary>See message selection and the right-click menu</summary>

![Several sample messages selected in FreeMail, with the context menu showing local and permanent deletion options.](docs/images/mailbox-actions.png)

</details>

Both screenshots use simulated mailboxes. No real accounts or messages are shown.

## Getting started

1. **Add an account.** For Hotmail, Outlook, Live, or MSN, use Microsoft sign-in or the four-field import format below. For other providers, select the email-and-password option and enter the address and password or app password. FreeMail matches the domain to a server profile. If several domains use the same server, select an existing profile instead of re-entering its host and port.
2. **Choose what to fetch.** Select a single account, several accounts, a group, or all accounts, then fetch mail. **All Mail = Inbox + Junk**: FreeMail fetches the message history from both folders. To fetch sent messages, switch to the separate Sent view. The first fetch downloads everything; later fetches download only new messages and pick up what was read or deleted elsewhere.
3. **Click a subject to read; use the checkboxes to manage messages.** Switch between rendered HTML, plain text, and HTML source. Opening an unread message marks it as read and syncs that to the mail server. Use ⌘/Ctrl-click for individual messages, Shift-click for a range, or select the current page. Right-clicking a message outside the selection leaves the selection intact.

### Deleting messages: choose where, then which messages

| Action | On this device | On the mail server |
| --- | --- | --- |
| **Delete locally** | Removes the message from the list and deletes its cached body. Fetching again will not bring back the same remote ID from the same source and folder.¹ | Sends no delete request. The original remains available in webmail and on other devices. |
| **Permanently delete from server** | Removes the local copy only after the server confirms deletion. In a batch, unconfirmed messages are listed individually and are not retried automatically. | Bypasses the ordinary Trash folder and deletes only the specified messages. It never empties a folder. |

Either action can target **the message you right-clicked** or **the N selected messages**. All four options show the list for confirmation; permanent deletion also requires a separate checkbox. FreeMail currently offers local deletion only for Gmail over IMAP. Other IMAP servers must support expunging specific message IDs, and Microsoft Graph requires mail read/write permission.

¹ Older cached messages without a source identifier are an exception: FreeMail can remove the local copy, but will not guess which remote message to suppress on the next fetch.

## Accounts, reading, and sending

| Task | How it works |
| --- | --- |
| Manage mail servers | Mail server management, in the More menu at the top of the sidebar, lets you add or edit IMAP/SMTP profiles and test the incoming and outgoing connections separately. Presets include Hotmail/Outlook, QQ, NetEase 163/126/Yeah, Gmail, iCloud, and Yahoo. A successful handshake does not prove an account is authorized to send or receive mail. |
| Use iCloud or Hide My Email | Use an app-specific password for your primary iCloud mailbox. A Hide My Email address is a forwarding alias, not a mailbox you can sign in to: register it in the alias book to the mailbox that actually receives its mail (the Apple entry in mail server management opens the alias book filtered to Apple addresses). FreeMail neither sets a separate password for the alias nor changes forwarding settings at Apple. |
| Alias book | Open it from the More menu at the top of the sidebar, from the command palette, or from the Apple entry in mail server management. It records which mailbox receives the mail sent to an address, in four kinds: Apple hidden addresses, plus aliases (`name+shop@example.com`), whole domains (written `*@mydomain.example`, covering any address at that domain; mailboxes already added at that domain are not affected, and public mail domains cannot be registered whole), and others (provider aliases, forwarded addresses, and so on), each with an optional note. A mailbox's own plus addresses are recognized without registering them; a plus address follows its base address, so when the base moves to another receiving mailbox in the alias book, its registered plus addresses move with it. The discovered addresses tab lists the recipient addresses that appear in received mail but are not registered yet, with how often they appear (in mail received through the mailbox itself or a registered address, the other recipients do not count); you can register one with a click, register its whole domain, view its mail, or dismiss it, and dismissals are remembered. Addresses already recognized and dismissed ones are hidden unless you turn them on. With many mailboxes (more than 20), counting across all of them starts only when you ask, or you can pick one mailbox to count just that one. A registered full address can no longer be added as a sign-in account. The alias book lives only on this computer; FreeMail never creates or changes aliases at the provider. |
| See only the mail sent to one alias | The reading pane shows the To and Cc lines of each message. When a mailbox has aliases in the alias book, a recipient filter appears above the message list: pick an alias and only the mail addressed to it (and its plus addresses) remains, or pick `*@domain` for the mail sent anywhere at that domain. Opening the receiving mailbox or viewing mail from the alias book applies that filter for you. Messages addressed to an alias, a plus address, or an address at a registered domain are labeled with it in the list, together with the note if there is one. Messages cached before this upgrade have no recorded recipients; they are filled in the next time that mailbox is fetched. |
| View or edit an account | Double-click an account in the sidebar, or choose its edit action in the context menu. The editor shows the locally saved password and, for Microsoft accounts, the effective client ID and saved refresh token. You can copy or edit individual values. Opening the editor does not sign in; canceling discards changes. The email address identifies the account and is read-only. |
| Export credentials | Right-click a Microsoft account or open its editor to copy its four-field record. For a batch, select sidebar accounts and use their export action, or check messages and export their owning accounts. Copy the results or save a text file. Each local account appears once; a Microsoft account without a saved password has an empty second field. |
| Refresh Microsoft tokens | Right-click one sidebar account, or select several and right-click within the selection. Choose the token refresh action, review the accounts, then start. The message context menu can also refresh the owner of the clicked message or the owners of all checked messages. Each local account is verified once; password-based mailboxes are skipped. |
| Organize accounts | Search or filter the sidebar, create groups, and move accounts between them. Right-click one or more accounts to set or clear their notes. Deleting a group keeps its accounts. |
| Bulk import | On the bulk import tab of the add-account dialog, paste the accounts, choose a .txt or .csv file, or drag the file into the window. Every line is checked first, and only checked lines are imported. You can pick a group (or create one on the spot) and a mail server, or choose to update the passwords, tokens, and client_ids of accounts you already have. The formats are described below. |
| Fetch only new mail, or everything again | The fetch button is incremental: it asks the server for a list without message bodies, compares it with the local cache, downloads only new messages, updates read status, and removes messages deleted on the server. The small arrow next to the button offers a full re-fetch, which downloads everything in scope again. You rarely need it; use it to repair a cache that looks wrong. Both kinds of fetch download only the last year of mail, so the first fetch of a very large mailbox is much faster; the receive settings let you change this to anything from one month to two years, or no limit. Older messages that are already in the local cache stay where they are, and a longer range fills in what is missing at the next fetch. |
| Mark as read or unread | Opening an unread message marks it as read. You can also right-click one message, or check several and right-click, to mark them read or unread. The change is written back to the mail server, so webmail and other devices show the same status. If the server cannot be reached, FreeMail shows the new status locally and retries the next time that account is fetched. To keep reading from changing the server, turn off the mark-as-read option in the send and receive settings. To clear many unread messages at once, right-click a mailbox (or a selection) or a group and choose the mark-all-as-read item, or use the mark-all-as-read link above the message list; after a confirmation, every unread message in the current scope and folder is marked as read and written back to the server. |
| The numbers in the sidebar | The number next to a mailbox counts new mail: messages that arrived after you last opened that mailbox and are still unread. Opening the mailbox clears it. Messages from the first fetch, messages that were there before the upgrade, and older messages filled in after lengthening the fetch range do not count. The number next to all inboxes is the sum over mailboxes; hovering over a number shows how many unread messages there are in total. |
| Adjust concurrency or use a proxy | The setting controls **how many accounts are fetched at once**: 40 by default, adjustable from 1 to 128. Manual send and receive, and automatic fetching, use a direct connection by default. Under "Default proxy" in the receive settings you can switch to one fixed HTTP or SOCKS5 proxy, or to proxies assigned from the proxy pool. When a mailbox is meant to use a proxy and the proxy cannot be reached, or none is available, the operation fails; the app does not fall back to a direct connection. |
| Set a proxy for a mailbox or a group | Right-click a mailbox (or a selection of several) and choose the proxy item, or right-click a group and choose the group proxy item. There are four choices: follow the level above, connect directly, take a proxy from the pool, or use one specific proxy from the pool. A mailbox's own setting wins, then its group's, then the default proxy in the receive settings; mailboxes and groups with a proxy setting carry a small mark in the sidebar. In the proxy pool you can paste many proxies at once, one per line: `socks5://user:password@host:port`, `host:port`, `host:port:user:password`, and `user:password@host:port` are all accepted, and lines without a scheme use the one you pick. You can test proxies one by one or all together, then select the ones that failed and delete them in one step. When proxies come from the pool, a mailbox keeps the same proxy, and mailboxes are spread as evenly as possible across the proxies; the reassign button reshuffles everything. A proxy that a mailbox or group points to explicitly cannot be deleted until that setting is changed. Proxy addresses are stored encrypted together with their passwords, and the list never shows a password. |
| View images and links | Embedded bitmap images can display offline. Remote images are blocked until you choose to show images for that message. If the mailbox a message belongs to uses a proxy, FreeMail does not connect directly to image hosts. Both the message body and the link list below it let you open or copy links. |
| Translate English mail | Choose Translate to Chinese in the reading pane. Use a build with Apple translation support on macOS 26 or later and download the English–Chinese language packs, or run LibreTranslate locally at `127.0.0.1:15000`. The message body is not sent to a public translation service. |
| Compose or forward | Choose a sending account when composing. Forwarding from the context menu opens an editable draft using the original message’s account. Currently, both actions support **one recipient, plain text, and no attachments**. A success message means the server accepted the submission, not that the recipient received it. |
| Get verification codes | While fetching, FreeMail recognizes verification codes and verification links in mail on its own; there are no rules to configure. A row in the message list that has a code shows it on the right: click it to copy, without opening the message. A row with a verification link shows a link tag that copies the link. The opened message shows both in its header and can open the link in your browser. Mail cached before the upgrade is scanned automatically after the app starts. Recognition is rule-based and can be wrong; when in doubt, trust the body. |
| Search and filter mail | The search box above the message list looks through every mailbox in the current scope: sender, recipients, subject, and the mailbox a message is in. Separate several words with spaces; all of them must match. Below it are three quick filters, Unread, Today, and Verification, which can be combined. The recipient-address filter takes a pasted batch of addresses and shows only mail sent to any of them; pasting two or more addresses into the search box opens the same dialog. From a pasted list in the `address----password` form, each line is read only up to the column separator after the address, and the recognized addresses are listed for you to check before the filter is applied. Bodies are stored encrypted and are not searched, and only mail already fetched is searched. |
| Use the keyboard | Press ⌘K (Ctrl+K on Windows and Linux) to open the command palette. Search for a command (switch folders, toggle filters, fetch, mark all as read, open any settings window), or type a mailbox address, alias, or group name to jump straight to it (an unregistered plus address or an address at a registered domain also finds its receiving mailbox and filters by it); it stays quick with thousands of mailboxes. Jumping to a mailbox hidden in a collapsed group or by the sidebar search expands the group and clears what was hiding it. Mark all as read, which changes data, asks for confirmation inside the palette. In the message list, J and K or the arrow keys move up and down, Enter opens a message, U marks it read or unread, C copies its verification code, and Delete removes it from this computer only after a confirmation whose default button is Cancel (permanent deletion has no key). When several messages are checked and the current one is among them, U and Delete act on the checked ones; they also act on the checked ones when focus is on no message at all (for example right after clicking a checkbox). R fetches the current scope, / searches mail, ⌘F searches mailboxes in the sidebar, and ? lists every shortcut. While you type in a text box only ⌘K and ⌘F work; while a dialog or menu is open, or while an input method is composing, no shortcut works, with or without modifier keys; nor does any while focus is inside a message body shown as HTML, so click the message list first. When a window opened from the palette closes, focus returns to where it was before the palette opened. The More menu at the top of the sidebar also opens the command palette and the shortcut list. The interface is in Chinese, so commands are searched by their Chinese names; common English words such as proxy, api, or forward also match. |
| Fetch automatically and get notified | Right-click a mailbox and choose the automatic fetching item; select several mailboxes, or right-click a group, to turn it on for many at once. While FreeMail is open it then fetches new mail for those mailboxes at an interval, and the sidebar marks them with a clock. Set the interval in the send and receive settings, from 1 minute to 24 hours, 5 minutes by default; after the computer wakes from sleep, FreeMail fetches right away. Automatic fetching fully reconciles each mailbox every half hour (and when the app starts), syncing read status and deletions on the server; the rounds in between only look for new mail without downloading the whole listing, so a short interval does not cost much traffic. With mail servers that support CONDSTORE (such as Gmail), even the reconciliation is skipped when a folder has not changed. New mail raises a system notification: for one message it shows the sender, the subject, and the recognized verification code; several messages are combined into one. Clicking the notification brings the window back and opens that message. You can keep codes out of notifications. With the keep-in-tray setting on, closing the main window does not quit the app; it keeps fetching in the background, and the tray menu can show the window, fetch all mailboxes, pause automatic fetching, or quit. By default no mailbox is fetched automatically and the app does not stay in the tray. |
| Let scripts read mail | Open the local API service from the More menu at the top of the sidebar. Once it is on, a script can read mail FreeMail has already fetched with a single GET request that passes the mailbox address, or an address registered in the alias book, a plus address, any address at a registered domain, or `*@domain`. You can require a token, and each mailbox has its own token that reads only that mailbox. Right-click an account to copy its API address. The API returns recognized verification codes and links directly, and a request can wait until new mail arrives before it answers. The service is off by default and read-only. See [Local API service](docs/local-api.en.md). |
| Forward new mail | Open the forwarding rules from the More menu at the top of the sidebar. Each rule has a scope (all mailboxes, chosen mailboxes, or chosen groups) and conditions: words the sender, the subject, or the recipient address must contain. Put several words in one box separated by commas, enumeration commas, or new lines, and any one of them matches; every box you fill must match, and letter case does not matter. In the recipient box, `*@domain` means any address at that domain, a full address also covers its plus addresses, and addresses can be added from the alias book. A rule can also take only mail with a recognized verification code or link. When matching new mail arrives, FreeMail posts it to the target address in the chosen format: for a Telegram bot, `https://api.telegram.org/bot<bot token>/sendMessage?chat_id=<chat id>`; for a WeCom group robot, its webhook address (such as `https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=example-key`); for a Feishu custom group bot, its webhook address (such as `https://open.feishu.cn/open-apis/bot/v2/hook/example-hook`; bots with signature verification turned on are not supported); for generic JSON, the address of your own service, with the fields shown in the example below. Only mail that arrives while the app is open is forwarded: the backlog from a mailbox's first fetch (still not new if it later moves to another folder), older mail filled in later (dated more than a day ago), mail that arrived more than 10 minutes before the rule was created, and sent mail are never forwarded, while new mail already read elsewhere still is. If the app quits in the middle of a fetch, the new mail already stored in that round is picked up in the next one. Each rule sends a given message once, even if the message moves to another folder or is fetched again. A send is retried once a few seconds later only when it certainly did not arrive: the connection fails, the server answers 429 or 503, or WeCom says messages are coming too fast. After a timeout, a connection dropped after sending, or any other 5xx, it is unclear whether the message arrived, so it is not resent; FreeMail prefers missing a message to sending it twice. Other errors point at the address or settings and are not retried either. Each rule forwards at most 20 messages per fetch; the rest are recorded and not sent. Messages from one fetch go out oldest first; messages to the same chat bot are at least three seconds apart, whichever rule sends them; a rule with a long backlog does not hold up other rules; a message still unsent after an hour is dropped, and the list shows how many; and a message whose rule is disabled, deleted, or changed so that it no longer matches while it waits is not sent. A message carries only the mailbox, sender, subject, verification code, verification link, and time, never the body or attachments, but codes and links do pass through the bot provider. In Feishu messages `<` is replaced with its full-width form, so tags in a subject cannot make the bot mention people in the group. Target addresses are stored encrypted, and the interface masks their secret parts: short query values and user names are hidden entirely and long ones keep their first four characters, and in generic JSON addresses every path segment after the first is hidden. The host stays visible so you can tell which service it is, which means services that put the secret in the subdomain are not masked. The editor can send a test message first; when it tests unsaved changes, the result is shown only in the editor and not recorded on the rule. A rule can send through a specific proxy from the pool; if that proxy cannot be reached the send fails instead of connecting directly. The list shows each rule's latest result. When an enabled rule's latest send failed, the More button carries a red dot and the forwarding rules entry in its menu notes that a rule failed; the reason is in that rule's result in the forwarding rules window. |

**Generic JSON for forwarded mail** looks like this. `recipient` is the address the message was sent to, present only when it differs from the mailbox (an alias, for example); `code` and `link` are `null` when nothing was recognized; `test` is `true` for a test message; and `text` is the text sent to chat bots:

```json
{
  "event": "mail.received",
  "test": false,
  "rule": "Codes",
  "mailbox": "user@example.com",
  "recipient": "alias@example.com",
  "sender": "Example <no-reply@example.com>",
  "subject": "Your sign-in code",
  "code": "123456",
  "link": null,
  "folder": "inbox",
  "receivedAt": "2026-12-10T08:02:11Z",
  "receivedAtMs": 1796889731000,
  "text": "FreeMail 新邮件（规则：Codes）\n收件邮箱：user@example.com（寄给 alias@example.com）\n…"
}
```

The message text is written in Chinese, the app's interface language.

**Bulk import:** enter one account per line. You can mix two formats, and either can end with an optional note:

```text
alice@example.com----app-password-1----work
bob@example.org----Passw0rd----00000000-0000-0000-0000-000000000000----M.C000_EXAMPLE…
```

The first line is a regular mailbox (address, then password or app password). The second is a Microsoft mailbox (address, password, client_id, refresh_token; the password may be empty). If a line contains four ASCII hyphens (`----`), FreeMail splits on them only. Otherwise it uses the character right after the address: a tab, a vertical bar, an ASCII comma, a full-width comma, or two or more spaces. A colon works only for two or four fields, and a single space only for two. You can paste from a spreadsheet or start with a header row (email, password, client_id, refresh_token, note), with the columns in any order; unknown columns are ignored. If the header is missing a column or names the same kind of column twice (for example both a password and an app password column), every other line is rejected until you fix the header. With tab or comma separators, put a password that contains the separator in ASCII double quotes. Ambiguous lines are rejected rather than guessed. Notes are stored in plain text, so do not put passwords or tokens there. You can also choose or drag in a .txt or .csv file; UTF-8 and GBK are detected automatically.

After you paste, FreeMail checks every line and shows its type, separator, target mail server, and status (new, same credentials, changed credentials, token already rotated, different account type, duplicate, no matching server, or invalid). The counts put every line into exactly one group (new, updatable, nothing to change, problem, or duplicate); select a count to show only that group. Only checked lines are imported, and a repeated address is imported from its first line only. You can choose a group for the new accounts (or create one on the spot) and one mail server for all two-field lines; otherwise the server is chosen by domain. Existing accounts are skipped by default; you can choose to update only their passwords, tokens, and, for Microsoft accounts, the client_id instead (group, server, and note stay as they are, accounts whose token this computer has already rotated are unchecked by default, and each changed line names the fields that differ). The password of a Microsoft account is only kept for export, so when it is the only difference the account keeps its status and is not tested again. Connections are tested right after import unless you turn that off; untested accounts are marked as not checked and are tested the next time FreeMail starts. For personal Microsoft accounts, FreeMail probes IMAP first, then tries Graph if IMAP permissions or sign-in do not work. A read-only grant does not authorize sending or server-side deletion.

## Install and check for updates

Visit [official releases](https://github.com/lovezm/FreeMail/releases). Linux x64 users can choose a Debian/Ubuntu `.deb` or a portable `.AppImage` (enable execution in the file properties). On Windows x64, use `_setup.exe`. On macOS, check **About This Mac**: choose `_macos_arm64.dmg` for Apple silicon or `_macos_x64.dmg` for Intel.

**First launch on macOS:** Download the DMG for your chip and `SHA256SUMS` from the same [official release](https://github.com/lovezm/FreeMail/releases). Put them in one directory, open Terminal there, and run:

```bash
shasum -a 256 --check --ignore-missing SHA256SUMS
```

Check that **your DMG’s filename** is reported as `OK`. Open the DMG, drag FreeMail into Applications, then double-click it. The Mac build is ad-hoc signed and not notarized by Apple. If the only warning is that the developer cannot be verified, try opening it once, then choose **System Settings → Privacy & Security → Open Anyway**. Terminal is normally not needed. [Apple’s first-launch instructions](https://support.apple.com/en-us/102445)

**Optional Terminal method:** Only if you trust the release, have verified the DMG as above, and see only the unidentified-developer warning, run these commands for the installed copy:

```bash
xattr -d com.apple.quarantine "/Applications/FreeMail.app"
open "/Applications/FreeMail.app"
```

The first command removes only this app’s download quarantine attribute; system-wide protections stay enabled. The second command launches the app. No `sudo` is needed, and you do not need to repeat this at every launch. `No such xattr` means the attribute is already absent. Stop if the checksum differs or macOS reports that the app is damaged or will harm your computer; do not use this command for those warnings.

**Check for updates:** The lower-left corner shows the running version. Choose the update check to contact GitHub; if a stable update is available, open its official releases page to download it. FreeMail does not silently download or install updates, or include mailbox data in the request.

## Run from source

Install **Rust 1.94+, Node.js 22.18+, and pnpm 10**, along with the [Tauri 2 prerequisites for your platform](https://tauri.app/start/prerequisites/). The browser preview also reads the current version via Cargo.

```bash
git clone https://github.com/lovezm/FreeMail.git
cd FreeMail
pnpm install --frozen-lockfile
pnpm tauri dev
```

| Command | Purpose |
| --- | --- |
| `pnpm dev` | Preview the UI in a browser with sample accounts; no connection to a real mail server |
| `pnpm build` | Type-check and build the frontend |
| `pnpm test:mail-selection` | Test message selection, action targets, and batch operations |
| `pnpm test:mail-search` | Test mail search conditions and recipient address list parsing |
| `pnpm test:commands` | Test shortcut matching and conflicts, and command palette search and ranking |
| `pnpm test:aliases` | Test the alias book's address checks, plus and whole-domain matching, receiving-mailbox lookup, and list labels |
| `pnpm test:import` | Test bulk import: the UI's parsing rules checked against the same shared cases as the core library, file encoding detection, and the check table's selection rules |
| `node --test scripts/package-release.test.mjs` | Test manual release rules, tags, installers, and checksums locally without publishing to GitHub |
| `cargo test --workspace --locked` | Test the desktop shell and Rust core; cases requiring external accounts or services are skipped by default |
| `pnpm tauri build` | Build a bundle for the current platform; a local build is not an officially signed release |

### Maintainers: build installers

**Pushing code or tags never triggers packaging.** Open **Actions**, select [Package FreeMail](.github/workflows/package.yml), choose **Run workflow**, and select the branch to release. One manual run builds all platforms at that commit. Only after every installer is ready and `SHA256SUMS` is generated does it publish a GitHub Release. No pre-existing tag is needed: for example, version `0.1.0` publishes as `v0.1.0`. Existing public releases are not overwritten. The release starts with direct download links by operating system, chip, and installation method, followed by the changelog.

To bump a version, edit `[workspace.package].version` in the root `Cargo.toml`, run `cargo check --workspace`, and commit the updated `Cargo.lock` alongside it. The workflow must exist on the default branch and Actions must be allowed to publish releases.

## Where is my data stored?

Accounts and mail are cached in a local SQLite database. **Passwords, refresh tokens, message bodies, proxy settings, and the target addresses of forwarding rules are encrypted; the database as a whole is not.** List fields such as subjects, senders, account addresses, and dates remain in plain text. Access tokens stay in memory.

**How do I check my account?** Double-click a Microsoft mailbox in the sidebar to view its authorization status. It shows the last successful exchange, the last time a replacement refresh token was saved, and the expiry reported for the current in-memory mail access token. Older installations without recorded exchanges show unknown, not a deadline based on import time. Choose **Verify and refresh now** to contact Microsoft using the mail proxy settings without fetching or sending mail. Success confirms the grant at that moment; a network error does not mean the grant has expired.

**When do Microsoft tokens refresh?** When fetching mail, FreeMail requests a token if it has no cached access token for that resource or the token has five minutes or less left. If Microsoft returns a new refresh token, FreeMail encrypts and saves it locally. Repeated fetches usually reuse the cached access token. Export reads the latest saved values without refreshing; the app does not renew tokens while closed. For most flows the default refresh-token lifetime is 90 days, but a token can be revoked earlier and require sign-in again. [Microsoft’s token lifetime documentation](https://learn.microsoft.com/en-us/entra/identity-platform/refresh-tokens)

Release builds use the system keychain when available. They fall back to a local key file only on a fresh install with no working system credential store. Development builds use a separate data directory and a local key file. Do not share your database, `master.key`, account import/export files, or screenshots containing real messages. Loading a remote image can tell its sender that you opened the message.

## Project and license

The [frontend](src/), [desktop interface](src-tauri/), and [Rust mail, authorization, and storage core](crates/core/) are in separate directories. See [project status](docs/progress.en.md) for the roadmap and features that exist in the backend but do not yet have a complete UI.

FreeMail is **source-available for noncommercial use** under the [PolyForm Noncommercial License 1.0.0](LICENSE). It is an independent project and is not affiliated with the listed mail providers.
