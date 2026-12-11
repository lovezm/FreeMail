-- 每个邮箱上次收取的结果。手动收取、自动收取、等验证码、本地 API 的 refresh=1 收完一次都会写（见 Store::record_receive_result）。
-- last_receive_at：上次收取结束的时刻（毫秒时间戳），不论成败；没收过为 NULL。
-- last_receive_ok_at：上次收取成功结束的时刻；没成功过为 NULL。
-- last_receive_error：上次收取失败的原因，给人看的说明，和 last_error 一样明文存（不含凭据，会进加密备份）；
--   上次收取成功时为 NULL。不另存错误类别。收取开始以后换过凭据、这次又失败了的，三列都不写（旧凭据的失败已经过时）。
-- credentials_changed_at：上次换登录凭据的时刻（导入换凭据、编辑里改了参与登录的凭据或设置、微软重新登录）；没换过为 NULL。
-- 状态灯 state 仍以检测为准：收取只在确认凭据失效时改成 auth_required、成功时改回 ok，
-- 而且只在收取开始以后既没检测过、也没换过凭据时才改。换凭据以后不一定跟着检测（导入时可以不测，检测也可以叫停），
-- 开始得更早的收取用的是旧凭据，结论不能落到新凭据上。
ALTER TABLE accounts ADD COLUMN last_receive_at INTEGER;
ALTER TABLE accounts ADD COLUMN last_receive_ok_at INTEGER;
ALTER TABLE accounts ADD COLUMN last_receive_error TEXT;
ALTER TABLE accounts ADD COLUMN credentials_changed_at INTEGER;
