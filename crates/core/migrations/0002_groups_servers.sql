-- 分组、邮局（可保存的服务器配置）、账号备注。
-- 自定义账号原先各自内嵌服务器地址，这里改为引用邮局，并把已有账号的配置迁移过去。

CREATE TABLE groups (
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL COLLATE NOCASE UNIQUE,
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL
);

CREATE TABLE mail_servers (
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL COLLATE NOCASE UNIQUE,
  imap_host TEXT NOT NULL,
  imap_port INTEGER NOT NULL,
  imap_security TEXT NOT NULL CHECK (imap_security IN ('tls', 'starttls', 'none')),
  -- 自建服务器的自签名证书
  tls_accept_invalid INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

-- 一个域名只归属一个邮局；一个邮局可以有多个域名
CREATE TABLE mail_server_domains (
  domain TEXT PRIMARY KEY COLLATE NOCASE,
  server_id INTEGER NOT NULL REFERENCES mail_servers(id) ON DELETE CASCADE
) WITHOUT ROWID;

ALTER TABLE accounts ADD COLUMN group_id INTEGER REFERENCES groups(id) ON DELETE SET NULL;
ALTER TABLE accounts ADD COLUMN server_id INTEGER REFERENCES mail_servers(id);
ALTER TABLE accounts ADD COLUMN note TEXT;

-- 把已有自定义账号内嵌的服务器配置整理成邮局：同一个地址加端口算一个邮局。
-- 名称用服务器地址；非 993 端口的带上端口号以免重名。
INSERT INTO mail_servers (name, imap_host, imap_port, imap_security, tls_accept_invalid, created_at, updated_at)
SELECT
  lower(imap_host) || CASE WHEN imap_port = 993 THEN '' ELSE ':' || imap_port END,
  lower(imap_host),
  imap_port,
  min(imap_security),
  max(tls_accept_invalid),
  CAST(strftime('%s', 'now') AS INTEGER) * 1000,
  CAST(strftime('%s', 'now') AS INTEGER) * 1000
FROM accounts
WHERE provider = 'imap'
  AND imap_host IS NOT NULL
  AND imap_port IS NOT NULL
  AND imap_security IS NOT NULL
GROUP BY lower(imap_host), imap_port;

UPDATE accounts
SET server_id = (
  SELECT s.id FROM mail_servers s
  WHERE s.imap_host = lower(accounts.imap_host) AND s.imap_port = accounts.imap_port
)
WHERE provider = 'imap' AND imap_host IS NOT NULL;

-- 这些账号的域名顺带归到各自的邮局名下，之后导入同域名的邮箱可以自动匹配。
-- 同一个域名出现在多个邮局时只保留先遇到的那个。
INSERT OR IGNORE INTO mail_server_domains (domain, server_id)
SELECT lower(substr(email, instr(email, '@') + 1)), server_id
FROM accounts
WHERE provider = 'imap' AND server_id IS NOT NULL AND instr(email, '@') > 0
ORDER BY id;

ALTER TABLE accounts DROP COLUMN imap_host;
ALTER TABLE accounts DROP COLUMN imap_port;
ALTER TABLE accounts DROP COLUMN imap_security;
ALTER TABLE accounts DROP COLUMN tls_accept_invalid;

CREATE INDEX idx_accounts_group ON accounts(group_id);
CREATE INDEX idx_accounts_server ON accounts(server_id);
