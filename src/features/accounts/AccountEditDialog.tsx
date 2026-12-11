import { useEffect, useId, useRef, useState, type Ref, type RefObject } from "react";
import { Copy, Eye, EyeOff, KeyRound, Loader2 } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { useAccounts } from "@/hooks/useAccounts";
import { useGroups } from "@/hooks/useGroups";
import { useReturnFocus } from "@/hooks/useReturnFocus";
import { useServers } from "@/hooks/useServers";
import { api, type AccountDto, type AccountEdit, type AccountSecrets } from "@/ipc";
import { toAppError } from "@/lib/errors";
import { usesMicrosoftMail } from "@/lib/microsoftMail";
import { useTasks } from "@/stores/tasks";
import type { AccountEditorFocus } from "@/stores/ui";
import { copyFourPart } from "./accountExport";
import { MicrosoftTokenPanel } from "./MicrosoftTokenPanel";

const labelClass = "text-xs font-medium";
const hintClass = "text-[11.5px] leading-relaxed text-muted-foreground";
const inputClass = "font-mono text-[12px]! select-text";
const selectClass = "h-8 min-w-0 rounded-lg border border-input bg-popover px-2 text-sm outline-none focus-visible:ring-2 focus-visible:ring-ring";

interface FieldProps {
  label: string;
  value: string;
  onChange?(value: string): void;
  masked?: boolean;
  multiline?: boolean;
  hint?: string;
  placeholder?: string;
  /** 单行输入框的引用，用来把焦点直接放进去 */
  inputRef?: Ref<HTMLInputElement>;
}

function CredentialField({ label, value, onChange, masked, multiline, hint, placeholder, inputRef }: FieldProps) {
  const id = useId();
  const props = {
    id, value, placeholder, readOnly: !onChange, spellCheck: false,
    autoComplete: "off", autoCapitalize: "none", autoCorrect: "off",
    "aria-describedby": hint ? id + "-hint" : undefined,
    onChange: (event: React.ChangeEvent<HTMLInputElement | HTMLTextAreaElement>) => onChange?.(event.target.value),
  };
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(value);
      toast.success(label + "已复制到剪贴板");
    } catch {
      toast.error("未写入剪贴板，请选中字段内容后手动复制");
    }
  };
  return <div className="grid min-w-0 gap-1">
    <label htmlFor={id} className={labelClass}>{label}</label>
    <div className="flex items-start gap-1.5">
      {multiline && !masked
        ? <textarea {...props} rows={2} className={`scroll-thin min-h-14 w-full min-w-0 resize-y rounded-lg border border-input bg-transparent px-2.5 py-1.5 leading-[1.45] outline-none focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/50 ${inputClass}`} />
        : <Input {...props} ref={inputRef} type={masked ? "password" : "text"} className={inputClass} />}
      <Button type="button" size="icon" variant="outline" disabled={!value} aria-label={"复制" + label} title={"复制" + label} onClick={() => void copy()}><Copy /></Button>
    </div>
    {hint && <p id={id + "-hint"} className={hintClass}>{hint}</p>}
  </div>;
}

type Load = { state: "loading" | "failed" } | { state: "ready"; id: number; secrets: AccountSecrets };

