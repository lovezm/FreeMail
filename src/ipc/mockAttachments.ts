// 浏览器演示用的附件：清单由示例邮件给出，"保存"只记在内存里的虚拟文件夹，不读写真实的磁盘，也不弹系统对话框。
// 地址栏参数：
// - ?saveDialog=cancel 模拟在保存对话框里点了取消；
// - ?attachFail=1 让全部保存时"数据.xlsx"那一项失败；?attachFail=auth 让全部保存时每一项都因为登录不上失败；
// - ?attachList=legacy 每封都当作很早版本的缓存；?attachList=truncated 清单截断，另有 3 个没列出；
//   ?attachList=fail 补清单（升级前的旧邮件，配合 ?oldCache=1）第一次失败，重试才成；
// - ?inlineFail=1 每封邮件第一次补内嵌图片只补回第一张。
import type { Api, ApiEvents } from "./api";
import type { AppError, InlineMailImage, MailAttachment } from "./types";

type Emit = <K extends keyof ApiEvents>(event: K, payload: ApiEvents[K]) => void;

/** 示例邮件这一边要提供的：清单、清单知不知道、补清单、缓存里没有的内嵌图片 */
export interface MockAttachmentStore {
  /** 这封邮件的附件；邮件不存在时为 undefined */
  items(id: number): MailAttachment[] | undefined;
  /** 清单是不是已经知道（?oldCache=1 时第一次收下来的还不知道） */
  known(id: number): boolean;
  /** 补上清单，列表里这一行的个数跟着补上 */
  fill(id: number): void;
  /** 正文缓存里没有、要"联网"补的内嵌图片：Content-ID → 图片 */
  missingImages(id: number): Record<string, string>;
}

export interface MockSavedFile { folder: string; fileName: string; bytes: number; mailId: number; part: string }

/** 单个保存默认存到的虚拟文件夹 */
export const MOCK_DOWNLOADS = "下载";
/** 全部保存时选的虚拟文件夹，里面事先放着一个"数据.xlsx"，用来看重名加序号 */
export const MOCK_SAVE_ALL = "下载/示例附件";
const LARGE = 100 * 1024 * 1024;

interface Shared { saved: MockSavedFile[]; revealed: string[]; reveals: Map<string, MockSavedFile[]> }
// 验收脚本另外引用这个模块时拿到的是同一份记录
const shared: Shared = ((globalThis as { __freemailAttachments?: Shared }).__freemailAttachments ??= {
  saved: [{ folder: MOCK_SAVE_ALL, fileName: "数据.xlsx", bytes: 2048, mailId: 0, part: "" }],
  revealed: [],
  reveals: new Map(),
});

/** 虚拟文件夹里现在有哪些文件 */
export function mockSavedFiles(): MockSavedFile[] {
  return shared.saved.map((file) => ({ ...file }));
}
/** 点过"在访达中显示"的保存记录编号 */
export function mockRevealed(): string[] {
  return [...shared.revealed];
}

const fail = (code: string, message: string): AppError => ({ code, message });
const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

/** 和后端一样：名字被占用时依次加 " (1)"、" (2)"…… */
function unique(folder: string, name: string): string {
  const taken = new Set(shared.saved.filter((f) => f.folder === folder).map((f) => f.fileName));
  if (!taken.has(name)) return name;
  const dot = name.lastIndexOf(".");
  const [stem, ext] = dot > 0 && /^\.[A-Za-z0-9]{1,16}$/.test(name.slice(dot)) ? [name.slice(0, dot), name.slice(dot)] : [name, ""];
  for (let n = 1; ; n++) if (!taken.has(`${stem} (${n})${ext}`)) return `${stem} (${n})${ext}`;
}

