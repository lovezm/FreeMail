import React from "react";
import ReactDOM from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import App from "./App";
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
    <QueryClientProvider client={queryClient}>
      <App />
    </QueryClientProvider>
  </React.StrictMode>,
);
