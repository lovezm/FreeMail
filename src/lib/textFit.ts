// 量文字宽度用的小工具。纯函数，Node 测试直接 import。

type FontParts = Pick<CSSStyleDeclaration, "font" | "fontStyle" | "fontWeight" | "fontSize" | "fontFamily">;

/**
 * 给 canvas 用的字体串。getComputedStyle 的 font 简写在有的网页视图里（比如 macOS 的 WKWebView）是空串，
 * canvas 拿到空串会忽略、仍按默认的 10px 量，量出来偏窄、以为放得下；这时用字形、粗细、字号、字体各项自己拼
 */
export function canvasFont(style: FontParts): string {
  if (style.font.trim() !== "") return style.font;
  return [style.fontStyle, style.fontWeight, style.fontSize, style.fontFamily].filter((part) => part && part.trim() !== "").join(" ");
}
