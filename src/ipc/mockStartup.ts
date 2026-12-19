// 启动失败的模拟实现：浏览器预览里按地址栏参数给出各类启动失败的样例，方便验收说明页。
//
//   ?startupFail=keyring|keyfile|keymissing|keyfilemissing|keymismatch|newer|busy|corrupt|storage|other|copy|upgrade
//     返回对应类别的样例（keymissing 钥匙串里没有主密钥、keyfilemissing master.key 不在、keymismatch 主密钥和库对不上）
//   ?startupFail=nodir|newer-empty|upgrade-busy  后端真会给出、上面没覆盖到的情况：拿不到数据目录；
//     库比程序新但数据目录里没有能退回的副本；升级没成功、里层是库被占着（按被占着说，同时带着刚留的副本）
//   ?startupFail=throw   问启动情况的接口本身报错（验证界面照常挂上主界面，不白屏）
//   不带这个参数或者值不认识时返回 null，照常进入主界面
//   ?startupOs=macos|windows|linux  说明页按哪个系统写；不给时按浏览器的 userAgent 判断
//
// 样例按结构版本 21 写：newer 是第 22 版的库，copy、upgrade 是第 20 版的库。原始说明里的数据目录外壳已换成「[数据目录]」。
// other 的原始说明里故意混进外壳漏换的用户目录、虚构的邮箱和 40 位虚构令牌，验证界面兜底打码。
// 重试、显示数据目录、退出在预览里一律报错，说明不会真的去做。

import type { Api } from "./api";
import type { AppError, StartupFailure, UpgradeCopy } from "./types";

type StartupApi = Pick<Api, "startupFailure" | "startupRestart" | "startupRevealDataDir" | "startupQuit">;

const SUPPORTED = 21;
/** 虚构的 40 位令牌 */
const FAKE_TOKEN = "Zx9kQ2mV7pL4tR8wB1nC6dF3gH5jK0sA2eY7uI9o";

const DATA_DIRS: Record<string, string> = {
  macos: "~/Library/Application Support/com.freemail.desktop",
  windows: "~\\AppData\\Roaming\\com.freemail.desktop",
  linux: "~/.local/share/com.freemail.desktop",
};

function currentOs(params: URLSearchParams): string {
  const asked = params.get("startupOs");
  if (asked && asked in DATA_DIRS) return asked;
  const agent = navigator.userAgent;
  if (/Mac OS X|Macintosh/.test(agent)) return "macos";
  if (/Windows/.test(agent)) return "windows";
  return "linux";
}

const COPIES: UpgradeCopy[] = [
  { name: "pre-upgrade-v21-20261210-091500", version: 21, createdAt: "2026-12-10 09:15:00", sameVersion: true },
  { name: "pre-upgrade-v20-20261120-203000", version: 20, createdAt: "2026-11-20 20:30:00", sameVersion: false },
];

type Sample = Pick<StartupFailure, "kind" | "code" | "detail"> & Partial<StartupFailure>;

/** 和 crates/core/src/error.rs 里 KeyMissing 的说明一字不差 */
const KEY_MISSING_DETAIL = "找不到本机主密钥，而数据库里已有用它加密的数据；为免这些数据再也解不开，程序没有生成新密钥";

const SAMPLES: Record<string, Sample> = {
  keyring: { kind: "keyring", code: "keyring", detail: "系统密钥存储不可用：Platform secure storage failure: User canceled the operation." },
  keyfile: { kind: "key_file", code: "keyring", detail: "系统密钥存储不可用：主密钥长度应为 32 字节，实际为 0 字节" },
  keymissing: { kind: "key_missing", code: "key_missing", detail: KEY_MISSING_DETAIL },
  keyfilemissing: { kind: "key_file_missing", code: "key_missing", detail: KEY_MISSING_DETAIL },
  keymismatch: { kind: "key_mismatch", code: "key_mismatch", detail: "本机主密钥和这份数据库对不上，库里加密的数据一条也解不开" },
  newer: {
    kind: "schema_newer", code: "schema_newer", foundVersion: 22, copies: COPIES,
    detail: "数据库由更新版本的 FreeMail 创建（结构版本 22），当前程序只认识到版本 21",
  },
  "newer-empty": {
    kind: "schema_newer", code: "schema_newer", foundVersion: 24, copies: [],
    detail: "数据库由更新版本的 FreeMail 创建（结构版本 24），当前程序只认识到版本 21",
  },
  nodir: { kind: "other", code: "data_dir", dataDir: null, detail: "unknown path" },
  busy: { kind: "db_busy", code: "db", detail: "数据库错误：database is locked" },
  corrupt: { kind: "db_corrupt", code: "db", detail: "数据库错误：file is not a database" },
  storage: { kind: "storage", code: "db", detail: "数据库错误：unable to open database file: [数据目录]/freemail.db" },
  other: {
    kind: "other", code: "network",
    detail: "网络错误：读取 /Users/someone/Library/Application Support/com.freemail.desktop/proxy.txt 和 C:\\Users\\someone\\AppData\\x.txt 时"
      + " 带出了 someone@example.com 和令牌 " + FAKE_TOKEN,
  },
  copy: {
    kind: "upgrade_copy", code: "upgrade_copy", foundVersion: 20,
    detail: "升级数据库前没能留下副本，所以没有升级，数据仍是第 20 版：读写文件失败：No space left on device (os error 28)",
  },
  upgrade: {
    kind: "upgrade_failed", code: "upgrade_failed", foundVersion: 20, keptCopy: "pre-upgrade-v20-20261213-101500",
    detail: "数据库从第 20 版升级到第 21 版没有成功，已整体撤回，数据仍是第 20 版；升级前的副本在数据目录的 "
      + "pre-upgrade-v20-20261213-101500 文件夹：数据库错误：no such table: no_such_table",
  },
  "upgrade-busy": {
    kind: "db_busy", code: "upgrade_failed", foundVersion: 20, keptCopy: "pre-upgrade-v20-20261213-101500",
    detail: "数据库从第 20 版升级到第 21 版没有成功，已整体撤回，数据仍是第 20 版；升级前的副本在数据目录的 "
      + "pre-upgrade-v20-20261213-101500 文件夹：数据库错误：database is locked",
  },
};

function preview(action: string): AppError {
  return { code: "preview", message: "浏览器预览：不会真的" + action };
}

export function createMockStartup(): StartupApi {
  const params = new URLSearchParams(window.location.search);
  const which = params.get("startupFail");
  return {
    async startupFailure() {
      if (which === "throw") throw { code: "preview", message: "浏览器预览：模拟问启动情况时出错" } satisfies AppError;
      const sample = which !== null && Object.prototype.hasOwnProperty.call(SAMPLES, which) ? SAMPLES[which] : null;
      if (!sample) return null;
      const os = currentOs(params);
      return {
        dataDir: DATA_DIRS[os],
        foundVersion: null,
        supportedVersion: SUPPORTED,
        keptCopy: null,
        copies: [],
        appVersion: __APP_VERSION__,
        os,
        arch: "aarch64",
        ...sample,
      };
    },
    async startupRestart() { throw preview("重新启动程序"); },
    async startupRevealDataDir() { throw preview("打开数据目录"); },
    async startupQuit() { throw preview("退出程序"); },
  };
}
