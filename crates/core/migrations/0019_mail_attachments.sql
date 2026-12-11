-- 附件清单。不存附件内容：保存时按需从邮箱服务器取，边下边写到用户选的位置，不进数据库。
-- attachment_count：附件个数，不含被 HTML 正文 cid: 引用的内嵌图片。
--   NULL 表示还不知道：升级前收下来的旧缓存，或者收取时清单没取到（例如 Graph 列附件失败）。
--   下次全量收取到这封邮件、或者在阅读窗格（以及本地 API 的单封接口）打开它时补上；增量同步不为它重新下载。
--   这一列是明文，和 verification_kind 一样只透露有没有、有几个，供列表标记和"有附件"筛选用。
-- attachments：附件清单（文件名、类型、大小、IMAP 部件号或 Graph 附件编号、内嵌图片的 Content-ID）。
--   文件名属于邮件内容，和识别结果一样用本机主密钥加密，写成"随机数.密文"两段十六进制，
--   关联数据绑定账号、文件夹和远端标识。清单一项都没有时为 NULL。
ALTER TABLE received_mail ADD COLUMN attachment_count INTEGER CHECK (attachment_count IS NULL OR attachment_count >= 0);
ALTER TABLE received_mail ADD COLUMN attachments TEXT;
-- "有附件"筛选按时间倒序翻页和计数用；没有附件的邮件不进这个索引
CREATE INDEX received_mail_with_attachments ON received_mail(received_at DESC, id DESC) WHERE attachment_count > 0;
