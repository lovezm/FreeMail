import { useMsLogin } from "@/stores/msLogin";
import { useTasks } from "@/stores/tasks";
import { useUi } from "@/stores/ui";

/**
 * 关掉「添加账号」窗口并收尾：已经看过的结果不留到下次打开，登录结果回到初始态，跑完的导入回到编辑态。
 * 窗口自己的关闭和对话框那一层错误边界的清理都走这里：只改开关的话，出错的坏结果还留着，再打开马上又出同一个错。
 * 放在这个目录、不放进界面仓库，免得 stores/ui.ts 反过来引用 msLogin、tasks（它们引用了 ui）。
 */
export function closeAddAccount() {
  useUi.getState().closeAddDialog();
  useMsLogin.getState().reset();
  const tasks = useTasks.getState();
  const result = tasks.importResult;
  if (result && (result.jobId === null || (tasks.jobs[result.jobId]?.finished ?? true))) {
    tasks.setImportResult(null);
  }
}
