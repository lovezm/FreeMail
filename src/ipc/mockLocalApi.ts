// 本地 API 服务的模拟实现：浏览器预览里不监听端口，只模拟设置的保存和运行状态。
// 单独令牌用和后端相同的算法算，界面上显示的值可以直接和文档里的测试向量核对。

import type { Api } from "./api";
import type { AppError, LocalApiSettings, LocalApiState, LocalApiStatus } from "./types";

/** 模拟“端口被别的程序占用”的端口号 */
const BUSY_PORT = 18766;
const KEY_PATTERN = /^[A-Za-z0-9._~-]{16,128}$/;
// 和后端一样不收带前导零的写法
const IPV4 = /^(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)(\.(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)){3}$/;

/** 合法的 IPv6 地址返回规范写法，否则返回 null */
function ipv6(text: string): string | null {
  if (!text.includes(":") || !/^[0-9a-fA-F:.]+$/.test(text)) return null;
  try { return new URL(`http://[${text}]/`).hostname.slice(1, -1); } catch { return null; }
}

const invalid = (message: string): AppError => ({ code: "invalid", message });
const hex = (bytes: Uint8Array) => Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
const newKey = () => hex(crypto.getRandomValues(new Uint8Array(16)));

function validated(settings: LocalApiSettings): LocalApiSettings {
  let host = settings.host.trim();
  if (host.toLowerCase() === "localhost") host = "127.0.0.1";
  const bare = IPV4.test(host) ? host : ipv6(host.replace(/^\[|\]$/g, ""));
  if (bare === null) throw invalid("监听地址要填 IP 地址：0.0.0.0 表示所有网卡，127.0.0.1 表示仅本机");
  if (!Number.isInteger(settings.port) || settings.port < 1 || settings.port > 65535) throw invalid("端口要在 1 到 65535 之间");
  const key = settings.key.trim();
  if (!KEY_PATTERN.test(key)) throw invalid("访问密钥要 16 到 128 位，只能用字母、数字和 - . _ ~");
  // 和后端一样：领取和标记只认访问密钥本身，不验证时开关一并关掉
  return { ...settings, host: bare, key, allowClaim: settings.auth === "none" ? false : !!settings.allowClaim };
}

function statusOf(settings: LocalApiSettings): LocalApiStatus {
  if (!settings.enabled) return { running: false, address: null, error: null };
  if (settings.port === BUSY_PORT) return { running: false, address: null, error: `端口 ${BUSY_PORT} 已被别的程序占用，请换一个端口` };
  return { running: true, address: `${settings.host.includes(":") ? `[${settings.host}]` : settings.host}:${settings.port}`, error: null };
}

/** 另外给出 enabled()：设置里是不是开着。模拟的备份生成时记下它（真实的备份里带着这份设置） */
export function createMockLocalApi(): Pick<Api, "localApiState" | "localApiSave" | "localApiNewKey" | "localApiToken"> & { enabled(): boolean } {
  let settings: LocalApiSettings = { enabled: false, host: "0.0.0.0", port: 18765, auth: "token", key: newKey(), allowClaim: false };
  const state = (): LocalApiState => ({ settings: { ...settings }, status: statusOf(settings) });
  // 地址里带 ?localApiFail=1 时，开头两次读取设置失败（侧栏按钮一次、打开窗口一次），用来看窗口的出错和重试
  let failures = new URLSearchParams(location.search).get("localApiFail") === "1" ? 2 : 0;
  return {
    enabled: () => settings.enabled,
    async localApiState() {
      if (failures > 0) { failures -= 1; throw { code: "db", message: "模拟：读取本地 API 设置失败" } satisfies AppError; }
      return state();
    },
    localApiSave: async (next) => { settings = validated(next); return state(); },
    localApiNewKey: async () => newKey(),
    async localApiToken(key, email) {
      const encode = (text: string) => new TextEncoder().encode(text);
      const secret = await crypto.subtle.importKey("raw", encode(key), { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
      return hex(new Uint8Array(await crypto.subtle.sign("HMAC", secret, encode(email.trim().toLowerCase()))));
    },
  };
}
