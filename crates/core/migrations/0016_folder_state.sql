-- 每个 IMAP 文件夹上次照常对完账时服务器报的几个数。下一轮打开文件夹时四个数都没变，
-- 说明这期间没来新邮件、没删邮件、没改过标记，可以不取整份清单。
-- history_days 是当时的"只收最近多少天"：改过以后要重新对账，把范围里缺的补上。
CREATE TABLE mail_folder_state (
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  source_key TEXT NOT NULL,
  folder TEXT NOT NULL,
  uid_validity INTEGER NOT NULL,
  uid_next INTEGER,
  message_count INTEGER,
  mod_seq INTEGER,
  history_days INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY (account_id, source_key, folder)
);
