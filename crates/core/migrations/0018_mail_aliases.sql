-- 通用别名簿：任何收信邮箱都能登记别名，苹果隐藏地址是其中一类。只是本机的对应关系，不含凭据，
-- 不会去服务商那里创建或修改别名。
-- address：小写的完整地址；kind 为 domain 时写成 "*@域名"，表示寄到这个域名下任何地址的邮件都在这个邮箱里收。
-- kind：apple 苹果隐藏地址；plus 加号别名；domain 整个域名；other 其他（Outlook 别名、转发来的地址等）。
CREATE TABLE mail_aliases (
  address TEXT PRIMARY KEY COLLATE NOCASE NOT NULL,
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  kind TEXT NOT NULL CHECK (kind IN ('apple', 'plus', 'domain', 'other')),
  note TEXT CHECK (note IS NULL OR length(note) BETWEEN 1 AND 64),
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  CHECK ((kind = 'domain') = (address LIKE '*@%'))
) WITHOUT ROWID;
CREATE INDEX mail_aliases_by_account ON mail_aliases(account_id);

-- 第 6 版的苹果隐藏地址原样搬过来，类型记为 apple。旧触发器和旧表随后删掉：留着的话两边会对不上
-- （旧触发器还会挡住已经从别名簿里移除的地址）。都在同一个升级事务里完成，不会只搬一半。
INSERT INTO mail_aliases(address, account_id, kind, note, created_at, updated_at)
  SELECT lower(address), account_id, 'apple', NULL,
         CAST(strftime('%s','now') AS INTEGER) * 1000, CAST(strftime('%s','now') AS INTEGER) * 1000
  FROM apple_mail_aliases;
DROP TRIGGER reject_account_for_apple_alias;
DROP TABLE apple_mail_aliases;

-- 已登记的完整地址不能再作为可登录账号添加（并发添加时也挡得住）；整个域名的登记不挡真实账号。
-- 苹果隐藏地址沿用原来的报错，程序据此给出苹果的说明。
CREATE TRIGGER reject_account_for_apple_alias BEFORE INSERT ON accounts
WHEN EXISTS(SELECT 1 FROM mail_aliases WHERE address = NEW.email AND kind = 'apple')
BEGIN SELECT RAISE(ABORT, 'apple_mail_alias_is_not_an_account'); END;
CREATE TRIGGER reject_account_for_mail_alias BEFORE INSERT ON accounts
WHEN EXISTS(SELECT 1 FROM mail_aliases WHERE address = NEW.email AND kind IN ('plus', 'other'))
BEGIN SELECT RAISE(ABORT, 'mail_alias_is_not_an_account'); END;

-- 自动发现里被忽略的地址，按邮箱记：同一个地址在别的邮箱里出现仍会列出。
CREATE TABLE alias_dismissals (
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  address TEXT NOT NULL COLLATE NOCASE,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (account_id, address)
) WITHOUT ROWID;
