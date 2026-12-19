// 取下一个未用邮箱：在侧栏列出的邮箱里按侧栏顺序挑第一个能取的，复制地址、标为已用、在侧栏选中。
// 侧栏登记成 N 键的处理函数，命令面板也调它，规则只有这一份。
// 写库用 accountTake：只在仍未用时标上。本地 API 的脚本同时领走了同一个号时提示剪贴板里的地址不要用，
// 给「取下一个」，靠那次点击重新复制，不自动再挑（等过写库以后再写剪贴板，有的网页视图不让写）。

import { useQueryClient, type QueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import i18n from "@/i18n";
import { ACCOUNTS_KEY } from "@/hooks/useAccounts";
import { api, type AccountDto, type GroupDto } from "@/ipc";
import { errorMessage } from "@/lib/errors";
import { useUi, type SelectionSnapshot } from "@/stores/ui";
import { reprobeAccounts } from "./actions";
import { BLOCKERS, bucketOf, pickNext, type TakeRange, type TakeResult } from "./takeNext";

/**
 * 取号的提示（已取、没复制上、撤销结果）用这一个编号：一次只能撤销最近一次取号。
 * 提示条上的按钮点完以后，提示条库会把这个编号的提示删掉，删的过程中再用同一个编号发的提示也会跟着没了，
 * 所以要接着换内容的按钮（撤销、在全部邮箱里取、复制）都拦下默认的关闭，由这里换成下一条
 */
const TOAST_ID = "take-next";
/** 取不到时的说明另用一个编号：不冲掉最近一次取号提示里的「撤销」 */
const NOTE_ID = "take-next-note";
/** 从「撤销」副按钮撤销时提示条一定会被删掉，撤销的结果换一个编号显示 */
const UNDONE_ID = "take-next-undone";
/** 取号提示停留的时间，留够点撤销的工夫 */
const TOAST_MS = 15_000;
/** 已取走、写库还没落定的邮箱。按 N 和命令面板共用：连按时缓存里的乐观标记被旧数据冲掉也不会取重 */
const writing = new Set<number>();
/** 上一次取到的邮箱和当时的范围。选中的还是它时接着在同一个范围里取：连按既不跑出分组，也不会从全部取了一个以后被困在它所在的分组 */
let last: { id: number; range: TakeRange } | null = null;
/**
 * 主编号的提示现在归哪一次取号。后来又取了号、主编号被占走以后，先前那次的写库失败、撤销结果改用它自己的编号，
 * 不冲掉后来那次取号的提示和它的「撤销」
 */
let owner: object | null = null;
/** 给每次取号编一个自己的提示编号 */
let serial = 0;

const sidebarList = () => document.querySelector<HTMLElement>("[data-shortcut-area=sidebar] [role=listbox]");

/** 在缓存里改一个邮箱的已用时刻 */
function patchUsed(qc: QueryClient, id: number, usedAt: number | null, only?: (current: number | null) => boolean) {
  qc.setQueryData<AccountDto[]>(ACCOUNTS_KEY, (list) =>
    list?.map((account) => (account.id === id && (!only || only(account.usedAt)) ? { ...account, usedAt } : account)));
}

/**
 * 侧栏用的取号处理函数。matches 是能取的范围：侧栏的显示条件（搜索、状态筛选、未用开关），但只靠别名、加号地址、
 * 整域登记列出来的不算（见 SidebarSearch.takeable）；filtering 表示开着其中某一个。
 * 返回 false 表示账号还没加载完，按键照常放行
 */
export function useTakeNext(matches: (account: AccountDto) => boolean, filtering: boolean, groups: readonly GroupDto[]) {
  const qc = useQueryClient();
  const t = i18n.t.bind(i18n);

  /** 这次在哪里挑 */
  function rangeOf(all: readonly AccountDto[]): TakeRange {
    const ui = useUi.getState();
    const known = (range: TakeRange) => range.kind === "all" || range.groupId === null || groups.some((g) => g.id === range.groupId);
    if (last && !ui.groupMailbox && ui.selectedIds.size === 1 && ui.selectedIds.has(last.id) && known(last.range)) return last.range;
    // 侧栏选的是分组：在这个分组里找，分组已经删了就退回全部
    if (ui.groupMailbox) {
      const range: TakeRange = { kind: "group", groupId: ui.groupMailbox.id };
      return known(range) ? range : { kind: "all" };
    }
    // 只选了一个邮箱：在它所在的分组里找
    if (ui.selectedIds.size === 1) {
      const [id] = ui.selectedIds;
      const account = all.find((a) => a.id === id);
      if (account) return { kind: "group", groupId: bucketOf(account, groups) };
    }
    return { kind: "all" };
  }

  function rangeLabel(range: TakeRange): string {
    if (range.kind === "all") return "";
    if (range.groupId === null) return t("accounts.take.rangeUngrouped");
    return t("accounts.take.rangeGroup", { name: groups.find((g) => g.id === range.groupId)?.name ?? "" });
  }

  /** 取不到时按原因说明，能补救的给一个按钮 */
  function explain(result: Extract<TakeResult, { kind: "none" }>, range: TakeRange, shown: readonly AccountDto[]) {
    const label = rangeLabel(range);
    const title = result.reason === "empty" ? t("accounts.take.empty", { range: label })
      : result.reason === "allUsed" ? t("accounts.take.allUsed", { range: label, count: result.total })
        : t("accounts.take.notReady", { range: label });
    const parts = result.reason === "notReady"
      ? BLOCKERS.filter((b) => b !== "used" && result.counts[b] > 0).map((b) => t(`accounts.take.parts.${b}`, { count: result.counts[b] }))
      : [];
    const description = [parts.join("、"), filtering ? t("accounts.take.filtering") : ""].filter(Boolean).join("；") || undefined;
    // 在分组里取不到、全部列出的邮箱里还取得到：给「在全部邮箱里取」；否则有检测通过就能取的，给「检测这些邮箱」
    const elsewhere = range.kind === "group" && pickNext({ accounts: shown, groups, range: { kind: "all" }, skip: writing }).kind === "found";
    const action = elsewhere ? { label: t("accounts.take.takeAll"), onClick: (event: { preventDefault(): void }) => { event.preventDefault(); takeIn({ kind: "all" }); } }
      : result.retry.length ? { label: t("accounts.take.probe", { count: result.retry.length }), onClick: () => void reprobeAccounts(result.retry) }
        : undefined;
    toast.info(title, { id: NOTE_ID, description, action, cancel: undefined, duration: action ? TOAST_MS : undefined });
  }

  /** 取到了：先复制（必须在任何等待之前，这样仍在按键或点击的处理过程里），再选中、乐观地标为已用、写库 */
  function grab(account: AccountDto, range: TakeRange) {
    const copying = navigator.clipboard.writeText(account.email);
    const ui = useUi.getState();
    const before: SelectionSnapshot = { scope: ui.scope, groupMailbox: ui.groupMailbox, selectedIds: ui.selectedIds, anchorId: ui.anchorId };
    ui.reveal(account.id);
    writing.add(account.id);
    // 记下上一次取到的：撤销这次时和选中一起退回去，不然下一次取号的范围还跟着撤销掉的这个号走
    const previous = last;
    last = { id: account.id, range };
    // 主编号归这次取号；先前取不到的说明已经过时
    const take = {};
    owner = take;
    const ownId = `${TOAST_ID}-${++serial}`;
    /** 这次取号的后续提示放在哪：主编号还归这次取号时接着用，否则用自己的编号 */
    const slot = () => (owner === take ? TOAST_ID : ownId);
    toast.dismiss(NOTE_ID);
    // 不取消正在跑的拉取：它可能带着别处刚做的改动（比如刚右键标为已用的），取消了缓存就停在旧数据上。
    // 它要是在写库之前开始的、回来时冲掉了下面的乐观标记，正在写库的编号仍会被跳过；写完以后再拉一次
    const stamp = Date.now();
    patchUsed(qc, account.id, stamp);
    const email = account.email;
    let failed = false;
    const saving = api.accountTake(account.id).then(
      async (taken) => {
        if (taken) {
          // 拿到写库之后的结果；缺省会取消还在跑的旧拉取
          await qc.refetchQueries({ queryKey: ACCOUNTS_KEY });
          return true;
        }
        // 刚被本地 API 的脚本领走：库里它确实已用了，只是不是这次标的。不撤回乐观标记——撤回的话重新拉取回来之前
        // 侧栏会显示未用，连按 N 还会再取到它；重新拉取，用库里的时刻覆盖。剪贴板失败的提示和撤销都不再起作用
        failed = true;
        void qc.refetchQueries({ queryKey: ACCOUNTS_KEY });
        const ui = useUi.getState();
        if (!ui.groupMailbox && ui.selectedIds.size === 1 && ui.selectedIds.has(account.id)) {
          ui.restoreSelection(before);
          if (last?.id === account.id) last = previous;
        }
        // 靠这次点击复制下一个地址。提示在主编号上时拦下默认的关闭，由下一次取号换掉它；
        // 在自己的编号上时（等写库的工夫里又取了号），下一次取号的提示发在主编号上换不掉它，让提示条库照常删掉，免得反复点、每点一次又领走一个
        const id = slot();
        toast.warning(t("accounts.take.lost", { email }), {
          id, description: t("accounts.take.lostHint"), duration: TOAST_MS,
          action: { label: t("accounts.take.next"), onClick: (event) => { if (id === TOAST_ID) event.preventDefault(); takeIn(range); } },
          cancel: undefined,
        });
        return false;
      },
      (error: unknown) => {
        failed = true;
        // 只在缓存里还是自己写的那个值时才撤回
        patchUsed(qc, account.id, null, (current) => current === stamp);
        toast.error(t("accounts.take.markFailed", { email }), { id: slot(), description: errorMessage(error), action: undefined, cancel: undefined });
        return false;
      },
    ).finally(() => { writing.delete(account.id); });
    // 只撤销一次；点了主按钮以后提示条留着，撤销有了结果再换内容。点的是副按钮时提示条会被删掉，结果换一个编号显示
    let undone = false;
    const undo = (secondary: boolean) => (event?: { preventDefault(): void }) => {
      event?.preventDefault();
      if (undone) return;
      undone = true;
      void undoTake(account, before, previous, saving, secondary ? () => UNDONE_ID : slot);
    };
    const taken = () => toast.success(t("accounts.take.taken", { email }), {
      id: slot(), description: t("accounts.take.copied"), duration: TOAST_MS,
      action: { label: t("accounts.take.undo"), onClick: undo(false) }, cancel: undefined,
    });
    taken();
    // 复制失败不撤销取号：地址已经显示并选中了，给一个再复制的按钮，撤销放在副按钮上
    copying.catch(() => {
      if (failed || undone) return;
      toast.warning(t("accounts.take.taken", { email }), {
        id: slot(), description: t("accounts.take.copyFailed"), duration: TOAST_MS,
        action: {
          label: t("accounts.take.copy"),
          onClick: (event) => {
            event.preventDefault();
            navigator.clipboard.writeText(email).then(() => { if (!failed && !undone) taken(); }, () => {});
          },
        },
        cancel: { label: t("accounts.take.undo"), onClick: undo(true) },
      });
    });
  }

  /** slot 给出撤销结果放在哪个编号的提示里，有了结果再问：等写库的工夫里可能又取了号 */
  async function undoTake(
    account: AccountDto, before: SelectionSnapshot, previous: typeof last, saving: Promise<boolean>, slot: () => string,
  ) {
    // 写库失败的已经撤回过
    if (!(await saving)) return;
    patchUsed(qc, account.id, null);
    // 还停在这个邮箱上时恢复取号前的选中，上一次取号的范围也退回去；已经点去别处的不动
    const ui = useUi.getState();
    if (!ui.groupMailbox && ui.selectedIds.size === 1 && ui.selectedIds.has(account.id)) {
      ui.restoreSelection(before);
      if (last?.id === account.id) last = previous;
    }
    try {
      await api.accountSetUsed([account.id], false);
      toast.success(t("accounts.take.undone", { email: account.email }), {
        id: slot(), description: t("accounts.take.undoneHint"), action: undefined, cancel: undefined, duration: undefined,
      });
    } catch (error) {
      toast.error(t("accounts.take.undoFailed"), { id: slot(), description: errorMessage(error), action: undefined, cancel: undefined, duration: undefined });
      void qc.refetchQueries({ queryKey: ACCOUNTS_KEY });
    }
    // 点了提示里的按钮以后提示没了，焦点会落到页面最外层：交给侧栏的账号列表
    if (document.activeElement === document.body || document.activeElement === null) sidebarList()?.focus({ preventScroll: true });
  }

  /** 在给定的范围里取；不给时按当前的选中推出范围 */
  function takeIn(forced?: TakeRange): void | false {
    // 读最新的缓存，不用渲染时的数据：连按时第二下要看得到第一下的乐观标记
    const all = qc.getQueryData<AccountDto[]>(ACCOUNTS_KEY);
    if (!all) return false;
    if (!all.length) {
      toast.info(t("accounts.take.noAccounts"), { id: NOTE_ID, action: undefined, cancel: undefined });
      return;
    }
    const range = forced ?? rangeOf(all);
    // 折叠分组里的邮箱也参与
    const shown = all.filter(matches);
    const result = pickNext({ accounts: shown, groups, range, skip: writing });
    if (result.kind === "found") grab(result.account, range);
    else explain(result, range, shown);
  }

  return () => takeIn();
}
