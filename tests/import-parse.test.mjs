// 使用 Node 22.18+：pnpm test:import
// 界面模拟数据里的导入解析和 Rust 的 crates/core/src/import.rs 共用 tests/fixtures/import-cases.json，
// 这里逐条比对；另外检查读文件时的编码识别和预检表的勾选规则。
import test from "node:test";
import assert from "node:assert/strict";
import cases from "./fixtures/import-cases.json" with { type: "json" };
import relay from "../shared/apple-private-mail.json" with { type: "json" };
import { MAX_LINES, parseImportText, tooManyLines } from "../src/ipc/importParse.ts";
import { decodeImportBytes, isImportFileName } from "../src/features/add-account/importFile.ts";
import { countChecked, defaultChecked, filterCounts, isChecked, picksFor, selectable } from "../src/features/add-account/importSelection.ts";

// 和 Rust 的 presets::is_microsoft 一样的几个域名；样例里只用 example.com 这类虚构地址，不会碰到
const MICROSOFT = ["outlook.com", "hotmail.com", "live.com", "live.cn", "msn.com"];
const ctx = {
  isMicrosoft: (email) => MICROSOFT.includes(email.slice(email.lastIndexOf("@") + 1).toLowerCase()),
  relayHint: (domain) => (relay.domains.includes(domain) ? relay.loginHint : null),
};

/** 和 Rust 那边的比较方式一致：每行一条，按行号排 */
function actualRows(parsed) {
  const rows = [];
  for (const e of parsed.microsoft) {
    rows.push({ line: e.lineNo, kind: "microsoft", email: e.email, password: e.password, clientId: e.clientId, refreshToken: e.refreshToken, note: e.note, delimiter: e.delimiter });
  }
  for (const e of parsed.password) {
    rows.push({ line: e.lineNo, kind: "password", email: e.email, password: e.password, note: e.note, delimiter: e.delimiter });
  }
  for (const e of parsed.duplicateLines) rows.push({ line: e.lineNo, duplicateOf: e.firstLine });
  for (const e of parsed.invalid) rows.push({ line: e.lineNo, invalid: e.reason, preview: e.preview });
  return rows.sort((a, b) => a.line - b.line);
}

test("与 Rust 共用的样例逐条一致", () => {
  assert.ok(cases.length >= 20);
  for (const c of cases) {
    const parsed = parseImportText(c.text, ctx);
    const header = parsed.header && { line: parsed.header.lineNo, delimiter: parsed.header.delimiter, columns: parsed.header.columns };
    assert.deepEqual(header ?? undefined, c.header, `${c.name}：表头`);
    if (c.total !== undefined) assert.equal(parsed.total, c.total, `${c.name}：总行数`);
    const actual = actualRows(parsed);
    assert.equal(actual.length, c.rows.length, `${c.name}：行数`);
    actual.forEach((got, i) => {
      const want = c.rows[i];
      if (typeof want.invalid === "string") {
        assert.equal(got.line, want.line, c.name);
        assert.ok(got.invalid?.includes(want.invalid), `${c.name}：第 ${want.line} 行的原因“${got.invalid}”里没有“${want.invalid}”`);
        if (want.preview !== undefined) assert.equal(got.preview, want.preview, `${c.name}：报错片段`);
      } else {
        assert.deepEqual(got, want.kind && want.note === undefined ? { ...want, note: null } : want, c.name);
      }
    });
  }
});

test("微软邮箱、别名和苹果转发地址的提示", () => {
  const aliasHint = (email) => (email.toLowerCase() === "alias@example.com" ? "别名提示" : null);
  const parsed = parseImportText(
    "a@outlook.com----pw\nb@hotmail.com,pw,备注\nalias@EXAMPLE.com----pw\nx@private.icloud.com----pw\nc@outlook.com\tpw\t11111111-2222-3333-4444-555555555555\tTOKEN",
    { ...ctx, aliasHint },
  );
  const reasons = parsed.invalid.map((line) => line.reason);
  assert.match(reasons[0], /四段式/);
  assert.match(reasons[1], /实际是 3 段/);
  assert.equal(reasons[2], "别名提示");
  assert.equal(reasons[3], relay.loginHint);
  assert.equal(parsed.microsoft[0].email, "c@outlook.com");
});

