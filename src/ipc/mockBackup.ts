// 整库备份与恢复的模拟实现：浏览器预览里不读写任何文件，只在内存里记下生成过的备份，
// 按后端（crates/core/src/backup.rs、service/backup.rs）的规则检查密码、报错和发进度，方便在浏览器里验收界面。
//
// 验收脚本可以 import("/src/ipc/mockBackup.ts") 拿到 mockBackupControl：
//   · nextPick(kind)：下一次「选择备份文件」给出哪一种文件，用过一次后回到 sample
//       latest 最近生成的那份（还没生成过时同 sample）；sample 内置样例；old 第 12 版的旧样例；
//       corrupt 损坏的；tooNew 更新版本的程序做的；notBackup 不是备份的文件；cancel 用户点了取消
//     内置样例的密码都是 MOCK_BACKUP_PASSWORD；内置样例里本地 API 是开着的，latest 照生成那一刻的设置
//   · cancelNextSave()：下一次「生成备份」时用户在保存对话框里点了取消
//   · failNextCreate(message)：下一次「生成备份」拍完快照后失败，报这句话
//   · failNextEstimate()：下一次估算大小失败
//   · unreadableNext(n)：下一次生成或恢复成功时，报告有 n 项数据解不开
//   · tamperNextRestore()：下一次恢复时文件已经在确认后被换掉（创建时间对不上）
//   · receivingFor(ms)：下一次恢复开始时，有一轮收取还要这么久才结束（不用真去收取）
//   · localCopies(升级前, 恢复前)：数据目录里有几份升级前、恢复前的副本（默认都是 0）
//   · failLocalCopies()：下一次查副本份数失败
//   · copiesLog()：到现在为止每次查副本份数的结果（"ok" 或 "fail"，查完才记）
// 地址栏参数：?copies=2,1 一打开就有 2 份升级前、1 份恢复前的副本；?copiesFail=2 开头两次查副本份数失败。
// 「显示数据目录」在预览里不会真的打开，只报一句预览的提示。
// 控制状态放在全局对象上：开发服务器热更新过这个文件以后，验收脚本拿到的可能是另一份模块，状态仍要是同一份。

import type { Api, ApiEvents } from "./api";
import type { AppError, BackupPhase, BackupSummary } from "./types";

type Emit = <K extends keyof ApiEvents>(event: K, payload: ApiEvents[K]) => void;
export type MockPickKind = "latest" | "sample" | "old" | "corrupt" | "tooNew" | "notBackup" | "cancel";
type FileKind = Exclude<MockPickKind, "cancel">;

/** 内置样例文件的备份密码（虚构） */
export const MOCK_BACKUP_PASSWORD = "example-backup-pass-01";
const DB_VERSION = 18;
const MIN_CHARS = 10;
const MAX_BYTES = 1024;
const BASE_BYTES = 1_500_000;
const MAIL_BYTES = 9 * 1024;
const ACCOUNT_BYTES = 2 * 1024;

interface Control {
  pick: MockPickKind;
  cancelSave: boolean;
  createFail: string | null;
  estimateFail: boolean;
  unreadable: number;
  tamper: boolean;
  receivingMs: number;
  copies: { upgrade: number; restore: number };
  copiesFail: boolean;
  copiesLog: string[];
}
const DEFAULTS: Control = {
  pick: "sample", cancelSave: false, createFail: null, estimateFail: false, unreadable: 0, tamper: false, receivingMs: 0,
  copies: { upgrade: 0, restore: 0 }, copiesFail: false, copiesLog: [],
};
const shared = globalThis as { __freemailBackupControl?: Control };
// 旧的那份模块可能还拿着这个对象：只补上缺的字段，不换成新对象
const control: Control = Object.assign(shared.__freemailBackupControl ??= { ...DEFAULTS }, { ...DEFAULTS, ...shared.__freemailBackupControl });

