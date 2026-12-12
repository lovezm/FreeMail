import { lazy, Suspense, useRef, type ComponentType } from "react";
import { Files, KeyRound, Server, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { useReturnFocus } from "@/hooks/useReturnFocus";
import { cn } from "@/lib/utils";
import { useUi, type AddAccountTab } from "@/stores/ui";
import { closeAddAccount } from "./closeAddAccount";
import { ImapTab } from "./ImapTab";
import { MsLoginTab } from "./MsLoginTab";

// 批量导入页连同预检表、格式说明单独成块，打开对话框时才加载
const ImportTab = lazy(() => import("./ImportTab").then((m) => ({ default: m.ImportTab })));

const TABS: { value: AddAccountTab; icon: ComponentType<{ className?: string }> }[] = [
  { value: "imap", icon: Server },
  { value: "microsoft", icon: KeyRound },
  { value: "import", icon: Files },
];

/**
 * “添加账号”对话框：邮箱密码 / 微软登录 / 批量导入 三个标签页。
 * 关闭对话框不会中断后台任务（登录、通道探测都在后端进行），
 * 结果会改用提示条和侧栏底部的任务条告知。
 */
export function AddAccountDialog() {
  const { t } = useTranslation();
  const open = useUi((state) => state.addDialog.open);
  const tab = useUi((state) => state.addDialog.tab);
  const setTab = useUi((state) => state.setAddDialogTab);
  // 这个对话框没有触发按钮，关掉以后自己把焦点还给打开前的位置；那里已经不在了，回到侧栏顶部的「添加账号」
  const returnFocus = useReturnFocus(open, () => document.querySelector<HTMLElement>("[data-add-account-entry]")?.focus());
  // 导入页点了「在侧栏选中失败的」才关的：焦点交给侧栏的账号列表，不还给打开前的位置
  const toSidebar = useRef(false);
  const closeToSidebar = () => {
    toSidebar.current = true;
    closeAddAccount();
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!next) closeAddAccount();
      }}
    >
      <DialogContent
        showCloseButton={false}
        onCloseAutoFocus={(event) => {
          if (!toSidebar.current) {
            returnFocus(event);
            return;
          }
          toSidebar.current = false;
          // 清掉筛选时侧栏列表会重新挂载，等下一帧再找
          event.preventDefault();
          requestAnimationFrame(() => {
            document.querySelector<HTMLElement>("[data-shortcut-area=sidebar] [role=listbox]")?.focus({ preventScroll: true });
          });
        }}
        // 自己处理 Esc 的区域（比如就地新建分组的表单）按 Esc 时不关闭对话框
        onEscapeKeyDown={(event) => {
          if (event.target instanceof Element && event.target.closest("[data-own-escape]")) event.preventDefault();
        }}
        className={cn(
          "flex w-[calc(100vw-3rem)] flex-col gap-0 overflow-hidden p-0 shadow-2xl transition-[max-width,height] duration-200",
          // 批量导入要放预检表，对话框放大一些
          tab === "import"
            ? "h-[min(680px,calc(100vh-3rem))] max-w-[920px] sm:max-w-[920px]"
            : "h-[min(600px,calc(100vh-3rem))] max-w-[748px] sm:max-w-[748px]",
        )}
      >
        <div className="airmail-stripe h-[3px] shrink-0" aria-hidden="true" />

        <div className="flex shrink-0 items-start gap-3 px-5 pt-4">
          <div className="min-w-0 flex-1">
            <DialogTitle className="text-[15px] leading-tight font-semibold">{t("add.title")}</DialogTitle>
            <DialogDescription className="mt-1.5 text-[12.5px]">{t("add.description")}</DialogDescription>
          </div>
          <DialogClose asChild>
            <Button variant="ghost" size="icon-sm" className="-mt-1 -mr-2" aria-label={t("common.close")}>
              <X />
            </Button>
          </DialogClose>
        </div>

        <Tabs
          value={tab}
          onValueChange={(value) => setTab(value as AddAccountTab)}
          className="mt-2.5 min-h-0 flex-1 gap-0"
        >
          <TabsList
            variant="line"
            className="h-9! w-full shrink-0 justify-start gap-4 rounded-none border-b px-4 py-0"
          >
            {TABS.map(({ value, icon: Icon }) => (
              <TabsTrigger
                key={value}
                value={value}
                className="h-full flex-none gap-1.5 rounded-md border-0 px-1 text-[13px] after:bottom-[-1px]! focus-visible:ring-2 focus-visible:outline-none data-active:after:bg-primary [&_svg]:size-3.5!"
              >
                <Icon />
                {t(`add.tabs.${value}`)}
              </TabsTrigger>
            ))}
          </TabsList>

          <TabsContent value="microsoft" className="flex min-h-0 flex-col">
            <MsLoginTab onDone={closeAddAccount} />
          </TabsContent>
          {/* 这两页保持挂载，切换标签时不丢已经填写的内容 */}
          <TabsContent value="import" forceMount className="flex min-h-0 flex-col data-[state=inactive]:hidden">
            <Suspense fallback={null}>
              <ImportTab onDone={closeAddAccount} onDoneToSidebar={closeToSidebar} />
            </Suspense>
          </TabsContent>
          <TabsContent value="imap" forceMount className="flex min-h-0 flex-col data-[state=inactive]:hidden">
            <ImapTab onDone={closeAddAccount} />
          </TabsContent>
        </Tabs>
      </DialogContent>
    </Dialog>
  );
}
