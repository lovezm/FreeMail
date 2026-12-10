import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectSeparator, SelectTrigger, SelectValue } from "@/components/ui/select";
import { GROUPS_KEY, useGroups } from "@/hooks/useGroups";
import { useServers } from "@/hooks/useServers";
import { api, type GroupDto } from "@/ipc";
import { errorMessage } from "@/lib/errors";
import { usesMicrosoftMail } from "@/lib/microsoftMail";
import { useTasks } from "@/stores/tasks";

const NEW_GROUP = "new";

/**
 * 导入选项：导入到哪个分组（可以就地新建）、二段式的新账号用哪个邮局。
 * 选中的分组或邮局被删了，自动改回默认并说一声。
 */
export function ImportOptionsBar({ disabled }: { disabled: boolean }) {
  const { t } = useTranslation();
  const ids = useId();
  const queryClient = useQueryClient();
  const settings = useTasks((state) => state.importSettings);
  const setSettings = useTasks((state) => state.setImportSettings);
  const groups = useGroups();
  const servers = useServers();
  // 微软收信端点不能当二段式的邮局
  const offices = (servers.data ?? []).filter((server) => !usesMicrosoftMail("", server.host));

  const [creating, setCreating] = useState(false);
  const [name, setName] = useState("");
  const [saving, setSaving] = useState(false);
  const [createError, setCreateError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const nameRef = useRef<HTMLInputElement>(null);
  /** 刚选了“新建分组…”：菜单关上时把焦点交给名称输入框，不还给分组选择框 */
  const focusName = useRef(false);

  /** 收起就地新建的表单，焦点回到分组选择框 */
  const closeCreate = () => {
    setCreating(false);
    setCreateError(null);
    requestAnimationFrame(() => triggerRef.current?.focus());
  };

  useEffect(() => {
    const list = groups.data;
    if (settings.groupId === null || !list || groups.isFetching || list.some((group) => group.id === settings.groupId)) return;
    setSettings({ groupId: null });
    setNotice(t("import.options.groupGone"));
  }, [settings.groupId, groups.data, groups.isFetching, setSettings, t]);

  useEffect(() => {
    const list = servers.data;
    if (settings.serverId === null || !list || servers.isFetching) return;
    if (list.some((server) => server.id === settings.serverId && !usesMicrosoftMail("", server.host))) return;
    setSettings({ serverId: null });
    setNotice(t("import.options.serverGone"));
  }, [settings.serverId, servers.data, servers.isFetching, setSettings, t]);

  const create = async (event: FormEvent) => {
    event.preventDefault();
    setSaving(true);
    setCreateError(null);
    try {
      const group = await api.groupCreate(name);
      // 列表随后会因为 groups://changed 重新拉取；先放进缓存，免得被当成已删除的分组
      queryClient.setQueryData<GroupDto[]>(GROUPS_KEY, (old) =>
        old?.some((item) => item.id === group.id) ? old : [...(old ?? []), group],
      );
      setSettings({ groupId: group.id });
      closeCreate();
      setName("");
      setNotice(null);
    } catch (error) {
      setCreateError(errorMessage(error));
    } finally {
      setSaving(false);
    }
  };

  const groupValue = creating ? NEW_GROUP : settings.groupId === null ? "none" : String(settings.groupId);
  const serverValue = settings.serverId === null ? "auto" : String(settings.serverId);

  return (
    <div className="shrink-0">
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
        <label className="flex items-center gap-2 text-[12px] text-muted-foreground" htmlFor={`${ids}-group`}>
          {t("import.options.group")}
          <Select
            value={groupValue}
            disabled={disabled}
            onValueChange={(value) => {
              setNotice(null);
              if (value === NEW_GROUP) {
                setCreating(true);
                setCreateError(null);
                focusName.current = true;
                return;
              }
              setCreating(false);
              setSettings({ groupId: value === "none" ? null : Number(value) });
            }}
          >
            <SelectTrigger ref={triggerRef} id={`${ids}-group`} size="sm" className="min-w-[132px] text-[12.5px] text-foreground" aria-label={t("import.options.group")}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent
              onCloseAutoFocus={(event) => {
                if (!focusName.current) return;
                focusName.current = false;
                // 拦下默认的“焦点还给触发按钮”，否则刚出现的输入框拿不到焦点
                event.preventDefault();
                nameRef.current?.focus();
              }}
            >
              <SelectItem value="none">{t("import.options.noGroup")}</SelectItem>
              {(groups.data ?? []).map((group) => (
                <SelectItem key={group.id} value={String(group.id)}>{group.name}</SelectItem>
              ))}
              <SelectSeparator />
              <SelectItem value={NEW_GROUP}>{t("import.options.newGroup")}</SelectItem>
            </SelectContent>
          </Select>
        </label>

        {creating && (
          <form
            className="flex items-center gap-1.5"
            // Esc 只收起这个表单；对话框那边认这个标记，不跟着关闭
            data-own-escape
            onSubmit={(event) => void create(event)}
            onKeyDown={(event) => {
              if (event.key !== "Escape") return;
              event.preventDefault();
              event.stopPropagation();
              closeCreate();
            }}
          >
            <Input
              ref={nameRef}
              value={name}
              onChange={(event) => { setName(event.target.value); setCreateError(null); }}
              placeholder={t("import.options.newGroupName")}
              aria-label={t("import.options.newGroupName")}
              aria-invalid={createError !== null}
              maxLength={40}
              className="h-7 w-[150px] text-[12.5px]"
            />
            <Button type="submit" size="sm" className="h-7" disabled={saving || name.trim() === ""}>{t("import.options.create")}</Button>
            <Button type="button" size="sm" variant="ghost" className="h-7" onClick={closeCreate}>
              {t("import.options.cancel")}
            </Button>
          </form>
        )}

        <label className="flex items-center gap-2 text-[12px] text-muted-foreground" htmlFor={`${ids}-server`} title={t("import.options.serverHint")}>
          {t("import.options.server")}
          <Select
            value={serverValue}
            disabled={disabled}
            onValueChange={(value) => {
              setNotice(null);
              setSettings({ serverId: value === "auto" ? null : Number(value) });
            }}
          >
            <SelectTrigger id={`${ids}-server`} size="sm" className="min-w-[150px] text-[12.5px] text-foreground" aria-label={t("import.options.server")}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="auto">{t("import.options.autoServer")}</SelectItem>
              {offices.map((server) => (
                <SelectItem key={server.id} value={String(server.id)}>{server.name}</SelectItem>
              ))}
            </SelectContent>
          </Select>
        </label>
      </div>
      {createError && <p role="alert" className="mt-1 text-[11.5px] text-danger">{createError}</p>}
      {notice && <p role="status" className="mt-1 text-[11.5px] text-warn">{notice}</p>}
    </div>
  );
}
