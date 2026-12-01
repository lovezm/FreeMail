import { execFileSync } from "node:child_process";
import path from "node:path";
import process from "node:process";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

const host = process.env.TAURI_DEV_HOST;

// 桌面外壳、安装包、浏览器预览均取 Cargo 工作区的版本，不依赖 Git 标签或手写的前端常量。
const versionScript = path.resolve(import.meta.dirname, "scripts/package-release.mjs");
const appVersion = execFileSync(process.execPath, [versionScript, "version"], { encoding: "utf8" }).trim();

// https://vite.dev/config/
export default defineConfig(() => ({
  define: { __APP_VERSION__: JSON.stringify(appVersion) },
  plugins: [react(), tailwindcss()],
  resolve: {
    alias: { "@": path.resolve(import.meta.dirname, "./src") },
  },

  // 以下选项是为 Tauri 开发准备的，只在 `tauri dev` 和 `tauri build` 时起作用
  // 1. 不清屏，避免遮住 Rust 的报错
  clearScreen: false,
  // 2. Tauri 需要固定端口，端口被占用时直接失败
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host ? { protocol: "ws", host, port: 1421 } : undefined,
    watch: {
      // 3. 不监听 Rust 侧的目录
      ignored: ["**/src-tauri/**", "**/crates/**", "**/target/**"],
    },
  },
}));
