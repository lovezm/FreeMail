import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Image as ImageIcon } from "lucide-react";
import { api, type AppError, type InlineMailImage } from "@/ipc";
import { toAppError } from "@/lib/errors";
import { isRasterData, mailDocument, type MailDocument } from "./mailDocument";
import { MailLinkList, openMailLink, PlainLetter, useMailLinkMenu } from "./MailLinks";

export default function HtmlLetter({ raw, text, inlineImages, mailId }: { raw: string; text: string; inlineImages?: InlineMailImage[]; mailId?: number }) {
  const { t } = useTranslation();
  const prepared = useMemo(() => mailDocument(raw, inlineImages), [raw, inlineImages]);
  if (!prepared) return <>
    <p role="status" className="shrink-0 border-b px-5 py-1.5 text-[11.5px] text-muted-foreground">{t("mail.formatFallback")}</p>
    <PlainLetter text={text || t("mail.noBody")} />
  </>;
  return <SafeLetter prepared={prepared} mailId={mailId} />;
}
interface LoadRun { failures: Map<number, AppError>; ready: Map<number, string>; prepared: MailDocument; aborted: boolean; done: boolean }
interface Status { prepared: MailDocument; loaded: number; failed: number; done: boolean; reasons: string[]; dnsFailed: number }
function fillImages(doc: Document, ready: Map<number, string>) {
  for (const image of Array.from(doc.querySelectorAll<HTMLImageElement>("img[data-fm-image]"))) {
    const data = ready.get(Number(image.dataset.fmImage));
    if (data && !image.hasAttribute("src")) image.setAttribute("src", data);
  }
}

