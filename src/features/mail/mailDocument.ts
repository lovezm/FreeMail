// 邮件内容只作为沙箱框架的 srcDoc，原始 DOM 从不挂在应用页面上。框架和应用不同源（sandbox 只给 allow-scripts，
// 不给 allow-same-origin），框架里能运行的只有程序自己的桥接脚本（内容安全策略按每封随机的令牌放行它），
// 邮件里的脚本在净化时就去掉了，漏网的也会被策略挡住；即使哪一层失守，框架里的东西也碰不到应用页面和后端接口。
import DOMPurify from "dompurify";
import { publicMailUrl } from "@/lib/mailUrl";
import type { InlineMailImage } from "@/ipc";

const tags = ("html head body style div span p a img picture br hr table caption colgroup col thead tbody tfoot tr th td " +
  "b strong u i em strike s del ins mark small big font center h1 h2 h3 h4 h5 h6 blockquote pre code kbd samp " +
  "ul ol li dl dt dd figure figcaption article aside header footer main section address sub sup time wbr bdi bdo").split(" ");
const attrs = ("class id title style dir lang align valign bgcolor color face size width height border cellspacing cellpadding " +
  "colspan rowspan scope start type reversed nowrap alt src href").split(" ");
const policy = (nonce: string) => `default-src 'none'; script-src 'nonce-${nonce}'; style-src 'unsafe-inline'; img-src data:; font-src 'none'; ` +
  "frame-src 'none'; object-src 'none'; connect-src 'none'; form-action 'none'; base-uri 'none'";
export const MAX_REMOTE_IMAGES = 20;
/** 缓存里没有的内嵌图片最多补这么多张（和后端一致） */
export const MAX_MISSING_CIDS = 40;
const MAX_LINKS = 50;
export interface MailDocument {
  srcDoc: string; links: string[]; moreLinks: boolean; images: string[]; moreImages: boolean;
  /** 这封邮件的随机令牌：内容安全策略只放行带它的桥接脚本，框架发来的消息也要带着它 */
  channel: string;
  /** 正文引用了、缓存里却没有的内嵌图片（去重）。对应的 img 标着 data-fm-cid 序号，补回来以后按序号填上 */
  missingCids: string[];
}
export function isRasterData(value: string | null): value is string {
  return !!value && /^data:image\/(?:png|gif|jpe?g|webp|avif);base64,[A-Za-z0-9+/]/i.test(value);
}
function cidKey(value: string): string {
  try { return decodeURIComponent(value.replace(/^cid:/i, "")).trim().replace(/^<([^<>]+)>$/, "$1"); } catch { return ""; }
}
/** 框架里的桥接脚本发给外层的消息。link 是 data-fm-link 序号，x、y 是框架视口里的坐标 */
export type BridgeMessage =
  | { fm: string; kind: "open"; link: number }
  | { fm: string; kind: "menu"; link: number; x: number; y: number }
  | { fm: string; kind: "key"; key: string; code: string; shiftKey: boolean; ctrlKey: boolean; altKey: boolean; metaKey: boolean; repeat: boolean };

/**
 * 框架里唯一能运行的脚本。外层挂进框架的监听在 WebKit（macOS 上的 WKWebView）里不会触发，所以点击、右键、按键
 * 都由它在框架里接住，用 postMessage 交给外层；外层核对来源和令牌以后才打开链接、弹菜单、交给快捷键分发器。
 * 只认真实的用户操作（isTrusted），链接没有 href，框架自己不会跳走。外层送来的补图只认四种位图的 data: 地址；
 * 链接菜单关掉以后外层让它把焦点放回那个链接。文件或链接拖到正文上时拦下，不让框架被导航过去。
 */
const BRIDGE = `(() => {
  "use strict";
  const up = window.parent, token = __TOKEN__;
  const send = (message) => { message.fm = token; up.postMessage(message, "*"); };
  const linkOf = (event) => {
    const node = event.target, element = node && node.nodeType === 1 ? node : node && node.parentElement;
    return element && element.closest ? element.closest("a[data-fm-link]") : null;
  };
  const index = (link) => Number(link.getAttribute("data-fm-link"));
  for (const type of ["click", "auxclick", "contextmenu", "dragstart", "keydown"]) document.addEventListener(type, (event) => {
    const link = linkOf(event);
    if (!link) return;
    const key = event.key;
    if (type === "keydown" && !(key === "Enter" || key === "ContextMenu" || (event.shiftKey && key === "F10"))) return;
    event.preventDefault(); event.stopPropagation();
    if (!event.isTrusted) return;
    if (type === "contextmenu" || (type === "keydown" && key !== "Enter")) {
      const box = link.getBoundingClientRect();
      send(type === "keydown" ? { kind: "menu", link: index(link), x: box.left + 4, y: box.bottom } : { kind: "menu", link: index(link), x: event.clientX, y: event.clientY });
    } else if ((type === "click" && event.button === 0 && !event.ctrlKey) || (type === "keydown" && !event.repeat)) {
      send({ kind: "open", link: index(link) });
    }
  }, true);
  for (const type of ["dragover", "drop"]) document.addEventListener(type, (event) => {
    event.preventDefault();
    if (event.dataTransfer) event.dataTransfer.dropEffect = "none";
  }, true);
  document.addEventListener("keydown", (event) => {
    if (!event.isTrusted || event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
    send({ kind: "key", key: event.key, code: event.code, shiftKey: event.shiftKey, ctrlKey: event.ctrlKey, altKey: event.altKey, metaKey: event.metaKey, repeat: event.repeat });
  });
  const raster = new RegExp("^data:image/(?:png|gif|jpe?g|webp|avif);base64,[A-Za-z0-9+/]", "i");
  window.addEventListener("message", (event) => {
    const data = event.data;
    if (event.source !== up || !data || data.fm !== token) return;
    if (data.kind === "focus") {
      const link = document.querySelector('a[data-fm-link="' + Number(data.link) + '"]');
      if (link) link.focus({ preventScroll: true });
      return;
    }
    if (data.kind !== "fill" || !Array.isArray(data.images)) return;
    const attribute = data.target === "cid" ? "data-fm-cid" : "data-fm-image";
    for (const entry of data.images) {
      if (!Array.isArray(entry) || typeof entry[1] !== "string" || !raster.test(entry[1])) continue;
      for (const image of document.querySelectorAll("img[" + attribute + "]")) {
        if (image.getAttribute(attribute) === String(entry[0]) && !image.hasAttribute("src")) image.setAttribute("src", entry[1]);
      }
    }
  });
})();`;

