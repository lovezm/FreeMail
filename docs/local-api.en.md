[简体中文](local-api.md) | **English**

# Local API service

When enabled, scripts on this computer or on the same network can read the mail FreeMail has already fetched with a single GET request: all they pass is the mailbox address. It is meant for automation, such as picking up verification codes or feeding mail into your own tools. [Back to the user guide](../README.en.md)

- Read-only: the API cannot send or delete mail and never changes read status.
- Off by default. It listens on `0.0.0.0:18765` and requires a token unless you change that.
- The service runs only while FreeMail is open. Closing the window quits the app and stops the API.

## Turning it on

1. Click the plug button next to Add Account to open the local API service settings.
2. Turn the service on, adjust the listen address and port if needed, then save and apply.
3. Once the status shows it is running, test it with the address below. While the service is running, the plug button carries a green dot. A red dot means the service is turned on but could not listen, for example because the port is in use; hover over the button to see why.

```bash
curl http://127.0.0.1:18765/api/health
```

A listen address of `0.0.0.0` means every network interface of this computer, so other devices on the same network can reach it through this computer's LAN address. `127.0.0.1` restricts it to this computer. If another program already uses the port, the status says so; pick a different port and save again.

Right-click an account and choose the copy local API address action to get a complete URL for that mailbox's latest message, with its own token included. The copied URL uses `127.0.0.1`; when calling from another device, replace it with this computer's LAN address.

## Authentication

The settings hold a single **access key**. It is generated the first time you open the settings, and you can replace it with your own (16 to 128 characters; letters, digits, and `-` `.` `_` `~` only). Two kinds of token derive from it:

| Token | What it can read | How to get it |
| --- | --- | --- |
| The access key itself | Every mailbox, and the mailbox list | Copy it from the settings |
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

Every endpoint is a GET and answers with UTF-8 JSON. On success `ok` is `true`. On failure `ok` is `false`, with `error.code` and `error.message`. Error messages are in Chinese; rely on the status code and `error.code` in scripts.

| Path | Purpose |
| --- | --- |
| `/api/health` | Whether the service is running. No token needed. |
| `/api/mails?email=` | Message list, without bodies |
| `/api/mails/latest?email=` | The newest message, with its body |
| `/api/mail?email=&id=` | One specific message, with its body |
| `/api/accounts` | The mailbox list. Accepts only the access key itself |

### Parameters

| Parameter | Used by | Meaning |
| --- | --- | --- |
| `email` | The three mail endpoints; required | A mailbox address, or a linked Hide My Email address. Case-insensitive. A plus sign in the address may be written as `+` or `%2B`. |
| `token` | Required when authentication is on | The access key, or this mailbox's token |
| `folder` | List, latest | `all` (default: Inbox plus Junk), `inbox`, `junk`, or `sent` |
| `limit` | List | Messages per page, 1 to 100, default 20 |
| `offset` | List | How many messages to skip, default 0 |
| `refresh` | List, latest | `1` fetches new mail from the mail server before answering; see below |
| `id` | One specific message; required | The message number, taken from `id` in a list |

Messages are ordered newest first.

### Message list

```bash
curl 'http://127.0.0.1:18765/api/mails?email=user@example.com&limit=2&token=TOKEN'
```

```json
{
  "ok": true,
  "email": "user@example.com",
  "account": "user@example.com",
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
      "seen": false
    }
  ]
}
```

| Field | Meaning |
| --- | --- |
| `id` | The message's local number, used with `/api/mail`. It can change after a full re-fetch. |
| `account` | The account that actually received the message |
| `folder` | `inbox`, `junk`, or `sent` |
| `from`, `fromAddress` | The sender as written, and the address inside it |
| `to`, `cc` | Recipients. Both are `null` for messages cached before the upgrade whose recipients have not been filled in yet |
| `date`, `timestamp` | Message time as ISO 8601 in UTC, and as a millisecond timestamp. `date` is `null` when the message has no usable time |
| `seen` | Whether the message is read |

