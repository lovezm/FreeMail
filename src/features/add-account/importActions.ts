// 把一个账号文件读进导入页。选择文件和拖进窗口都走这里。

import { toast } from "sonner";
import i18n from "@/i18n";
import { useTasks } from "@/stores/tasks";
import { decodeImportBytes, ImportFileError, isImportFileName, MAX_IMPORT_FILE_BYTES } from "./importFile";

/** 不看内容就能判断的问题：扩展名、大小。能读返回 null，否则返回给用户看的原因。 */
export function importFileProblem(file: File): string | null {
  const t = i18n.t.bind(i18n);
  if (!isImportFileName(file.name)) return t("import.file.unsupported");
  if (file.size > MAX_IMPORT_FILE_BYTES) return t("import.fileTooLarge");
  return null;
}

/** 读入成功返回真；读不了时提示原因并返回假，文本框里原有的内容不动。 */
export async function loadImportFile(file: File): Promise<boolean> {
  const t = i18n.t.bind(i18n);
  const problem = importFileProblem(file);
  if (problem) {
    toast.error(problem);
    return false;
  }
  // 导入请求返回后会清空文本框，这时读进来的内容会被一并清掉；读文件期间也可能开始导入，读完再查一次
  const running = () => {
    if (useTasks.getState().importRunning) toast.error(t("import.file.running"));
    return useTasks.getState().importRunning;
  };
  if (running()) return false;
  const tasks = useTasks.getState();
  const result = tasks.importResult;
  if (result) {
    // 上一批还在检测时不换掉它的进度页；已经结束的就回到编辑页
    const probing = result.jobId !== null && !(tasks.jobs[result.jobId]?.finished ?? true);
    if (probing) {
      toast.error(t("import.file.busy"));
      return false;
    }
    tasks.setImportResult(null);
  }

  let decoded: ReturnType<typeof decodeImportBytes>;
  try {
    decoded = decodeImportBytes(new Uint8Array(await file.arrayBuffer()));
  } catch (error) {
    const description = error instanceof ImportFileError ? error.message : t("import.readFailed");
    toast.error(t("import.file.readFailed"), { description });
    return false;
  }
  if (running()) return false;
  tasks.setImportText(decoded.text);
  tasks.setImportFileInfo({ name: file.name, encoding: decoded.encoding });
  tasks.resetImportChecks();
  return true;
}
