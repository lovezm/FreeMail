// 邮件内容仅作为无脚本沙箱的 srcDoc。原始 DOM 从不挂在应用页面上。
import DOMPurify from "dompurify";
import { publicMailUrl } from "@/lib/mailUrl";
import type { InlineMailImage } from "@/ipc";

const tags = ("html head body style div span p a img picture br hr table caption colgroup col thead tbody tfoot tr th td " +
  "b strong u i em strike s del ins mark small big font center h1 h2 h3 h4 h5 h6 blockquote pre code kbd samp " +
  "ul ol li dl dt dd figure figcaption article aside header footer main section address sub sup time wbr bdi bdo").split(" ");
const attrs = ("class id title style dir lang align valign bgcolor color face size width height border cellspacing cellpadding " +
  "colspan rowspan scope start type reversed nowrap alt src href").split(" ");
const policy = "default-src 'none'; script-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src 'none'; " +
  "frame-src 'none'; object-src 'none'; connect-src 'none'; form-action 'none'; base-uri 'none'";
export const MAX_REMOTE_IMAGES = 20;
/** 缓存里没有的内嵌图片最多补这么多张（和后端一致） */
export const MAX_MISSING_CIDS = 40;
const MAX_LINKS = 50;
export interface MailDocument {
  srcDoc: string; links: string[]; moreLinks: boolean; images: string[]; moreImages: boolean;
  /** 正文引用了、缓存里却没有的内嵌图片（去重）。对应的 img 标着 data-fm-cid 序号，补回来以后按序号填上 */
  missingCids: string[];
}
export function isRasterData(value: string | null): value is string {
  return !!value && /^data:image\/(?:png|gif|jpe?g|webp|avif);base64,[A-Za-z0-9+/]/i.test(value);
}
function cidKey(value: string): string {
  try { return decodeURIComponent(value.replace(/^cid:/i, "")).trim().replace(/^<([^<>]+)>$/, "$1"); } catch { return ""; }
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
    const metadata = `<meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${policy}"><meta name="referrer" content="no-referrer"><meta name="format-detection" content="telephone=no,date=no,address=no,email=no,url=no"><style>html{overflow-wrap:anywhere}body{margin:0;color:#1c222b;background:white;font:15px/1.55 system-ui,sans-serif}img,table{max-width:100%}pre{white-space:pre-wrap}a[data-fm-link]{cursor:pointer;color:#245c9c;text-decoration:underline}a[data-fm-link]:focus-visible{outline:2px solid #245c9c}</style>`;
    const head = doc.querySelector("head"); if (!head || !doc.querySelector("body")) return null;
    head.insertAdjacentHTML("afterbegin", metadata);
    return { srcDoc: "<!doctype html>" + doc.outerHTML, links: [...links.keys()], images: [...images.keys()], moreLinks, moreImages, missingCids: [...missing.keys()] };
  } catch { return null; }
}
