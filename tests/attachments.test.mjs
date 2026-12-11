// 使用 Node 22.18+：pnpm test:attachments
import test from "node:test";
import assert from "node:assert/strict";
import zh from "../src/locales/zh-CN.json" with { type: "json" };
import {
  LARGE_ATTACHMENT, MAX_FAILURE_GROUPS, groupFailures, kindLabel, revealLabelKey, savableItems, sizeText, stageKey, summaryOf, totalSize, visibleItems,
} from "../src/features/mail/attachments.ts";

const item = (over) => ({ part: "2", name: "a.pdf", fileName: "a.pdf", mime: "application/pdf", size: 10, approx: false, inline: false, kind: "file", risky: false, ...over });
const list = (items) => ({ state: "known", items, count: items.filter((i) => !i.inline).length, truncated: false, filled: false });

test("大附件的门槛和后端一致", () => {
  assert.equal(LARGE_ATTACHMENT, 100 * 1024 * 1024);
});

test("按扩展名和类型认出附件的种类", () => {
  assert.equal(kindLabel("application/octet-stream", "报告.PDF"), "pdf");
  assert.equal(kindLabel("application/pdf", "noext"), "pdf");
  assert.equal(kindLabel("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", "数据"), "sheet");
  assert.equal(kindLabel("application/octet-stream", "数据.xlsx"), "sheet");
  assert.equal(kindLabel("application/octet-stream", "稿.docx"), "word");
  assert.equal(kindLabel("application/vnd.ms-powerpoint", "x"), "slides");
  assert.equal(kindLabel("application/zip", "x"), "archive");
  assert.equal(kindLabel("application/octet-stream", "包.7z"), "archive");
  assert.equal(kindLabel("image/png", ""), "image");
  assert.equal(kindLabel("text/plain", "说明"), "text");
  assert.equal(kindLabel("message/rfc822", "转发"), "mail");
  assert.equal(kindLabel("application/octet-stream", "会议纪要.eml"), "mail");
  assert.equal(kindLabel("text/calendar", "invite"), "calendar");
  assert.equal(kindLabel("audio/mpeg", "x"), "audio");
  assert.equal(kindLabel("video/mp4", "x"), "video");
  assert.equal(kindLabel("application/x-msdownload", "安装程序.exe"), "file");
  assert.equal(kindLabel("application/octet-stream", "名字.超长的扩展名不算扩展名不算扩展名"), "file");
});

test("大小写成好读的样子，估算的前面加约", () => {
  assert.equal(sizeText(item({ size: 1_258_291 })), "1.2 MB");
  assert.equal(sizeText(item({ size: 230 * 1024 * 1024, approx: true })), "约 230 MB");
  assert.equal(sizeText(item({ size: 512 })), "512 B");
});

test("内嵌图片默认收起，全部保存不含内嵌图片和云端链接", () => {
  const all = list([item({ part: "2" }), item({ part: "3", inline: true }), item({ part: "4", kind: "link" }), item({ part: "5", kind: "message" })]);
  assert.deepEqual(visibleItems(all, false).map((i) => i.part), ["2", "4", "5"]);
  assert.deepEqual(visibleItems(all, true).map((i) => i.part), ["2", "3", "4", "5"]);
  assert.deepEqual(savableItems(all).map((i) => i.part), ["2", "5"]);
  assert.deepEqual(totalSize([item({ size: 5 }), item({ size: 7 })]), { size: 12, approx: false });
  assert.deepEqual(totalSize([item({ size: 5 }), item({ size: 7, approx: true })]), { size: 12, approx: true });
  assert.deepEqual(totalSize([]), { size: 0, approx: false });
});

test("摘要的个数含云端链接和没列出的，大小只算能下载的", () => {
  assert.deepEqual(summaryOf(list([item({ size: 1024 }), item({ part: "3", size: 1024 })])), { key: "summary", count: 2, size: "2 KB" });
  assert.equal(summaryOf(list([item({ approx: true })])).key, "summaryApprox");
  // 只有云端链接：没有能下载的，只写个数，不写"共 0 B"
  const onlyLink = summaryOf(list([item({ kind: "link", size: 0 })]));
  assert.deepEqual(onlyLink, { key: "summaryCount", count: 1, size: "0 B" });
  assert.equal(zh.mail.attachments[onlyLink.key].replace("{{count}}", 1), "1 个附件");
  // 有链接或清单截断时，写明是可下载的那部分
  assert.equal(summaryOf(list([item({}), item({ part: "r", kind: "link" })])).key, "summaryPartial");
  const truncated = { ...list([item({ approx: true })]), count: 300, truncated: true };
  assert.deepEqual(summaryOf(truncated), { key: "summaryPartialApprox", count: 300, size: "10 B" });
  // 内嵌图片不算可下载的附件，也不让大小变成"可下载的"
  assert.equal(summaryOf(list([item({}), item({ part: "i", inline: true })])).key, "summary");
});

