// 必须是第一个 import：要在其余模块执行之前开始记录全局错误、兜底拦住拖进窗口的文件
import "./lib/errorLog";
import React from "react";
import ReactDOM from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import App from "./App";
import { ErrorBoundary } from "./components/app/ErrorBoundary";
import { followSystemTheme } from "./lib/theme";
import "./i18n";
import "./index.css";

// 首次渲染前就切好明暗主题，避免闪烁
followSystemTheme();

const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      // 数据全在本地，由后端事件驱动刷新，不需要按时间或窗口聚焦自动重拉；
      // 也不依赖网络是否在线（默认设置在离线时会暂停请求）
      networkMode: "always",
      staleTime: Infinity,
      gcTime: Infinity,
      retry: false,
      refetchOnWindowFocus: false,
      refetchOnReconnect: false,
    },
  },
});

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    {/* 最外层兜底：哪一层都没接住的渲染错误在这里换成全窗口的出错提示，不至于整个窗口白屏 */}
    <ErrorBoundary area="root" variant="window">
      <QueryClientProvider client={queryClient}>
        <App />
      </QueryClientProvider>
    </ErrorBoundary>
  </React.StrictMode>,
);
