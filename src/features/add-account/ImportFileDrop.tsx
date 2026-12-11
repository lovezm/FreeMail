import { useEffect, useState } from "react";
import { FileUp } from "lucide-react";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";
import { useUi } from "@/stores/ui";
import { importFileProblem, loadImportFile } from "./importActions";

const hasFiles = (event: DragEvent) => Array.from(event.dataTransfer?.types ?? []).includes("Files");

/** 拖放会落在可编辑的地方（输入框、文本框）时，交给它自己处理 */
function editable(target: EventTarget | null): boolean {
  return target instanceof HTMLElement && (target.isContentEditable || target.closest("input, textarea, [contenteditable]") !== null);
}

/** 文件落在导入页以外的输入框上（比如写信的正文）：不是要导入账号，不接 */
function foreignField(target: EventTarget | null): boolean {
  return editable(target) && !(target as HTMLElement).closest("[data-import-drop-zone]");
}

/** 落在自己读文件的地方（按清单选中账号的窗口）：交给它处理，这里既不拦默认行为也不显示遮罩 */
function listZone(target: EventTarget | null): boolean {
  return target instanceof Element && target.closest("[data-list-drop-zone]") !== null;
}

/**
 * 按清单选中账号的窗口开着，文件却落在窗口外面（多半是窗口四周的遮罩）：不是要导入账号。
 * 只拦下默认行为（不然网页视图会被导航到那个文件），光标显示不能放，不出导入遮罩、不打开添加账号
 */
function outsideList(target: EventTarget | null): boolean {
  return useUi.getState().selectByListOpen && !listZone(target);
}

/**
 * 把文件拖进窗口都能导入账号；导入页以外的输入框和邮件正文上不接（光标显示不能放）。
 * 程序启动时就挂上：桌面程序关掉了 Tauri 自带的拖放（dragDropEnabled 为假），拖进来的文件交给网页处理，
 * 这里必须拦下默认行为，否则网页视图会被导航到那个文件。拖进来的链接落在非输入框的地方时也拦下，理由相同。
 * 不是 .txt、.csv、.tsv 的文件只提示，不打开添加账号对话框。按清单选中账号的窗口自己接文件，落在它上面时这里不管；
 * 它开着时落在它外面的文件一律不接。
 */
export function ImportFileDrop() {
  const { t } = useTranslation();
  const [active, setActive] = useState(false);

  useEffect(() => {
    let depth = 0;
    const blockLink = (event: DragEvent) => {
      if (hasFiles(event) || editable(event.target) || !Array.from(event.dataTransfer?.types ?? []).includes("text/uri-list")) return false;
      event.preventDefault();
      if (event.dataTransfer) event.dataTransfer.dropEffect = "none";
      return true;
    };
    const enter = (event: DragEvent) => {
      if (!hasFiles(event)) return;
      event.preventDefault();
      depth += 1;
      setActive(!foreignField(event.target) && !listZone(event.target) && !outsideList(event.target));
    };
    const over = (event: DragEvent) => {
      if (hasFiles(event) && listZone(event.target)) { setActive(false); return; }
      if (blockLink(event) || !hasFiles(event)) return;
      event.preventDefault();
      const refuse = foreignField(event.target) || outsideList(event.target);
      if (event.dataTransfer) event.dataTransfer.dropEffect = refuse ? "none" : "copy";
      setActive(!refuse);
    };
    const leave = (event: DragEvent) => {
      if (!hasFiles(event)) return;
      event.preventDefault();
      depth = Math.max(0, depth - 1);
      if (depth === 0) setActive(false);
    };
    const drop = (event: DragEvent) => {
      if (hasFiles(event) && listZone(event.target)) { depth = 0; setActive(false); return; }
      if (blockLink(event) || !hasFiles(event)) return;
      event.preventDefault();
      depth = 0;
      setActive(false);
      const files = Array.from(event.dataTransfer?.files ?? []);
      const file = files[0];
      if (!file || foreignField(event.target) || outsideList(event.target)) return;
      const problem = importFileProblem(file);
      if (problem) {
        toast.error(problem);
        return;
      }
      useUi.getState().openAddDialog("import");
      if (files.length > 1) toast.info(t("import.file.multiple", { name: file.name }));
      void loadImportFile(file);
    };
    window.addEventListener("dragenter", enter, true);
    window.addEventListener("dragover", over, true);
    window.addEventListener("dragleave", leave, true);
    window.addEventListener("drop", drop, true);
    return () => {
      window.removeEventListener("dragenter", enter, true);
      window.removeEventListener("dragover", over, true);
      window.removeEventListener("dragleave", leave, true);
      window.removeEventListener("drop", drop, true);
    };
  }, [t]);

  if (!active) return null;
  return (
    <div
      data-import-drop-overlay
      aria-hidden="true"
      className="pointer-events-none fixed inset-0 z-[200] grid place-items-center bg-background/70 p-6 backdrop-blur-[2px]"
    >
      <div className="grid w-full max-w-[420px] place-items-center gap-2 rounded-xl border-2 border-dashed border-primary bg-primary/[0.06] px-6 py-8 text-center">
        <FileUp className="size-6 text-primary" />
        <p className="text-[14px] font-medium text-primary">{t("import.dropHere")}</p>
        <p className="text-[12px] text-muted-foreground">{t("import.dropHint")}</p>
      </div>
    </div>
  );
}
