import type { ComponentType } from "react";
import { ChevronRight, Files, KeyRound, Server } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useUi, type AddAccountTab } from "@/stores/ui";

/** 没有任何账号时的引导：直接给出三种添加方式的入口。 */
export function SidebarEmpty() {
  const { t } = useTranslation();
  const openAddDialog = useUi((state) => state.openAddDialog);

  const options: { tab: AddAccountTab; icon: ComponentType<{ className?: string }> }[] = [
    { tab: "microsoft", icon: KeyRound },
    { tab: "import", icon: Files },
    { tab: "imap", icon: Server },
  ];

  return (
    <div className="scroll-thin flex min-h-0 flex-1 flex-col overflow-y-auto px-3.5 pt-5 pb-4">
      <AirmailEnvelope />
      <h2 className="mt-4 animate-rise text-[14px] font-semibold [animation-delay:60ms]">
        {t("accounts.empty.title")}
      </h2>
      <p className="mt-1 animate-rise text-[12px] leading-relaxed text-muted-foreground [animation-delay:100ms]">
        {t("accounts.empty.description")}
      </p>

      <div className="mt-4 flex flex-col gap-1.5">
        {options.map(({ tab, icon: Icon }, index) => (
          <button
            key={tab}
            type="button"
            onClick={() => openAddDialog(tab)}
            style={{ animationDelay: `${160 + index * 60}ms` }}
            className="group flex animate-rise items-center gap-2.5 rounded-lg border border-sidebar-border bg-background/60 px-2.5 py-2 text-left transition-colors outline-none hover:border-primary/40 hover:bg-background focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/40"
          >
            <span className="grid size-7 shrink-0 place-items-center rounded-md bg-primary/10 text-primary">
              <Icon className="size-3.5" />
            </span>
            <span className="min-w-0 flex-1">
              <span className="block text-[12.5px] font-medium">{t(`accounts.empty.options.${tab}.title`)}</span>
              <span className="block truncate text-[11.5px] text-muted-foreground">
                {t(`accounts.empty.options.${tab}.description`)}
              </span>
            </span>
            <ChevronRight className="size-3.5 shrink-0 text-faint transition-transform group-hover:translate-x-0.5 group-hover:text-primary" />
          </button>
        ))}
      </div>
    </div>
  );
}

/** 一枚小小的航空信封：红蓝斜纹镶边，右上角贴着邮票。 */
function AirmailEnvelope() {
  return (
    <div className="airmail-stripe w-[84px] animate-rise rounded-md p-[3px] shadow-sm" aria-hidden="true">
      <div className="relative h-[50px] rounded-[4px] bg-background">
        <svg viewBox="0 0 78 50" className="absolute inset-0 size-full text-foreground/15" fill="none">
          <path d="M1 1.5l38 24 38-24" stroke="currentColor" strokeWidth="1.2" strokeLinejoin="round" />
        </svg>
        <span className="absolute top-1.5 right-1.5 h-3.5 w-3 rounded-[2px] border border-dashed border-primary/50 bg-primary/10" />
        <span className="absolute bottom-2.5 left-2.5 h-px w-7 bg-foreground/20" />
        <span className="absolute bottom-[14px] left-2.5 h-px w-10 bg-foreground/20" />
      </div>
    </div>
  );
}
