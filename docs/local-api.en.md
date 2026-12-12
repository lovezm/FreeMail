[简体中文](local-api.md) | **English**

# Local API service

When enabled, scripts on this computer or on the same network can read the mail FreeMail has already fetched with a single GET request: all they pass is the mailbox address. It is meant for automation, such as picking up verification codes or feeding mail into your own tools. FreeMail recognizes verification codes and verification links on its own and the API returns them directly, so a script does not have to parse message bodies; a request can also wait until new mail arrives before it answers. [Back to the user guide](../README.en.md)

- Read-only for mail: the API cannot send or delete mail and never changes read status. With "Allow scripts to claim and mark mailboxes" turned on, the access key can also claim an unused mailbox and mark or unmark mailboxes as used; see "Claiming and marking".
- Off by default. It listens on `0.0.0.0:18765` and requires a token unless you change that.
- The service runs only while FreeMail is open. Closing the window quits the app and stops the API. With the keep-in-tray setting on (in the send and receive settings), closing the window leaves FreeMail running in the background, and the API stays available.

## Turning it on

1. Click the More button at the top of the sidebar and choose Local API service from the menu. You can also press ⌘K (Ctrl+K on Windows and Linux) to open the command palette, type "api", and press Enter (the interface is in Chinese, and the command's search words include "api").
2. Turn the service on, adjust the listen address and port if needed, then save and apply.
3. Once the status shows it is running, test it with the address below. While the service is running, the More button carries a green dot. A red dot means the service is turned on but could not listen, for example because the port is in use (a failed forwarding rule also shows a red dot). Open the menu to see the listen address or the reason under Local API service, or hover over the button.

```bash
curl http://127.0.0.1:18765/api/health
```

A listen address of `0.0.0.0` means every network interface of this computer, so other devices on the same network can reach it through this computer's LAN address. `127.0.0.1` restricts it to this computer. If another program already uses the port, the status says so; pick a different port and save again.

Right-click an account and choose the copy local API address action to get a complete URL for that mailbox's latest message, with its own token included. The copied URL uses `127.0.0.1`; when calling from another device, replace it with this computer's LAN address.

The usage section at the bottom of the settings window lists a few example addresses you can copy directly. When a token is required, it also lists the full mailbox list: until you choose to show the access key, that address carries only a placeholder in its place, while copying it gives the address with the real access key, which can read every mailbox. The hint below it says so too: give it only to scripts you trust, do not open it in a browser (it would stay in the browsing history), and do not send it to anyone. With "Allow scripts to claim and mark mailboxes" also turned on, there is one more example: a curl command that claims an unused mailbox. It too shows only a placeholder, while the copied command carries the real access key and can claim a mailbox and mark it as used, so give it only to scripts you trust and do not send it to anyone.

## Authentication

The settings hold a single **access key**. It is generated the first time you open the settings, and you can replace it with your own (16 to 128 characters; letters, digits, and `-` `.` `_` `~` only). Two kinds of token derive from it:

| Token | What it can read | How to get it |
| --- | --- | --- |
| The access key itself | Every mailbox, and the mailbox list; with the claim switch on, it can also claim and mark mailboxes (see "Claiming and marking") | Copy it from the settings |
| A per-mailbox token | That one mailbox only | Computed from the access key and the address, as described below |

Pass the token in the `token` query parameter or in an `Authorization: Bearer <token>` header. If both are present, the header wins.

Keep the access key to yourself and give each script only the token of the mailbox it needs: if a script leaks, the other mailboxes stay safe. That holds only when the access key itself cannot be guessed. If you set your own key, do not pick a memorable one: someone holding a per-mailbox token could try candidate keys offline until one matches. A generated key does not have this problem. Generating a new access key immediately invalidates the old key and every per-mailbox token derived from it.

### The per-mailbox token algorithm

```text
token = lowercase_hex( HMAC-SHA256( key = access key, message = mailbox address ) )
```

Trim the address and convert it to lowercase first. Key and message are both UTF-8. The result is 64 hexadecimal characters.

A test vector for checking your own implementation:

| Item | Value |
| --- | --- |
| Access key | `freemail-demo-key-0001` |
| Mailbox | `user@example.com` |
| Token | `50ec42c13395631629cc7c77663f557144ff08aef600b7c818907c1cfe9ad9eb` |

One-liners:

```bash
printf '%s' 'user@example.com' | openssl dgst -sha256 -hmac 'freemail-demo-key-0001' | awk '{print $NF}'
```

```python
import hmac, hashlib
token = hmac.new(b"freemail-demo-key-0001", b"user@example.com", hashlib.sha256).hexdigest()
```

```javascript
const token = require("crypto").createHmac("sha256", "freemail-demo-key-0001").update("user@example.com").digest("hex");
```

The settings window also has a calculator: pick a mailbox and it shows the token and the API address.

### No authentication

You can switch authentication off. Requests then need no token:

```bash
curl 'http://127.0.0.1:18765/api/mails/latest?email=user@example.com'
```

**Without authentication, anyone who can reach the port can read the mail of every mailbox.** With a listen address of `0.0.0.0`, that is every device on the same network. Use this only on a network you trust, or change the listen address to `127.0.0.1`. Two extra restrictions apply in this mode:

- The service must be addressed by IP address or `localhost`; requests that use a domain name are refused. This stops a malicious web page from pointing its own domain at your computer to read your mail.
- The mailbox list endpoint is not available.

## Endpoints

The endpoints that read mail and the mailbox list are GET; the two endpoints that claim and mark mailboxes accept only POST and are off by default. Every endpoint answers with UTF-8 JSON. On success `ok` is `true`. On failure `ok` is `false`, with `error.code` and `error.message`. Error messages are in Chinese; rely on the status code and `error.code` in scripts.

| Path | Purpose |
| --- | --- |
| `/api/health` | Whether the service is running. No token needed. |
| `/api/mails?email=` | Message list, without bodies |
| `/api/mails/latest?email=` | The newest message, with its body |
| `/api/mail?email=&id=` | One specific message, with its body |
| `/api/code?email=` | The verification code from the newest message that has one |
| `/api/link?email=` | The verification link from the newest message that has one |
| `/api/attachment?email=&id=&part=` | Download one attachment of a message; the answer is the file itself. See "Downloading attachments" |
| `/api/accounts` | The mailbox list, which can be filtered by group, status, and used mark. Accepts only the access key itself |
| `/api/accounts/claim` | POST. Claim an unused mailbox and mark it as used. Accepts only the access key itself and must be turned on first; see "Claiming and marking" |
| `/api/accounts/used?email=&used=` | POST. Mark a mailbox as used, or clear the mark. Accepts only the access key itself and must be turned on first; see "Claiming and marking" |

### Parameters

| Parameter | Used by | Meaning |
| --- | --- | --- |
| `email` | Every mail endpoint, marking; required | A mailbox address, an address registered in the alias book, a plus address, any address at a domain registered as a whole, or `*@domain` itself. Case-insensitive. A plus sign in the address may be written as `+` or `%2B`. See "Aliases, plus addresses, and domain mail". Marking accepts only the mailbox's own address |
| `token` | Required when authentication is on | The access key, or this mailbox's token |
| `folder` | All but "one specific message" | `all` (default: Inbox plus Junk), `inbox`, `junk`, or `sent`. `sent` is not allowed when `email` is an alias, plus address, or domain address; see "Aliases, plus addresses, and domain mail" |
| `limit` | List | Messages per page, 1 to 100, default 20 |
| `offset` | List | How many messages to skip, default 0 |
| `refresh` | All but "one specific message" | `1` fetches new mail from the mail server before answering; see below |
| `id` | One specific message, attachment download; required | The message number, taken from `id` in a list |
| `part` | Attachment download; required | The attachment number, taken from `part` in a message's `attachments`; using the `url` given there is simpler |
| `from` | All but "one specific message" | Only messages whose sender contains this text (ASCII letters are case-insensitive). This is a substring match that also looks at the display name: `from=example.org` also matches a sender whose display name contains `example.org`, and an address such as `no-reply@example.org.evil.example`. To pin down one sender, use `fromAddress` |
| `fromAddress` | All but "one specific message" | Only messages whose sender address is exactly this: the sender is this address alone, or "Name <this address>"; the display name is ignored and ASCII letters are case-insensitive. It only compares the sender address written in the header and does not mean the sender was verified; when you use it to take codes or links, add `folder=inbox` as well (see "Verification codes and links"). A plus sign in the address may be written as `+` or `%2B`, and a space in the query string also counts as a plus sign. Whitespace at either end of the value (tabs and line breaks included) is dropped; if what remains is not one complete address (no @, two @, whitespace other than spaces inside it, angle brackets, control characters, or invisible characters such as zero-width ones), the answer is a 400, returned before any fetch or wait starts. The parameter name must match in case (`fromaddress` is a 400), and it cannot be combined with `from`. The `fromAddress` in a response is split out of the sender without checking: when the sender is a plain address or a well-formed "Name <address>", passing it back as is finds the message; when the sender has only a name it is that name as is and passing it back is a 400; for old cached mail written irregularly (for example with spaces inside the angle brackets) passing it back may find nothing |
| `subject` | All but "one specific message" | Only messages whose subject contains this text |
| `since` | All but "one specific message" | Only messages dated after it; a message dated exactly at it does not count. A millisecond timestamp; seconds are accepted too |
| `has` | List, latest | `code` keeps only messages with a recognized verification code, `link` only those with a verification link |
| `wait` | Latest, code, link | How many seconds to wait when nothing matches, 0 to 60, where `0` means no waiting; see "Waiting for new mail" |
| `group` | Mailbox list, claiming | Only mailboxes in this group (claim only from this group). ASCII letters in the group name are case-insensitive and surrounding spaces are ignored; a group that does not exist gives 404. Write a plus sign in the group name as `%2B`, or it is read as a space |
| `ungrouped` | Mailbox list, claiming | `1` keeps only mailboxes in no group (claims only from them); cannot be combined with `group` |
| `status` | Mailbox list | Only mailboxes in this state: `new`, `ok`, `auth_required`, or `error`; see "Mailbox list" |
| `used` | Mailbox list; marking, required | In the list: `1` keeps only mailboxes marked as used, `0` only unused ones. When marking: `1` marks as used, `0` clears the mark |

Messages are ordered newest first. Filters can be combined; a message must satisfy all of them.

### Message list

```bash
curl 'http://127.0.0.1:18765/api/mails?email=user@example.com&limit=2&token=TOKEN'
```

```json
{
  "ok": true,
  "email": "user@example.com",
  "account": "user@example.com",
  "via": "account",
  "total": 37,
  "offset": 0,
  "limit": 2,
  "mails": [
    {
      "id": 412,
      "account": "user@example.com",
      "folder": "inbox",
      "subject": "Your verification code",
      "from": "Example <no-reply@example.org>",
      "fromAddress": "no-reply@example.org",
      "to": [{ "name": "", "address": "user@example.com" }],
      "cc": [],
      "date": "2026-12-06T02:20:00Z",
      "timestamp": 1796523600000,
      "seen": false,
      "code": "482913",
      "link": null,
      "attachmentCount": 0
    }
  ]
}
```

| Field | Meaning |
| --- | --- |
| `id` | The message's local number, used with `/api/mail`. It can change after a full re-fetch. |
| `account` | The account that actually received the message |
| `folder` | `inbox`, `junk`, or `sent` |
| `from`, `fromAddress` | The sender as written, and the address inside it. When the sender has only a name and no address, `fromAddress` is that name as is. When the header has no valid address (only a name, or a broken address), the ASCII angle brackets in `from` are stored as full-width ones, so no address is split out of it |
| `to`, `cc` | Recipients. Both are `null` for messages cached before the upgrade whose recipients have not been filled in yet |
| `date`, `timestamp` | Message time, meaning when the mail server received the message, to the second: as ISO 8601 in UTC, and as a millisecond timestamp. `date` is `null` when the message has no usable time |
| `seen` | Whether the message is read |
| `code` | The verification code recognized in this message, or `null`. See "Verification codes and links" |
| `link` | The verification link recognized in this message, or `null` |
| `attachmentCount` | The number of attachments, not counting embedded images referenced by the body. `null` means not known yet: mail cached before the upgrade, filled in once it is read through `/api/mail`, opened in FreeMail, or fetched again in full |

### Latest message and one specific message

```bash
curl 'http://127.0.0.1:18765/api/mails/latest?email=user@example.com&token=TOKEN'
```

`mail` in the answer has four fields beyond those of a list entry:

| Field | Meaning |
| --- | --- |
| `text` | Plain-text body |
| `html` | HTML body, or `null` if there is none |
| `complete` | Whether the body is complete. Only the beginning of a very large message is cached; this is then `false` |
| `attachments` | The attachment list, described below; an empty array when there are none. For a message whose attachments are not known yet, FreeMail asks the mail server for its structure at this point (waiting up to 20 seconds); if that fails, this is `null` and `attachmentsError` says why. For two minutes after a failure, reading the same message again (or reading old mail of a mailbox whose login just failed) gives the same reason right away without contacting the mail server |

Each entry of `attachments`:

| Field | Meaning |
| --- | --- |
| `part` | The attachment number, used for downloading |
| `name` | The file name written in the message, with control characters and text-direction characters removed; may be empty |
| `fileName` | The file name used when saving: path separators and characters the system does not allow are removed, and a name is generated from the type when there is none, such as `附件-1.pdf` |
| `type` | The lowercase type, such as `application/pdf` |
| `size`, `approxSize` | The size in bytes; when `approxSize` is `true` it is estimated from the encoded length |
| `inline` | An embedded image referenced by the HTML body |
| `kind` | `file` for an ordinary file; `message` for a forwarded message, which downloads as .eml; `link` for a Microsoft cloud link attachment, which has only a link and cannot be downloaded |
| `url` | The download address (a relative path without the token), such as `/api/attachment?email=user%40example.com&id=412&part=2` |

When the mailbox has no messages at all, `/api/mails/latest` still answers 200 with `mail` set to `null`. `/api/mail` answers 404 when the message is not found.

### Downloading attachments

```bash
curl -o report.pdf 'http://127.0.0.1:18765/api/attachment?email=user@example.com&id=412&part=2&token=TOKEN'
```

The answer is the file itself. `Content-Type` is the attachment's type, and `Content-Disposition` is always `attachment`, with a fallback name made only of letters, digits, and `._-()`, plus the original name encoded as UTF-8 (`filename*`). `curl -OJ` uses only the fallback name, where non-ASCII characters become underscores, so name the file yourself with `-o`, or take `fileName` from `attachments` first.

- Attachment content is not cached locally. It is fetched from the mail server each time (through that mailbox's own proxy), written to a temporary file in the system temporary folder, and deleted once sent. Only read-only commands are used, so the message is not marked read.
- Tokens are limited exactly as for `/api/mail`: a per-mailbox token can only download from its own mailbox; when `email` is an alias, plus address, or domain address, only incoming mail sent to it can be downloaded, never sent mail.
- Embedded images referenced by the body can be downloaded the same way. Cloud link attachments cannot be downloaded and answer 400.
- One attachment can be at most 100 MiB; larger ones answer 413, so save them in FreeMail instead. At most 4 attachments download at once, counted from the start of fetching until the answer has been sent (or the connection drops); more answer 429. Once fetched, the time allowed for sending it depends on its size: at least 60 seconds, estimated at 256 KiB per second, and never beyond the 15-minute connection limit; a client that reads too slowly is disconnected when that time is up.
- Errors answer with the same JSON as the other endpoints. When the mail server cannot be reached, login fails, or the attachment is no longer on the server, the answer is 502. When the system temporary folder cannot be written (for example, the disk is full), the answer is 500 and the message does not include the temporary file's path.

### Fetch first, then answer

The API reads what FreeMail has already fetched. With `refresh=1` it first runs an incremental fetch of that mailbox (new messages only), then answers, adding a `refresh` object:

| `refresh.status` | Meaning |
| --- | --- |
| `done` | The fetch finished; the answer is up to date |
| `recent` | This mailbox was fetched within the last 10 seconds, so it was not fetched again |
| `timeout` | The fetch was still running after 20 seconds. The answer holds what is cached; the fetch continues in the background, so ask again shortly |
| `busy` | Sixteen API-triggered fetches were already running, so this one did not start |
| `failed` | The fetch failed; the reason is in `refresh.error`. The answer holds what is cached |

In every case the HTTP status is 200 and the mail data is returned as usual.

A fetch made by `refresh=1` updates the mailbox's fetch record just like a fetch from the interface: when the sign-in credential is confirmed invalid (an IMAP mailbox's login is rejected or it has no saved password, or a Microsoft mailbox's refresh token is confirmed revoked), the mailbox is marked as needing to sign in again, and a successful fetch marks it as working again; failures such as network, proxy, or server errors only record the reason and leave the state alone, and so does an IMAP server answering the login with a temporary-failure code (such as maintenance or too many connections), which counts as a network failure. `lastReceiveOkAt` in the mailbox list follows; the list never returns the failure reason.

### Verification codes and links

While fetching, FreeMail recognizes verification codes and verification links in the subject and body on its own; there are no rules to configure. Every message in the list, latest, and single-message answers carries `code` and `link`. When the code is all you want, the dedicated endpoint is simpler:

```bash
curl 'http://127.0.0.1:18765/api/code?email=user@example.com&token=TOKEN'
```

```json
{
  "ok": true,
  "email": "user@example.com",
  "account": "user@example.com",
  "via": "account",
  "code": "482913",
  "link": "https://example.org/verify?t=abc",
  "mail": { "id": 412, "subject": "Your verification code", "from": "Example <no-reply@example.org>", "timestamp": 1796523600000 }
}
```

- `/api/code` returns the newest message **with a recognized code**; `/api/link` returns the newest message **with a recognized verification link**. Both answer in the same shape: that message's `code` and `link` (whichever it lacks is `null`) and the message itself (`mail`, with the same fields as a list entry and no body).
- When nothing matches, the answer is still 200 and `code`, `link`, and `mail` are all `null`.
- `fromAddress`, `subject`, `since`, and `folder` narrow the search. For example, `&fromAddress=no-reply@example.org&folder=inbox` accepts codes only from that sender address in the inbox. Do not use `from` to identify a sender: it is a substring match that also looks at the display name, so a message sent from elsewhere whose display name reads `no-reply@example.org` would pass as the same sender.
- `fromAddress` also only compares the sender address written in the header: FreeMail does not check whether the sender was verified (SPF, DKIM, DMARC), so a forged message whose sender address is written as `no-reply@example.org` passes too. Such mail is usually judged suspicious by the provider and put in junk, and the default scope (`folder=all`) includes junk, so add `folder=inbox` when taking codes or links.
- A header that has only a name, where the name itself looks like "Name <address>", and a broken address with another address nested inside, are stored with their ASCII angle brackets turned into full-width ones, so `fromAddress` does not take them for that address. Only mail fetched by this version onward is stored this way: such messages fetched earlier are corrected only after a full refetch of their mailbox, and only within the recent-mail limit in the receive settings.

After you upgrade to a version with recognition, FreeMail scans the mail it fetched earlier in the background when it starts. Until that finishes, `has`, `/api/code`, and `/api/link` may miss codes and links in old messages. Newly fetched mail is not affected.

#### How recognition works

Verification codes:

- It looks for a cue, then takes the number attached to it: 4 to 8 digits, or a group of capital letters that includes digits. Grouped forms such as `123 456`, `123-456`, and `4 8 2 9 1 3` are joined into one code.
- Four layouts are recognized, and a code in the subject wins over the body:
  - The code follows the cue directly ("Verification code: 482913"), or is introduced by "is" or a colon later in the same sentence ("Your verification code for Example is 482913"). When an order number, user number, or amount sits in between, the introduced number is the one taken.
  - The code opens the sentence and what follows says what it is ("482913 is your verification code", "482913 (verification code)").
  - The sentence with the cue has ended and the number sits alone on the next line. That sentence must end with a colon, say "below" or "following", or be short.
  - The cue is only in the subject and the body has one number on a line of its own. When the subject is explicit and the body has no cue at all, the only six-digit number in the body also counts.
- Cues come in three strengths. Explicit ones such as "verification code", "OTP", or 验证码 always count. "Confirmation code", "security code", "access code", and the like count in order, booking, meeting, receipt, or payment mail only when the sentence says "your ... code" and the text around it is about signing in or verifying. A bare "code" or "PIN" counts when it is "your" code or the message as a whole is about verifying or signing in; a discount code in a promotion does not count. Common wordings are covered in English, Chinese (Simplified and Traditional), Japanese, Korean, Spanish, Portuguese, French, German, Italian, Dutch, Russian, Ukrainian, Polish, Czech, Romanian, Hungarian, Swedish, Danish, Norwegian, Finnish, Greek, Turkish, Vietnamese, Indonesian, Arabic, Hebrew, and Thai.
- What does not count: numbers without a cue; amounts, dates, times, phone numbers, years; order numbers, ticket numbers, references such as `#4821`, card endings, masked numbers; pickup codes, door codes, meeting passcodes; digits inside URLs and email addresses. When the message says the code "was sent to your phone", a number that follows is not taken. A long run of grouped digits is never cut down to one of its parts. Codes made of lowercase letters and digits are not recognized yet.

Verification links:

- A sentence asks you to verify when it has an action such as verify, confirm, or activate, the thing being verified (email, account, registration, sign-in) is next to the action, and it is not about something already done ("Thanks for confirming", 已激活).
- The link text is checked first. Text that is such a sentence counts by itself, for example "Confirm your email", "Activate account", or 验证邮箱. A button that says only "Verify" or "Confirm", or an answer such as "Yes, subscribe me", counts when some sentence in the message asks you to verify.
- For "click here", an image button, or a bare URL, the sentence it sits in decides; when it stands on a line of its own, the sentence above it decides. When the sentence above asks you to verify and says "click the button below", the button below counts whatever its text. A subject that asks you to verify, with a body that only says "click the link below", counts as well.
- In plain-text mail, the sentence before the URL decides. A URL on a line of its own is judged by the last two sentences of the paragraph above, and a URL cited by number ("[1]") by the line that cites it. A long URL folded onto several lines is joined back together.
- What does not count: unsubscribe, cancel, help, troubleshooting, and "this wasn't me" links; deactivating or deleting an account; view, manage, and download links; order, appointment, and event confirmations; promotions.
- A path segment such as `verify`, `confirm`, or `activate` followed by a token or query is the last resort (for a link in HTML, the message must also mention verifying, confirming, or activating). Password-reset, sign-in, and order addresses do not count. Addresses with credentials, spaces, or backslashes are never taken.

A message with only an HTML body is read as laid-out text; text hidden from view is ignored, and an HTML body over 4 MB is not read. Mail you sent is not scanned.

Recognition can be wrong: when in doubt, read the body with `/api/mail` and decide yourself.

### Waiting for new mail

`/api/mails/latest`, `/api/code`, and `/api/link` accept `wait=SECONDS` (60 at most). When no cached message matches, the request does not answer at once. It fetches from the mail server every 5 seconds and answers as soon as a matching message arrives. If none arrives in time, `mail` (and `code`, `link`) is `null`. The answer gains `waited`, the number of milliseconds actually spent waiting.

```bash
curl 'http://127.0.0.1:18765/api/code?email=user@example.com&since=1796523590000&wait=60&token=TOKEN'
```

What counts as a match depends on `since`:

- **With `since`**: messages dated after `since`, including ones already cached, which are returned at once. The most reliable pattern is to note the current time **before** you trigger the sender, then pass it as `since`: nothing is missed even if the message was fetched before your request went out. Message times are set by the mail server, are precise only to the second, and can differ from your clock by a few seconds. Because a message dated exactly at `since` does not count, set `since` a few seconds early.
- **Without `since`**: only messages that were fetched after this request arrived and are dated no earlier than 5 minutes before it arrived. An old code that was already cached is not returned, and neither is backlog mail that happens to be downloaded now. If the wait ends with nothing while messages that match your other conditions but are dated too early were fetched meanwhile, the answer gains `skipped`, the number of such messages. If those were in fact new, this computer's clock is fast; use `since` to get them.

When a request without `since` runs out of time, sending the same request again misses any message fetched between the two. Pass `since` when you retry.

If a fetch ran during the wait, `refresh` describes how fetching went over that time:

| `refresh.status` | Meaning |
| --- | --- |
| `done` | At least one fetch succeeded during the wait |
| `failed` | A fetch failed (for example, the login was rejected); the reason is in `refresh.error`. The request does not keep waiting and answers at once |
| `recent`, `timeout`, `busy` | No fetch finished during the wait: another request had just fetched, the fetch was too slow, or this mailbox did not get a turn |

One mailbox can have at most 4 requests waiting at once; further ones get 429. Set your client's timeout somewhat longer than `wait`.

Each fetch made while waiting also updates the mailbox's fetch record, by the same rules as "Fetch first, then answer": a confirmed invalid credential marks it as needing to sign in again, a success marks it as working, and other failures only record the reason without changing the state.

### Aliases, plus addresses, and domain mail

`email` does not have to be a sign-in account. FreeMail looks for the receiving mailbox in this order and stops at the first match:

| Order | `email` is | Receiving mailbox | Mail returned | `via` |
| --- | --- | --- | --- | --- |
| 1 | A mailbox you added | That mailbox | All mail in that mailbox | `account` |
| 2 | An address registered in the alias book (Apple hidden address, plus alias, or other), or a registered `*@domain` itself | The registered receiving mailbox | Only mail **addressed to that address**; for `*@domain`, mail addressed to any address at that domain | `alias`; `domain` for `*@domain` |
| 3 | A plus address `name+tag@domain` whose base `name@domain` is a mailbox you added or a registered full address. With several plus signs, they are removed one at a time from the end: `a+b+c@domain` checks `a+b@domain` first and then `a@domain`, and the first match wins | The mailbox of the base address | Only mail addressed to that plus address | `plus` |
| 4 | Any address at a domain registered as a whole | The registered receiving mailbox | Only mail addressed to that address | `domain` |

- `account` in the answer is the real receiving mailbox, and `via` tells which rule found it.
- A whole-domain registration never overrides a real account at the same domain: if `colleague@mydomain.example` has been added, it matches rule 1.
- "Addressed to" looks at the To, Cc, and delivery addresses in the message headers. A full address also covers its plus variants (`shop@example.com` also matches `shop+2fa@example.com`); `*@domain` matches only that exact domain, not its subdomains.
- Aliases, plus addresses, and domain addresses cover **incoming** mail only (Inbox and Junk): `folder=sent` returns 400, and reading a sent message with `/api/mail?id=` returns 404. Otherwise a token for `*@domain` could read everything you sent to anyone at that domain. To read sent mail, use the receiving mailbox itself.
- Messages cached before the upgrade whose recipients have not been filled in yet do not show who they were sent to, so these addresses cannot find them until that mailbox is fetched once.
- A per-mailbox token is always computed from **the address written in the request**: the token for `shop@mydomain.example` reads only the mail addressed to it, not the receiving mailbox itself or any other address, and the receiving mailbox's own token cannot read its plus addresses. The token for `*@mydomain.example` reads all of that mailbox's mail sent anywhere at the domain, so think before handing it out.
- Aliases are registered only in the local alias book; FreeMail never creates or changes aliases at the provider.

### Mailbox list

```bash
curl 'http://127.0.0.1:18765/api/accounts?token=ACCESS_KEY'
```

```json
{
  "ok": true,
  "accounts": [
    {
      "email": "user@example.com",
      "aliases": ["*@mydomain.example", "sample-alias9x@icloud.com"],
      "aliasDetails": [
        { "address": "*@mydomain.example", "kind": "domain", "note": "catch-all" },
        { "address": "sample-alias9x@icloud.com", "kind": "apple", "note": null }
      ],
      "group": "Signups",
      "status": "ok",
      "note": "main account",
      "autoReceive": true,
      "used": true,
      "unread": 3,
      "lastReceiveOkAt": 1796523590000
    },
    {
      "email": "backup@example.net",
      "aliases": [],
      "aliasDetails": [],
      "group": null,
      "status": "auth_required",
      "note": null,
      "autoReceive": false,
      "used": false,
      "unread": 0,
      "lastReceiveOkAt": null
    }
  ]
}
```

Mailboxes are listed in the order they were added.

| Field | Meaning |
| --- | --- |
| `email` | The mailbox address |
| `aliases` | The alias addresses that belong to the mailbox |
| `aliasDetails` | Each alias address with its kind (`apple` Apple hidden address, `plus` plus alias, `domain` whole domain, `other` other) and note |
| `group` | The name of the mailbox's group; `null` when it is in no group |
| `status` | The mailbox state, matching the interface: `new` not checked yet, `ok` working, `auth_required` needs to sign in again, `error` failed. While the interface shows the channel being checked, this is still the state from before the check. A fetch that confirms the sign-in credential is invalid (an IMAP login rejected or no saved password, or a revoked Microsoft refresh token) also turns it to `auth_required`, and a successful fetch turns it back to `ok`, even from `error` or `new`. A temporary-failure code from an IMAP server at login (such as maintenance or too many connections) does not count as an invalid credential: a fetch leaves the state alone and a check records `error` |
| `note` | The account note, or `null`. Every script holding the access key can read it, so keep passwords and similar secrets out of notes |
| `autoReceive` | Whether automatic background fetching is on. For a mailbox that needs reauthorization, background fetching is slowed down to one try every 6 hours while this stays `true` |
| `used` | Whether the mailbox is marked as used (from the context menu or automatically when N takes it in the interface, or by a script through the claim and mark endpoints). The time of the mark is not given; scripts can change the mark with the claim and mark endpoints, see "Claiming and marking" |
| `unread` | Unread messages in Inbox plus Junk, not counting sent mail. This is not the number in the sidebar, which counts only mail that arrived since the mailbox was last opened |
| `lastReceiveOkAt` | When this mailbox was last fetched successfully (Unix milliseconds), or `null` if never. Manual fetches, automatic fetches, waiting for a code in the interface, and `refresh=1` in the API all update it |

The list can be filtered by group, status, and used mark; a mailbox must satisfy every condition given:

```bash
curl -G 'http://127.0.0.1:18765/api/accounts' --data-urlencode 'group=Signups' -d status=ok -d token=ACCESS_KEY
```

- `group` matches the group name; ASCII letters are case-insensitive (other scripts are compared as written) and surrounding spaces are ignored. A group that exists but holds no mailbox gives an empty list; a group that does not exist gives 404.
- To see only mailboxes in no group, use `ungrouped=1`; it cannot be combined with `group` (`ungrouped=0` is the same as leaving it out).
- An empty value is the same as leaving the parameter out: `group=` does not mean "no group" and still returns every mailbox.
- `status` must be lowercase; anything else gives 400.
- `used=1` (or `true`) keeps only used mailboxes and `used=0` (or `false`) only unused ones; any other value gives 400, and an empty value is the same as leaving it out.

### Claiming and marking

A signup script often needs an unused mailbox first and wants to tell FreeMail once it has used it. With the switch on, two POST endpoints do that:

- `POST /api/accounts/claim` picks the first ready, unused mailbox in sidebar order, marks it as used, and returns its address. Scripts claiming at the same time always get different mailboxes, and a claim never collides with pressing N in the interface (the interface says the mailbox was just claimed by a script and lets you take another).
- `POST /api/accounts/used?email=…&used=1` marks one mailbox as used; `used=0` clears the mark.

**The switch** is in the Local API service settings: turn on "Allow scripts to claim and mark mailboxes" and choose Save and apply. It is off by default. Once it is on, the usage section at the bottom of the settings window lists one more example, a command that claims an unused mailbox; the copied command carries the real access key.

- Only the access key itself is accepted: a per-mailbox token gets 401. Without authentication these endpoints always answer 403, and the switch cannot be turned on (saving with "No authentication" turns it off).
- With the switch off, a request carrying the access key gets 403 saying where to turn it on; a request without the access key only ever gets 401, so it cannot tell whether the switch is on.
- After restoring a backup, this switch is turned off along with the service itself and has to be turned on again on that computer.

**Parameters go in the URL only**, and they must be written exactly. Each of the following gives 400 instead of quietly claiming from all mailboxes:

- the request has a body (`curl -d`, `requests.post(data=…)`, and the like);
- an unknown parameter name (say `grp` instead of `group`);
- an empty or blank value (say `group=$GROUP` with an empty variable);
- the same parameter given more than once.

The endpoints that read mail and the mailbox list are lenient about these (an empty value counts as missing and extra parameters are ignored); these two write endpoints are not. Error messages never echo the parameter names or values from the request.

#### Claiming

| Parameter | Meaning |
| --- | --- |
| `group` | Claim only from this group; the name is matched the same way as in the mailbox list. A group that does not exist gives 404 |
| `ungrouped` | `1` claims only from mailboxes in no group; cannot be combined with `group`. `0` is the same as leaving it out |

With neither, the claim is made from all mailboxes. Claims follow sidebar order: groups first in their sidebar order, mailboxes in no group last, and the sidebar order within each group. This differs from the mailbox list, which is in the order mailboxes were added. These mailboxes are skipped: used ones, ones not checked yet (`new`), ones whose channel is being checked, ones in a bad state (`auth_required`, `error`), and ones whose most recent fetch failed with no successful check since. The rules match pressing N in the interface.

```bash
curl -X POST -H 'Authorization: Bearer ACCESS_KEY' 'http://127.0.0.1:18765/api/accounts/claim'
```

```json
{
  "ok": true,
  "email": "user@example.com",
  "group": "Signups",
  "aliases": ["sample-alias9x@icloud.com"]
}
```

`group` is the name of the mailbox's group, or `null`; `aliases` are the alias addresses that belong to the mailbox. The mailbox is already marked as used, and FreeMail's sidebar shows it right away.

When nothing can be claimed the answer is 409:

```json
{
  "ok": false,
  "error": { "code": "none_available", "message": "这个范围里没有能直接用的未用邮箱：都在待检测、正在检测、状态异常或最近一次收取失败" },
  "reason": "notReady",
  "total": 6,
  "counts": { "used": 1, "probing": 1, "pending": 2, "problem": 1, "receiveFailed": 1 }
}
```

| Field | Meaning |
| --- | --- |
| `reason` | `empty` the range holds no mailbox; `allUsed` every mailbox is used; `notReady` some are unused but none is ready |
| `total` | How many mailboxes the range holds |
| `counts` | How many mailboxes could not be claimed for each reason: `used` used, `probing` being checked, `pending` not checked yet, `problem` bad state, `receiveFailed` most recent fetch failed. Each mailbox counts once, checked in this order |

For `notReady`, check those mailboxes in FreeMail (when N finds nothing, its notice offers to check them); once they pass, they can be claimed. A 409 gives counts only, never addresses.

#### Marking

| Parameter | Meaning |
| --- | --- |
| `email` | Required. Only the mailbox's own address; aliases, plus addresses, and domain addresses are not accepted. Case-insensitive |
| `used` | Required. `1` (or `true`) marks as used, `0` (or `false`) clears the mark |

```bash
curl -X POST -H 'Authorization: Bearer ACCESS_KEY' 'http://127.0.0.1:18765/api/accounts/used?email=user@example.com&used=1'
```

```json
{ "ok": true, "email": "user@example.com", "used": true }
```

`email` is spelled the way FreeMail stores it. Marking an already used mailbox keeps the first time it was marked, as in the interface; the time is not returned. An unknown mailbox (or an alias) gives 404.

#### Things to keep in mind

- **The used mark belongs to the account.** Aliases such as Apple hidden addresses all hang off the same iCloud account, so claiming it once marks the whole account, with every hidden address, as used. If you need to use addresses separately, keep track in your script instead of using these endpoints.
- **If the connection drops, the mailbox may already be claimed.** When FreeMail has written the claim but the answer never reaches the script, the script does not know which mailbox it got. Compare `/api/accounts?used=1` before and after claiming, or find the mailbox in the interface and clear its mark. FreeMail never puts a claimed mailbox back on its own.
- Encode non-ASCII group names. With curl, write `curl -G -X POST --data-urlencode 'group=注册用' …`: `-G` puts the parameter in the URL. Do not use `-d`, which puts it in the body and gives 400. In Python, use `requests.post(url, params=…)`, not `data=`.
- In Windows PowerShell, `curl` is another command; write `curl.exe`.

```bash
curl -G -X POST --data-urlencode 'group=Signups' -H 'Authorization: Bearer ACCESS_KEY' 'http://127.0.0.1:18765/api/accounts/claim'
```

```python
import requests

BASE = "http://127.0.0.1:18765"
HEADERS = {"Authorization": "Bearer ACCESS_KEY"}

r = requests.post(f"{BASE}/api/accounts/claim", params={"group": "Signups"}, headers=HEADERS, timeout=10)
if r.status_code == 409:
    print("Nothing to claim:", r.json()["reason"], r.json()["counts"])
else:
    r.raise_for_status()
    email = r.json()["email"]
    # ... sign up with email ...
    # Not used after all? Clear the mark to put it back
    requests.post(f"{BASE}/api/accounts/used", params={"email": email, "used": 0}, headers=HEADERS, timeout=10)
```

## Errors

| Status | `error.code` | When |
| --- | --- | --- |
| 400 | `bad_request` | A parameter is missing or invalid; the mailbox list or a claim was given both `group` and `ungrouped=1`; a claim or mark request has a body, an unknown parameter name, an empty value, or a repeated parameter, or a mark request lacks `used` |
| 401 | `unauthorized` | No token, or the wrong token. The mailbox list, claiming, and marking accept only the access key itself, so a per-mailbox token gets 401 too. Does not reveal whether the mailbox exists |
| 403 | `forbidden` | The request was made from a web page; or, without authentication, it used a domain name, asked for the mailbox list, or tried to claim or mark; or "Allow scripts to claim and mark mailboxes" is off |
| 404 | `not_found` | No such mailbox, message, group, or endpoint. If the address is an alias, register it in the alias book first; marking accepts only the mailbox's own address |
| 405 | `method_not_allowed` | A read endpoint got a method other than GET, or claiming or marking got a method other than POST. The `Allow` header says which one to use |
| 409 | `none_available` | Nothing in the range can be claimed. The answer also carries `reason`, `total`, and `counts`; see "Claiming and marking" |
| 413 | `too_large` | The attachment to download is larger than 100 MiB |
| 429 | `too_many_requests` | This mailbox already has 4 requests with `wait` pending, or too many attachments are downloading at once (at most 4). Try again when one of them ends |
| 500 | `internal` | Reading local data failed |
| 502 | `upstream` | While downloading an attachment or filling in an attachment list, the mail server could not be reached, login failed, or the attachment is no longer on the server |

## Security notes

- The API speaks plain HTTP with no encryption. Across a network, others on that network may see the token and the mail. If you need access across networks, wrap it in an encrypted channel of your own, such as an SSH tunnel.
- A token written in the URL can end up in shell history and logs. Use the `Authorization: Bearer` header if that matters.
- The service sends no cross-origin response headers and refuses requests made from a web page (those that carry `Origin`, or whose `Sec-Fetch-Site` header names another site). A web page can neither read mail through it nor quietly trigger a fetch. Opening an API address directly in the browser's address bar still works.
- Each connection serves one request and lasts at most 100 seconds; a connection downloading an attachment lasts at most 15 minutes. At most 64 connections are open at once; any beyond that are dropped. A request with `wait` holds its connection for as long as it waits.
- Attachment content is fetched from the mail server on demand through that mailbox's proxy, written to the system temporary folder (readable only by the current user), deleted once sent, and never stored in the database. The answer always carries `Content-Disposition: attachment`, `X-Content-Type-Options: nosniff`, and `Content-Security-Policy: sandbox`, so a browser will not open it as a web page.
- The attachment list, including file names, is stored encrypted with the local master key like the message body; only the number of attachments is plain text.
- Codes and links recognized in a message body are stored encrypted with the local master key, the same as the body; they are never written to disk in plain text. Subjects have always been stored in plain text, so a code written in the subject is stored there as part of it.
- The access key is stored in the database encrypted with the local master key.
- The mailbox list includes account notes, groups, and states, so it is open only to the access key itself: a per-mailbox token gets 401, and without authentication it is not offered (403). A request without a valid token gets 401 before any filter is looked at, so it cannot probe which groups exist.
- The two write endpoints, claiming and marking, are off by default and must be turned on in the settings. They accept only the access key itself, are forced off without authentication, and are turned off after restoring a backup; like the read endpoints, they refuse requests made from a web page. Without the access key a request only gets 401 and cannot tell whether the switch is on or which groups exist. After a claim or mark the interface refreshes right away, at most once every 300 milliseconds while a script claims in a row. Errors never echo request parameters, and a 409 gives counts only, never addresses.

## Example: trigger a message, then get the code

```python
import time, requests

BASE = "http://127.0.0.1:18765"
EMAIL = "user@example.com"
TOKEN = "this mailbox's token"

started = int(time.time() * 1000) - 5000   # a moment before triggering the sender, with 5 seconds of slack
# ... make the website send a code to EMAIL here ...

r = requests.get(
    f"{BASE}/api/code",
    params={"email": EMAIL, "since": started, "wait": 60},
    headers={"Authorization": f"Bearer {TOKEN}"},
    timeout=75,
)
r.raise_for_status()
result = r.json()
if result["code"]:
    print("code:", result["code"])
else:
    print("no code within a minute", result.get("refresh"))
```

With curl it takes two lines. Note the time first, then trigger the sender:

```bash
SINCE=$(( $(date +%s) - 5 ))
```

```bash
curl -s "http://127.0.0.1:18765/api/code?email=user@example.com&since=$SINCE&wait=60&token=TOKEN" | python3 -c 'import json,sys; print(json.load(sys.stdin)["code"])'
```
