import { useRef, useState } from "react";
import { ChevronRight, Loader2, Plus, Search, Server, ShieldCheck, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { useReturnFocus } from "@/hooks/useReturnFocus";
import { useServers } from "@/hooks/useServers";
import type { ServerDto } from "@/ipc";
import { errorMessage } from "@/lib/errors";
import relay from "../../../shared/apple-private-mail.json";
import { AliasBookPanel } from "@/features/aliases/AliasBook";
import { ServerEditor } from "./ServerEditor";

export function ServerManager({ onClose, onReturnFocus }: { onClose(): void; onReturnFocus(): void }) {
  const { t } = useTranslation();
  const query = useServers();
  const [editor, setEditor] = useState<"new" | "apple" | ServerDto | null>(null);
  const [busy, setBusy] = useState(false);
  const [term, setTerm] = useState("");
  const search = useRef<HTMLInputElement>(null);
  // 关掉以后焦点回到打开前的位置；那里已经不在了，再回到 onReturnFocus 指定的按钮
  const returnFocus = useReturnFocus(true, onReturnFocus);
  const servers = query.data ?? [];
  const needle = term.trim().toLowerCase();
  const appleEntry = [...relay.domains, "icloud.com", t("appleMail.search"), t("appleMail.title")].some((v) => v.toLowerCase().includes(needle));
  const listed = servers.filter((s) =>
    [s.name, s.host, s.smtp?.host ?? "", ...s.domains, ...(s.host.toLowerCase() === "imap.mail.me.com" ? ["apple 苹果 icloud 主邮箱"] : [])].some((value) => value.toLowerCase().includes(needle)),
  );

  return (
    <Dialog open onOpenChange={(open) => { if (!open && !busy) onClose(); }}>
      <DialogContent showCloseButton={false}
        className="flex max-h-[min(90dvh,720px)] flex-col gap-0 overflow-hidden p-0 sm:max-w-[740px]"
        onPointerDownOutside={(event) => { if (editor !== null) event.preventDefault(); }}
        onCloseAutoFocus={returnFocus}
        onOpenAutoFocus={(event) => { if (search.current) { event.preventDefault(); search.current.focus(); } }}
      >
        <header className="flex shrink-0 items-start gap-3 border-b px-5 py-4">
          <div className="grid size-9 shrink-0 place-items-center rounded-lg border border-primary/20 bg-primary/8 text-primary">
            <Server className="size-[18px]" />
          </div>
          <div className="min-w-0 flex-1">
            <DialogTitle className="text-[16px] font-semibold leading-5">
              {t(editor === null ? "serverManager.title" : editor === "apple" ? "appleMail.title" : editor === "new" ? "serverManager.new" : "serverManager.edit")}
            </DialogTitle>
            <DialogDescription className="mt-1 text-xs leading-snug">
              {t(editor === null ? "serverManager.intro" : editor === "apple" ? "appleMail.directoryIntro" : "serverManager.handshakeNote")}
            </DialogDescription>
          </div>
          <Button variant="ghost" size="icon-sm" aria-label={t("common.close")}
            disabled={busy} onClick={onClose}><X /></Button>
        </header>
        {/* 苹果隐藏地址是别名簿里的一类：这里打开的就是按苹果类型筛选的别名簿 */}
        {editor === "apple" ? <AliasBookPanel initial={{ kind: "apple" }} onBack={() => setEditor(null)} onOpen={onClose} /> : editor !== null ? (
          <ServerEditor key={editor === "new" ? "new" : editor.id}
            initial={editor === "new" ? null : editor}
            accountCount={editor === "new" ? 0 : (servers.find((s) => s.id === editor.id)?.accountCount ?? editor.accountCount)}
            busy={busy} setBusy={setBusy} onBack={() => setEditor(null)} />
        ) : (
          <>
            <div className="flex shrink-0 items-center gap-3 px-5 py-3">
              <div className="relative min-w-0 flex-1">
                <Search aria-hidden className="pointer-events-none absolute top-2 left-2.5 size-4 text-muted-foreground" />
                <Input ref={search} className="pl-8 text-[13px]!" type="search" value={term} onChange={(e) => setTerm(e.target.value)}
                  placeholder={t("serverManager.search")} aria-label={t("serverManager.search")} />
              </div>
              <Button size="sm" onClick={() => setEditor("new")}><Plus />{t("serverManager.new")}</Button>
            </div>
            <div className="scroll-thin min-h-0 overflow-y-auto px-5 pb-2">
              {query.isPending ? (
                <p role="status" className="flex justify-center gap-2 py-12 text-muted-foreground"><Loader2 className="size-4 animate-spin" />{t("serverManager.loading")}</p>
              ) : query.isError ? (
                <div role="alert" className="space-y-2 py-8 text-center text-sm text-destructive">
                  <p>{errorMessage(query.error)}</p>
                  <Button variant="outline" size="sm" onClick={() => void query.refetch()}>{t("common.retry")}</Button>
                </div>
              ) : !appleEntry && listed.length === 0 ? (
                <div className="grid place-items-center gap-2 py-12 text-center">
                  <Server className="mb-1 size-6 text-muted-foreground" />
                  <p className="text-[13px] font-medium">{t(servers.length ? "serverManager.noMatch" : "serverManager.empty")}</p>
                  {servers.length > 0 && <Button variant="outline" size="sm" onClick={() => setTerm("")}>{t("accounts.clearSearch")}</Button>}
                </div>
              ) : (
                <>
                  <div aria-hidden className="hidden grid-cols-[1.1fr_1fr_1fr_14px] gap-4 border-b py-2 text-[11px] font-medium text-muted-foreground sm:grid">
                    <span>{t("serverManager.identity")}</span><span>{t("serverManager.imap")}</span><span>{t("serverManager.smtp")}</span>
                  </div>
                  <ul className="divide-y">
                    {listed.map((item) => (
                      <li key={item.id}>
                        <button type="button" onClick={() => setEditor(item)}
                          className="group grid w-full grid-cols-[1fr_14px] items-center gap-x-3 gap-y-1.5 rounded-sm py-3 text-left hover:bg-muted/50 focus-visible:bg-muted/60 focus-visible:outline-ring sm:grid-cols-[1.1fr_1fr_1fr_14px] sm:gap-4">
                          <span className="min-w-0">
                            <span className="block truncate text-[13px] font-semibold">{item.name}</span>
                            <span title={item.domains.join("、")} className="block truncate font-mono text-[11px] text-muted-foreground">
                              {item.domains.join(" · ") || t("serverManager.manual")}
                            </span>
                          </span>
                          <EndpointSummary endpoint={item} />
                          <EndpointSummary endpoint={item.smtp} />
                          <ChevronRight className="col-start-2 row-start-1 size-3.5 text-faint group-hover:text-primary sm:col-start-4" />
                        </button>
                      </li>
                    ))}
                  </ul>
                  {appleEntry && <button type="button" className="my-2 flex w-full items-center gap-3 rounded-lg border border-dashed border-primary/30 bg-primary/[0.035] px-3 py-2.5 text-left hover:bg-primary/[0.07]" onClick={() => setEditor("apple")}>
                    <ShieldCheck className="size-[18px] shrink-0 text-primary" />
                    <span className="min-w-0 flex-1"><span className="block text-[13px] font-semibold">{t("appleMail.title")}</span>
                    <span className="block text-[11px] text-muted-foreground">{t("appleMail.summary")}</span></span>
                    <ChevronRight className="size-3.5 text-faint" /></button>}
                </>
              )}
            </div>
            <footer className="flex shrink-0 items-center justify-between border-t bg-muted/30 px-5 py-2.5 text-[11.5px] text-muted-foreground">
              <span>{t("serverManager.total", { count: servers.length })} · {t("appleMail.oneRelay")}</span>
              <span>{t("serverManager.listHint")}</span>
            </footer>
          </>
        )}
      </DialogContent>
    </Dialog>
  );
}

function EndpointSummary({ endpoint }: { endpoint: ServerDto["smtp"] }) {
  const { t } = useTranslation();
  return endpoint ? (
    <span className="hidden min-w-0 sm:block">
      <span className="block truncate font-mono text-[12px]" title={endpoint.host}>{endpoint.host}</span>
      <span className="text-[11px] text-muted-foreground">
        <span className="font-mono tabular-nums">{endpoint.port}</span> · {t(`security.${endpoint.security}`)}
      </span>
    </span>
  ) : <span className="hidden text-[12px] text-muted-foreground sm:block">{t("serverManager.notEnabled")}</span>;
}
