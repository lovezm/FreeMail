-- 从邮件里认出的验证码和验证链接。
-- verification_kind：NULL 表示还没识别过（升级前的旧缓存，程序启动后在后台补上）；
--   0 没有；1 有验证码；2 有验证链接；3 两样都有。
-- verification：识别结果 {"code":…,"link":…}，用本机主密钥加密后写成"随机数.密文"两段十六进制；
--   什么都没认出时为 NULL。正文是加密保存的，从正文里认出来的东西也不能明文落盘；
--   主题本来就是明文，写在主题里的验证码不在此列。
ALTER TABLE received_mail ADD COLUMN verification_kind INTEGER;
ALTER TABLE received_mail ADD COLUMN verification TEXT;
-- 后台补算时用来找还没识别的邮件；补完以后这个索引是空的。
CREATE INDEX received_mail_unscanned ON received_mail(id) WHERE verification_kind IS NULL;
