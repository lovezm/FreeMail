**简体中文** | [English](local-api.en.md)

# 本地 API 服务

开启后，本机或同一网络里的脚本可以用一个 GET 请求读取 FreeMail 已经收下来的邮件：只要传入邮箱地址。适合自动化脚本取验证码、把邮件接进自己的工具。[返回使用说明](../README.md)

- 只读：接口不能发信、删信，也不会改动已读状态。
- 默认关闭。默认监听 `0.0.0.0:18765`，默认要求令牌。
- 程序开着才有服务。关闭 FreeMail 窗口后程序退出，接口随之停止。

## 开启

1. 点「添加账号」旁边的插头按钮，打开「本地 API 服务」。
2. 打开「开启本地 API 服务」，按需要改监听地址和端口，点「保存并应用」。
3. 状态显示「正在运行」后，用下面的地址测试。服务开着时插头按钮上有一个绿点；开启了却没能监听（例如端口被占用）时是红点，鼠标停在按钮上能看到原因。

```bash
curl http://127.0.0.1:18765/api/health
```

监听地址填 `0.0.0.0` 表示这台电脑的所有网卡，同一网络里的其他设备可以用这台电脑的局域网 IP 访问；填 `127.0.0.1` 表示只有本机能访问。端口被别的程序占用时，状态里会写明原因，换一个端口再保存即可。

在账号上点右键选「复制本地 API 地址」，可以直接得到读取这个邮箱最新一封邮件的完整地址（已带上它的单独令牌）。复制出来的地址用的是 `127.0.0.1`；在别的设备上调用时，换成这台电脑的局域网 IP。

## 验证方式

设置里只有一把**访问密钥**，第一次打开时自动生成，可以改成自己的（16 到 128 位，只能用字母、数字和 `-` `.` `_` `~`）。由它得到两种令牌：

| 令牌 | 能读什么 | 怎么得到 |
| --- | --- | --- |
| 访问密钥本身 | 所有邮箱，以及邮箱清单 | 设置里直接复制 |
| 邮箱的单独令牌 | 只有这一个邮箱 | 用访问密钥和邮箱地址算出来，算法见下 |

令牌放在查询参数 `token` 里，或者放在请求头 `Authorization: Bearer 令牌` 里。两处都写时以请求头为准。

把访问密钥留在自己手里，给每个脚本只发它要用的那个邮箱的单独令牌：脚本泄露了，别的邮箱不受影响。这一点要求访问密钥本身猜不出来：自己设密钥时不要用好记的值，否则拿到单独令牌的人可以反过来把访问密钥试出来；用「重新生成」得到的随机密钥没有这个问题。重新生成访问密钥后，旧密钥和所有旧的单独令牌立即失效。

### 邮箱单独令牌的算法

```text
令牌 = 十六进制小写( HMAC-SHA256( 密钥 = 访问密钥, 内容 = 邮箱地址 ) )
```

邮箱地址先去掉首尾空白并转成小写；密钥和内容都按 UTF-8 编码。结果是 64 个十六进制字符。

测试向量，用来核对自己的实现：

| 项 | 值 |
| --- | --- |
| 访问密钥 | `freemail-demo-key-0001` |
| 邮箱 | `user@example.com` |
| 令牌 | `50ec42c13395631629cc7c77663f557144ff08aef600b7c818907c1cfe9ad9eb` |

各种环境里的一行写法：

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

设置窗口里也有一个计算器：选一个邮箱，直接显示它的令牌和接口地址。

### 不验证

验证方式可以改成「不验证」，此时不用带令牌：

```bash
curl 'http://127.0.0.1:18765/api/mails/latest?email=user@example.com'
```

**不验证时，能连上这个端口的任何人都能读取所有邮箱的邮件。** 监听 `0.0.0.0` 时，同一网络里的任何设备都可以。只在可信的网络里这样用，或者把监听地址改成 `127.0.0.1`。这个模式下另有两条限制：

- 只能用 IP 地址或 `localhost` 访问，用域名访问会被拒绝（防止恶意网页把自己的域名解析到你的电脑来读邮件）。
- 不提供邮箱清单接口。

## 接口

所有接口都是 GET，应答是 UTF-8 的 JSON。成功时 `ok` 为 `true`；失败时 `ok` 为 `false`，并带 `error.code` 和 `error.message`。

| 地址 | 作用 |
| --- | --- |
| `/api/health` | 服务是否在运行。不需要令牌。 |
| `/api/mails?email=` | 邮件列表，不含正文 |
| `/api/mails/latest?email=` | 最新一封，含正文 |
| `/api/mail?email=&id=` | 指定的一封，含正文 |
| `/api/accounts` | 邮箱清单。只认访问密钥本身 |

### 参数

