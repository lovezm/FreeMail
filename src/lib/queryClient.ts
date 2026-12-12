// 整个界面共用的查询缓存。组件里照常用 useQueryClient；界面仓库这类拿不到钩子的地方直接引用它读缓存。
import { QueryClient } from "@tanstack/react-query";

export const queryClient = new QueryClient({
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
