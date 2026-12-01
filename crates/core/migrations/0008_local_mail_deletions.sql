-- 仅记录本机隐藏的精确远端身份，不保留邮件正文或主题。移除账号时一并清理。
CREATE TABLE local_mail_deletions (
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    source_key TEXT NOT NULL,
    folder TEXT NOT NULL,
    remote_id TEXT NOT NULL,
    PRIMARY KEY (account_id, source_key, folder, remote_id)
) WITHOUT ROWID;