test("全部保存的失败按原因归拢且最多列三种", () => {
  const items = [item({ part: "1.2", name: "", fileName: "附件-1.png" }), item({ part: "3", name: "b.pdf", fileName: "b.pdf" })];
  const same = Array.from({ length: 30 }, (_, i) => ({ part: String(i), name: `文件${i}.pdf`, message: "登录不上" }));
  assert.deepEqual(groupFailures(same, items), { groups: [{ message: "登录不上", names: same.map((f) => f.name) }], more: 0 }, "同一个原因只写一次");
  // 后端没给名字时用清单里的文件名，清单里也找不到才用编号
  assert.deepEqual(groupFailures([{ part: "1.2", name: "", message: "x" }, { part: "9", name: "", message: "x" }], items).groups[0].names, ["附件-1.png", "9"]);
  const many = ["一", "二", "三", "四", "五"].map((message, i) => ({ part: String(i), name: `f${i}`, message }));
  many.push({ part: "x", name: "fx", message: "五" });
  const grouped = groupFailures(many, items);
  assert.equal(grouped.groups.length, MAX_FAILURE_GROUPS);
  assert.equal(grouped.more, 3, "列不下的原因涉及的附件数");
  const a = zh.mail.attachments;
  assert.ok(a.failedGroup.includes("{{count}}") && a.failedGroup.includes("{{message}}") && a.failedMore.includes("{{count}}"));
});

test("保存进行中按阶段说明在等什么", () => {
  const p = (stage) => ({ jobId: "j", index: 0, count: 1, done: 0, total: 10, stage });
  assert.equal(stageKey(undefined, false), null, "还没有进度（系统保存对话框还开着）时不说");
  assert.equal(stageKey(p("queued"), false), "queued");
  assert.equal(stageKey(p("connecting"), false), "connecting");
  assert.equal(stageKey(p("receiving"), false), null, "正在接收时画进度条");
  assert.equal(stageKey(p("receiving"), true), "cancelling");
  for (const key of ["queued", "connecting", "cancelling", "unknown", "unknownOffline", "check", "summaryPartial", "summaryPartialApprox", "summaryCount"]) {
    assert.ok(zh.mail.attachments[key], "缺少文案：mail.attachments." + key);
  }
  assert.ok(zh.mail.missingCidPartial.includes("{{count}}") && zh.mail.missingCidRetry);
  assert.ok(zh.mail.search.attachmentsEmptyHint.includes("全量") && zh.mail.search.refetchFull);
});

test("在访达中显示按系统换叫法", () => {
  assert.equal(revealLabelKey("Mozilla/5.0 (Macintosh; Intel Mac OS X 15_0)"), "mail.attachments.revealMac");
  assert.equal(revealLabelKey("Mozilla/5.0 (Windows NT 10.0; Win64; x64)"), "mail.attachments.revealWindows");
  assert.equal(revealLabelKey("Mozilla/5.0 (X11; Linux x86_64)"), "mail.attachments.revealOther");
});

test("附件用到的文案都写了", () => {
  const a = zh.mail.attachments;
  for (const key of ["title", "summary", "summaryApprox", "loading", "failed", "legacy", "save", "saveLabel", "saveAll", "saving", "savingAll",
    "cancel", "cancelLabel", "cancelAll", "saved", "savedAll", "savedSome", "failedItem", "cancelledSome", "saveFailed", "saveAllFailed",
    "revealMac", "revealWindows", "revealOther", "largeTitle", "largeBody", "largeAllBody", "largeConfirm", "risky", "link",
    "inlineKind", "inlineToggle", "inlineHide", "more"]) {
    assert.ok(a[key], "缺少文案：mail.attachments." + key);
  }
  for (const kind of ["pdf", "word", "sheet", "slides", "archive", "image", "text", "mail", "calendar", "audio", "video", "file"]) {
    assert.ok(a.kinds[kind], "缺少类型名：" + kind);
  }
  assert.ok(a.saveLabel.includes("{{name}}") && a.summary.includes("{{count}}") && a.summary.includes("{{size}}"));
  assert.ok(a.savedSome.includes("{{saved}}") && a.savedSome.includes("{{failed}}"));
  assert.ok(zh.mail.hasAttachments.includes("{{count}}"));
  assert.ok(zh.mail.missingCid.includes("{{count}}") && zh.mail.missingCidLoad && zh.mail.missingCidLoading && zh.mail.missingCidNone);
  assert.equal(zh.mail.search.attachments, "有附件");
  assert.ok(zh.mail.search.attachmentsHint.includes("升级前"));
  assert.ok(zh.commands.items.filterAttachments.title && zh.commands.items.filterAttachments.keywords);
});
