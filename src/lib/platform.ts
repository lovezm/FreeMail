// 平台判断。macOS 上窗口使用覆盖式标题栏，左上角要给红黄绿按钮留位置。

export const isMac = /Mac OS X|Macintosh/.test(navigator.userAgent);

/** macOS 红黄绿按钮占用的宽度（像素），该范围内不放可点击内容。 */
export const TRAFFIC_LIGHT_WIDTH = 78;
