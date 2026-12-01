-- “隐藏邮件地址”仅映射至实际收件账号，不包含凭据或收发端点。
CREATE TABLE apple_mail_aliases (
    address TEXT PRIMARY KEY COLLATE NOCASE NOT NULL,
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE
) WITHOUT ROWID;
CREATE INDEX apple_mail_aliases_by_account ON apple_mail_aliases(account_id);

-- 即使添加账号与保存别名并发运行，已有别名也不会被注册成可登录账号。
CREATE TRIGGER reject_account_for_apple_alias BEFORE INSERT ON accounts
WHEN EXISTS(SELECT 1 FROM apple_mail_aliases WHERE address=NEW.email)
BEGIN
    SELECT RAISE(ABORT, 'apple_mail_alias_is_not_an_account');
END;
