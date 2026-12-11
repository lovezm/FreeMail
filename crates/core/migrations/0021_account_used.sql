-- 邮箱「已用」标记：拿去注册过的邮箱由用户标上，取下一个未用邮箱时跳过。
-- used_at：第一次标为已用的时刻（毫秒时间戳，和 created_at 一样），空值表示未用；重复标记不覆盖，取消时清空。
-- 只是明文时刻，不含凭据，不是密文列也不是摘要列，随整库备份带走。批量导入更新已有账号时不动这一列。
ALTER TABLE accounts ADD COLUMN used_at INTEGER CHECK (used_at IS NULL OR used_at > 0);
