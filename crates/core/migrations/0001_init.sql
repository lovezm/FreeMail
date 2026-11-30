-- 账号、加密凭据、设置

CREATE TABLE accounts (
  id INTEGER PRIMARY KEY,
  email TEXT NOT NULL COLLATE NOCASE UNIQUE,
  display_name TEXT,
  provider TEXT NOT NULL CHECK (provider IN ('microsoft', 'imap')),
  -- 实际使用的收信通道；微软账号探测成功前为空
  channel TEXT CHECK (channel IN ('imap', 'graph')),
  auth_kind TEXT NOT NULL CHECK (auth_kind IN ('password', 'oauth2')),
  -- IMAP 登录名，为空时使用邮箱地址
  login_name TEXT,
  imap_host TEXT,
  imap_port INTEGER,
  imap_security TEXT CHECK (imap_security IN ('tls', 'starttls', 'none')),
  -- 自建服务器的自签名证书
  tls_accept_invalid INTEGER NOT NULL DEFAULT 0,
  -- 为空表示使用内置的微软应用；四段式导入的账号各带自己的 client_id
  oauth_client_id TEXT,
  -- 上次换令牌成功的端点
  oauth_token_endpoint TEXT,
  state TEXT NOT NULL DEFAULT 'new' CHECK (state IN ('new', 'ok', 'auth_required', 'error')),
  last_error TEXT,
  last_probe_at INTEGER,
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

-- 只存密文。明文用主密钥加密，主密钥保存在系统钥匙串里。
CREATE TABLE secrets (
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  kind TEXT NOT NULL CHECK (kind IN ('password', 'refresh_token')),
  nonce BLOB NOT NULL,
  ciphertext BLOB NOT NULL,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY (account_id, kind)
) WITHOUT ROWID;

CREATE TABLE settings (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
) WITHOUT ROWID;
