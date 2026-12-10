-- 新邮件转发规则：收到新邮件时按条件 POST 到用户设定的地址。
-- 目标地址常含机器人密钥，整条加密保存（与 proxies 相同做法），界面只拿到遮住密钥的写法。
CREATE TABLE forward_rules (
  -- 编号不复用：投递记录和界面上的结果按编号对应
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL,
  enabled INTEGER NOT NULL DEFAULT 1,
  -- all：全部邮箱；accounts：forward_rule_accounts 里的邮箱；groups：forward_rule_groups 里的分组
  scope TEXT NOT NULL CHECK (scope IN ('all', 'accounts', 'groups')),
  -- 条件：空表示不限。一个框里可写多个词（逗号、顿号或换行分开），命中任一即可；不同条件要同时满足
  sender_contains TEXT,
  subject_contains TEXT,
  recipient_contains TEXT,
  -- 只转发认出了验证码或验证链接的
  verification_only INTEGER NOT NULL DEFAULT 0,
  format TEXT NOT NULL CHECK (format IN ('json', 'telegram', 'wecom', 'feishu')),
  target_nonce BLOB NOT NULL,
  target_ciphertext BLOB NOT NULL,
  -- 经哪个代理发；NULL 是直连。被规则指定着的代理不能删（不设 ON DELETE，删除前在程序里拦）
  proxy_id INTEGER REFERENCES proxies(id),
  -- 最近一次结果：ok 成功、failed 失败；测试消息也记在这里，last_test 标明
  last_status TEXT CHECK (last_status IN ('ok', 'failed')),
  last_http INTEGER,
  -- 错误摘要，已去掉密钥并截断；成功时为空
  last_detail TEXT,
  last_test INTEGER NOT NULL DEFAULT 0,
  -- 实际发了几次（失败后重试过一次是 2）
  last_attempts INTEGER,
  last_at INTEGER,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE TABLE forward_rule_accounts (
  rule_id INTEGER NOT NULL REFERENCES forward_rules(id) ON DELETE CASCADE,
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  PRIMARY KEY (rule_id, account_id)
) WITHOUT ROWID;
CREATE INDEX forward_rule_accounts_by_account ON forward_rule_accounts(account_id);

CREATE TABLE forward_rule_groups (
  rule_id INTEGER NOT NULL REFERENCES forward_rules(id) ON DELETE CASCADE,
  group_id INTEGER NOT NULL REFERENCES groups(id) ON DELETE CASCADE,
  PRIMARY KEY (rule_id, group_id)
) WITHOUT ROWID;
CREATE INDEX forward_rule_groups_by_group ON forward_rule_groups(group_id);

-- 投递记录：同一封邮件同一条规则只发一次，重启后也不重发。
-- fingerprint 是邮件的指纹（见 forward::fingerprint），带本机密钥的摘要，反推不出邮件里的验证码；
-- 不含文件夹和行号：邮件在文件夹之间挪动、换了服务器标识重新入库，都还是同一封。
-- 不存邮件内容，发的时候按 mail_id 现读；mail_at 是邮件时间，同一轮里按它从旧到新发。
-- state：pending 等着发；sending 正在发（程序在这时退出的，重启后记为失败，不重发）；
--   sent 已发；failed 发了没成；expired 等了一小时以上没发出去；skipped 超过每轮上限没发；
--   dropped 不再发：规则停用、删除或改了范围和条件，邮件已删，以及第一次收取的积压（只记指纹，以后挪了文件夹也不发）。
-- 只用来去重：邮件时间早于一天前的不会再被选中，所以 7 天前的记录可以清掉。
CREATE TABLE forward_deliveries (
  rule_id INTEGER NOT NULL REFERENCES forward_rules(id) ON DELETE CASCADE,
  fingerprint TEXT NOT NULL,
  account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  mail_id INTEGER REFERENCES received_mail(id) ON DELETE SET NULL,
  mail_at INTEGER NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('pending', 'sending', 'sent', 'failed', 'expired', 'skipped', 'dropped')),
  created_at INTEGER NOT NULL,
  finished_at INTEGER,
  PRIMARY KEY (rule_id, fingerprint)
) WITHOUT ROWID;
CREATE INDEX forward_deliveries_pending ON forward_deliveries(created_at, mail_at) WHERE state = 'pending';
-- 删邮件时要把这里的 mail_id 置空，没有索引的话每删一封都要整表扫一遍
CREATE INDEX forward_deliveries_by_mail ON forward_deliveries(mail_id);

-- 收取开始时库里最大的邮件行号，这一轮的转发入队以后清空。程序在收取途中退出时它留着，
-- 下一轮从这里算起，补上被打断那一轮已经存下的新邮件。
ALTER TABLE accounts ADD COLUMN forward_mark INTEGER;
