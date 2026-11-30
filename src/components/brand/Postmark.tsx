import { useId } from "react";
import { cn } from "@/lib/utils";

interface PostmarkProps {
  /** 邮戳下沿的一圈小字 */
  caption: string;
  className?: string;
}

function todayStamp(): string {
  const now = new Date();
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${now.getFullYear()}.${pad(now.getMonth() + 1)}.${pad(now.getDate())}`;
}

/** 阅读窗格空状态的插画：一枚盖着今天日期的邮戳，右侧带波浪销票线。 */
export function Postmark({ caption, className }: PostmarkProps) {
  const id = useId();
  const topArc = `${id}-top`;
  const bottomArc = `${id}-bottom`;

  return (
    <svg
      viewBox="0 0 232 140"
      className={cn("h-auto w-[232px] -rotate-6 text-foreground", className)}
      fill="none"
      stroke="currentColor"
      aria-hidden="true"
    >
      <defs>
        <path id={topArc} d="M 30 70 A 40 40 0 0 1 110 70" />
        <path id={bottomArc} d="M 20 70 A 50 50 0 0 0 120 70" />
      </defs>

      <g opacity="0.3">
        <circle cx="70" cy="70" r="58" strokeWidth="1.5" />
        <circle cx="70" cy="70" r="54.5" strokeWidth="0.6" />
        <circle cx="70" cy="70" r="33" strokeWidth="0.6" />
        <path d="M43 60.5h54M43 80.5h54" strokeWidth="0.6" />
        {[0, 1, 2, 3, 4].map((row) => (
          <path
            key={row}
            d={`M 134 ${44 + row * 13} q 8 -7 16 0 t 16 0 t 16 0 t 16 0 t 16 0 t 14 0`}
            strokeWidth="1.2"
            strokeLinecap="round"
          />
        ))}
      </g>

      <g fill="currentColor" stroke="none" className="font-mono" opacity="0.42">
        <text fontSize="8.5" letterSpacing="3.2" fontWeight="500">
          <textPath href={`#${topArc}`} startOffset="50%" textAnchor="middle">
            FREEMAIL
          </textPath>
        </text>
        <text fontSize="7" letterSpacing="1.6">
          <textPath href={`#${bottomArc}`} startOffset="50%" textAnchor="middle">
            {caption}
          </textPath>
        </text>
        <text x="70" y="73.6" fontSize="9.5" letterSpacing="0.6" textAnchor="middle" fontWeight="500">
          {todayStamp()}
        </text>
        <path d="M28.5 68.4l1.6 1.6-1.6 1.6-1.6-1.6zM111.5 68.4l1.6 1.6-1.6 1.6-1.6-1.6z" />
      </g>
    </svg>
  );
}