/** `focus` 为 password 时（中栏的「修改密码」），凭据读完就把焦点放进密码框并选中原值。 */
export function AccountEditDialog({ accountId, focus = null, onClose }: { accountId: number; focus?: AccountEditorFocus | null; onClose(): void }) {
  const accounts = useAccounts();
  const account = accounts.data?.find(item => item.id === accountId);
  const [attempt, setAttempt] = useState(0);
  const [load, setLoad] = useState<Load>({ state: "loading" });
  const submitting = useRef(false);
  const title = useRef<HTMLHeadingElement>(null);
  // 关掉以后焦点还给打开它的地方（侧栏的账号列表，或者中栏的「修改密码」）；那里已经不在了
  // （比如保存以后开始检测，按钮收起了），退回侧栏里这个账号所在的列表
  const returnFocus = useReturnFocus(true, () => document.querySelector<HTMLElement>('[role="option"][data-account-id="' + accountId + '"]')
    ?.closest<HTMLElement>('[role="listbox"]')?.focus({ preventScroll: true }));
  useEffect(() => {
    let active = true;
    // 不走 React Query / 全局仓库。延至微任务以排除 StrictMode 已取消的首次挂载。
    void (async () => {
      await Promise.resolve();
      if (!active) return;
      setLoad({ state: "loading" });
      try {
        const secrets = await api.accountSecrets(accountId);
        if (active) setLoad({ state: "ready", id: accountId, secrets });
      } catch {
        if (active) setLoad({ state: "failed" });
      }
    })();
    return () => { active = false; };
  }, [accountId, attempt]);

  const missing = accounts.isSuccess && !account;
  const failed = load.state === "failed" || (accounts.isError && !account);
  const close = () => { if (!submitting.current) onClose(); };
  return <Dialog open onOpenChange={open => { if (!open) close(); }}>
    <DialogContent showCloseButton={false} className="flex max-h-[90dvh] flex-col gap-0 overflow-hidden p-0 sm:max-w-[550px]"
      onOpenAutoFocus={e => { e.preventDefault(); title.current?.focus(); }}
      onCloseAutoFocus={returnFocus}>
      <div className="airmail-stripe h-[3px] shrink-0" aria-hidden="true" />
      <DialogHeader className="shrink-0 gap-1 border-b px-5 py-3">
        <DialogTitle ref={title} tabIndex={-1} className="flex items-center gap-2 text-[15px] font-semibold outline-none"><KeyRound className="size-4 text-primary" />编辑邮箱账号</DialogTitle>
        <DialogDescription className="text-xs">查看或修改这台设备上保存的账号资料和登录凭据。</DialogDescription>
      </DialogHeader>
      {!missing && account && load.state === "ready" && load.id === accountId
        ? <Editor key={accountId} account={account} secrets={load.secrets} submitting={submitting} close={close} focus={focus} />
        : <div className="grid gap-4 px-5 py-4">
          <p role={failed || missing ? "alert" : "status"} className="text-sm">{missing ? "该账号已被移除，请关闭窗口。" : failed ? "读取本机账号资料或凭据失败，请检查本机密钥存储后重试。" : "正在读取本机凭据…"}</p>
          <div className="flex justify-end gap-2"><Button variant="outline" onClick={close}>取消</Button>
            {failed && !missing && <Button onClick={() => { setLoad({ state: "loading" }); setAttempt(n => n + 1); if (accounts.isError) void accounts.refetch(); }}>重试</Button>}
          </div>
        </div>}
    </DialogContent>
  </Dialog>;
}

