import { useCallback, useMemo, useRef, useState } from "react";
import { ChevronRight, Copy, ExternalLink, Link2 } from "lucide-react";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";
import { ContextMenu, ContextMenuContent, ContextMenuItem, ContextMenuLabel, ContextMenuSeparator, ContextMenuTrigger } from "@/components/ui/context-menu";
import { api, isTauri } from "@/ipc";
import { isMac } from "@/lib/platform";
import i18n from "@/i18n";
import { showError } from "@/lib/errors";
import { publicMailUrl } from "@/lib/mailUrl";

export const openMailLink = (url: string) => { void api.mailOpenLink(url).catch((e: unknown) => showError(e)); };
export async function copyMailLink(url: string) {
  try {
    if (isTauri && isMac) await api.mailCopyLink(url);
    else await navigator.clipboard.writeText(url);
    toast.success(i18n.t("mail.linkCopied"), { position: "top-center", duration: 1600 });
  } catch (e) { showError(e, i18n.t("mail.linkCopyFailed")); }
}

export function useMailLinkMenu() {
  const { t } = useTranslation();
  const [url, setUrl] = useState("");
  const trigger = useRef<HTMLSpanElement>(null);
  // 菜单关掉以后怎样把焦点放回去：纯文本正文是链接本身；HTML 正文在框架里，外层够不着，交给框架里的脚本
  const restore = useRef<(() => void) | null>(null);
  const show = useCallback((url: string, x: number, y: number, back: () => void) => {
    restore.current = back; setUrl(url);
    trigger.current?.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: x, clientY: y }));
  }, []);
  const menu = <ContextMenu>
    <ContextMenuTrigger asChild><span ref={trigger} aria-hidden className="pointer-events-none fixed size-0" /></ContextMenuTrigger>
    <ContextMenuContent className="max-w-80" onCloseAutoFocus={(e) => { e.preventDefault(); restore.current?.(); }}>
      <ContextMenuLabel className="text-[11px] font-normal break-all text-muted-foreground">{url}</ContextMenuLabel><ContextMenuSeparator />
      <ContextMenuItem onSelect={() => { void copyMailLink(url); }}><Copy />{t("mail.copyLink")}</ContextMenuItem>
      <ContextMenuItem onSelect={() => openMailLink(url)}><ExternalLink />{t("mail.openLink")}</ContextMenuItem>
    </ContextMenuContent>
  </ContextMenu>;
  return { show, menu };
}

function plainParts(text: string): { text: string; url?: string }[] {
  const parts: { text: string; url?: string }[] = [];
  let last = 0, count = 0;
  const urls = /https?:\/\/[^\s<>“”‘’「」《》【】（）"，。！？；、']+/ig;
  for (const match of text.matchAll(urls)) {
    if (count >= 200 || match.index == null) break;
    let displayed = match[0].replace(/[.,!?:;]+$/, "");
    if (displayed.endsWith(")") && !displayed.includes("(")) displayed = displayed.replace(/\)+$/, "");
    const url = publicMailUrl(displayed); if (!url) continue;
    parts.push({ text: text.slice(last, match.index) }, { text: displayed, url }); last = match.index + displayed.length; count++;
  }
  parts.push({ text: text.slice(last) }); return parts;
}
export function MailLinkList({ links, more }: { links: string[]; more: boolean }) {
  const { t } = useTranslation();
  if (!links.length) return null;
  return <details className="group/links scroll-thin max-h-[26%] shrink-0 overflow-auto border-t">
      <summary className="flex cursor-pointer list-none items-center gap-1.5 px-4 py-1.5 text-[11.5px] text-muted-foreground hover:bg-muted/40 [&::-webkit-details-marker]:hidden">
        <ChevronRight className="size-3 transition-transform group-open/links:rotate-90" /><Link2 className="size-3.5" />
        {t("mail.links")} <span className="font-mono text-[10px] tabular-nums">{links.length}{more ? "+" : ""}</span>
      </summary>
      <div className="px-4 pb-2"><p className="text-[11px] text-muted-foreground">{t(more ? "mail.moreLinks" : "mail.linksHint")}</p>
        <ul className="mt-1 divide-y">{links.map((url) => <li key={url} className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1 py-1.5">
          <bdi dir="ltr" className="min-w-0 flex-[1_1_180px] font-mono text-[11px] break-all">{url}</bdi>
          <button type="button" title={url} className="flex items-center gap-1 rounded px-1 py-0.5 text-[11px] font-medium text-primary hover:bg-primary/10"
            onClick={() => void copyMailLink(url)}><Copy className="size-3" />{t("mail.copyLink")}</button>
          <button type="button" title={url} className="flex items-center gap-1 rounded px-1 py-0.5 text-[11px] font-medium text-primary hover:bg-primary/10"
            onClick={() => openMailLink(url)}><ExternalLink className="size-3" />{t("mail.openLink")}</button>
        </li>)}</ul></div>
    </details>;
}

export function PlainLetter({ text }: { text: string }) {
  const { show, menu } = useMailLinkMenu();
  const parts = useMemo(() => plainParts(text), [text]);
  const links = useMemo(() => [...new Set(parts.flatMap(p => p.url ? [p.url] : []))], [parts]);
  return <><div dir="auto" className="scroll-thin min-h-0 flex-1 overflow-auto px-5 py-4 text-sm leading-7 whitespace-pre-wrap [overflow-wrap:anywhere] md:px-7">
    {parts.map((p, i) => !p.url ? p.text : <button key={i} type="button" role="link" title={p.url} className="inline cursor-pointer text-left align-baseline text-primary underline underline-offset-2"
      onClick={() => openMailLink(p.url!)} onContextMenu={(e) => { e.preventDefault(); const el = e.currentTarget; show(p.url!, e.clientX, e.clientY, () => el.focus({ preventScroll: true })); }}
      onKeyDown={(e) => {
        if (e.key !== "ContextMenu" && !(e.shiftKey && e.key === "F10")) return;
        e.preventDefault(); const el = e.currentTarget, r = el.getBoundingClientRect(); show(p.url!, r.left + 4, r.bottom, () => el.focus({ preventScroll: true }));
      }}>{p.text}</button>)}{menu}
  </div><MailLinkList links={links.slice(0, 50)} more={links.length > 50} /></>;
}
