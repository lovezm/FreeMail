import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { Image as ImageIcon } from "lucide-react";
import { api, type AppError, type InlineMailImage } from "@/ipc";
import { dispatchShortcut } from "@/features/commands/useShortcut";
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
function fillImages(doc: Document, ready: Map<number, string>, attribute = "fmImage") {
  const selector = attribute === "fmImage" ? "img[data-fm-image]" : "img[data-fm-cid]";
  for (const image of Array.from(doc.querySelectorAll<HTMLImageElement>(selector))) {
    const data = ready.get(Number(image.dataset[attribute]));
    if (data && !image.hasAttribute("src")) image.setAttribute("src", data);
  }
}
/** 补回来的内嵌图片合计最多这么大（按 data: 地址的长度算）。和后端一致：后端合计最多给 32 MiB 原始字节，
 * base64 以后大三分之一，再给每张（最多 40 张）的 "data:image/…;base64," 前缀留出余量。 */
const MAX_INLINE_DATA = Math.ceil((32 * 1024 * 1024) / 3) * 4 + 40 * 64;

/** 内嵌图片提示条的说明：还没去补、补到一半、一张也没补回、只补回一部分。 */
function missingCidText(inline: { ready: Map<number, string>; loading: boolean; error: string | null } | null, total: number, t: TFunction): string {
  const left = total - (inline?.ready.size ?? 0);
  if (!inline || inline.loading) return t("mail.missingCid", { count: left });
  if (inline.error) return inline.error;
  return t("mail.missingCidPartial", { count: left });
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
  // 缓存里没有的内嵌图片：点了"加载内嵌图片"以后向后端要，补回来的按 data-fm-cid 序号填上
  const [inline, setInline] = useState<{ prepared: MailDocument; ready: Map<number, string>; loading: boolean; error: string | null } | null>(null);
  const inlineNow = inline?.prepared === prepared ? inline : null;
  // 只补回一部分时可以再试，再试只要还没补上的
  async function loadInline() {
    if (!mailId || inlineNow?.loading) return;
    const ready = new Map(inlineNow?.ready);
    const wanted = prepared.missingCids.filter((_, index) => !ready.has(index));
    if (!wanted.length) return;
    setInline({ prepared, ready, loading: true, error: null });
    try {
      const images = await api.mailInlineImages(mailId, wanted);
      let bytes = [...ready.values()].reduce((sum, data) => sum + data.length, 0);
      for (const image of images) {
        const index = prepared.missingCids.indexOf(image.cid);
        if (index < 0 || ready.has(index) || !isRasterData(image.dataUrl) || bytes + image.dataUrl.length > MAX_INLINE_DATA) continue;
        bytes += image.dataUrl.length;
        ready.set(index, image.dataUrl);
      }
      setInline({ prepared, ready, loading: false, error: ready.size ? null : t("mail.missingCidNone") });
      const doc = frame.current?.contentDocument; if (doc) fillImages(doc, ready, "fmCid");
    } catch (e) {
      setInline({ prepared, ready, loading: false, error: toAppError(e).message });
    }
  }
  const inlineRef = useRef(inlineNow);
  inlineRef.current = inlineNow;
  useEffect(() => () => {
    cleanup.current?.(); cleanup.current = null;
    if (run.current) { run.current.aborted = true; run.current = null; }
  }, [prepared]);
  const attach = useCallback(() => {
    cleanup.current?.(); const box = frame.current; const doc = box?.contentDocument;
    if (!box || !doc) return;
    if (run.current?.prepared === prepared) fillImages(doc, run.current.ready);
    // iframe 重新加载以后把补回来的内嵌图片也填回去
    if (inlineRef.current?.prepared === prepared) fillImages(doc, inlineRef.current.ready, "fmCid");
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
    // 正文框架里的按键到不了窗口：交给快捷键分发器，区域算阅读窗格，J、K、U、Delete 这些照样起作用。
    // 只认真实的按键；链接上的回车、菜单键已经由上面捕获阶段的 handle 处理并 preventDefault，分发器看到就跳过。
    // 方向键只在邮件列表里登记，正文里照常滚动；⌘C、⌘A 在阅读窗格匹配不到快捷键，照常复制、全选正文
    const keys = (event: KeyboardEvent) => { if (event.isTrusted) dispatchShortcut(event, "reader"); };
    doc.addEventListener("keydown", keys);
    cleanup.current = () => {
      names.forEach(n => doc.removeEventListener(n, handle, true));
      drops.forEach(n => doc.removeEventListener(n, blockDrop, true));
      doc.removeEventListener("keydown", keys);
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
    {prepared.missingCids.length > 0 && (inlineNow?.ready.size ?? 0) < prepared.missingCids.length && <p data-missing-cid
      className="flex shrink-0 flex-wrap items-center gap-x-2 border-b px-4 py-1 text-[11px] text-muted-foreground">
      <span role="status">{missingCidText(inlineNow, prepared.missingCids.length, t)}</span>
      {mailId != null && <button type="button" disabled={inlineNow?.loading}
        className="rounded px-1 font-medium text-primary underline underline-offset-2 disabled:opacity-50"
        onClick={() => void loadInline()}>{inlineNow?.loading ? t("mail.missingCidLoading") : t(inlineNow ? "mail.missingCidRetry" : "mail.missingCidLoad")}</button>}
    </p>}
    <iframe ref={frame} title={t("mail.formattedBody")} sandbox="allow-same-origin" referrerPolicy="no-referrer"
      onLoad={attach} srcDoc={prepared.srcDoc} className="min-h-0 w-full flex-1 border-0 bg-white" />
    {menu}
    <MailLinkList links={prepared.links} more={prepared.moreLinks} />
  </>;
}
