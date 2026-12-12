// 浏览器演示里的「等验证码」：规则和后端（crates/core/src/service/watch.rs、src-tauri/src/watch.rs）一致——
// 参数检查、同一时间只等一个、开始前两分钟内刚到的未读验证码或验证链接直接算等到、连接失败的邮箱移出、全部移出就停下。
// 等待目标 want 为 code 时只认验证码；为 any（默认）时验证码或验证链接都算，同一批里验证码优先。
// 能收的邮箱第 1 秒收一次、之后每 5 秒收一次，结果和真实收取一样记到账号上（见 mockReceive 的 receiveOnce，
// mockReceiveControl.failWith 指定的失败照样生效：网络错误下次再收，别的错误移出）；收取失败、或者界面看得到的几项
// （状态灯、检测写的原因、上次收取失败的原因）变了才让界面刷新账号，和外壳一样。本来就连接失败的示例邮箱第一拍直接移出，不记收取结果。
// 示例验证码（或验证链接）邮件什么时候到由 mockWatchControl 决定，不连接任何邮箱。
//
// 验收脚本可以 import("/src/ipc/mockWatch.ts") 拿到 mockWatchControl：
//   · arriveAfter(seconds)：开始等待后过几秒到一封新的验证码邮件（默认 3 秒），0 表示一直不到
//   · arriveLink(on)：开始等待以后到的是只带验证链接的邮件（默认关，到的是验证码邮件）
//   · deliverNow(accountId, secondsAgo, kind)：马上收下一封未读验证码邮件，邮件时间是若干秒前（默认 30 秒），返回它的编号
//     （模拟"开始等待前就到了"）；kind 为 "link" 时是只带验证链接的邮件
//   · backgroundCopy(on)：等到以后像 macOS 那样在后台复制（写 navigator.clipboard：有验证码写验证码，只有链接时写链接），事件里 copied 为真
//   · fast(on)：时间走快十倍（每 100 毫秒算一秒），超时的用例不用真等一分钟
//   · skippedNext(n)：下一次超时报告有 n 封符合条件、但邮件时间太早没算进来的邮件
//   · reset()：都回到默认
// 控制状态放在全局对象上：开发服务器热更新过这个文件以后，验收脚本拿到的可能是另一份模块，状态仍要是同一份。

import { recipientMatches } from "@/features/aliases/aliasMatch";
import type { Api, ApiEvents } from "./api";
import { receiveOnce, type DeliverCode, type ReceiveOwner } from "./mockReceive";
import type { AppError, MailRow, WatchStatus, WatchWant } from "./types";

type Owner = ReceiveOwner;
type Emit = <K extends keyof ApiEvents>(event: K, payload: ApiEvents[K]) => void;

/** 和后端一致的几个上限 */
const SECONDS = [60, 180, 300];
const ACCOUNTS = 10;
const SKIP_LIMIT = 200;
const RECIPIENT_MAX = 320;
const EARLIER_MS = 2 * 60_000;
const LOOKBACK_MS = 5 * 60_000;

interface Control { arriveAfter: number; arriveLink: boolean; backgroundCopy: boolean; fast: boolean; skipped: number }
const DEFAULTS: Control = { arriveAfter: 3, arriveLink: false, backgroundCopy: false, fast: false, skipped: 0 };
const shared = globalThis as { __freemailWatchControl?: Control; __freemailWatchDeliver?: DeliverCode };
// 旧的那份模块可能还拿着这个对象：只补上缺的字段，不换成新对象
const control: Control = Object.assign(shared.__freemailWatchControl ??= { ...DEFAULTS }, { ...DEFAULTS, ...shared.__freemailWatchControl });

export const mockWatchControl = {
  arriveAfter(seconds: number) { control.arriveAfter = seconds; },
  arriveLink(on: boolean) { control.arriveLink = on; },
  deliverNow(accountId: number, secondsAgo = 30, kind: "code" | "link" = "code"): number | null {
    return shared.__freemailWatchDeliver?.(accountId, { receivedAt: Date.now() - secondsAgo * 1000, kind })?.id ?? null;
  },
  backgroundCopy(on: boolean) { control.backgroundCopy = on; },
  fast(on: boolean) { control.fast = on; },
  skippedNext(count: number) { control.skipped = count; },
  reset() { Object.assign(control, DEFAULTS); },
};

const fail = (code: string, message: string): AppError => ({ code, message });
/** 界面看得到的几项，和外壳 watch.rs 的 shown 一样：收取的时刻不算 */
const shownOf = (a: Owner) => JSON.stringify([a.state, a.lastError, a.lastReceiveError]);
const newest = (a: MailRow, b: MailRow) => b.receivedAt - a.receivedAt || b.id - a.id;
/** 从新到旧排好的几封里挑一封：先取有验证码的，没有再取第一封（只有链接的），和后端一样验证码优先 */
const pick = (rows: MailRow[]) => rows.find((r) => r.code) ?? rows[0];

