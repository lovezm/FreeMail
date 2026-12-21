import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { Image as ImageIcon } from "lucide-react";
import { api, type AppError, type InlineMailImage } from "@/ipc";
import { dispatchShortcut } from "@/features/commands/useShortcut";
import { toAppError } from "@/lib/errors";
import { isRasterData, mailDocument, type BridgeMessage, type MailDocument } from "./mailDocument";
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
/**
 * 把补回来的图片交给框架里的桥接脚本填上（框架和应用不同源，外层碰不到里面的 DOM）。
 * target 是远程图片（data-fm-image）还是内嵌图片（data-fm-cid）；只发这次新补的，框架重新加载时再整份发一遍
 */
function sendImages(box: HTMLIFrameElement | null, channel: string, target: "image" | "cid", images: Iterable<[number, string]>) {
  const entries = [...images];
  if (entries.length) box?.contentWindow?.postMessage({ fm: channel, kind: "fill", target, images: entries }, "*");
}
const flag = (value: unknown) => value === true;
/** 框架发来的消息先核对形状：序号是本封邮件里的链接，坐标是有限的数，按键名不超长 */
function bridgeMessage(data: unknown, prepared: MailDocument): BridgeMessage | null {
  if (!data || typeof data !== "object") return null;
  const message = data as Record<string, unknown>;
  if (message.fm !== prepared.channel) return null;
  const link = (value: unknown) => Number.isInteger(value) && (value as number) >= 0 && (value as number) < prepared.links.length;
  switch (message.kind) {
    case "open": return link(message.link) ? { fm: prepared.channel, kind: "open", link: message.link as number } : null;
    case "menu": return link(message.link) && Number.isFinite(message.x) && Number.isFinite(message.y)
      ? { fm: prepared.channel, kind: "menu", link: message.link as number, x: message.x as number, y: message.y as number } : null;
    case "key": return typeof message.key === "string" && message.key.length <= 32 && typeof message.code === "string" && message.code.length <= 32
      ? { fm: prepared.channel, kind: "key", key: message.key, code: message.code, shiftKey: flag(message.shiftKey), ctrlKey: flag(message.ctrlKey),
        altKey: flag(message.altKey), metaKey: flag(message.metaKey), repeat: flag(message.repeat) } : null;
    default: return null;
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

// 框架和应用不同源，不准弹窗、表单和跳转，只运行程序自己的桥接脚本（见 mailDocument）。链接没有 href、没有 srcset，
// 浏览器的中键、拖放或菜单都不会把应用内页面导向邮件目标；点击、右键、按键由桥接脚本转来，这里核对来源和令牌后处理。
function SafeLetter({ prepared, mailId }: { prepared: MailDocument; mailId?: number }) {
  const { t } = useTranslation();
  const frame = useRef<HTMLIFrameElement>(null);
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
      sendImages(frame.current, prepared.channel, "cid", ready);
    } catch (e) {
      setInline({ prepared, ready, loading: false, error: toAppError(e).message });
    }
  }
  const inlineRef = useRef(inlineNow);
  inlineRef.current = inlineNow;
  useEffect(() => () => {
    if (run.current) { run.current.aborted = true; run.current = null; }
  }, [prepared]);
  // 框架加载好以后把已经补回来的图片整份发过去（加载完成前发的可能落空）
  const attach = useCallback(() => {
    const box = frame.current;
    if (run.current?.prepared === prepared) sendImages(box, prepared.channel, "image", run.current.ready);
    if (inlineRef.current?.prepared === prepared) sendImages(box, prepared.channel, "cid", inlineRef.current.ready);
  }, [prepared]);
  // 桥接脚本转来的操作。只认这个框架发来、带着这封邮件令牌的消息；框架里的脚本只认真实的用户操作
  useEffect(() => {
    const receive = (event: MessageEvent) => {
      const box = frame.current;
      if (!box || event.source !== box.contentWindow) return;
      const message = bridgeMessage(event.data, prepared);
      if (!message) return;
      if (message.kind === "open") openMailLink(prepared.links[message.link]);
      else if (message.kind === "menu") {
        // 菜单关掉以后焦点回到框架里的这个链接。焦点离开框架时，有的浏览器会清掉框架里的焦点，所以让框架里的脚本重新聚焦它
        const outer = box.getBoundingClientRect(), link = message.link;
        show(prepared.links[link], outer.left + message.x, outer.top + message.y, () => {
          box.focus({ preventScroll: true });
          box.contentWindow?.postMessage({ fm: prepared.channel, kind: "focus", link }, "*");
        });
      } else {
        // 正文框架里的按键到不了窗口：交给快捷键分发器，区域算阅读窗格，J、K、U、Delete 这些照样起作用。
        // 链接上的回车、菜单键框架里已经处理了，不会转过来；方向键只在邮件列表里登记，⌘C、⌘A 在阅读窗格匹配不到快捷键，
        // 框架里照常滚动、复制、全选正文
        const { key, code, shiftKey, ctrlKey, altKey, metaKey, repeat } = message;
        dispatchShortcut(new KeyboardEvent("keydown", { key, code, shiftKey, ctrlKey, altKey, metaKey, repeat, cancelable: true }), "reader");
      }
    };
    window.addEventListener("message", receive);
    return () => window.removeEventListener("message", receive);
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
          sendImages(frame.current, prepared.channel, "image", [[index, data]]);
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
    <iframe ref={frame} title={t("mail.formattedBody")} sandbox="allow-scripts" referrerPolicy="no-referrer"
      onLoad={attach} srcDoc={prepared.srcDoc} className="min-h-0 w-full flex-1 border-0 bg-white" />
    {menu}
    <MailLinkList links={prepared.links} more={prepared.moreLinks} />
  </>;
}
