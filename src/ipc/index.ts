// 界面代码获取 api 的唯一入口。
// 在 Tauri 窗口里使用真实实现；在普通浏览器里（pnpm dev 预览）使用模拟实现。

import type { Api } from "./api";
import { mockApi } from "./mock";
import { tauriApi } from "./tauri";

export const isTauri = "__TAURI_INTERNALS__" in window;

export const api: Api = isTauri ? tauriApi : mockApi;

export type { Api, ApiEvents, Unlisten } from "./api";
export type * from "./types";