| 参数 | 用在 | 说明 |
| --- | --- | --- |
| `email` | 三个邮件接口，必填 | 邮箱地址，或已关联的隐藏地址。不分大小写。地址里的加号写成 `+` 或 `%2B` 都可以。 |
| `token` | 验证令牌时必填 | 访问密钥或这个邮箱的单独令牌 |
| `folder` | 列表、最新一封 | `all`（默认，收件箱加垃圾箱）、`inbox`、`junk`、`sent` |
| `limit` | 列表 | 每页多少封，1 到 100，默认 20 |
| `offset` | 列表 | 跳过前面多少封，默认 0 |
| `refresh` | 列表、最新一封 | `1` 表示先向邮箱服务器收取一次新邮件再返回，见下 |
| `id` | 指定的一封，必填 | 邮件编号，取自列表里的 `id` |

邮件按时间从新到旧排列。

### 邮件列表

```bash
curl 'http://127.0.0.1:18765/api/mails?email=user@example.com&limit=2&token=令牌'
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
      "subject": "你的验证码",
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

| 字段 | 说明 |
| --- | --- |
| `id` | 这封邮件在本机的编号，用于 `/api/mail`。重新全量收取后编号可能变化。 |
| `account` | 实际收到这封邮件的账号 |
| `folder` | `inbox`、`junk` 或 `sent` |
| `from`、`fromAddress` | 发件人的完整写法，和其中的地址 |
| `to`、`cc` | 收件人和抄送。升级前收下来、还没补齐收件人的旧邮件这两项是 `null` |
| `date`、`timestamp` | 邮件时间：UTC 的 ISO 8601 写法，和毫秒时间戳。邮件没有可用的时间时 `date` 是 `null` |
| `seen` | 是否已读 |

### 最新一封与指定的一封

```bash
curl 'http://127.0.0.1:18765/api/mails/latest?email=user@example.com&token=令牌'
```

应答里的 `mail` 在列表字段之外多三项：

| 字段 | 说明 |
| --- | --- |
| `text` | 纯文本正文 |
| `html` | HTML 正文，没有时是 `null` |
| `complete` | 正文是否完整。很大的邮件只缓存开头一部分，此时为 `false` |

邮箱里一封邮件都没有时，`/api/mails/latest` 仍然返回 200，`mail` 是 `null`。`/api/mail` 找不到这封邮件时返回 404。

### 先收取再返回

接口读的是 FreeMail 本机已经收下来的邮件。加上 `refresh=1`，会先对这个邮箱做一次增量收取（只下载新邮件），再返回结果，应答里多一项 `refresh`：

| `refresh.status` | 含义 |
| --- | --- |
| `done` | 收取完成，返回的是最新结果 |
| `recent` | 这个邮箱 10 秒内刚收取过，没有重复收取 |
| `timeout` | 等了 20 秒还没收完，先返回本机已有的邮件；收取在后台继续，稍后再请求即可 |
| `busy` | 同时进行的收取已经有 4 个，这次没有收取 |
| `failed` | 收取失败，原因在 `refresh.error` 里；返回的是本机已有的邮件 |

无论哪一种，HTTP 状态码都是 200，邮件数据照常返回。等验证码的脚本可以每隔几秒带着 `refresh=1` 请求一次最新一封，直到拿到想要的邮件。

### 隐藏地址

`email` 可以填已经在 FreeMail 里关联了收件账号的 Apple 隐藏邮件地址。这时只返回**寄给这个隐藏地址**的邮件，`account` 是实际的收件账号；隐藏地址的单独令牌用隐藏地址本身来算，它读不了这个账号里寄给别的地址的邮件。

### 邮箱清单

```bash
curl 'http://127.0.0.1:18765/api/accounts?token=访问密钥'
```

```json
{ "ok": true, "accounts": [{ "email": "user@example.com", "aliases": ["sample-alias9x@icloud.com"] }] }
```

## 错误

| 状态码 | `error.code` | 什么时候 |
| --- | --- | --- |
| 400 | `bad_request` | 参数缺失或不合法 |
| 401 | `unauthorized` | 没带令牌，或令牌不对。不会透露邮箱是否存在 |
| 403 | `forbidden` | 从网页里发起的请求；不验证时用域名访问，或请求邮箱清单 |
| 404 | `not_found` | 没有这个邮箱、这封邮件或这个接口 |
| 405 | `method_not_allowed` | 用了 GET 以外的方法 |
| 500 | `internal` | 读取本机数据时出错 |

## 安全说明

- 接口走明文 HTTP，没有加密。跨网络访问时，令牌和邮件内容可能被同一网络里的其他人看到；需要跨网络用时请自己套一层加密通道（例如 SSH 隧道）。
- 令牌写在地址里时，可能留在命令行历史和日志中。介意的话改用请求头 `Authorization: Bearer`。
- 服务不发送任何允许跨域的响应头，并且拒绝从网页里发起的请求（带 `Origin`，或 `Sec-Fetch-Site` 注明来自别的站点）：浏览器里的网页既不能通过它读邮件，也不能悄悄触发收取。直接在浏览器地址栏里打开接口地址不受影响。
- 每个连接只处理一个请求，最多保持 60 秒；同时最多 64 个连接，超出的直接断开。
- 访问密钥用本机主密钥加密后保存在数据库里。

## 例子：等一封新邮件

```python
import time, requests

BASE = "http://127.0.0.1:18765"
EMAIL = "user@example.com"
TOKEN = "这个邮箱的单独令牌"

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
