import { useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { ArrowLeft, Languages, LoaderCircle } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger } from "@/components/ui/dialog";
import { api, isTauri, type MailRow } from "@/ipc";
import { isMac } from "@/lib/platform";
import { showError, toAppError } from "@/lib/errors";

const localChoiceKey = "freemail.translation.loopback-v1";
function remembersLocal() { try { return localStorage.getItem(localChoiceKey) === "yes"; } catch { return false; } }

// 每封邮件单独挂载；译文仅在其阅读期间留在内存，不覆盖原文，不触发收信、转发或自动网络调用。
export function MailTranslation({ row }: { row: MailRow }) {
  const [open, setOpen] = useState(false);
  const [pending, setPending] = useState(false);
  const [output, setOutput] = useState("");
  const [failure, setFailure] = useState<{ code: string; message: string } | null>(null);
  const [engine, setEngine] = useState<"apple" | "local">("apple");
  const gate = useRef(false);
  const info = useQuery({ queryKey: ["mail-content", row.id], queryFn: () => api.mailContent(row.id), enabled: open, staleTime: 10000, gcTime: 0 });

  async function translate(using: "apple" | "local") {
    if (gate.current) return;
    gate.current = true; setPending(true); setFailure(null); setEngine(using);
    try {
      const result = await (using === "apple" ? api.mailTranslate(row.id) : api.mailTranslateLocal(row.id));
      try {
        if (using === "local") localStorage.setItem(localChoiceKey, "yes");
        else localStorage.removeItem(localChoiceKey);
      } catch { /* 本次仍可阅读。 */ }
      setOutput(result);
    } catch (e) { setFailure(toAppError(e)); }
    finally { setPending(false); gate.current = false; }
  }
  function enter() {
    if (output || pending || failure) return;
    if (isTauri && remembersLocal()) void translate("local");
    else if (!isTauri || isMac) void translate("apple");
  }
  const needModel = failure?.code === "translation_languages_missing";
  return <Dialog open={open} onOpenChange={(next) => { setOpen(next); if (next) enter(); }}>
    <DialogTrigger asChild><Button type="button" size="sm" variant="ghost" title={remembersLocal() ? "使用本机 LibreTranslate 翻译正文" : "将当前邮件的英文正文译为简体中文"}><Languages />翻译成中文</Button></DialogTrigger>
    <DialogContent className="flex max-h-[85dvh] min-h-0 flex-col gap-3 sm:max-w-2xl">
      <DialogHeader>
        <DialogTitle>邮件译文 <span className="ms-2 text-xs font-normal text-muted-foreground">英语 → 简体中文</span></DialogTitle>
        <DialogDescription className="truncate" title={row.subject}>{row.subject || "（无主题）"}</DialogDescription>
      </DialogHeader>
      {(info.data?.legacy || info.data?.complete === false) && <p className="text-xs text-muted-foreground">仅翻译当前已保存的正文；旧版缓存或部分正文可能缺少内容。</p>}
      {pending ? <p role="status" className="flex items-center gap-2 py-5 text-sm"><LoaderCircle className="size-4 animate-spin" />正在本机翻译邮件正文…</p>
        : output ? <><div lang="zh-CN" className="scroll-thin min-h-0 flex-1 overflow-auto border-y py-3 text-sm leading-7 whitespace-pre-wrap select-text [overflow-wrap:anywhere]">{output}</div>
          <p className="text-xs text-muted-foreground">{isTauri ? (engine === "apple" ? "由苹果设备端翻译" : "由本机 LibreTranslate 翻译") : "浏览器预览 · 示例译文"}，原邮件保持不变。</p></>
        : <div className="space-y-3 overflow-auto">
          {failure && <p role="alert" className="text-sm leading-6">{failure.message}</p>}
          {needModel && <Button size="sm" variant="outline" onClick={() => void api.mailTranslationSettings().catch(showError)}>打开「语言与地区」</Button>}
          {failure && isMac && <Button size="sm" variant="outline" className="ms-1" onClick={() => void translate("apple")}>{engine === "apple" ? "重试系统翻译" : "改用系统翻译"}</Button>}
          <div className="space-y-2 rounded-md border bg-muted/25 p-3 text-xs leading-5 text-muted-foreground">
            <p className="font-medium text-foreground">本机翻译服务（可选）</p>
            <p>如果已自行部署 LibreTranslate，可将这封邮件的文字发送到本机 <code>127.0.0.1:15000</code>。成功后，下次点翻译会继续使用此本机服务，不会访问公共翻译网站。</p>
            <details><summary className="cursor-pointer text-primary">如何准备本机服务</summary><p className="mt-1">安装 LibreTranslate 后，在终端运行：</p>
              <code className="block break-all select-all">libretranslate --host 127.0.0.1 --port 15000 --load-only en,zh</code></details>
            <Button size="sm" variant="outline" onClick={() => void translate("local")}>用本机服务翻译此邮件</Button>
          </div>
        </div>}
      <div className="flex justify-end"><Button variant="outline" size="sm" onClick={() => setOpen(false)}><ArrowLeft />返回原文</Button></div>
    </DialogContent>
  </Dialog>;
}