// iframe 不准脚本、弹窗和表单。仅宿主可读取净化后的 DOM 并在可信用户手势下处理编号；
// 无 href、无 srcset，浏览器的中键、拖放或菜单都不会把应用内页面导向邮件目标。
function SafeLetter({ prepared, mailId }: { prepared: MailDocument; mailId?: number }) {
  const { t } = useTranslation();
  const frame = useRef<HTMLIFrameElement>(null);
  const cleanup = useRef<(() => void) | null>(null);
  const run = useRef<LoadRun | null>(null);
  const [status, setStatus] = useState<Status | null>(null);
  const { show, menu } = useMailLinkMenu();
  const current = status?.prepared === prepared ? status : null;
  useEffect(() => () => {
    cleanup.current?.(); cleanup.current = null;
    if (run.current) { run.current.aborted = true; run.current = null; }
  }, [prepared]);
  const attach = useCallback(() => {
    cleanup.current?.(); const box = frame.current; const doc = box?.contentDocument;
    if (!box || !doc) return;
    if (run.current?.prepared === prepared) fillImages(doc, run.current.ready);
    const handle = (event: Event) => {
      const elem = (event.target as Element | null)?.closest?.("a[data-fm-link]") as HTMLElement | null;
      if (!elem) return;
      const url = prepared.links[Number(elem.dataset.fmLink)]; if (!url) return;
      const key = event as KeyboardEvent, mouse = event as MouseEvent;
      if (event.type === "keydown" && !(key.key === "Enter" || key.key === "ContextMenu" || (key.shiftKey && key.key === "F10"))) return;
      event.preventDefault(); event.stopPropagation();
      if (!event.isTrusted) return;
      if (event.type === "contextmenu" || (event.type === "keydown" && key.key !== "Enter")) {
        const r = box.getBoundingClientRect(), a = elem.getBoundingClientRect();
        show(url, r.left + (event.type === "keydown" ? a.left + 4 : mouse.clientX),
          r.top + (event.type === "keydown" ? a.bottom : mouse.clientY), elem);
      } else if ((event.type === "click" && mouse.button === 0 && !mouse.ctrlKey) || (event.type === "keydown" && !key.repeat)) openMailLink(url);
    };
    const names = ["click", "auxclick", "contextmenu", "dragstart", "keydown"];
    names.forEach(n => doc.addEventListener(n, handle, true));
    // 正文是同源的 iframe：文件或链接拖到正文上时，不让它把 iframe 导航过去。
    // 这里的拖放事件到不了外层窗口的导入监听，光标明确显示不能放，免得松手后什么也没发生
    const blockDrop = (event: Event) => {
      event.preventDefault();
      const transfer = (event as DragEvent).dataTransfer;
      if (transfer) transfer.dropEffect = "none";
    };
    const drops = ["dragover", "drop"];
    drops.forEach(n => doc.addEventListener(n, blockDrop, true));
    cleanup.current = () => {
      names.forEach(n => doc.removeEventListener(n, handle, true));
      drops.forEach(n => doc.removeEventListener(n, blockDrop, true));
    };
  }, [prepared, show]);
  async function loadImages(publicDns = false) {
    const previous = run.current?.prepared === prepared ? run.current : null;
    if (previous && (!previous.done || previous.ready.size === prepared.images.length)) return;
    const pending = prepared.images.map((_, i) => i).filter(i => !previous?.ready.has(i) &&
      (!publicDns || previous?.failures.get(i)?.code === "image_dns"));
    if (!pending.length) return;
    const work: LoadRun = { prepared, ready: new Map(previous?.ready), failures: new Map(previous?.failures), aborted: false, done: false };
    run.current = work;
    pending.forEach(i => work.failures.delete(i));
    let next = 0, bytes = [...work.ready.values()].reduce((sum, data) => sum + data.length, 0);
    const update = (done = false) => {
      const errors = [...work.failures.values()];
      if (!work.aborted) setStatus({ prepared, loaded: work.ready.size, failed: errors.length, done,
        reasons: [...new Set(errors.map(e => e.message))].slice(0, 3), dnsFailed: errors.filter(e => e.code === "image_dns").length });
    };
    update();
    async function worker() {
      while (!work.aborted && next < pending.length) {
        const index = pending[next++];
        try {
          // 后端负责公网地址校验、下载和位图验证；WebView 绝不接触原始图片 URL。
          if (bytes >= 16 * 1024 * 1024) throw new Error(t("mail.imageLimit"));
          const data = await api.mailImage(prepared.images[index], publicDns, mailId);
          if (work.aborted) return;
          if (!isRasterData(data) || bytes + data.length > 16 * 1024 * 1024) throw new Error(t("mail.imageLimit"));
          bytes += data.length; work.ready.set(index, data);
          const doc = frame.current?.contentDocument; if (doc) fillImages(doc, work.ready);
        } catch (e) { work.failures.set(index, toAppError(e)); }
        update();
      }
    }
    await Promise.all(Array.from({ length: Math.min(3, pending.length) }, worker)); work.done = true; update(true);
  }
  return <>
    {!!prepared.images.length && <div className="flex shrink-0 flex-wrap items-center gap-x-2 gap-y-0.5 border-b bg-muted/25 px-4 py-1.5 text-[11.5px] text-muted-foreground">
      <ImageIcon className="size-3.5" /><span role="status">{current ? t(current.done ? "mail.imageResult" : "mail.loadingImages", { loaded: current.loaded, failed: current.failed, count: prepared.images.length }) : t("mail.imagesBlocked", { count: prepared.images.length })}</span>
      {!current && <button type="button" title={t("mail.imagePrivacyHint")} className="rounded px-1 font-medium text-primary underline underline-offset-2" onClick={() => void loadImages()}>{t("mail.showImages")}</button>}
      {current?.done && current.failed > 0 && <>
        <button type="button" className="rounded px-1 font-medium text-primary underline underline-offset-2" onClick={() => void loadImages()}>{t("mail.retryImages")}</button>
        {current.reasons.map(reason => <span key={reason} className="basis-full text-[11px]">{reason}</span>)}
        {current.dnsFailed > 0 && <div className="basis-full">
          <span>{t("mail.publicDnsHint")}</span>{" "}
          <button type="button" className="rounded px-1 font-medium text-primary underline underline-offset-2"
            onClick={() => void loadImages(true)}>{t("mail.retryPublicDns")}</button>
        </div>}
      </>}
      {prepared.moreImages && <span>{t("mail.moreImages")}</span>}
    </div>}
    {prepared.missingCid && <p className="shrink-0 border-b px-4 py-1 text-[11px] text-muted-foreground">{t("mail.missingCid")}</p>}
    <iframe ref={frame} title={t("mail.formattedBody")} sandbox="allow-same-origin" referrerPolicy="no-referrer"
      onLoad={attach} srcDoc={prepared.srcDoc} className="min-h-0 w-full flex-1 border-0 bg-white" />
    {menu}
    <MailLinkList links={prepared.links} more={prepared.moreLinks} />
  </>;
}
