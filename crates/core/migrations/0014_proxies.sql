-- 代理清单，以及每个邮箱、每个分组走哪条路。
-- 代理地址里可能带用户名和密码，整条加密保存。

CREATE TABLE proxies (
  -- 编号不复用：界面按编号记着测试结果，删掉的代理的结果不能落到新加的上
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  nonce BLOB NOT NULL,
  ciphertext BLOB NOT NULL,
  note TEXT,
  -- 参不参与"从代理池自动分配"。关掉后只能被指定给某个邮箱或分组
  in_pool INTEGER NOT NULL DEFAULT 1,
  created_at INTEGER NOT NULL
);

-- inherit：邮箱跟随分组，分组跟随全局设置；direct：直连；fixed：用 proxy_id 那个代理；
-- pool：从代理池里分一个固定下来
ALTER TABLE accounts ADD COLUMN proxy_mode TEXT NOT NULL DEFAULT 'inherit'
  CHECK (proxy_mode IN ('inherit', 'direct', 'fixed', 'pool'));
-- 指定的代理。还被指定着的代理不能删
ALTER TABLE accounts ADD COLUMN proxy_id INTEGER REFERENCES proxies(id);
-- 代理池分给这个邮箱的代理。分到以后一直用它，它被删掉后下次重新分
ALTER TABLE accounts ADD COLUMN pool_proxy_id INTEGER REFERENCES proxies(id) ON DELETE SET NULL;

ALTER TABLE groups ADD COLUMN proxy_mode TEXT NOT NULL DEFAULT 'inherit'
  CHECK (proxy_mode IN ('inherit', 'direct', 'fixed', 'pool'));
ALTER TABLE groups ADD COLUMN proxy_id INTEGER REFERENCES proxies(id);

CREATE INDEX accounts_proxy ON accounts(proxy_id) WHERE proxy_id IS NOT NULL;
CREATE INDEX accounts_pool_proxy ON accounts(pool_proxy_id) WHERE pool_proxy_id IS NOT NULL;
CREATE INDEX groups_proxy ON groups(proxy_id) WHERE proxy_id IS NOT NULL;