export const mockBackupControl = {
  nextPick(kind: MockPickKind) { control.pick = kind; },
  cancelNextSave() { control.cancelSave = true; },
  failNextCreate(message: string) { control.createFail = message; },
  failNextEstimate() { control.estimateFail = true; },
  unreadableNext(count: number) { control.unreadable = count; },
  tamperNextRestore() { control.tamper = true; },
  receivingFor(ms: number) { control.receivingMs = ms; },
  localCopies(upgrade: number, restore: number) { control.copies = { upgrade, restore }; },
  failLocalCopies() { control.copiesFail = true; },
  copiesLog() { return [...control.copiesLog]; },
};

/** 用一次就回到默认的开关 */
function take<K extends keyof Control>(key: K): Control[K] {
  const value = control[key];
  control[key] = DEFAULTS[key];
  return value;
}

interface MockFile { kind: FileKind; name: string; bytes: number; password: string; summary: BackupSummary; localApiEnabled: boolean }

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));
const fail = (code: string, message: string): AppError => ({ code, message });
const invalid = (message: string) => fail("invalid", message);
const two = (n: number) => String(n).padStart(2, "0");
const day = (at: Date) => `${at.getFullYear()}-${two(at.getMonth() + 1)}-${two(at.getDate())}`;
const stamp = (at: Date) => `${at.getFullYear()}${two(at.getMonth() + 1)}${two(at.getDate())}-${two(at.getHours())}${two(at.getMinutes())}${two(at.getSeconds())}`;

function summary(extra: Partial<BackupSummary>): BackupSummary {
  return {
    format: 1, appVersion: "0.1.1", dbVersion: DB_VERSION, createdAt: 0, includesMail: true,
    accounts: 0, groups: 0, servers: 0, proxies: 0, aliases: 0, forwardRules: 0, mails: 0, payloadLen: 0, ...extra,
  };
}

/** 内置的几份文件。时间按本机时区算，显示出来是整点半点，好核对。里面的本地 API 都是开着的 */
function builtin(kind: Exclude<FileKind, "latest">): MockFile {
  const at = (y: number, m: number, d: number) => new Date(y, m - 1, d, 9, 30).getTime();
  const file = (name: string, bytes: number, extra: Partial<BackupSummary>, password = MOCK_BACKUP_PASSWORD): MockFile =>
    ({ kind, name, bytes, password, summary: summary(extra), localApiEnabled: true });
  switch (kind) {
    case "sample": return file("FreeMail-备份-2026-12-01.freemail-backup", 158_000_000,
      { createdAt: at(2026, 12, 1), accounts: 12, groups: 3, servers: 5, proxies: 4, aliases: 7, forwardRules: 2, mails: 17206, payloadLen: 157_900_000 });
    case "old": return file("FreeMail-备份-2026-03-15.freemail-backup", 21_000_000,
      { appVersion: "0.1.0", dbVersion: 12, createdAt: at(2026, 3, 15), accounts: 8, groups: 2, servers: 4, aliases: 3, mails: 2400, payloadLen: 20_900_000 });
    case "corrupt": return file("损坏的备份.freemail-backup", 4_200_000, { createdAt: at(2026, 11, 2), accounts: 5, payloadLen: 4_100_000 });
    case "tooNew": return file("新版程序的备份.freemail-backup", 3_100_000,
      { appVersion: "0.3.0", dbVersion: DB_VERSION + 1, createdAt: at(2027, 2, 1), accounts: 6, payloadLen: 3_000_000 });
    case "notBackup": return file("账号清单.freemail-backup", 2_048, {}, "");
  }
}

/** 和后端 backup::check_password 一样：按字符计至少 10 个、不能全是空白、不超过 1024 字节 */
function checkPassword(password: string) {
  if (new TextEncoder().encode(password).length > MAX_BYTES) throw invalid(`备份密码太长，最多 ${MAX_BYTES} 字节`);
  if ([...password].length < MIN_CHARS) throw invalid(`备份密码至少 ${MIN_CHARS} 个字符`);
  if (password.trim() === "") throw invalid("备份密码不能全是空白");
}

