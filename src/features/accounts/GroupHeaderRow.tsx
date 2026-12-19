import { memo } from "react";
import { useTranslation } from "react-i18next";
import { useUi } from "@/stores/ui";
import { ChevronRight, MailOpen, Network } from "lucide-react";
import { routeNote } from "@/features/proxy/proxy";
import type { GroupDto } from "@/ipc";
import { cn } from "@/lib/utils";
import { SearchHitTag } from "./SearchHitTag";

/** 组头占用的高度（像素），虚拟滚动按这个值排布 */
export const GROUP_ROW_HEIGHT = 30;

const BY_NAME = { kind: "group" } as const;

interface GroupHeaderRowProps {
  /** null 表示“未分组” */
  group: GroupDto | null;
  label: string;
  count: number;
  collapsed: boolean;
  /** 这一行在列表里的纵向偏移（像素），由虚拟滚动给出 */
  start: number;
  onToggle(group: GroupDto | null): void;
  onContextMenu(group: GroupDto | null): void;
  /** 侧栏搜索的文字在组名里：整组都列出，组头上标出来 */
  nameHit?: boolean;
}

/** 分组的组头：点击折叠或展开，右键出分组菜单。在虚拟滚动里和账号行一样算一行。 */
export const GroupHeaderRow = memo(function GroupHeaderRow({
  group,
  label,
  count,
  collapsed,
  start,
  onToggle,
  onContextMenu,
  nameHit = false,
}: GroupHeaderRowProps) {
  const { t } = useTranslation();
  const active = useUi((s) => !!s.groupMailbox && s.groupMailbox.id === (group?.id ?? null));
  return (
    <div
      data-group-header
      onContextMenu={() => onContextMenu(group)}
      className="absolute inset-x-0 top-0 flex items-end"
      style={{ height: GROUP_ROW_HEIGHT, transform: `translateY(${start}px)` }}
    >
      <button
        type="button"
        data-group-header
        aria-expanded={!collapsed}
        onClick={() => onToggle(group)}
        className="group/header flex h-[26px] min-w-0 flex-1 items-center gap-1 rounded-md pr-2 pl-1 text-left outline-none transition-colors hover:bg-sidebar-accent focus-visible:ring-2 focus-visible:ring-ring/50"
      >
        <ChevronRight
          className={cn(
            "size-3.5 shrink-0 text-faint transition-transform duration-150 group-hover/header:text-muted-foreground",
            !collapsed && "rotate-90",
          )}
        />
        <span
          className={cn(
            "min-w-0 flex-1 truncate text-[12px] font-medium",
            group ? "text-foreground/80" : "text-muted-foreground",
          )}
        >
          {label}
        </span>
        {group && group.proxy.mode !== "inherit" && (
          <span data-proxy-mode={group.proxy.mode} title={routeNote(t, group.proxy) ?? undefined} className="shrink-0">
            <Network aria-label={routeNote(t, group.proxy) ?? undefined} className="size-3 text-primary/70" />
          </span>
        )}
        {nameHit && <SearchHitTag reason={BY_NAME} />}
        <span className="shrink-0 font-mono text-[11px] text-faint tabular-nums">{count}</span>
      </button>
      <button type="button" aria-label={t("mail.viewGroup", { name: label })} title={t("mail.viewGroup", { name: label })}
        aria-pressed={active} onClick={() => useUi.getState().showGroupMailbox(group?.id ?? null)}
        className="grid size-[26px] shrink-0 place-items-center rounded-md text-faint outline-none hover:bg-sidebar-accent hover:text-primary focus-visible:ring-2 focus-visible:ring-ring/50 aria-pressed:bg-primary/10 aria-pressed:text-primary">
        <MailOpen className="size-3.5" />
      </button>
    </div>
  );
});
