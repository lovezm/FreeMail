// 侧栏的状态页签（全部、可用、异常、待检测）和「未用」开关。侧栏多宽、计数几位，字都不挤成省略号：
// 不按固定的宽度门槛，而是按实际放不放得下一档档收紧；全收紧了还放不下，开关才换到下一行。

import { useLayoutEffect, useRef, useState, type RefObject } from "react";
import { flushSync } from "react-dom";
import { useTranslation } from "react-i18next";
import type { StatusGroup } from "@/lib/account";
import { cn } from "@/lib/utils";

export type Filter = "all" | StatusGroup;

/**
 * 从宽松到紧凑一共这几档，每一档在上一档的基础上再收一点：
 * 1 开关不写数字（悬停提示里有）、内边距收窄；2 页签不显示圆点；3 页签去掉内边距；4 页签里文字和数字的间距收窄；
 * 5 「全部」不写数字（读屏名称和悬停提示里一直有）。页签按内容分宽度、余下的平分，内边距只是最少留多少，
 * 有余量时看起来和不收时一样
 */
export const DENSITY_MAX = 5;

/** 挤了：页签的字被截成省略号，或者开关换到了下一行 */
function crowded(bar: HTMLElement): boolean {
  const list = bar.querySelector("[role=tablist]");
  const toggle = bar.querySelector("[data-unused-filter]");
  if (list && toggle && toggle.getBoundingClientRect().top >= list.getBoundingClientRect().bottom - 1) return true;
  return [...bar.querySelectorAll<HTMLElement>("[data-tab-label]")].some((el) => el.scrollWidth > el.clientWidth);
}

/**
 * 按实际放不放得下定档：内容、宽度或字体一变，就从最宽松的一档重新试，放不下收一档，都在绘制之前定下来，不会闪。
 * 宽度从 ResizeObserver 来，只看宽度（开关换行时高度会变，不能因此重试，否则来回打转）
 */
function useDensity(barRef: RefObject<HTMLDivElement | null>, content: string): { density: number; width: number } {
  const [width, setWidth] = useState(0);
  const [fonts, setFonts] = useState(0);
  const key = `${content}|${width}|${fonts}`;
  const [fit, setFit] = useState({ key: "", density: 0 });
  const density = fit.key === key ? fit.density : 0;
  // 只在内容、宽度、档位变了时量：侧栏因为别的原因重绘（比如打字搜索）时不去读布局
  useLayoutEffect(() => {
    const bar = barRef.current;
    if (bar && density < DENSITY_MAX && crowded(bar)) setFit({ key, density: density + 1 });
  }, [barRef, key, density]);
  useLayoutEffect(() => {
    const bar = barRef.current;
    if (!bar) return;
    setWidth(bar.clientWidth);
    // 拖动侧栏时当场定档：不等到下一帧，免得先画出一帧挤着的样子
    const observer = new ResizeObserver(() => flushSync(() => setWidth(bar.clientWidth)));
    observer.observe(bar);
    const refit = () => setFonts((n) => n + 1);
    document.fonts?.addEventListener("loadingdone", refit);
    return () => {
      observer.disconnect();
      document.fonts?.removeEventListener("loadingdone", refit);
    };
  }, [barRef]);
  return { density, width };
}

interface StatusFilterProps {
  filter: Filter;
  onChange(filter: Filter): void;
  counts: { all: number; ok: number; problem: number; pending: number };
  /** 「未用」开关：有已用的邮箱或开关开着时才有 */
  unused: { on: boolean; count: number; toggle(): void } | null;
}

/**
 * 汇总兼筛选：共多少账号、多少可用、多少异常、多少待检测；点一下只看那一类。
 * 右边的「未用」是独立的开关，不属于这一组页签，可以和它们叠加。
 * 筛选条上的 data-density 是当前收到第几档，data-fit-width 是定档时量到的宽度（验收脚本据此等到定档完再量）
 */
export function StatusFilter({ filter, onChange, counts, unused }: StatusFilterProps) {
  const { t } = useTranslation();
  const barRef = useRef<HTMLDivElement>(null);
  const items: { key: Filter; count: number; dot?: string }[] = [
    { key: "all", count: counts.all },
    { key: "ok", count: counts.ok, dot: "bg-ok" },
    { key: "problem", count: counts.problem, dot: "bg-danger" },
    { key: "pending", count: counts.pending, dot: "bg-idle" },
  ];
  // 选中的页签字是粗的，也算内容
  const content = JSON.stringify([counts.all, counts.ok, counts.problem, counts.pending, unused && [unused.on, unused.count], filter]);
  const { density, width } = useDensity(barRef, content);

  return (
    <div ref={barRef} data-density={density} data-fit-width={width}
      className="mx-2.5 mt-2.5 mb-1.5 flex flex-wrap items-center gap-0.5 border-b border-sidebar-border pb-1.5">
    <div role="tablist" aria-label={t("accounts.filter.label")} className="flex min-w-0 flex-auto items-center gap-0.5">
      {items.map((item) => {
        const active = filter === item.key;
        const all = item.key === "all";
        // 「全部」的数字收到最紧时不显示，读屏名称和悬停提示里一直有
        const allLabel = all ? t("accounts.filter.allCount", { count: item.count }) : undefined;
        return (
          <button
            key={item.key}
            type="button"
            role="tab"
            aria-selected={active}
            aria-label={allLabel}
            title={allLabel}
            onClick={() => onChange(active && !all ? "all" : item.key)}
            className={cn(
              "flex h-6 min-w-0 flex-auto items-center justify-center rounded-[5px] text-[11.5px] whitespace-nowrap transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring/50",
              density >= 3 ? "px-0" : "px-0.5",
              density >= 4 ? "gap-0.5" : "gap-1",
              active
                ? "bg-foreground/[0.08] font-medium text-foreground"
                : "text-muted-foreground hover:bg-sidebar-accent hover:text-foreground",
            )}
          >
            {item.dot && <span className={cn("size-[5px] shrink-0 rounded-full", item.dot, density >= 2 && "hidden")} />}
            <span data-tab-label className="truncate">{t(`accounts.filter.${item.key}`)}</span>
            <span className={cn("font-mono text-[11px] tabular-nums", all && density >= 5 && "hidden", active ? "text-foreground/70" : "text-faint")}>
              {item.count}
            </span>
          </button>
        );
      })}
    </div>
    {unused && (
      <button
        type="button"
        data-unused-filter
        aria-pressed={unused.on}
        title={t("accounts.filter.unusedHint", { count: unused.count })}
        onClick={unused.toggle}
        className={cn(
          "ml-auto flex h-6 shrink-0 items-center gap-1 rounded-[5px] text-[11.5px] whitespace-nowrap transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring/50",
          density >= 1 ? "px-1" : "px-1.5",
          unused.on
            ? "bg-primary/[0.12] font-medium text-primary"
            : "text-muted-foreground hover:bg-sidebar-accent hover:text-foreground",
        )}
      >
        <span>{t("accounts.filter.unused")}</span>
        <span className={cn("font-mono text-[11px] tabular-nums", density >= 1 && "hidden", unused.on ? "text-primary/70" : "text-faint")}>{unused.count}</span>
      </button>
    )}
    </div>
  );
}
