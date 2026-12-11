import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { Progress } from "@/components/ui/progress";
import { selectProbeActivity, useTasks } from "@/stores/tasks";

/** 侧栏底部的任务条：有通道探测在后台进行时显示“正在检测 N/M”，旁边可以停止。 */
export function ProbeIndicator() {
  const { t } = useTranslation();
  const jobs = useTasks((state) => state.jobs);
  const activity = useMemo(() => selectProbeActivity(jobs), [jobs]);

  if (activity.running === 0) return null;
  const percent = activity.total > 0 ? (activity.done / activity.total) * 100 : 0;

  return (
    <div className="shrink-0 animate-rise border-t border-sidebar-border px-3 pt-2 pb-2.5" data-probe-indicator>
      <div className="flex items-center gap-2 text-[12px]">
        <div role="status" className="flex min-w-0 flex-1 items-center gap-2">
          <span className="size-2.5 shrink-0 animate-spin rounded-full border-[1.5px] border-primary/25 border-t-primary" />
          <span className="truncate">{t(activity.stopping ? "probe.stopping" : "probe.running")}</span>
          <span className="ml-auto shrink-0 font-mono text-[11px] text-muted-foreground tabular-nums">
            {activity.done}/{activity.total}
          </span>
        </div>
        {/* 只停还没开始测的；正在测的测完，没测的账号状态不变 */}
        <button
          type="button"
          data-probe-stop
          disabled={activity.stopping}
          title={t("probe.stopTitle")}
          onClick={() => useTasks.getState().stopAll()}
          className="shrink-0 rounded px-1.5 py-0.5 text-[11.5px] text-muted-foreground outline-none hover:bg-sidebar-accent hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 disabled:pointer-events-none disabled:opacity-60"
        >
          {t("probe.stop")}
        </button>
      </div>
      <Progress value={percent} className="mt-2 h-[3px] bg-foreground/[0.08]" />
    </div>
  );
}
