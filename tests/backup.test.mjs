// 使用 Node 22.18+：pnpm test:backup
import test from "node:test";
import assert from "node:assert/strict";
import zh from "../src/locales/zh-CN.json" with { type: "json" };
import { PASSWORD_MIN_CHARS, passwordStrength } from "../src/features/backup/passwordStrength.ts";
import { BACKUP_PHASES, formatBytes, phaseKey, progressCounts, progressPercent } from "../src/features/backup/backup.ts";

const level = (password) => passwordStrength(password).level;

test("强度分级：太短、弱、一般、强", () => {
  assert.equal(PASSWORD_MIN_CHARS, 10, "和后端的下限一致");
  assert.deepEqual(passwordStrength(""), { chars: 0, tooShort: true, level: 0 });
  assert.deepEqual(passwordStrength("abcdefghi"), { chars: 9, tooShort: true, level: 0 });
  assert.equal(level("abcdefghik"), 1, "10 个小写字母");
  assert.equal(level("abcdefghik12"), 2, "12 个字符、两类");
  assert.equal(level("abcdefg12!"), 2, "不到 12 个字符但有三类");
  assert.equal(level("Abcdefgh12!x"), 3, "12 个字符、四类");
  assert.equal(level("correct horse battery"), 3, "16 个字符以上、两类（小写和空格）");
  assert.equal(level("correcthorsebattery"), 2, "16 个字符以上只有一类：一般");
  assert.equal(level("Correct-Horse-9"), 3);
});

test("同一个字符和常见连续串算弱，不管多长、有几类", () => {
  for (const weak of ["aaaaaaaaaaaa", "1111111111111111", "1234567890", "0987654321", "7890123456", "abcdefghijklmnop", "qwertyuiopqw", "QWERTYUIOP", "zyxwvutsrqponm", "asdfghjklasdfghjkl"]) {
    assert.equal(level(weak), 1, weak);
  }
  assert.equal(level("1234567890ab"), 2, "连续串后面多两个字母就不算连续串了，12 个字符算一般");
});

test("按码点计字符数：一个汉字、一个表情各算一个", () => {
  assert.equal(passwordStrength("密".repeat(9)).tooShort, true);
  assert.deepEqual(passwordStrength("密".repeat(10)), { chars: 10, tooShort: false, level: 1 });
  const emoji = "\u{1F511}".repeat(10);
  assert.equal(emoji.length, 20, "UTF-16 长度是 20");
  assert.equal(passwordStrength(emoji).chars, 10);
  assert.equal(passwordStrength("我的备份密码很长很长啊").level, 1, "11 个汉字只有一类");
  assert.equal(passwordStrength("我的备份密码 2026 年用的").level, 2, "15 个字符、两类（汉字和空格算一类，数字一类）");
  assert.equal(passwordStrength("我的备份密码是 2026 年的春天").level, 3, "17 个字符、两类");
});

test("字节数写成好读的样子", () => {
  assert.equal(formatBytes(0), "0 B");
  assert.equal(formatBytes(-5), "0 B");
  assert.equal(formatBytes(1023), "1023 B");
  assert.equal(formatBytes(1024), "1 KB");
  assert.equal(formatBytes(9 * 1024), "9 KB");
  assert.equal(formatBytes(1536 * 1024), "1.5 MB");
  assert.equal(formatBytes(155 * 1024 * 1024), "155 MB");
  assert.equal(formatBytes(3 * 1024 ** 4), "3 TB");
  assert.equal(formatBytes(Number.NaN), "0 B");
});

test("进度的百分比和数字", () => {
  assert.equal(progressPercent(null), 0);
  assert.equal(progressPercent({ phase: "write", done: 50, total: 200 }), 25);
  assert.equal(progressPercent({ phase: "upgrade", done: 0, total: 0 }), 100, "总数为 0 时按做完算");
  assert.equal(progressPercent({ phase: "write", done: 300, total: 200 }), 100);
  assert.deepEqual(progressCounts({ phase: "write", done: 1024, total: 2 * 1024 * 1024 }), { done: "1 KB", total: "2 MB" });
  assert.deepEqual(progressCounts({ phase: "prepare", done: 1200, total: 17206 }), { done: "1,200", total: "17,206" });
  assert.equal(progressPercent({ phase: "drain", done: 0, total: 0 }), 0, "等收取结束时进度条留空，不按做完算");
  assert.equal(progressCounts({ phase: "drain", done: 0, total: 0 }), null, "等收取结束时不显示数字");
});

test("每个阶段都有文案，界面用到的文案都写了", () => {
  assert.deepEqual([...BACKUP_PHASES].sort(), Object.keys(zh.backup.phase).sort(), "阶段和文案一一对应");
  for (const phase of BACKUP_PHASES) {
    const [, group, key] = phaseKey(phase).split(".");
    assert.ok(zh.backup[group][key], phase);
  }
  for (const n of ["0", "1", "2", "3"]) assert.ok(zh.backup.strength[n], "强度 " + n);
  for (const k of ["password", "corrupt"]) assert.ok(zh.backup.restore.errors[k], k);
  assert.notEqual(zh.backup.restore.errors.password, zh.backup.restore.errors.corrupt, "密码错误和文件损坏的提示不同");
  assert.ok(zh.backup.includeMailHint.includes("{{size}}") && zh.backup.includeMailHint.includes("{{count}}") && zh.backup.includeMailHint.includes("{{small}}"));
  assert.ok(zh.backup.restore.confirmText.includes("{{current}}") && zh.backup.restore.confirmText.includes("pre-restore"));
  assert.ok(zh.backup.restore.willUpgrade.includes("{{version}}") && zh.backup.restore.willUpgrade.includes("{{current}}"));
  assert.equal(zh.backup.tooShort, "至少 10 个字符");
  assert.equal(zh.backup.mismatch, "两次输入的密码不一致");
  assert.equal(zh.commands.items.openBackup.title, "备份与恢复");
  for (const k of ["readCancelled", "cancelled"]) assert.ok(zh.backup.restore[k], k);
  assert.ok(zh.backup.restore.cancelled.includes("没有改动"), "取消恢复时说明当前数据没动过");
  assert.ok(!zh.backup.restore.localApiOff.includes("设置里"), "本地 API 的开关不在收发设置里");
  assert.ok(zh.backup.restore.localApiOff.includes(`「${zh.accounts.more}」`) && zh.backup.restore.localApiOff.includes(`「${zh.localApi.title}」`),
    "写明到侧栏「更多」菜单里的哪一项重新开启");
});
