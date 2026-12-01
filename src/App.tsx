import { useTranslation } from "react-i18next";
import { AppShell } from "@/components/app/AppShell";
import { Toaster } from "@/components/ui/sonner";
import { TooltipProvider } from "@/components/ui/tooltip";
import { GroupNameDialog, RemoveGroupDialog } from "@/features/accounts/GroupDialogs";
import { AccountNoteDialog } from "@/features/accounts/AccountNoteDialog";
import { RemoveAccountsDialog } from "@/features/accounts/RemoveAccountsDialog";
import { AddAccountDialog } from "@/features/add-account/AddAccountDialog";
import { useApiEvents } from "@/hooks/useApiEvents";

export default function App() {
  const { t } = useTranslation();
  useApiEvents();

  return (
    <TooltipProvider delayDuration={500} skipDelayDuration={150}>
      <AppShell />
      <AddAccountDialog />
      <RemoveAccountsDialog />
      <AccountNoteDialog />
      <GroupNameDialog />
      <RemoveGroupDialog />
      <Toaster position="bottom-right" containerAriaLabel={t("shell.notifications")} />
    </TooltipProvider>
  );
}
