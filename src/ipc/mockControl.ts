// 模拟账号操作的控制开关，只给浏览器验收脚本用。
//
// 验收脚本可以 import("/src/ipc/mockControl.ts") 拿到 mockAccountControl：
//   · failUsed(次数 = 1)：接下来这么多次标记已用（或取消已用）写库失败，报 db 错误
//   · slowUsed(毫秒 | null)：标记已用固定等这么久再落库；null 回到默认的 60 到 120 毫秒
//   · stealTake(次数 = 1)：接下来这么多次按 N 取号时，那个邮箱刚被本地 API 的脚本领走（取号返回假，邮箱已是已用）
//   失败次数和写库耗时对按 N 取号（accountTake）同样生效
//   · reset()：都回到默认
// 控制状态放在全局对象上：开发服务器热更新过这个文件以后，验收脚本拿到的可能是另一份模块，状态仍要是同一份。

interface UsedControl {
  /** 还要失败几次 */
  failures: number;
  /** 固定的写库耗时（毫秒）；null 用默认的随机耗时 */
  delayMs: number | null;
  /** 还有几次按 N 取号时撞上脚本刚领走 */
  stolen: number;
}

interface Control { used: UsedControl }

const shared = globalThis as { __freemailAccountControl?: Control };
const control: Control = shared.__freemailAccountControl ??= { used: { failures: 0, delayMs: null, stolen: 0 } };
// 旧的那份模块可能存着没有 stolen 的对象：补上
control.used.stolen ??= 0;

export const mockAccountControl = {
  failUsed(times = 1) { control.used.failures = Math.max(0, Math.floor(times)); },
  slowUsed(ms: number | null) { control.used.delayMs = ms === null ? null : Math.max(0, ms); },
  stealTake(times = 1) { control.used.stolen = Math.max(0, Math.floor(times)); },
  reset() { control.used = { failures: 0, delayMs: null, stolen: 0 }; },
};

/** 给 mock.ts 读写：标记已用时看要不要失败、等多久，按 N 取号时看会不会撞上脚本。 */
export function usedControl(): UsedControl {
  return control.used;
}