function Editor({ account, secrets, submitting, close, focus }: {
  account: AccountDto; secrets: AccountSecrets; submitting: RefObject<boolean>; close(): void; focus: AccountEditorFocus | null;
}) {
  const groups = useGroups();
  const servers = useServers();
  const [original] = useState(account);
  const microsoft = original.provider === "microsoft";
  const [password, setPassword] = useState(secrets.password ?? "");
  const [savedToken, setSavedToken] = useState(secrets.refreshToken ?? "");
  const [token, setToken] = useState(savedToken);
  const [tokenReadFailed, setTokenReadFailed] = useState(false);
  const [verifying, setVerifying] = useState(false);
  const verifyingRef = useRef(false);
  const mounted = useRef(false);
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  // 凭据要读完才挂上这一块，读取期间焦点先停在标题上；挂上以后立刻移到密码框
  const passwordRef = useRef<HTMLInputElement>(null);
  const focusPassword = focus === "password";
  useEffect(() => {
    if (!focusPassword) return;
    passwordRef.current?.focus();
    passwordRef.current?.select();
  }, [focusPassword]);
  const [client, setClient] = useState(secrets.clientId ?? "");
  const [note, setNote] = useState(original.note ?? "");
  const [group, setGroup] = useState(original.groupId);
  const [server, setServer] = useState(original.serverId);
  const [login, setLogin] = useState(original.loginName ?? "");
  const [visible, setVisible] = useState(true);
  const [confirmedServer, setConfirmedServer] = useState("");
  const [busy, setBusy] = useState(false);
  const [copying, setCopying] = useState(false);
  const [error, setError] = useState("");

  const nextServer = servers.data?.find(s => s.id === server);
  const serverChanged = !microsoft && server !== original.serverId;
  const endpoint = nextServer && JSON.stringify([nextServer.id, nextServer.host, nextServer.port, nextServer.security, nextServer.acceptInvalidCerts]);
  const normalizedLogin = !login.trim() || login.trim().toLowerCase() === original.email.toLowerCase() ? null : login.trim();
  const noteValue = note.trim() || null;
  const clientValue = client.trim().toLowerCase();
  const clientChanged = microsoft && clientValue !== (secrets.clientId ?? "").toLowerCase();
  const passwordChanged = password !== (secrets.password ?? "");
  const tokenChanged = microsoft && token.trim() !== savedToken;
  const dirty = passwordChanged || tokenChanged || (clientChanged && !!(clientValue || original.clientId)) ||
    group !== original.groupId || serverChanged || normalizedLogin !== original.loginName || noteValue !== original.note;
  const validation =
    Array.from(note.trim()).length > 128 ? "备注最多 128 个字符。" :
    clientChanged && clientValue && !/^[\da-f]{8}(-[\da-f]{4}){3}-[\da-f]{12}$/.test(clientValue) ? "客户端 ID 应为形如 8-4-4-4-12 位十六进制数的标识。" :
    tokenChanged && (!token.trim() || /\s/.test(token.trim())) ? "刷新令牌不能为空或包含空白。" :
    !microsoft && !password && (passwordChanged || serverChanged || normalizedLogin !== original.loginName) ? "请输入邮箱密码或授权码。" : "";

  async function save() {
    if (submitting.current || verifyingRef.current || tokenReadFailed || !dirty || validation || (serverChanged && (!endpoint || confirmedServer !== endpoint))) return;
    submitting.current = true;
    setBusy(true);
    setError("");
    try {
      // 非凭据字段是旧命令要求的全量元数据；未编辑的字段沿用列表最新值。
      // 密码、令牌仅在确实更改时才提交，避免用打开窗口时的旧值覆盖后台已轮换的新令牌。
      const edit: AccountEdit = {
        groupId: group === original.groupId ? account.groupId : group,
        note: noteValue === original.note ? account.note : noteValue,
        serverId: microsoft ? null : serverChanged ? server : account.serverId,
        loginName: microsoft ? null : normalizedLogin === original.loginName ? account.loginName : normalizedLogin,
        clientId: microsoft ? (clientChanged ? clientValue || null : account.clientId) : null,
        ...(passwordChanged && { password }),
        ...(tokenChanged && { refreshToken: token.trim() }),
      };
      const { jobId } = await api.accountUpdate(original.id, edit);
      if (jobId) useTasks.getState().registerJob(jobId, 1);
      toast.success(jobId ? "账号已保存，正在重新验证登录" : "账号已保存");
      submitting.current = false;
      close();
    } catch (e) {
      const code = toAppError(e).code;
      setError(code === "invalid" ? "保存未完成，请检查账号字段、分组和邮局配置。" :
        code === "not_found" ? "账号或所选配置已被移除，请关闭后重新打开。" : "保存未完成，请检查本机数据库和密钥存储后再试。");
    } finally {
      submitting.current = false;
      setBusy(false);
    }
  }

  const validServers = servers.data?.filter(s => !usesMicrosoftMail("", s.host) && !s.domains.some(d => usesMicrosoftMail(d)));
  const serverHint = serverChanged && nextServer;
  return <form className="flex min-h-0 flex-col" autoComplete="off" onSubmit={e => { e.preventDefault(); void save(); }}>
    <div className="scroll-thin min-h-0 overflow-y-auto px-5 py-3">
      <fieldset disabled={busy || verifying} className="grid min-w-0 gap-3">
        <CredentialField label="邮箱账号" value={original.email} hint="邮箱地址用于关联本地邮件。要切换到其他邮箱，请另外添加账号。" />
        {microsoft && <MicrosoftTokenPanel id={original.id} dirty={dirty} hasToken={tokenReadFailed ? null : !!savedToken} verifying={verifying} copying={copying}
          begin={() => {
            if (submitting.current || verifyingRef.current) return false;
            verifyingRef.current = true; setVerifying(true); return true;
          }}
          syncToken={async () => {
            // 只在显式联网验证后重读该账号。轮换过的旧字段不能继续显示、复制或用于判断「已编辑」。
            try {
              const latest = (await api.accountSecrets(original.id)).refreshToken ?? "";
              if (mounted.current) { setSavedToken(latest); setToken(latest); setTokenReadFailed(false); }
            } catch {
              if (mounted.current) { setSavedToken(""); setToken(""); setTokenReadFailed(true); }
            }
          }}
          end={() => { verifyingRef.current = false; setVerifying(false); }}
        />}
        <div className="rounded-lg border bg-muted/20">
          <div className="flex items-center justify-between border-b px-3 py-1.5">
            <h3 className="text-xs font-semibold">{microsoft ? "微软账号凭据" : "邮局登录凭据"}</h3>
            <div className="flex items-center gap-1">
              {microsoft && <Button type="button" variant="outline" size="xs" disabled={dirty || busy || copying}
                title="将本机最新保存的四段式明文凭据复制到系统剪贴板"
                onClick={async () => {
                  setCopying(true);
                  try { await copyFourPart(original); } finally { setCopying(false); }
                }}>{copying ? <Loader2 className="animate-spin" /> : <Copy />}复制四段式</Button>}
              <Button type="button" variant="ghost" size="xs" onClick={() => setVisible(old => !old)}>{visible ? <EyeOff /> : <Eye />}{visible ? "隐藏凭据" : "显示凭据"}</Button>
            </div>
          </div>
          <div className="grid min-w-0 gap-2.5 p-3">
            {microsoft && dirty && <p className={hintClass}>有未保存的修改，请先保存再复制四段式。</p>}
            <CredentialField label="密码" value={password} onChange={setPassword} masked={!visible} inputRef={passwordRef}
              placeholder={microsoft ? "未保存密码" : "未保存密码或授权码"} hint={microsoft ? "微软登录使用令牌；此处仅展示或修改本机保存的密码。" : undefined} />
            {microsoft ? <>
              <CredentialField label="客户端 ID" value={client} onChange={setClient} masked={!visible} placeholder="使用内置应用"
                hint={original.clientId ? "更换应用时，请核对刷新令牌是否属于同一个应用；留空使用内置应用。" : "当前使用内置应用；上方显示实际标识，留空仍使用内置应用。"} />
              <CredentialField label="刷新令牌" value={token} onChange={setToken} masked={!visible} multiline placeholder={tokenReadFailed ? "请重新打开以读取最新值" : "未保存刷新令牌"} hint="这里显示保存在本机的刷新令牌；短期访问令牌不落盘。" />
              {tokenReadFailed && <p role="alert" className="text-xs text-destructive">未能读回最新凭据。已隐藏旧值；请关闭后重新打开编辑器。</p>}
            </> : <p className={hintClass}>此账号使用密码登录，不使用客户端 ID 和刷新令牌。</p>}
          </div>
        </div>
        {!microsoft && <div className="grid min-w-0 gap-2.5 sm:grid-cols-2">
          <label className="grid gap-1"><span className={labelClass}>登录名</span>
            <Input className={inputClass} spellCheck={false} autoComplete="off" value={login} placeholder={original.email} onChange={e => setLogin(e.target.value)} /></label>
          <label className="grid gap-1"><span className={labelClass}>使用邮局</span>
            <select className={selectClass} disabled={!servers.data} value={server ?? ""} onChange={e => { setServer(Number(e.target.value)); setConfirmedServer(""); }}>
              {server === null && <option value="">请选择邮局</option>}
              {server !== null && !validServers?.some(s => s.id === server) && <option value={server}>{original.serverName || "当前邮局"}</option>}
              {validServers?.map(s => <option key={s.id} value={s.id}>{s.name}</option>)}
            </select></label>
          {serverHint && <label className="flex items-start gap-2 rounded-md border bg-muted/35 p-2 text-xs sm:col-span-2">
            <input type="checkbox" className="mt-0.5 accent-primary" checked={confirmedServer === endpoint} onChange={e => setConfirmedServer(e.target.checked && endpoint ? endpoint : "")} />
            <span>我确认使用此账号密码连接新邮局 <bdi className="break-all font-mono">{serverHint.host}:{serverHint.port}</bdi> 重新验证登录。</span>
          </label>}
        </div>}
        <div className="grid min-w-0 gap-2.5 sm:grid-cols-[1fr_1.65fr]">
          <label className="grid gap-1"><span className={labelClass}>所属分组</span>
            <select className={selectClass} disabled={!groups.data} value={group ?? ""} onChange={e => setGroup(e.target.value === "" ? null : Number(e.target.value))}>
              <option value="">未分组</option>{group !== null && !groups.data?.some(g => g.id === group) && <option value={group}>原分组</option>}
              {groups.data?.map(g => <option key={g.id} value={g.id}>{g.name}</option>)}
            </select></label>
          <label className="grid gap-1"><span className={labelClass}>备注</span>
            <Input autoComplete="off" value={note} placeholder="添加备注，方便查找" onChange={e => setNote(e.target.value)} /></label>
        </div>
        {(validation || error) && <p role="alert" className="text-xs text-destructive">{validation || error}</p>}
      </fieldset>
    </div>
    <footer className="flex shrink-0 items-center justify-end gap-2 border-t px-5 py-3">
      <Button type="button" variant="outline" disabled={busy} onClick={close}>取消</Button>
      <Button type="submit" disabled={busy || verifying || tokenReadFailed || !dirty || !!validation || (serverChanged && (!endpoint || confirmedServer !== endpoint))}>
        {busy && <Loader2 className="animate-spin" />}{busy ? "保存中…" : "保存"}</Button>
    </footer>
  </form>;
}
