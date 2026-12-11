import { useTranslation } from "react-i18next";
import { AppShell } from "@/components/app/AppShell";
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
import { ImportFileDrop } from "@/features/add-account/ImportFileDrop";
import { ProxyPoolDialog } from "@/features/proxy/ProxyPoolDialog";
import { ProxyRouteDialog } from "@/features/proxy/ProxyRouteDialog";
import { useApiEvents } from "@/hooks/useApiEvents";
import { CommandPalette } from "@/features/commands/CommandPalette";
import { ShortcutHelpDialog } from "@/features/commands/ShortcutHelpDialog";

export default function App() {
  const { t } = useTranslation();
  useApiEvents();
  const accountAction = useUi(s => s.accountAction);
  const closeAction = useUi(s => s.closeAccountAction);
  const editId = useUi(s => s.editingAccountId);
  const editFocus = useUi(s => s.editingFocus);
  const closeEditor = useUi(s => s.closeAccountEditor);

  return (
    <TooltipProvider delayDuration={500} skipDelayDuration={150}>
      <AppShell />
      {/* 文件拖进窗口就能导入账号；也负责拦下拖放的默认行为，所以启动时就挂上 */}
      <ImportFileDrop />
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
      <Toaster position="bottom-right" containerAriaLabel={t("shell.notifications")} />
    </TooltipProvider>
  );
}
