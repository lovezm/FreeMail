-- 本机改过已读状态、还没写回服务器的邮件。每封邮件至多一条，后改的覆盖先改的。
-- 邮件被删除、被重新收取替换，或账号被移除时，随邮件一起清理。
CREATE TABLE mail_pending_ops (
  mail_id INTEGER PRIMARY KEY REFERENCES received_mail(id) ON DELETE CASCADE,
  -- 要写回服务器的目标状态
  seen INTEGER NOT NULL CHECK (seen IN (0, 1)),
  attempts INTEGER NOT NULL DEFAULT 0,
  last_error TEXT,
  created_at INTEGER NOT NULL
) WITHOUT ROWID;
