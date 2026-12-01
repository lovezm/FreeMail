-- 不推测老邮局的发信地址。未配置时三列均为空，配置时三列必须齐全。
ALTER TABLE mail_servers ADD COLUMN smtp_host TEXT;
ALTER TABLE mail_servers ADD COLUMN smtp_port INTEGER;
ALTER TABLE mail_servers ADD COLUMN smtp_security TEXT CHECK (
  (smtp_host IS NULL AND smtp_port IS NULL AND smtp_security IS NULL) OR
  (smtp_host IS NOT NULL AND length(trim(smtp_host)) > 0 AND
   smtp_port IS NOT NULL AND smtp_port BETWEEN 1 AND 65535 AND
   smtp_security IS NOT NULL AND smtp_security IN ('tls', 'starttls', 'none'))
);
