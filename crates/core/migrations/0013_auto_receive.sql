-- 后台自动收取：每个邮箱各自决定要不要定时收取，缺省不收。
-- 间隔、通知等全局选项和别的收发设置放在一起（receive_settings，整体加密），不在这里。
ALTER TABLE accounts ADD COLUMN auto_receive INTEGER NOT NULL DEFAULT 0;
