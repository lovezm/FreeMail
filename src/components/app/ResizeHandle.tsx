import { useRef } from "react";
import { cn } from "@/lib/utils";

interface ResizeHandleProps {
  /** 当前宽度（像素） */
  width: number;
  /** 拖动中持续回调新的宽度，由调用方负责限幅 */
  onResize(width: number): void;
  /** 双击恢复默认宽度 */
  onReset(): void;
  label: string;
}

/** 贴在栏右边缘的拖动条。平时不可见，悬停或拖动时显示一条细线。 */
export function ResizeHandle({ width, onResize, onReset, label }: ResizeHandleProps) {
  const drag = useRef<{ startX: number; startWidth: number } | null>(null);

  return (
    <div
      role="separator"
      aria-orientation="vertical"
      aria-label={label}
      className={cn(
        "group/handle absolute inset-y-0 -right-[5px] z-20 w-[9px] cursor-col-resize touch-none",
        "after:absolute after:inset-y-0 after:left-1/2 after:w-px after:-translate-x-1/2 after:bg-primary after:opacity-0 after:transition-opacity after:duration-150",
        "hover:after:opacity-60 data-[dragging=true]:after:w-[2px] data-[dragging=true]:after:opacity-100",
      )}
      onPointerDown={(event) => {
        if (event.button !== 0) return;
        event.preventDefault();
        event.currentTarget.setPointerCapture(event.pointerId);
        event.currentTarget.dataset.dragging = "true";
        drag.current = { startX: event.clientX, startWidth: width };
      }}
      onPointerMove={(event) => {
        if (!drag.current) return;
        onResize(drag.current.startWidth + event.clientX - drag.current.startX);
      }}
      onPointerUp={(event) => {
        drag.current = null;
        delete event.currentTarget.dataset.dragging;
        if (event.currentTarget.hasPointerCapture(event.pointerId)) {
          event.currentTarget.releasePointerCapture(event.pointerId);
        }
      }}
      onPointerCancel={(event) => {
        drag.current = null;
        delete event.currentTarget.dataset.dragging;
      }}
      onDoubleClick={onReset}
    />
  );
}
