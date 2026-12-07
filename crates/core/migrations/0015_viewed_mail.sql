-- 侧栏数字只算"新邮件"：上次点开这个邮箱以后才收到、还没读的。
-- viewed_mail_id 是点开时库里最大的邮件行号（行号只增不复用），比它大的是之后才收下来的；
-- viewed_at 是点开的时间（毫秒）。补收下来的老邮件（比如把"只收最近"改长了）行号虽然大，
-- 邮件时间却早，靠它排除。
-- 两列都空表示这个邮箱还没成功收取过：第一次收下来的都是积压，收完再定起点，不算新邮件。
ALTER TABLE accounts ADD COLUMN viewed_mail_id INTEGER;
ALTER TABLE accounts ADD COLUMN viewed_at INTEGER;

-- 升级前已经收下来的都当成看过了；还没收过信的邮箱留空，等第一次收完
UPDATE accounts
SET viewed_mail_id = (SELECT max(id) FROM received_mail),
    viewed_at = CAST(strftime('%s', 'now') AS INTEGER) * 1000
WHERE EXISTS (SELECT 1 FROM received_mail m WHERE m.account_id = accounts.id);