test("行数上限", () => {
  const many = "a@example.com----pw\n".repeat(MAX_LINES);
  assert.equal(tooManyLines(many), false);
  assert.equal(tooManyLines(`${many}b@example.com----pw`), true);
});

test("读文件：按标记和内容认出编码", () => {
  const bytes = (hex) => Uint8Array.from(hex.match(/../g).map((h) => parseInt(h, 16)));
  // GBK 的“邮箱,密码,备注”和“工作号”
  assert.deepEqual(decodeImportBytes(bytes("d3cacfe42cc3dcc2eb2cb1b8d7a2")), { text: "邮箱,密码,备注", encoding: "gbk" });
  assert.deepEqual(decodeImportBytes(bytes("b9a4d7f7bac5")), { text: "工作号", encoding: "gbk" });
  // 带标记的 UTF-8：标记去掉
  const utf8 = new Uint8Array([0xef, 0xbb, 0xbf, ...new TextEncoder().encode("工作号")]);
  assert.deepEqual(decodeImportBytes(utf8), { text: "工作号", encoding: "utf-8" });
  assert.deepEqual(decodeImportBytes(new TextEncoder().encode("a@example.com,pw")), { text: "a@example.com,pw", encoding: "utf-8" });
  // 带标记的 UTF-16（小端、大端）
  assert.deepEqual(decodeImportBytes(bytes("fffe4100e55d")), { text: "A工", encoding: "utf-16le" });
  assert.deepEqual(decodeImportBytes(bytes("feff00415de5")), { text: "A工", encoding: "utf-16be" });
  assert.throws(() => decodeImportBytes(new Uint8Array()), /空的/);
  assert.throws(() => decodeImportBytes(bytes("504b030414000600")), /Excel/);
  assert.throws(() => decodeImportBytes(bytes("410042000000")), /不是文本文件/);
  assert.throws(() => decodeImportBytes(bytes("ff80ff80")), /无法识别文件编码/);
  assert.equal(isImportFileName("账号.CSV"), true);
  assert.equal(isImportFileName("账号.xlsx"), false);
  assert.equal(isImportFileName("csv"), false);
});

const row = (lineNo, status, email = `u${lineNo}@example.com`) => ({
  lineNo, email, kind: "password", delimiter: "dashes", serverId: null, serverName: null, status,
  accountId: null, firstLine: null, reason: null, note: null,
});

test("预检表：默认勾选、能否勾选和交给后端的勾选", () => {
  const rows = [row(1, "new"), row(2, "changed"), row(3, "rotated"), row(4, "same"), row(5, "conflict"), row(6, "invalid", null), row(7, "duplicate", "u1@example.com"), row(8, "unmatched")];
  assert.deepEqual(rows.map((r) => selectable(r, false)), [true, false, false, false, false, false, false, false]);
  assert.deepEqual(rows.map((r) => selectable(r, true)), [true, true, true, false, false, false, false, false]);
  assert.deepEqual(rows.map((r) => defaultChecked(r, true)), [true, true, false, false, false, false, false, false]);

  assert.deepEqual(picksFor(rows, {}, false), [{ lineNo: 1, email: "u1@example.com" }]);
  assert.deepEqual(picksFor(rows, {}, true).map((p) => p.lineNo), [1, 2]);
  // 勾选按小写邮箱记住；不能勾的行记了也不算
  const checks = { "u1@example.com": false, "u3@example.com": true, "u4@example.com": true };
  assert.deepEqual(picksFor(rows, checks, true).map((p) => p.lineNo), [2, 3]);
  assert.equal(isChecked(row(9, "new", "U1@Example.com"), checks, false), false);
  assert.deepEqual(countChecked(rows, checks, true), { add: 0, update: 2 });
  assert.deepEqual(countChecked(rows, {}, false), { add: 1, update: 0 });
  const counts = filterCounts(rows);
  assert.deepEqual(counts, { all: 8, new: 1, updatable: 2, same: 1, problem: 3, duplicate: 1 });
  // 每种状态都归到某一类，各类加起来等于总行数
  assert.equal(counts.new + counts.updatable + counts.same + counts.problem + counts.duplicate, counts.all);
});
