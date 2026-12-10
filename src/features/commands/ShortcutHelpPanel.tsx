// 键盘快捷键说明窗口。读的是 shortcuts.ts 里那张表，和分发器、命令面板是同一份。单独分块，启动后空闲时提前加载（见 ShortcutHelpDialog.tsx）。

import { useTranslation } from "react-i18next";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { useReturnFocus } from "@/hooks/useReturnFocus";
import { isMac } from "@/lib/platform";
import { useUi } from "@/stores/ui";
import { Keys } from "./Keys";
import { ariaShortcut, comboText, shortcutDef, SHORTCUT_GROUPS, SHORTCUTS } from "./shortcuts";

/** 说明里点名的两个在输入框里也能用的快捷键，按平台写 */
const TYPING_KEYS = { palette: comboText(shortcutDef("palette").combos[0], isMac), search: comboText(shortcutDef("accountSearch").combos[0], isMac) };

export default function ShortcutHelpPanel() {
  const { t } = useTranslation();
  // 关掉以后焦点回到打开前的位置
  const returnFocus = useReturnFocus(true);
  return <Dialog open onOpenChange={(open) => { if (!open) useUi.getState().closeShortcutHelp(); }}>
    <DialogContent data-shortcut-help className="flex max-h-[min(88dvh,720px)] flex-col gap-0 overflow-hidden p-0 sm:max-w-[520px]"
      onCloseAutoFocus={returnFocus}>
      <DialogHeader className="border-b px-5 pt-4 pb-3">
        <DialogTitle>{t("shortcuts.title")}</DialogTitle>
        <DialogDescription className="text-[12px] leading-relaxed">{t("shortcuts.description", TYPING_KEYS)}</DialogDescription>
      </DialogHeader>
      <div className="scroll-thin min-h-0 flex-1 space-y-4 overflow-y-auto px-5 pt-3 pb-5">
        {SHORTCUT_GROUPS.map((group) => <section key={group} aria-labelledby={`shortcut-group-${group}`}>
          <h3 id={`shortcut-group-${group}`} className="mb-1 text-[11.5px] font-medium text-muted-foreground">{t(`shortcuts.groups.${group}`)}</h3>
          <ul className="divide-y rounded-md border">
            {SHORTCUTS.filter((def) => def.group === group).map((def) => <li key={def.id} data-shortcut={def.id}
              aria-keyshortcuts={ariaShortcut(def, isMac)} className="flex items-center justify-between gap-3 px-3 py-1.5 text-[12.5px]">
              <span className="min-w-0">{t(`shortcuts.items.${def.id}`)}</span>
              <span className="flex shrink-0 items-center gap-1.5 text-[11px] text-muted-foreground">
                {def.combos.map((combo, index) => <span key={index} className="flex items-center gap-1.5">
                  {index > 0 && <span aria-hidden>{t("shortcuts.or")}</span>}<Keys combo={combo} /></span>)}
              </span>
            </li>)}
          </ul>
        </section>)}
      </div>
    </DialogContent>
  </Dialog>;
}