export function createMockBackup(deps: {
  accounts(): number;
  mails(): number;
  emit: Emit;
  /** 本地 API 现在开没开：生成的备份记下它，恢复这份备份时据此说明本地 API 关掉了没有 */
  localApiEnabled(): boolean;
  /** 有没有收取正在进行：恢复前要等它结束 */
  receiving(): Promise<boolean>;
  /** 叫停正在进行的收取：没开始的邮箱不再收，正在收的收完 */
  stopReceiving(): void;
}): Pick<Api,
  "backupEstimate" | "backupCreate" | "backupCancel" | "backupPick" | "backupInspect" | "backupRestore" | "appRestart" | "localCopies" | "dataDirReveal"> {
  let lastBackupAt: number | null = null;
  let latest: MockFile | null = null;
  let picked: { id: string; file: MockFile } | null = null;
  let running: { cancelled: boolean } | null = null;
  let restored = false;
  let sequence = 0;
  const params = new URLSearchParams(location.search);
  const seeded = (params.get("copies") ?? "").split(",").map(Number);
  if (seeded.length === 2 && seeded.every((n) => Number.isInteger(n) && n >= 0)) control.copies = { upgrade: seeded[0], restore: seeded[1] };
  let copiesFailures = Math.max(0, Math.floor(Number(params.get("copiesFail")) || 0));
  // 每次打开页面重新记，不和默认值共用一个数组
  control.copiesLog = [];

  const estimate = () => {
    const mailBytes = deps.mails() * MAIL_BYTES;
    return { accounts: deps.accounts(), mails: deps.mails(), totalBytes: BASE_BYTES + deps.accounts() * ACCOUNT_BYTES + mailBytes, mailBytes, lastBackupAt };
  };

  function claim() {
    if (restored) throw fail("busy", "已经恢复完成，请先重启 FreeMail");
    if (running) throw fail("busy", "已有备份或恢复任务正在进行");
    const job = { cancelled: false };
    running = job;
    return job;
  }

  /** 按阶段发进度，每个阶段几下；除了替换那一步，每一下之前看一次取消 */
  async function progress(job: { cancelled: boolean }, phases: [BackupPhase, number][], ms: number) {
    const ticks = 5;
    const pause = ms / (phases.length * ticks);
    for (const [phase, total] of phases) {
      for (let i = 0; i <= ticks; i += 1) {
        if (job.cancelled && phase !== "replace") throw fail("cancelled", "操作已取消");
        deps.emit("backup://progress", { phase, done: Math.round((total * i) / ticks), total });
        await sleep(pause);
      }
    }
  }

  function file(id: string): MockFile {
    if (!picked || picked.id !== id) throw invalid("所选的备份文件已失效，请重新选择");
    return picked.file;
  }

  /** 打开文件时的检查顺序和后端一致：先认文件，再核密码，再看版本 */
  async function open(target: MockFile, password: string) {
    if (target.kind === "notBackup") { await sleep(120); throw invalid("所选文件不是 FreeMail 备份"); }
    // 密钥派生要一点时间
    await sleep(350);
    if (password !== target.password) throw fail("backup_password", "备份密码不正确");
    if (target.summary.dbVersion > DB_VERSION) {
      throw invalid(`这份备份来自更新版本的 FreeMail（数据库第 ${target.summary.dbVersion} 版），当前程序只支持到第 ${DB_VERSION} 版，请先升级程序再恢复`);
    }
  }

  const release = (job: { cancelled: boolean }) => { if (running === job) running = null; };

  return {
    async backupEstimate() {
      await sleep(200);
      if (take("estimateFail")) throw fail("db", "模拟：读取数据库大小失败");
      return estimate();
    },

    async backupCreate(password, includeMail) {
      checkPassword(password);
      const job = claim();
      try {
        // 保存对话框
        await sleep(150);
        if (control.cancelSave) {
          control.cancelSave = false;
          return { saved: false, path: null, bytes: 0, summary: null, unreadable: 0 };
        }
        const now = estimate();
        const size = includeMail ? now.totalBytes : now.totalBytes - now.mailBytes;
        const failure = take("createFail");
        if (failure) {
          await progress(job, [["snapshot", size]], 300);
          throw fail("io", failure);
        }
        await progress(job, [["snapshot", size], ["prepare", now.accounts * 3 + (includeMail ? now.mails : 0)], ["write", size]], 1500);
        const createdAt = Date.now();
        const result = summary({
          createdAt, includesMail: includeMail, accounts: now.accounts, groups: 3, servers: 5, proxies: 2, aliases: 4, forwardRules: 1,
          mails: includeMail ? now.mails : 0, payloadLen: size,
        });
        const name = `FreeMail-备份-${day(new Date(createdAt))}.freemail-backup`;
        latest = { kind: "latest", name, bytes: size + 400, password, summary: result, localApiEnabled: deps.localApiEnabled() };
        lastBackupAt = createdAt;
        return { saved: true, path: `~/Documents/${name}`, bytes: latest.bytes, summary: result, unreadable: take("unreadable") };
      } finally {
        release(job);
      }
    },

    async backupCancel() {
      if (running) running.cancelled = true;
    },

    async backupPick() {
      if (restored) throw fail("busy", "已经恢复完成，请先重启 FreeMail");
      const kind = control.pick;
      control.pick = "sample";
      await sleep(120);
      if (kind === "cancel") return null;
      const chosen = kind === "latest" ? latest ?? builtin("sample") : builtin(kind);
      sequence += 1;
      picked = { id: `backup-file-${sequence}`, file: chosen };
      return { id: picked.id, name: chosen.name, bytes: chosen.bytes };
    },

    async backupInspect(id, password) {
      const target = file(id);
      const job = claim();
      try {
        await open(target, password);
        await progress(job, [["verify", target.summary.payloadLen]], 700);
        if (target.kind === "corrupt") throw fail("backup_corrupt", "备份文件已损坏或被改动，无法恢复");
        return { summary: target.summary, currentDbVersion: DB_VERSION, currentAccounts: deps.accounts() };
      } finally {
        release(job);
      }
    },

    async backupRestore(id, password, expectedCreatedAt) {
      const target = file(id);
      const job = claim();
      try {
        // 和外壳一样：先叫停正在进行的收取、等正在收的收完，告诉界面在等什么，期间也能取消
        deps.stopReceiving();
        const heldUntil = Date.now() + take("receivingMs");
        const receiving = async () => Date.now() < heldUntil || await deps.receiving();
        if (await receiving()) {
          deps.emit("backup://progress", { phase: "drain", done: 0, total: 0 });
          for (const deadline = Date.now() + 30_000; await receiving() && Date.now() < deadline;) {
            if (job.cancelled) throw fail("cancelled", "操作已取消");
            await sleep(200);
          }
        }
        if (job.cancelled) throw fail("cancelled", "操作已取消");
        await open(target, password);
        const createdAt = take("tamper") ? target.summary.createdAt + 1 : target.summary.createdAt;
        if (createdAt !== expectedCreatedAt) throw invalid("备份文件在确认后被改动了，请重新选择");
        const { payloadLen, dbVersion } = target.summary;
        await progress(job, [["decrypt", payloadLen]], 500);
        if (target.kind === "corrupt") throw fail("backup_corrupt", "备份文件已损坏或被改动，无法恢复");
        const upgrade: [BackupPhase, number][] = dbVersion < DB_VERSION ? [["upgrade", DB_VERSION - dbVersion]] : [];
        await progress(job, [["check", 1], ...upgrade, ["prepare", target.summary.accounts * 3 + target.summary.mails], ["check", 1], ["replace", 1]], 1500);
        restored = true;
        lastBackupAt = target.summary.createdAt;
        return {
          summary: target.summary,
          preRestoreDir: `~/Library/Application Support/com.freemail.desktop/pre-restore-${stamp(new Date())}`,
          unreadable: take("unreadable"),
          localApiDisabled: target.localApiEnabled,
        };
      } finally {
        release(job);
      }
    },

    async localCopies() {
      await sleep(60);
      if (copiesFailures > 0 || take("copiesFail")) {
        copiesFailures = Math.max(0, copiesFailures - 1);
        control.copiesLog.push("fail");
        throw fail("io", "模拟：读取数据目录失败");
      }
      control.copiesLog.push("ok");
      return { ...control.copies };
    },

    async dataDirReveal() {
      throw fail("preview", "浏览器预览：不会真的打开数据目录");
    },

    async appRestart() {
      if (!restored) throw invalid("还没有完成恢复，不需要重启");
      sessionStorage.setItem("freemail-mock-restarted", "1");
      location.reload();
    },
  };
}
