import { toAppError } from "@/lib/errors";

const localDate = new Intl.DateTimeFormat("zh-CN", {
  year: "numeric", month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23",
});
export function dateAt(ms: number | null | undefined): Date | null {
  if (typeof ms !== "number" || !Number.isSafeInteger(ms)) return null;
  const date = new Date(ms);
  return Number.isFinite(date.getTime()) ? date : null;
}
export function tokenTime(ms: number | null, empty: string) {
  const date = dateAt(ms);
  return date ? <time dateTime={date.toISOString()} className="tabular-nums">{localDate.format(date)}</time>
    : ms == null ? empty : "日期超出可显示范围";
}

export function verificationError(e: unknown) {
  switch (toAppError(e).code) {
    case "auth": return "微软未接受当前授权。请重新登录这个邮箱，或核对已保存的客户端 ID 和刷新令牌。";
    case "network": return "尚未确认授权：请检查网络或代理后重试。这不表示刷新令牌已过期。";
    case "invalid": return "本次验证未通过，请核对应用和收信权限，再重新授权。";
    case "not_found": return "账号已更改或移除，请关闭后重新打开。";
    default: return "本次未能确认授权，请稍后重试。此前的成功记录不代表当前仍然有效。";
  }
}
