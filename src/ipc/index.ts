// 界面代码获取 api 的唯一入口。
// 在 Tauri 窗口里使用真实实现；在普通浏览器里（pnpm dev 预览）使用模拟实现。

import type { Api } from "./api";
import { tauriApi } from "./tauri";

export const isTauri = "__TAURI_INTERNALS__" in window;

// 模拟实现和它的假数据只在非 Tauri 环境才按需加载，
// 正式的桌面程序不会下载也不会执行这部分代码。
export const api: Api = isTauri ? tauriApi : (await import("./mock")).mockApi;

export type { Api, ApiEvents, Unlisten } from "./api";
export type * from "./types";
