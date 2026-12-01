-- 仅记录本机确实观察到的兑换/轮换。旧版的 updated_at 也可能来自导入或编辑，不能用于回填。
ALTER TABLE secrets ADD COLUMN last_refreshed_at INTEGER;
ALTER TABLE secrets ADD COLUMN last_rotated_at INTEGER;

-- 历史属于当前客户端及其刷新令牌。换令牌时取消继承，真正的服务器轮换将于同一事务
-- 中写入新时间；普通编辑、导入、重登只会得到未知，不会被误认成已成功刷新。
CREATE TRIGGER reset_refresh_history_on_token_write
AFTER UPDATE OF ciphertext, nonce ON secrets
WHEN NEW.kind = 'refresh_token' AND OLD.last_refreshed_at IS NOT NULL
BEGIN
    UPDATE secrets SET last_refreshed_at = NULL, last_rotated_at = NULL
    WHERE account_id = NEW.account_id AND kind = NEW.kind;
END;

CREATE TRIGGER reset_refresh_history_on_client_change
AFTER UPDATE OF oauth_client_id ON accounts
WHEN OLD.oauth_client_id IS NOT NEW.oauth_client_id
BEGIN
    UPDATE secrets SET last_refreshed_at = NULL, last_rotated_at = NULL
    WHERE account_id = NEW.id AND kind = 'refresh_token' AND last_refreshed_at IS NOT NULL;
END;