### Latest message and one specific message

```bash
curl 'http://127.0.0.1:18765/api/mails/latest?email=user@example.com&token=TOKEN'
```

`mail` in the answer has three fields beyond those of a list entry:

| Field | Meaning |
| --- | --- |
| `text` | Plain-text body |
| `html` | HTML body, or `null` if there is none |
| `complete` | Whether the body is complete. Only the beginning of a very large message is cached; this is then `false` |

When the mailbox has no messages at all, `/api/mails/latest` still answers 200 with `mail` set to `null`. `/api/mail` answers 404 when the message is not found.

### Fetch first, then answer

The API reads what FreeMail has already fetched. With `refresh=1` it first runs an incremental fetch of that mailbox (new messages only), then answers, adding a `refresh` object:

| `refresh.status` | Meaning |
| --- | --- |
| `done` | The fetch finished; the answer is up to date |
| `recent` | This mailbox was fetched within the last 10 seconds, so it was not fetched again |
| `timeout` | The fetch was still running after 20 seconds. The answer holds what is cached; the fetch continues in the background, so ask again shortly |
| `busy` | Four API-triggered fetches were already running, so this one did not start |
| `failed` | The fetch failed; the reason is in `refresh.error`. The answer holds what is cached |

In every case the HTTP status is 200 and the mail data is returned as usual. A script waiting for a verification code can request the latest message with `refresh=1` every few seconds until the message it wants arrives.

### Hide My Email addresses

`email` may be an Apple Hide My Email address that is linked to a receiving account in FreeMail. The answer then contains only the mail **addressed to that alias**, and `account` is the real receiving account. An alias's token is computed from the alias itself; it cannot read mail in that account that was addressed elsewhere.

### Mailbox list

```bash
curl 'http://127.0.0.1:18765/api/accounts?token=ACCESS_KEY'
```

```json
{ "ok": true, "accounts": [{ "email": "user@example.com", "aliases": ["sample-alias9x@icloud.com"] }] }
```

## Errors

| Status | `error.code` | When |
| --- | --- | --- |
| 400 | `bad_request` | A parameter is missing or invalid |
| 401 | `unauthorized` | No token, or the wrong token. Does not reveal whether the mailbox exists |
| 403 | `forbidden` | The request was made from a web page; or, without authentication, it used a domain name or asked for the mailbox list |
| 404 | `not_found` | No such mailbox, message, or endpoint |
| 405 | `method_not_allowed` | A method other than GET |
| 500 | `internal` | Reading local data failed |

## Security notes

- The API speaks plain HTTP with no encryption. Across a network, others on that network may see the token and the mail. If you need access across networks, wrap it in an encrypted channel of your own, such as an SSH tunnel.
- A token written in the URL can end up in shell history and logs. Use the `Authorization: Bearer` header if that matters.
- The service sends no cross-origin response headers and refuses requests made from a web page (those that carry `Origin`, or whose `Sec-Fetch-Site` header names another site). A web page can neither read mail through it nor quietly trigger a fetch. Opening an API address directly in the browser's address bar still works.
- Each connection serves one request and lasts at most 60 seconds. At most 64 connections are open at once; any beyond that are dropped.
- The access key is stored in the database encrypted with the local master key.

## Example: wait for a new message

```python
import time, requests

BASE = "http://127.0.0.1:18765"
EMAIL = "user@example.com"
TOKEN = "this mailbox's token"

def latest():
    r = requests.get(f"{BASE}/api/mails/latest", params={"email": EMAIL, "refresh": 1}, headers={"Authorization": f"Bearer {TOKEN}"}, timeout=30)
    r.raise_for_status()
    return r.json()["mail"]

seen = (latest() or {}).get("id")
for _ in range(30):
    time.sleep(5)
    mail = latest()
    if mail and mail["id"] != seen:
        print(mail["subject"], mail["text"])
        break
```
