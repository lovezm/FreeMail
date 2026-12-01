-- 给已有账号编号划出高水位，删除最后一个账号再添加时也不复用旧编号。
INSERT OR REPLACE INTO settings(key,value)
  SELECT 'internal.account-id-highwater', cast(coalesce(max(id),0) AS text) FROM accounts;

-- 远端标识只在指定账号和文件夹内唯一（IMAP 的标识还包含 UIDVALIDITY）。
CREATE TABLE received_mail (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  folder TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('inbox','junk','sent')),
  remote_id TEXT NOT NULL,
  subject TEXT NOT NULL,
  sender TEXT NOT NULL,
  received_at INTEGER NOT NULL,
  seen INTEGER NOT NULL CHECK (seen IN (0, 1)),
  body_nonce BLOB NOT NULL,
  body_ciphertext BLOB NOT NULL,
  round TEXT NOT NULL,
  UNIQUE(account_id, folder, remote_id)
);
CREATE INDEX received_mail_by_time ON received_mail(received_at DESC, id DESC);
CREATE INDEX received_mail_by_account_time ON received_mail(account_id, received_at DESC, id DESC);
CREATE INDEX received_mail_unread ON received_mail(account_id) WHERE seen=0;
-- 未写入设置时取客户端约定的默认值（并发 40、直连）。
-- 代理地址可能含有凭据，所以设置整体使用本机主密钥加密。
CREATE TABLE receive_settings (
  id INTEGER PRIMARY KEY CHECK (id=1),
  nonce BLOB NOT NULL,
  ciphertext BLOB NOT NULL
);
