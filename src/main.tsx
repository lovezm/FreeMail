// 必须是第一个 import：要在其余模块执行之前开始记录全局错误、兜底拦住拖进窗口的文件
import "./lib/errorLog";
import React from "react";
import ReactDOM from "react-dom/client";
import { QueryClientProvider } from "@tanstack/react-query";
import App from "./App";
import { ErrorBoundary } from "./components/app/ErrorBoundary";
import { StartupErrorPage } from "./components/app/StartupErrorPage";
import { api } from "./ipc";
import { recordError } from "./lib/errorLog";
import { queryClient } from "./lib/queryClient";
import { followSystemTheme } from "./lib/theme";
import "./i18n";
import "./index.css";

// 首次渲染前就切好明暗主题，避免闪烁
followSystemTheme();

// 先问启动有没有失败（数据目录、数据库或钥匙串打不开）。失败时只显示说明页，不挂主界面：
// 主界面一挂上就会接连调用这时都用不了的命令。问的时候本身出错就当正常启动，照常挂主界面，不至于白屏
const failure = await api.startupFailure().catch((error: unknown) => {
  recordError("rejection", error);
  return null;
});

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    {/* 最外层兜底：哪一层都没接住的渲染错误在这里换成全窗口的出错提示，不至于整个窗口白屏 */}
    <ErrorBoundary area="root" variant="window">
      {failure ? (
        <StartupErrorPage failure={failure} />
      ) : (
        <QueryClientProvider client={queryClient}>
          <App />
        </QueryClientProvider>
      )}
    </ErrorBoundary>
  </React.StrictMode>,
);
