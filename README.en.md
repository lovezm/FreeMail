[简体中文](README.md) | **English**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="public/brand/freemail-logo-dark.svg">
  <img src="public/brand/freemail-logo.svg" width="228" alt="FreeMail">
</picture>

# FreeMail — a desktop client for multiple email accounts

FreeMail brings your mailboxes into one view: choose accounts or groups on the left, filter messages in the middle, and read the original HTML layout on the right. The app connects to your mail providers directly. There is no FreeMail account to create, and your messages do not pass through a FreeMail server.

**FreeMail is currently available as source code. There are no published installers yet.** You can run the desktop app from source or try the browser preview with sample data and no mailbox password. [Run from source](#run-from-source) · [Project status](docs/progress.en.md) · [Noncommercial license](LICENSE)

![FreeMail’s three-pane layout with grouped accounts on the left, a message list in the middle, and an HTML email on the right. All data shown is fictional.](docs/images/mailbox-preview.png)

<details>
<summary>See message selection and the right-click menu</summary>

![Several sample messages selected in FreeMail, with the context menu showing local and permanent deletion options.](docs/images/mailbox-actions.png)

</details>

Both screenshots use simulated mailboxes. No real accounts or messages are shown.

## Getting started

1. **Add an account.** For Hotmail, Outlook, Live, or MSN, use Microsoft sign-in or the four-field import format below. For other providers, select the email-and-password option and enter the address and password or app password. FreeMail matches the domain to a server profile. If several domains use the same server, select an existing profile instead of re-entering its host and port.
2. **Choose what to fetch.** Select a single account, several accounts, a group, or all accounts, then fetch mail. **All Mail = Inbox + Junk**: FreeMail fetches the message history from both folders. To fetch sent messages, switch to the separate Sent view.
3. **Click a subject to read; use the checkboxes to manage messages.** Switch between rendered HTML, plain text, and HTML source. Use ⌘/Ctrl-click for individual messages, Shift-click for a range, or select the current page. Right-clicking a message outside the selection leaves the selection intact.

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
| Manage mail servers | The server button next to Add Account lets you add or edit IMAP/SMTP profiles and test the incoming and outgoing connections separately. Presets include Hotmail/Outlook, QQ, NetEase 163/126/Yeah, Gmail, iCloud, and Yahoo. A successful handshake does not prove an account is authorized to send or receive mail. |
| Use iCloud or Hide My Email | Use an app-specific password for your primary iCloud mailbox. A Hide My Email address is a forwarding alias: link it locally to the account that receives its mail. FreeMail neither sets a separate password for the alias nor changes forwarding settings at Apple. |
| Organize accounts | Search or filter the sidebar, create groups, and move accounts between them. Right-click one or more accounts to set or clear their notes. Deleting a group keeps its accounts. |
| Adjust concurrency or use a proxy | The setting controls **how many accounts are fetched at once**: 40 by default, adjustable from 1 to 128. Manual send and receive use a direct connection by default. You can configure an HTTP or SOCKS5 proxy; if it fails, the app does not fall back to a direct connection. |
| View images and links | Embedded bitmap images can display offline. Remote images are blocked until you choose to show images for that message. If a mail proxy is enabled, FreeMail does not connect directly to image hosts. Both the message body and the link list below it let you open or copy links. |
| Translate English mail | Choose Translate to Chinese in the reading pane. Use a build with Apple translation support on macOS 26 or later and download the English–Chinese language packs, or run LibreTranslate locally at `127.0.0.1:15000`. The message body is not sent to a public translation service. |
| Compose or forward | Choose a sending account when composing. Forwarding from the context menu opens an editable draft using the original message’s account. Currently, both actions support **one recipient, plain text, and no attachments**. A success message means the server accepted the submission, not that the recipient received it. |

**Bulk import:** enter one account per line, with four ASCII hyphens between fields. You can mix the two formats:

```text
microsoft_email----password----client_id----refresh_token
other_email----password_or_app_password
```

Paste the text or choose a file. The current import screen shows only the four-field example, but both formats work. For non-Microsoft accounts, import matches the address against registered domains. The bulk mail-server and group selectors are not yet in the UI. For personal Microsoft accounts, FreeMail probes IMAP first, then tries Graph if IMAP permissions or sign-in do not work. A read-only grant does not authorize sending or server-side deletion.

## Run from source

Install **Rust 1.94+, Node.js 22.18+, and pnpm 10**, along with the [Tauri 2 prerequisites for your platform](https://tauri.app/start/prerequisites/). This round of desktop testing was on macOS. Windows and Linux installers have not been tested or released.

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
| `cargo test --workspace --locked` | Test the desktop shell and Rust core; cases requiring external accounts or services are skipped by default |
| `pnpm tauri build` | Build a bundle for the current platform; a local build is not an officially signed release |

## Where is my data stored?

Accounts and mail are cached in a local SQLite database. **Passwords, refresh tokens, message bodies, and proxy settings are encrypted; the database as a whole is not.** List fields such as subjects, senders, account addresses, and dates remain in plain text. Access tokens stay in memory.

Release builds use the system keychain when available. They fall back to a local key file only on a fresh install with no working system credential store. Development builds use a separate data directory and a local key file. Do not share your database, `master.key`, account import/export files, or screenshots containing real messages. Loading a remote image can tell its sender that you opened the message.

## Project and license

The [frontend](src/), [desktop interface](src-tauri/), and [Rust mail, authorization, and storage core](crates/core/) are in separate directories. See [project status](docs/progress.en.md) for the roadmap and features that exist in the backend but do not yet have a complete UI.

FreeMail is **source-available for noncommercial use** under the [PolyForm Noncommercial License 1.0.0](LICENSE). It is an independent project and is not affiliated with the listed mail providers.
