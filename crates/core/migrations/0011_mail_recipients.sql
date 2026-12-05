-- 邮件头里的收件地址。NULL 表示旧缓存，还不知道收件人；下次收取这个邮箱时补上。
-- 内容是 JSON 数组，每项 {"name":显示名,"address":小写地址,"kind":"to"|"cc"|"delivered"}。
ALTER TABLE received_mail ADD COLUMN recipients TEXT;

-- 按收件地址找邮件用的索引。由下面两个触发器随 recipients 一起维护，程序不直接写它。
-- 触发器里用 ON CONFLICT DO NOTHING 而不是 INSERT OR IGNORE：保存邮件走的是
-- "INSERT ... ON CONFLICT DO UPDATE"，更新那一支会按外层语句的策略执行，OR IGNORE 在里面不起作用，
-- 同一封邮件里出现两个只差大小写的地址时会让整次保存失败。
CREATE TABLE mail_recipients (
  address TEXT NOT NULL COLLATE NOCASE,
  mail_id INTEGER NOT NULL REFERENCES received_mail(id) ON DELETE CASCADE,
  PRIMARY KEY (address, mail_id)
) WITHOUT ROWID;
-- 邮件被删除时按 mail_id 级联清理
CREATE INDEX mail_recipients_by_mail ON mail_recipients(mail_id);

CREATE TRIGGER received_mail_recipients_added AFTER INSERT ON received_mail
WHEN NEW.recipients IS NOT NULL
BEGIN
  INSERT INTO mail_recipients(address, mail_id)
    SELECT json_extract(value, '$.address'), NEW.id FROM json_each(NEW.recipients)
    WHERE json_extract(value, '$.address') IS NOT NULL
    ON CONFLICT DO NOTHING;
END;

CREATE TRIGGER received_mail_recipients_changed AFTER UPDATE OF recipients ON received_mail
BEGIN
  DELETE FROM mail_recipients WHERE mail_id = NEW.id;
  INSERT INTO mail_recipients(address, mail_id)
    SELECT json_extract(value, '$.address'), NEW.id FROM json_each(NEW.recipients)
    WHERE NEW.recipients IS NOT NULL AND json_extract(value, '$.address') IS NOT NULL
    ON CONFLICT DO NOTHING;
END;