function randomToken(): string {
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) => byte.toString(16).padStart(2, "0")).join("");
}

export function mailDocument(raw: string, inlineImages: InlineMailImage[] = []): MailDocument | null {
  if (!DOMPurify.isSupported) return null;
  let tagsSeen = 0;
  for (let i = raw.indexOf("<"); i >= 0; i = raw.indexOf("<", i + 1)) if (++tagsSeen > 60000) return null;
  try {
    // 模板的所有者是惰性文档；即使净化前解析到 img/link/iframe 也不连网。
    const inert = document.createElement("template").content.ownerDocument;
    const doc = inert.createElement("html");
    doc.innerHTML = raw;
    DOMPurify.sanitize(doc, { IN_PLACE: true, WHOLE_DOCUMENT: true, ALLOWED_TAGS: tags, ALLOWED_ATTR: attrs,
      ALLOW_DATA_ATTR: false, ALLOW_ARIA_ATTR: false });
    const links = new Map<string, number>(), images = new Map<string, number>();
    const local = new Map(inlineImages.filter(i => isRasterData(i.dataUrl)).map(i => [cidKey(i.cid), i.dataUrl]));
    let moreLinks = false, moreImages = false;
    const missing = new Map<string, number>();
    // 先移除所有 href/src，只给净化后的节点分配程序自己的序号。DOM 中没有可直接导航的 URL。
    for (const node of Array.from(doc.querySelectorAll("[href]"))) {
      const url = publicMailUrl(node.getAttribute("href")); node.removeAttribute("href");
      if (node.localName !== "a" || !url) continue;
      if (!links.has(url) && links.size >= MAX_LINKS) { moreLinks = true; continue; }
      if (!links.has(url)) links.set(url, links.size);
      node.setAttribute("data-fm-link", String(links.get(url))); node.setAttribute("role", "link");
      node.setAttribute("tabindex", "0"); node.setAttribute("title", url); node.setAttribute("draggable", "false");
    }
    for (const node of Array.from(doc.querySelectorAll("[src]"))) {
      const src = node.getAttribute("src") || ""; node.removeAttribute("src");
      if (node.localName !== "img") continue;
      if (isRasterData(src)) { node.setAttribute("src", src); continue; }
      if (/^cid:/i.test(src)) {
        const key = cidKey(src);
        const data = local.get(key);
        if (data) node.setAttribute("src", data);
        else if (key && (missing.has(key) || missing.size < MAX_MISSING_CIDS)) {
          if (!missing.has(key)) missing.set(key, missing.size);
          node.setAttribute("data-fm-cid", String(missing.get(key)));
        }
        continue;
      }
      const url = publicMailUrl(src); if (!url) continue;
      if (!images.has(url) && images.size >= MAX_REMOTE_IMAGES) { moreImages = true; continue; }
      if (!images.has(url)) images.set(url, images.size);
      node.setAttribute("data-fm-image", String(images.get(url)));
    }
    const channel = randomToken();
    const metadata = `<meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${policy(channel)}"><script nonce="${channel}">${BRIDGE.replace("__TOKEN__", JSON.stringify(channel))}</script><meta name="referrer" content="no-referrer"><meta name="format-detection" content="telephone=no,date=no,address=no,email=no,url=no"><style>html{overflow-wrap:anywhere}body{margin:0;color:#1c222b;background:white;font:15px/1.55 system-ui,sans-serif}img,table{max-width:100%}pre{white-space:pre-wrap}a[data-fm-link]{cursor:pointer;color:#245c9c;text-decoration:underline}a[data-fm-link]:focus-visible{outline:2px solid #245c9c}</style>`;
    const head = doc.querySelector("head"); if (!head || !doc.querySelector("body")) return null;
    head.insertAdjacentHTML("afterbegin", metadata);
    return {
      srcDoc: "<!doctype html>" + doc.outerHTML, links: [...links.keys()],
      images: [...images.keys()], moreLinks, moreImages, missingCids: [...missing.keys()], channel,
    };
  } catch { return null; }
}
