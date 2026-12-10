// 转发规则的查询键和几处界面共用的文字。

import { useQuery } from "@tanstack/react-query";
import type { TFunction } from "i18next";
import { api } from "@/ipc";
import type { AccountDto, ForwardConditions, ForwardFormat, ForwardResult, ForwardRule, GroupDto } from "@/ipc";

export const FORWARD_KEY = ["forward-rules"] as const;

/** 规则最多这么多条（后端 forward::MAX_RULES） */
export const MAX_FORWARD_RULES = 50;

/** 格式的排列顺序：常用的机器人在前 */
export const FORWARD_FORMATS: readonly ForwardFormat[] = ["telegram", "wecom", "feishu", "json"];

export function useForwardRules() {
  // 后台每发完一条转发会发 forward://changed；删邮箱、删分组会让范围变小，那两个事件也会刷新它（见 useApiEvents）
  return useQuery({ queryKey: FORWARD_KEY, queryFn: () => api.forwardRuleList() });
}

export function formatLabel(t: TFunction, format: ForwardFormat): string {
  return t(`forward.format.${format}`);
}

/** 每种格式的示例地址，只用虚构的值。 */
export function placeholderOf(format: ForwardFormat): string {
  switch (format) {
    case "telegram": return "https://api.telegram.org/bot123456:example-token/sendMessage?chat_id=-100123";
    case "wecom": return "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=example-key";
    case "feishu": return "https://open.feishu.cn/open-apis/bot/v2/hook/example-hook";
    case "json": return "https://hooks.example.com/freemail";
  }
}

/** 规则管哪些邮箱：全部邮箱、某个邮箱、N 个邮箱、分组：甲、乙。指定的全被删了时也说出来。 */
export function scopeSummary(t: TFunction, rule: Pick<ForwardRule, "scope">, accounts: readonly AccountDto[], groups: readonly GroupDto[]): string {
  const { scope } = rule;
  if (scope.kind === "all") return t("forward.scope.allSummary");
  if (scope.kind === "accounts") {
    // 邮箱清单读到了就只数还在的：刚删的邮箱在规则列表刷新以前不算进去
    const ids = accounts.length ? scope.ids.filter((id) => accounts.some((account) => account.id === id)) : scope.ids;
    if (!ids.length) return t("forward.scope.accountsGone");
    const only = ids.length === 1 ? accounts.find((account) => account.id === ids[0]) : undefined;
    return only ? only.email : t("forward.scope.accountsCount", { count: ids.length });
  }
  const names = scope.ids.flatMap((id) => groups.find((group) => group.id === id)?.name ?? []);
  return names.length ? t("forward.scope.groupsSummary", { names: names.join("、") }) : t("forward.scope.groupsGone");
}

/** 条件写成一句话：发件人含 甲、乙；只要验证码。都没填时是"所有新邮件"。 */
export function conditionSummary(t: TFunction, conditions: ForwardConditions): string {
  const words = (text: string) => text.split(/[,，、\n]/).map((term) => term.trim()).filter(Boolean).join("、");
  const parts = (["sender", "subject", "recipient"] as const)
    .filter((key) => words(conditions[key]))
    .map((key) => t(`forward.condition.${key}Has`, { words: words(conditions[key]) }));
  if (conditions.verificationOnly) parts.push(t("forward.condition.verificationOnly"));
  return parts.length ? parts.join("；") : t("forward.condition.any");
}

const timeFormat = new Intl.DateTimeFormat("zh-CN", { month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit", hour12: false });

/** 最近一次结果写成一行，例如"12-10 16:02 成功 · HTTP 200"、"测试消息：失败（HTTP 500：…）· 已重试一次"。 */
export function resultLine(t: TFunction, last: ForwardResult): string {
  const parts = timeFormat.formatToParts(last.at);
  const part = (type: Intl.DateTimeFormatPartTypes) => parts.find((item) => item.type === type)?.value ?? "";
  const time = `${part("month")}-${part("day")} ${part("hour")}:${part("minute")}`;
  const why = [last.http !== null ? `HTTP ${last.http}` : null, last.detail].filter(Boolean).join("：");
  const status = last.ok
    ? t("forward.result.ok") + (last.http !== null ? ` · HTTP ${last.http}` : "")
    : t("forward.result.failed") + (why ? `（${why}）` : "");
  return `${time} ${last.test ? t("forward.result.test") : ""}${status}${last.attempts > 1 ? " · " + t("forward.result.retried") : ""}`;
}

/** 侧栏入口要不要标红点：有启用着的规则最近一次没发成（停用的规则不算）。 */
export function hasFailure(rules: readonly ForwardRule[] | undefined): boolean {
  return !!rules?.some((rule) => rule.enabled && rule.last && !rule.last.ok);
}
