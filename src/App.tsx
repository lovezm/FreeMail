import { lazy, Suspense } from "react";
import { useTranslation } from "react-i18next";
import { AppShell } from "@/components/app/AppShell";
import { ErrorBoundary } from "@/components/app/ErrorBoundary";
import { Toaster } from "@/components/ui/sonner";
import { TooltipProvider } from "@/components/ui/tooltip";
import { GroupNameDialog, RemoveGroupDialog } from "@/features/accounts/GroupDialogs";
import { TokenRefreshDialog } from "@/features/accounts/TokenRefreshDialog";
import { AccountExportDialog } from "@/features/accounts/AccountExportDialog";
import { AccountEditDialog } from "@/features/accounts/AccountEditDialog";
import { useUi } from "@/stores/ui";
import { AccountNoteDialog } from "@/features/accounts/AccountNoteDialog";
import { RemoveAccountsDialog } from "@/features/accounts/RemoveAccountsDialog";
import { AddAccountDialog } from "@/features/add-account/AddAccountDialog";
import { closeAddAccount } from "@/features/add-account/closeAddAccount";
import { ImportFileDrop } from "@/features/add-account/ImportFileDrop";
import { ProxyPoolDialog } from "@/features/proxy/ProxyPoolDialog";
import { ProxyRouteDialog } from "@/features/proxy/ProxyRouteDialog";
import { useApiEvents } from "@/hooks/useApiEvents";
import { CommandPalette } from "@/features/commands/CommandPalette";
import { ShortcutHelpDialog } from "@/features/commands/ShortcutHelpDialog";

/** 取码表单独分块：打开时才加载 */
const CodeTableDialog = lazy(() => import("@/features/mail/CodeTableDialog").then((m) => ({ default: m.CodeTableDialog })));

/**
 * 对话框那一层的清理：只关这一层自己画的对话框，账号栏、邮件列表里开着的窗口不动。
 * 添加账号窗口开着时走它自己的收尾，把出错的登录状态和导入结果一起清掉，免得再打开马上又出同一个错
 */
const closeDialogs = () => {
  if (useUi.getState().addDialog.open) closeAddAccount();
  useUi.getState().closeLayerWindows("dialogs");
};

export default function App() {
  const { t } = useTranslation();
  useApiEvents();
  const accountAction = useUi(s => s.accountAction);
  const closeAction = useUi(s => s.closeAccountAction);
  const editId = useUi(s => s.editingAccountId);
  const editFocus = useUi(s => s.editingFocus);
  const closeEditor = useUi(s => s.closeAccountEditor);
  const codeTable = useUi(s => s.codeTable);

  return (
    <TooltipProvider delayDuration={500} skipDelayDuration={150}>
      <AppShell />
      {/* 文件拖进窗口就能导入账号；也负责拦下拖放的默认行为，所以启动时就挂上 */}
      <ImportFileDrop />
      {/* 对话框整组包一层，出错时浮出一张卡片。拖放和提示条放在这一层外面，这一层出错时照常工作；
          拖放还负责拦下默认行为。注意 key={editId} 这类表达式是 App 自己渲染时求值的，出错归最外层管 */}
      <ErrorBoundary area="dialogs" variant="floating" cleanup={closeDialogs}>
        <AddAccountDialog />
        <RemoveAccountsDialog />
        <AccountNoteDialog />
        {editId !== null && <AccountEditDialog key={editId} accountId={editId} focus={editFocus} onClose={closeEditor} />}
        {accountAction?.kind === "export" && <AccountExportDialog targets={accountAction.targets} onClose={closeAction} />}
        {accountAction?.kind === "refresh" && <TokenRefreshDialog targets={accountAction.targets} onClose={closeAction} />}
        <GroupNameDialog />
        <RemoveGroupDialog />
        <ProxyRouteDialog />
        <ProxyPoolDialog />
        <CommandPalette />
        <ShortcutHelpDialog />
        {codeTable && <Suspense fallback={null}>
          <CodeTableDialog scope={codeTable.scope} onClose={() => useUi.getState().closeCodeTable()} />
        </Suspense>}
      </ErrorBoundary>
      <Toaster position="bottom-right" containerAriaLabel={t("shell.notifications")} />
    </TooltipProvider>
  );
}
