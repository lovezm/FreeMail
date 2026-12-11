// 模拟账号操作的控制开关，只给浏览器验收脚本用。
//
// 验收脚本可以 import("/src/ipc/mockControl.ts") 拿到 mockAccountControl：
//   · failUsed(次数 = 1)：接下来这么多次标记已用（或取消已用）写库失败，报 db 错误
//   · slowUsed(毫秒 | null)：标记已用固定等这么久再落库；null 回到默认的 60 到 120 毫秒
//   · reset()：都回到默认
// 控制状态放在全局对象上：开发服务器热更新过这个文件以后，验收脚本拿到的可能是另一份模块，状态仍要是同一份。

interface UsedControl {
  /** 还要失败几次 */
  failures: number;
  /** 固定的写库耗时（毫秒）；null 用默认的随机耗时 */
  delayMs: number | null;
}

interface Control { used: UsedControl }

const shared = globalThis as { __freemailAccountControl?: Control };
const control: Control = shared.__freemailAccountControl ??= { used: { failures: 0, delayMs: null } };

export const mockAccountControl = {
  failUsed(times = 1) { control.used.failures = Math.max(0, Math.floor(times)); },
  slowUsed(ms: number | null) { control.used.delayMs = ms === null ? null : Math.max(0, ms); },
  reset() { control.used = { failures: 0, delayMs: null }; },
};

/** 给 mock.ts 读写：标记已用时看要不要失败、等多久。 */
export function usedControl(): UsedControl {
  return control.used;
}
