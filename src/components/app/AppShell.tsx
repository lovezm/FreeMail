import { useTranslation } from "react-i18next";
import { AccountSidebar } from "@/features/accounts/AccountSidebar";
import { MessageListPane } from "@/features/mail/MessageListPane";
import { isTauri } from "@/ipc";
import { ReadingPane } from "@/features/mail/ReadingPane";
import { useVisibleMail } from "@/features/mail/useMailbox";
import { LIST_WIDTH, SIDEBAR_WIDTH, useUi } from "@/stores/ui";
import { ErrorBoundary } from "./ErrorBoundary";
import { ResizeHandle } from "./ResizeHandle";

/** 阅读窗格至少保留的宽度；拖动左边两栏时不会把它挤得比这更窄。 */
const READING_MIN_WIDTH = 300;

/** 侧栏、列表两栏各自只清自己画的窗口（侧栏：服务器管理、本地 API、转发规则、别名簿、备份与恢复、按清单选中；列表：收发设置） */
const closeSidebarWindows = () => useUi.getState().closeLayerWindows("sidebar");
const closeListWindows = () => useUi.getState().closeLayerWindows("list");

/**
 * 阅读窗格的错误边界。只有它订阅正在看的邮件：换一封、换范围或文件夹时自动复位。
 * AppShell 自己不订阅，按 J、K 时侧栏和列表不跟着整栏重渲染。
 * 阅读窗格没有放在界面仓库里的对话框，写信窗口是它自己的状态，复位时自然清掉，所以不传 cleanup。
 */
function ReaderBoundary() {
  const { key } = useVisibleMail();
  return <ErrorBoundary area="reader" variant="pane" resetKey={key}><ReadingPane /></ErrorBoundary>;
}

/** 三栏外壳：账号侧栏 | 邮件列表 | 阅读窗格。前两栏的宽度可拖动，并记在本机。 */
export function AppShell() {
  const { t } = useTranslation();
  const sidebarWidth = useUi((state) => state.sidebarWidth);
  const listWidth = useUi((state) => state.listWidth);
  const setSidebarWidth = useUi((state) => state.setSidebarWidth);
  const setListWidth = useUi((state) => state.setListWidth);

  return (
    <div className="flex h-full flex-col overflow-hidden bg-background text-foreground">
      {/* 在普通浏览器里运行时用的是模拟数据，必须让人一眼看出来，免得当成真实程序去操作 */}
      {!isTauri && (
        <div
          role="status"
          className="shrink-0 border-b border-amber-500/40 bg-amber-500/15 px-4 py-1.5 text-center text-xs font-medium text-amber-900 dark:text-amber-200"
        >
          {t("shell.previewBanner")}
        </div>
      )}
      <div className="flex min-h-0 flex-1 overflow-hidden">
      {/* data-shortcut-area 标出焦点在哪一栏，快捷键据此决定生不生效 */}
      <aside
        data-shortcut-area="sidebar"
        className="relative flex min-w-[220px] shrink flex-col border-r border-sidebar-border bg-sidebar text-sidebar-foreground"
        style={{ flexBasis: sidebarWidth, flexGrow: 0 }}
      >
        {/* 错误边界只包这一栏本身，拖动宽度的把手留在外面，出错时照样能调宽度 */}
        <ErrorBoundary area="sidebar" variant="pane" cleanup={closeSidebarWindows}><AccountSidebar /></ErrorBoundary>
        <ResizeHandle
          label={t("shell.resizeSidebar")}
          width={sidebarWidth}
          onResize={(width) =>
            setSidebarWidth(Math.min(width, window.innerWidth - listWidth - READING_MIN_WIDTH))
          }
          onReset={() => setSidebarWidth(SIDEBAR_WIDTH.initial)}
        />
      </aside>

      <section
        data-shortcut-area="list"
        className="relative flex min-w-[260px] shrink flex-col border-r bg-pane"
        style={{ flexBasis: listWidth, flexGrow: 0 }}
      >
        <ErrorBoundary area="list" variant="pane" cleanup={closeListWindows}><MessageListPane /></ErrorBoundary>
        <ResizeHandle
          label={t("shell.resizeList")}
          width={listWidth}
          onResize={(width) =>
            setListWidth(Math.min(width, window.innerWidth - sidebarWidth - READING_MIN_WIDTH))
          }
          onReset={() => setListWidth(LIST_WIDTH.initial)}
        />
      </section>

      <main data-shortcut-area="reader" className="flex min-w-[280px] flex-1 flex-col">
        <ReaderBoundary />
      </main>
      </div>
    </div>
  );
}