export function createMockWatch({ accounts, deliver, rows, emit }: { accounts: () => Owner[]; deliver: DeliverCode; rows: () => MailRow[]; emit: Emit }):
  Pick<Api, "mailWatchStart" | "mailWatchCancel" | "mailWatchStatus"> {
  // 收下来以后让列表和侧栏刷新，和真实程序收取存下新邮件时一样
  const deliverAndTell: DeliverCode = (id, opts) => {
    const row = deliver(id, opts);
    if (row) emit("accounts://changed", null);
    return row;
  };
  shared.__freemailWatchDeliver = deliverAndTell;
  type Watching = { status: WatchStatus; timer: ReturnType<typeof setInterval> | null };
  let current: Watching | null = null;
  let serial = 0;
  function finish() {
    if (current?.timer) clearInterval(current.timer);
    current = null;
  }
  return {
    mailWatchStatus: async () => current ? structuredClone(current.status) : null,
    mailWatchCancel: async (id) => {
      if (current?.status.id !== id) return;
      finish();
      setTimeout(() => emit("mail://watch", { id, state: "cancelled" }), 0);
    },
    mailWatchStart: async (rawIds, seconds, recipient, skip, rawWant) => {
      const ids = [...new Set(rawIds)].sort((a, b) => a - b);
      if (!ids.length) throw fail("invalid", "请先选中要等的邮箱");
      if (ids.length > ACCOUNTS) throw fail("invalid", `等验证码一次最多 ${ACCOUNTS} 个邮箱`);
      if (!SECONDS.includes(seconds)) throw fail("invalid", "等待时长只能是 1、3 或 5 分钟");
      if (skip.length > SKIP_LIMIT) throw fail("invalid", `要跳过的邮件最多 ${SKIP_LIMIT} 封`);
      const address = recipient?.trim().toLowerCase() || null;
      if (address && [...address].length > RECIPIENT_MAX) throw fail("invalid", `收件地址最多 ${RECIPIENT_MAX} 个字`);
      const want: WatchWant = rawWant ?? "any";
      if (want !== "code" && want !== "any") throw fail("invalid", "等待目标只能是 code 或 any");
      const owners = accounts().filter((a) => ids.includes(a.id));
      if (owners.length !== ids.length) throw fail("invalid", "部分选中账号已被移除，请重新选择");
      if (current) throw fail("busy", "已经在等验证码了，先取消再重新开始");

      const id = `watch-${Date.now().toString(36)}-${++serial}`;
      const status: WatchStatus = { id, ids, recipient: address, seconds, left: seconds, want, dropped: [] };
      const watching: Watching = { status, timer: null };
      current = watching;
      const started = Date.now();
      const matches = (row: MailRow) => ids.includes(row.accountId) && row.kind !== "sent"
        && (want === "code" ? !!row.code : !!(row.code || row.link))
        && (!address || !!row.recipients?.some((to) => recipientMatches(address, to.address)));
      const found = (row: MailRow, earlier: boolean) => {
        if (current !== watching) return;
        finish();
        // 真实程序只在 macOS 上这样做：用户主动开始的等待，等到的就是要复制的那一个。有验证码复制验证码，只有链接时复制链接
        const copied = control.backgroundCopy;
        if (copied) void navigator.clipboard.writeText((row.code ?? row.link)!).catch(() => {});
        emit("mail://watch", { id, state: "found", mail: { ...row }, code: row.code, copied, earlier });
      };

      // 开始前两分钟内到的、还没读、没复制过的验证码或验证链接直接算等到；验证码优先
      const early = pick(rows().filter((r) => matches(r) && !r.seen && r.receivedAt > started - EARLIER_MS && !skip.includes(r.id)).sort(newest));
      if (early) {
        setTimeout(() => found(early, true), 0);
        return structuredClone(status);
      }

      const known = new Set(rows().map((r) => r.id));
      const arriveAfter = control.arriveAfter;
      const arriveKind = control.arriveLink ? "link" : "code";
      // 连接失败的邮箱第一拍就移出，和真实程序授权失败时一样
      const dead = owners.filter((a) => a.state === "error" || a.state === "auth_required");
      const live = owners.filter((a) => !dead.includes(a));
      const poll = () => {
        let tell = false;
        for (const a of [...live]) {
          const before = shownOf(a);
          const failed = receiveOnce(a);
          if (failed || shownOf(a) !== before) tell = true;
          // 网络错误过一会儿再收；授权、协议之类的错误重试也没用，移出这次等待
          if (failed && failed.code !== "network") {
            live.splice(live.indexOf(a), 1);
            status.dropped = [...status.dropped, { accountId: a.id, email: a.email, message: failed.message }];
          }
        }
        if (tell) emit("accounts://changed", null);
      };
      // 寄给整个域名时，示例邮件寄给这个域名下的一个地址
      const to = address?.startsWith("*@") ? "signup" + address.slice(1) : address;
      let ticks = 0;
      watching.timer = setInterval(() => {
        if (current !== watching) return;
        ticks++;
        if (ticks === 1 && dead.length) {
          status.dropped = dead.map((a) => ({ accountId: a.id, email: a.email, message: "示例账号连接失败，请检查登录状态" }));
        }
        if (ticks % 5 === 1) poll();
        const fresh = pick(rows().filter((r) => matches(r) && !known.has(r.id) && r.receivedAt > started - LOOKBACK_MS).sort(newest));
        if (fresh) { found(fresh, false); return; }
        if (!live.length) {
          finish();
          const reason = owners.length === 1 ? "这个邮箱收不了" : `这 ${owners.length} 个邮箱都收不了`;
          emit("mail://watch", { id, state: "failed", reason, errors: status.dropped });
          return;
        }
        if (arriveAfter > 0 && ticks === arriveAfter) {
          const row = deliverAndTell(live[0].id, { recipient: to, kind: arriveKind });
          // 只等验证码时，到的只有链接的邮件不算等到
          if (row && matches(row)) { found(row, false); return; }
        }
        if (ticks >= seconds) {
          const skipped = control.skipped;
          control.skipped = 0;
          finish();
          emit("mail://watch", { id, state: "timeout", skipped });
          return;
        }
        status.left = seconds - ticks;
        emit("mail://watch", { state: "running", ...structuredClone(status) });
      }, control.fast ? 100 : 1000);
      return structuredClone(status);
    },
  };
}
