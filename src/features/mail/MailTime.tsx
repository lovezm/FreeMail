import { useTranslation } from "react-i18next";
import { useClockValue } from "@/hooks/useMinuteClock";
import { fullTime, isoTime, listTimeKey } from "@/lib/mailTime";

/** 邮件列表一行里的时间。按显示出来的文字订阅共用时钟：换了一分钟，只有文字真变了的那几行重绘 */
export function MailTime({ at }: { at: number }) {
  const { t } = useTranslation();
  const text = useClockValue((now) => {
    const [key, options] = listTimeKey(at, now);
    return t(key, options);
  });
  return <time dateTime={isoTime(at)} title={fullTime(at) || undefined} className="shrink-0 text-[10.5px] text-faint tabular-nums">{text}</time>;
}
