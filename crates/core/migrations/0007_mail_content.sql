-- 老缓存没有服务器身份，只含加密纯文本。原记录保持可读；重新收取后才可远端操作。
-- 非 NULL 时，加密载荷同时包含 text、html 和是否完整，且认证数据绑定到收取来源。
ALTER TABLE received_mail ADD COLUMN source_key TEXT;