export function createMockAttachments(emit: Emit, store: MockAttachmentStore): Pick<Api,
  "mailAttachments" | "attachmentSave" | "attachmentSaveAll" | "attachmentCancel" | "attachmentReveal" | "mailInlineImages"> {
  const params = new URLSearchParams(location.search);
  const dialogCancel = params.get("saveDialog") === "cancel";
  const failData = params.get("attachFail") === "1";
  const failAuth = params.get("attachFail") === "auth";
  const listMode = params.get("attachList");
  const inlineFail = params.get("inlineFail") === "1";
  // 补清单失败过一次的邮件、补过一次内嵌图片的邮件
  const fillFailed = new Set<number>();
  const inlineTried = new Set<number>();
  const cancelled = new Set<string>();
  const running = new Set<string>();
  let reveals = 0;

  function listed(id: number): MailAttachment[] {
    const items = store.items(id);
    if (!items) throw fail("not_found", "这封邮件已不存在");
    return items;
  }
  function remember(files: MockSavedFile[]): string {
    const id = `saved-${++reveals}`;
    shared.reveals.set(id, files);
    return id;
  }
  /** 先报正在连接，再分段报接收进度：超过 100 MB 的分 20 次（约 5 秒，够在保存途中切到别的邮件再回来），
   * 超过 10 MB 的分 5 次。每次之间看一眼取消 */
  async function transfer(jobId: string, item: MailAttachment, index: number, count: number) {
    const steps = item.size > LARGE ? 20 : item.size > 10 * 1024 * 1024 ? 5 : 1;
    emit("attachment://progress", { jobId, index, count, done: 0, total: item.size, stage: "connecting" });
    await sleep(steps > 1 ? 200 : 30);
    for (let step = 1; step <= steps; step++) {
      if (cancelled.has(jobId)) throw fail("cancelled", "操作已取消");
      await sleep(steps > 1 ? 240 : 40);
      emit("attachment://progress", { jobId, index, count, done: Math.round((item.size * step) / steps), total: item.size, stage: "receiving" });
    }
    if (cancelled.has(jobId)) throw fail("cancelled", "操作已取消");
  }
  function start(jobId: string) {
    if (!/^[A-Za-z0-9-]{1,64}$/.test(jobId)) throw fail("invalid", "保存任务的编号无效");
    if (running.has(jobId)) throw fail("busy", "这个附件正在保存");
    running.add(jobId);
    cancelled.delete(jobId);
  }

  return {
    async mailAttachments(id) {
      const items = listed(id);
      if (listMode === "legacy") return { state: "legacy", items: [], count: 0, truncated: false, filled: false };
      let filled = false;
      if (!store.known(id)) {
        // 升级前的旧缓存：真实程序在这里联网取一次结构
        await sleep(300);
        if (listMode === "fail" && !fillFailed.has(id)) {
          fillFailed.add(id);
          throw fail("network", "网络错误：连不上邮箱服务器，请检查网络或代理设置");
        }
        store.fill(id);
        filled = true;
      }
      // 云端链接也算一个附件，内嵌图片不算（和后端一致）
      const count = items.filter((i) => !i.inline).length;
      if (listMode === "truncated") return { state: "known", items: items.map((item) => ({ ...item })), count: count + 3, truncated: true, filled };
      return { state: "known", items: items.map((item) => ({ ...item })), count, truncated: false, filled };
    },
    async attachmentSave(mailId, part, jobId, confirmLarge = false) {
      const item = listed(mailId).find((i) => i.part === part);
      if (!item) throw fail("not_found", "这封邮件里没有这个附件");
      if (item.kind === "link") throw fail("invalid", "云端附件暂不支持下载");
      if (item.size > LARGE && !confirmLarge) throw fail("confirm_large", "附件很大，确认后再保存");
      start(jobId);
      try {
        // 真实程序这里弹系统的保存对话框；预览里当作用户接受了默认的文件名和"下载"文件夹
        await sleep(80);
        if (dialogCancel) return { saved: false, fileName: null, bytes: 0, revealId: null };
        await transfer(jobId, item, 0, 1);
        // 系统对话框里已经确认过覆盖：同名文件被替换
        shared.saved = shared.saved.filter((f) => !(f.folder === MOCK_DOWNLOADS && f.fileName === item.fileName));
        const file = { folder: MOCK_DOWNLOADS, fileName: item.fileName, bytes: item.size, mailId, part };
        shared.saved.push(file);
        return { saved: true, fileName: item.fileName, bytes: item.size, revealId: remember([file]) };
      } finally {
        running.delete(jobId);
      }
    },
    async attachmentSaveAll(mailId, jobId, confirmLarge = false) {
      const items = listed(mailId).filter((i) => !i.inline && i.kind !== "link");
      if (items.reduce((sum, i) => sum + i.size, 0) > LARGE && !confirmLarge) throw fail("confirm_large", "附件很大，确认后再保存");
      start(jobId);
      try {
        await sleep(80);
        if (dialogCancel) return { saved: [], failed: [], revealId: null, cancelled: false, picked: false };
        const saved: MockSavedFile[] = [];
        const failed: { part: string; name: string; message: string }[] = [];
        for (const [index, item] of items.entries()) {
          if (failAuth) {
            // 登录不上：和后端一样，后面的不再逐个去试，全部记成同一个原因
            const message = "邮箱密码不正确或已失效，请在账号设置里重新登录";
            failed.push(...items.slice(index).map((rest) => ({ part: rest.part, name: rest.name || rest.fileName, message })));
            break;
          }
          try {
            await transfer(jobId, item, index, items.length);
          } catch (e) {
            if ((e as AppError).code === "cancelled") {
              return { saved: saved.map((f) => ({ part: f.part, fileName: f.fileName })), failed, revealId: saved.length ? remember(saved) : null, cancelled: true, picked: true };
            }
            throw e;
          }
          if (failData && item.fileName === "数据.xlsx") {
            failed.push({ part: item.part, name: item.name || item.fileName, message: "附件已不在服务器上，请重新收取" });
            continue;
          }
          const file = { folder: MOCK_SAVE_ALL, fileName: unique(MOCK_SAVE_ALL, item.fileName), bytes: item.size, mailId, part: item.part };
          shared.saved.push(file);
          saved.push(file);
        }
        return { saved: saved.map((f) => ({ part: f.part, fileName: f.fileName })), failed, revealId: saved.length ? remember(saved) : null, cancelled: false, picked: true };
      } finally {
        running.delete(jobId);
      }
    },
    async attachmentCancel(jobId) {
      if (running.has(jobId)) cancelled.add(jobId);
    },
    async attachmentReveal(revealId) {
      if (!shared.reveals.has(revealId)) throw fail("invalid", "保存记录已失效，请到保存的位置找这个文件");
      shared.revealed.push(revealId);
    },
    async mailInlineImages(id, cids): Promise<InlineMailImage[]> {
      listed(id);
      await sleep(150);
      const missing = store.missingImages(id);
      const found = cids.filter((cid) => missing[cid]).slice(0, 40).map((cid) => ({ cid, dataUrl: missing[cid] }));
      // 第一次只补回第一张，模拟中途断线
      if (inlineFail && !inlineTried.has(id)) { inlineTried.add(id); return found.slice(0, 1); }
      return found;
    },
  };
}
