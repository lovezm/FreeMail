//! 复查时找出来的样例：每一条都曾经认错、误认或漏认过，按应该得到什么分组。
//! 地址、人名、号码都是编的。

use super::*;

/// （主题，正文，应该认出的验证码，应该认出的验证链接）
type Sample = (&'static str, &'static str, Option<&'static str>, Option<&'static str>);

#[track_caller]
fn expect(samples: &[Sample], read: impl Fn(&str, &str) -> Verification) {
    for (subject, body, code, link) in samples {
        let found = read(subject, body);
        assert_eq!((found.code.as_deref(), found.link.as_deref()), (*code, *link), "主题 {subject:?}，正文 {body:?}");
    }
}

/// 纯文本邮件。
#[track_caller]
fn expect_text(samples: &[Sample]) {
    expect(samples, |subject, text| detect(subject, text, None));
}

/// 只有网页正文的邮件：纯文本那一份是收信时从网页转出来的。
#[track_caller]
fn expect_html(samples: &[Sample]) {
    expect(samples, html_mail);
}

#[test]
fn 旁边有别的数字时取验证码() {
    expect_text(&[
        ("Transaction OTP", "Dear Customer, OTP for txn of INR 4500 at Example Store on your card ending 4821 is 482913. Valid till 10:35. Do not share OTP with anyone.", Some("482913"), None),
        ("", "Your verification code for user 10482 is 482913.", Some("482913"), None),
        ("", "Your OTP for transaction 10482 is 482913. Do not share it.", Some("482913"), None),
        ("4399 账号验证码", "您好，\n\n您的验证码是 482913，10 分钟内有效。请勿泄露给他人。", Some("482913"), None),
        ("1688验证码", "尊敬的用户，您正在登录，验证码 482913，5 分钟内有效。", Some("482913"), None),
        ("12306 邮箱验证码", "您的验证码为：482913，请在 10 分钟内完成验证。", Some("482913"), None),
        ("", "17173 验证码\n\n482913\n\n请在 10 分钟内输入。", Some("482913"), None),
        ("Your Example verification code", "Hi Alice,\n\nHere you go: 4829137\n\nExample Pvt Ltd, 12 Example Road, Bengaluru 560001", Some("4829137"), None),
        // 小写字母加数字的验证码认不出来；至少不能把页脚的邮编当成它
        ("【示例】验证码", "您的验证码是：kx7p2m，10 分钟内有效。\n\n示例科技有限公司 北京市海淀区示例路 1 号 100080", None, None),
        // 下一行的验证码不会被后面提到的别的数字盖过
        ("", "Your verification code is:\n482913\n\nThis verification code is linked to session 20391 and expires soon.", Some("482913"), None),
        ("", "您的验证码为：\n482913\n\n本验证码仅用于设备 20391 的登录", Some("482913"), None),
    ]);
}

#[test]
fn 不是验证码的数字不认() {
    expect_text(&[
        ("[example/repo] Fix verification code expiry (#4821)", "@bob opened this pull request.\n\nCloses #4817.", None, None),
        ("[example/repo] 修复验证码过期问题 (#4821)", "@bob 评论了这个拉取请求。", None, None),
        ("Re: [example/repo] Add login code throttling (PR #4821)", "@carol commented on this pull request.", None, None),
        ("[example/repo] 3 new commits pushed to main", "Log Message:\n-----------\nFix OTP 6-digit padding (#4821)", None, None),
        ("[#482913] Verification code not received", "Hi Alice,\n\nThanks for getting in touch. We've resent the email.", None, None),
        ("Re: Not receiving verification code [#482913]", "Hi Alice,\n\nCould you tell us which email address you used to sign up?", None, None),
        ("[示例社区] Re: 收不到验证码 (#482913)", "Bob 回复了你关注的主题：\n\n我也是，等了十分钟才收到。", None, None),
        ("[FIRING:1] OTPDeliveryFailures (auth-service prod)", "Annotations:\n - summary = Verification code delivery failures above 1500 in the last 5 minutes", None, None),
        ("Weekly usage summary", "This week:\n48213 OTP messages delivered\n1203 failed", None, None),
        ("Security digest", "Verification code requested at 10:30 from device 48291. If this was you, no action is needed.", None, None),
        ("", "We've sent a verification code to 9123 4567. Enter it on the sign-in page.", None, None),
        ("", "【12306】验证码已发送至您的手机，请注意查收。", None, None),
        ("Your verification code", "Your verification code has been sent by SMS.\n\nExample Inc.\n548 Market St\nSan Francisco, CA\n94104", None, None),
        ("Payment approved", "Payment approved\n\nMerchant: Example Store\nAmount: $25.00\nAuthorization code: 048213\nCard: **** 4242", None, None),
        ("Q4 planning call", "Please join the Q4 planning call on Thursday at 3 pm.\n\nDial-in: 1-555-010-0199\nParticipant passcode: 4829137#", None, None),
        ("Your parcel is ready for collection", "Your parcel is ready at Locker 12, Example Road.\n\nYour pickup code is 482913\n\nPlease collect it by December 9.", None, None),
        ("Parcel ready", "Your parcel is waiting at the Example Point. Your collection PIN is 4821. Bring photo ID.", None, None),
        ("Check-in instructions for your stay", "The apartment is on the 3rd floor.\n\nYour door code is 4821. Check-out is at 11am.", None, None),
        ("A little something for you", "Hi Alice,\n\nIt's been a while! Your code is TREAT10 for £10 off your next shop with us.", None, None),
        ("Welcome to Example Coffee", "Your code is HELLO15. Enjoy 15% on your first bag, on us.", None, None),
        ("Booking confirmed at Example Hotel Lisbon", "Your booking is confirmed!\n\nConfirmation number: 4829137210\nPIN: 4821\n\nSign in to manage your booking or message the property.", None, None),
    ]);
}

#[test]
fn 各种写法的验证码() {
    expect_text(&[
        ("Confirm your email address", "Your confirmation code is below — enter it in your open browser window and we'll help you get signed in.\n\n482-913", Some("482913"), None),
        ("示例账号安全验证", "您好，\n\n您的验证码如下，请在 10 分钟内输入：\n\n482913\n\n如非本人操作请忽略。", Some("482913"), None),
        ("", "您好，您的验证码如下，请在 10 分钟内输入：482913", Some("482913"), None),
        ("Anmeldung bei Example", "Hallo Alice,\n\nGeben Sie den folgenden Code ein, um sich anzumelden:\n\n482913\n\nDer Code ist 10 Minuten gültig.", Some("482913"), None),
        ("", "您的验证码为\n482913（10 分钟内有效）", Some("482913"), None),
        ("", "Hi Alice, thanks for signing up. Your Example verification code is\n482913. Enter it within 10 minutes.", Some("482913"), None),
        ("Finish setting up", "Enter the following verification code when prompted to confirm your identity and finish setting up your account:\n\n482913", Some("482913"), None),
        ("Sign in", "Here is your verification code, which expires in 10 minutes:\n\n482913", Some("482913"), None),
        ("", "The verification code for your Example account (alice@example.com) is 482913.", Some("482913"), None),
        ("", "Your verification code for signing in to your Example Business Suite account is 482913", Some("482913"), None),
        ("", "Your verification code (Ref. 20391) is 482913.", Some("482913"), None),
        ("Your Example Hotels security code", "Your Example Hotels security code is 482913. Use it to sign in and manage your reservations.", Some("482913"), None),
        ("Sign in to Example Store", "Your Example Store security code is 482913. Enter it to sign in and track your order.", Some("482913"), None),
        ("", "【示例商城】您的安全码为 482913，用于登录后查看订单，请勿泄露。", Some("482913"), None),
        ("Your Example Air confirmation code", "Your confirmation code is 482913. Enter it to sign in to your Example Air account and view your flights.", Some("482913"), None),
        ("Your Example Eats code", "Your Example Eats code is 482913. Never share this code.\n\n--\nGet 20% off your next order with Example Pass.", Some("482913"), None),
        ("Example password reset", "Use the code below to reset your password. It expires in 20 minutes.\n\nReset code: 482913", Some("482913"), None),
        ("Recover your Example account", "Use this code to recover your account. It expires in 15 minutes.\n\nRecovery code: 482913", Some("482913"), None),
        ("Finish signing up", "Finish signing up by entering the code below.\n\nSign-up code: 482913\n\nIt expires in 30 minutes.", Some("482913"), None),
        ("Welcome back", "Here's your code:\n\n482913\n\nEnter it to continue. If you didn't request it, ignore this email.", Some("482913"), None),
        ("Anmeldung bei Example", "Bitte geben Sie diesen Code ein: 482913\n\nDer Code ist 10 Minuten gültig.", Some("482913"), None),
        ("", "Votre code temporaire est 482913", Some("482913"), None),
        ("", "Utilisez le code 482913 pour vérifier votre adresse e-mail.", Some("482913"), None),
        ("Restablece tu contraseña", "Tu código para restablecer la contraseña es 482913.", Some("482913"), None),
        ("", "Use o código 482913 para entrar na sua conta.", Some("482913"), None),
        ("", "確認番号：482913", Some("482913"), None),
        ("", "パスコード：482913\n有効期限は発行から10分です。", Some("482913"), None),
        ("ログインの確認", "本人確認のため、次のコードを入力してください：482913", Some("482913"), None),
        ("", "Ihr Verifikationscode lautet 482913", Some("482913"), None),
        ("", "Ваш одноразовый пароль: 482913", Some("482913"), None),
        ("", "Ваш код для подтверждения регистрации: 482913", Some("482913"), None),
        ("Вход в Example", "Введите этот код, чтобы войти:\n\n482913\n\nКод действителен 10 минут.", Some("482913"), None),
        ("", "Ваш код авторизации: 482913", Some("482913"), None),
        ("", "Tek kullanımlık şifreniz: 482913", Some("482913"), None),
        ("", "Din verifieringskod är 482913", Some("482913"), None),
        ("", "Ваш код підтвердження: 482913", Some("482913"), None),
        ("", "Váš ověřovací kód je 482913", Some("482913"), None),
        ("", "Codul tău de verificare este 482913", Some("482913"), None),
        ("", "קוד האימות שלך הוא 482913", Some("482913"), None),
        ("", "Your verification code for Example is 2031.", Some("2031"), None),
        ("", "Here is your verification code for Example: X7K9P2", Some("X7K9P2"), None),
    ]);
}

#[test]
fn 纯文本里不是验证链接的网址不认() {
    expect_text(&[
        ("Order confirmation #482913", "We have received your order. A confirmation email has been sent to alice@example.com.\nhttps://shop.example.com/orders/482913", None, None),
        ("Welcome to Example", "Your email address has been confirmed. You can now sign in at:\nhttps://www.example.com/login", None, None),
        ("You're registered: Example Conf 2026", "Your registration for Example Conf 2026 is confirmed.\nhttps://events.example.com/e/example-conf-2026/tickets/482913", None, None),
        ("Subscription confirmed", "Thanks, Alice. Your subscription to Example Weekly is confirmed.\nhttps://news.example.com/archive", None, None),
        ("Password reset on example.com", "Please go to the following page and choose a new password:\n\nhttps://www.example.com/password/reset/confirm/MTIz/c1a2b3-0a1b2c3d4e5f/", None, None),
        ("Your sign-in link for Example", "Click the link below to sign in to Example. This link expires in 10 minutes.\n\nhttps://app.example.com/login/verify?token=0a1b2c3d4e5f6a7b8c9d", None, None),
        ("Thanks for your order!", "Your order #48291 is being prepared.\n\nView your order confirmation:\nhttps://shop.example.com/checkout/confirmation/48291", None, None),
        ("Changes to SMS verification pricing", "Starting January 2027 we are updating pricing.\n\nSee details: https://www.example.com/pricing/verify", None, None),
    ]);
}

#[test]
fn 纯文本里的验证链接() {
    expect_text(&[
        ("欢迎注册示例网", "您好：\n\n感谢注册！请点击以下链接完成注册：\nhttps://www.example.com/e/9f2c7a?t=abc123\n\n链接 24 小时内有效。如非本人操作请忽略。", None, Some("https://www.example.com/e/9f2c7a?t=abc123")),
        ("【Example】仮登録のお知らせ", "Example に仮登録いただきありがとうございます。\n以下のURLをクリックして、本登録を完了してください。\n\nhttps://www.example.com/e/9f2c7a?t=abc123\n\n※このURLの有効期限は24時間です。", None, Some("https://www.example.com/e/9f2c7a?t=abc123")),
        ("Confirm your Example account", "Hi Alice,\n\nThanks for signing up for Example! Please confirm your email address by\nclicking the link below:\n\nhttps://www.example.com/e/9f2c7a?t=abc123\n\nIf you did not sign up for an Example account, you can safely ignore\nthis email.", None, Some("https://www.example.com/e/9f2c7a?t=abc123")),
        ("Welcome to Example", "To finish creating your account we need to verify your email address.\nPlease open the following link in your browser:\n\nhttps://www.example.com/e/9f2c7a?t=abc123\n\nThanks!", None, Some("https://www.example.com/e/9f2c7a?t=abc123")),
        ("Verify your email", "Welcome to Example!\n\nVerify your email address [1] to get started.\n\n[1] https://www.example.com/e/9f2c7a?t=abc123\n[2] https://www.example.com/help", None, Some("https://www.example.com/e/9f2c7a?t=abc123")),
    ]);
}

#[test]
fn 网页里有几个链接时取验证的那个() {
    expect_html(&[
        ("Welcome to Example", r##"<p>Please verify your email address so we know it's really you.</p><p><a href="https://www.example.com/e/9f2c7a?t=abc123">Verify</a></p><p>If you didn't sign up for Example, you can <a href="https://www.example.com/account/deactivate?t=abc123">deactivate your account</a>.</p>"##, None, Some("https://www.example.com/e/9f2c7a?t=abc123")),
        ("Confirm your email address", r##"<p>Please confirm your email address by clicking the button below.</p><p><a href="https://www.example.com/e/9f2c7a?t=abc123">Get started</a></p><p>If you have trouble verifying your email, <a href="https://help.example.com/contact">click here</a> for help.</p>"##, None, Some("https://www.example.com/e/9f2c7a?t=abc123")),
        // "Get started" 没说去向，认不出来；至少不能认成"不是你的账号"那个链接
        ("Welcome to Example", r##"<p>Tap the button to finish setting up.</p><p><a href="https://www.example.com/e/9f2c7a?t=abc123">Get started</a></p><p>This email was sent to alice@example.com to confirm your account. Not your account? <a href="https://www.example.com/e/9f2c7a/remove?t=abc123">Click here</a>.</p>"##, None, None),
        ("Confirm your email", r##"<table><tr><td><a href="https://www.example.com/"><img src="https://cdn.example.com/logo.png" alt=""></a></td></tr><tr><td><p>Please confirm your email address by clicking the button below.</p></td></tr><tr><td><a href="https://www.example.com/e/9f2c7a?t=abc123"><img src="https://cdn.example.com/btn-confirm.png"></a></td></tr><tr><td>Example Inc., 548 Market Street, San Francisco, CA 94104</td></tr></table>"##, None, Some("https://www.example.com/e/9f2c7a?t=abc123")),
    ]);
}

#[test]
fn 网页里不是验证链接的不认() {
    expect_html(&[
        ("Example Weekly", r##"<p><a href="https://blog.example.com/posts/creative-email-ideas">10 creative email ideas for the holidays</a></p>"##, None, None),
        ("【Example】商品発送のお知らせ", r##"<p>商品を発送いたしました。</p><p><a href="https://track.example.com/t/482913720145">配送状況を見る</a></p><p><a href="https://www.example.com/mypage/profile">ご登録内容の確認・変更</a> ｜ <a href="https://www.example.com/mail/stop?u=abc">メールマガジンの配信停止</a></p>"##, None, None),
        ("[Example] 새로운 기기 로그인 알림", r##"<p>새로운 기기에서 회원님의 계정에 로그인되었습니다.</p><p><a href="https://www.example.com/account/activity">계정 활동 확인</a></p>"##, None, None),
        ("【Example】新しい端末からのログインのお知らせ", r##"<p>お客様のアカウントに新しい端末からログインがありました。</p><p><a href="https://www.example.com/account/activity">アカウントのアクティビティを確認</a></p>"##, None, None),
        ("[Example Forum] Summary", r##"<h2>Popular topics this week</h2><p><a href="https://forum.example.com/t/email-verification-not-working/48291">Email verification not working after update</a></p>"##, None, None),
        ("Bob shared a document with you", r##"<p>Bob shared a document with you:</p><p><a href="https://docs.example.com/d/1AbCdEf/edit">Account verification checklist Q4</a></p>"##, None, None),
        ("Order #482913 confirmed", r##"<p>Thanks for your order, Alice!</p><p><a href="https://shop.example.com/orders/482913">View your order</a> <a href="https://shop.example.com/orders/482913/address">Confirm your address</a></p>"##, None, None),
        ("Example Weekly", r##"<p><a href="https://www.example.com/account">Manage your Creative Suite account</a></p>"##, None, None),
        ("Delete your Example account?", r##"<p>We received a request to permanently delete your Example account and all of its data.</p><p><a href="https://www.example.com/account/delete?t=abc123">Confirm account deletion</a></p>"##, None, None),
        ("Leaving so soon?", r##"<p>You asked to be removed from the Example Weekly mailing list.</p><p><a href="https://news.example.com/remove?u=abc123">Confirm removal from mailing list</a></p>"##, None, None),
        ("Konto", r##"<p>Sie möchten uns verlassen?</p><a href="https://www.example.com/account/close?t=1">Konto deaktivieren</a>"##, None, None),
        ("Compte", r##"<a href="https://www.example.com/account/close?t=1">Désactiver mon compte</a>"##, None, None),
        ("Alice, 3 months of Premium on us", r##"<p>Activate your 3 months of Example Premium on your account today!</p><p><a href="https://www.example.com/premium/redeem?c=WINTER">Activate now</a></p>"##, None, None),
        ("[Example] 상품이 발송되었습니다", r##"<p>주문하신 상품이 발송되었습니다.</p><p>회원님의 이메일로 배송 현황을 확인하실 수 있습니다.</p><p><a href="https://shop.example.com/my/delivery/482913">확인하기</a></p>"##, None, None),
        ("【示例诊所】请确认您的预约", r##"<p>您预约的 12 月 8 日上午门诊已为您保留，请在 24 小时内确认。确认后我们将向您的邮箱发送就诊须知。</p><p><a href="https://clinic.example.com/appt/482913?a=yes">立即确认</a></p>"##, None, None),
        ("Reminder: your visit on December 8", r##"<p>Your dental check-up is booked for Tuesday, December 8 at 9:30 am. Please let us know you're coming. A confirmation will be sent to your email address.</p><p><a href="https://clinic.example.com/appt/482913?a=yes">Confirm</a></p>"##, None, None),
        ("欢迎加入示例", r##"<p>恭喜，您的账号已激活，<a href="https://www.example.com/login">点击这里</a>登录。</p>"##, None, None),
        ("Reset your Example password", r##"<p>We received a request to reset the password for your Example account.</p><p><a href="https://www.example.com/password/reset/confirm/MTIz/c1a2b3/">Reset password</a></p><p>If the button doesn't work, copy and paste this link into your browser:<br><a href="https://www.example.com/password/reset/confirm/MTIz/c1a2b3/">https://www.example.com/password/reset/confirm/MTIz/c1a2b3/</a></p>"##, None, None),
    ]);
}

#[test]
fn 网页里的验证码() {
    expect_html(&[
        ("Sign in to Example", r##"<table><tr><td style="font-size:0px;padding:10px 25px;"><div style="font-size:13px;">Hi Alice,</div></td></tr><tr><td style="font-size:0px;padding:10px 25px;"><div style="font-size:13px;">Your verification code is</div></td></tr><tr><td style="font-size:0px;padding:10px 25px;"><div style="font-size:32px;">482913</div></td></tr><tr><td style="font-size:0px;padding:10px 25px;"><div style="font-size:13px;">It expires in 10 minutes.</div></td></tr></table>"##, Some("482913"), None),
        ("Sign in to Example", "<table>\n<tr><td style=\"font-size:0px;padding:10px 25px;\"><div style=\"font-size:13px;\">Use the code below to sign in.</div></td></tr>\n<tr><td style=\"font-size:0px;padding:10px 25px;\"><div style=\"font-size:32px;\">482913</div></td></tr>\n<tr><td style=\"font-size:0px;padding:10px 25px;\"><div style=\"font-size:13px;\">This code expires in 10 minutes.</div></td></tr>\n</table>", Some("482913"), None),
        ("Sign in to Example", r##"<p>Your verification code is</p><p><b>482913</b> (valid for 10 minutes)</p>"##, Some("482913"), None),
        // 藏起来的段落、单元格没写结束标签：后面的内容不跟着一起藏
        (
            "Sign in to Example",
            "<html><body><p style=\"display:none\">Your sign-in code<p>Hi Alice,</p><p>Your verification code is <b>482913</b>.</p></body></html>",
            Some("482913"),
            None,
        ),
        (
            "Sign in to Example",
            "<html><body><table><tr><td style=\"display:none\">preview<td>Your verification code is <b>482913</b>.</td></tr></table></body></html>",
            Some("482913"),
            None,
        ),
        // 压缩成一行的网页：现成的转换会把相邻的块粘在一起，自己转的那份分得开
        (
            "Sign in to Example",
            "<div>Your code is below</div><div>482913</div><div>Never share your verification code</div><div>1600 Example Parkway</div>",
            Some("482913"),
            None,
        ),
        // 页脚的警示语后面是门牌号、年份：现成的转换把它们接成了一句
        (
            "Your December statement is ready",
            "<p>Hi Alice, your statement is ready.</p>\n<table><tr><td>Never share your password or verification code</td></tr>\n<tr><td>1600 Example Parkway, Mountain View, CA 94043</td></tr></table>",
            None,
            None,
        ),
        (
            "【示例】12 月账单",
            "<div>您的 12 月账单已出，请及时查看。</div>\n<div>为了您的账号安全，请勿泄露验证码</div>\n<div>2026 示例科技有限公司 版权所有</div>",
            None,
            None,
        ),
    ]);
}

#[test]
fn 网页里的验证链接() {
    expect_html(&[
        ("Confirm your email address", r##"<table><tr><td style="direction:ltr;font-size:0px;padding:20px 0;text-align:center;"><div style="font-size:0px;display:inline-block;width:100%;"><table><tr><td style="font-size:0px;padding:10px 25px;"><div style="font-size:14px;">Please confirm your email address to get started.</div></td></tr><tr><td style="font-size:0px;padding:10px 25px;"><table><tr><td bgcolor="#414141"><a href="https://www.example.com/e/9f2c7a?t=abc123" style="display:inline-block;color:#ffffff;font-size:13px;">Confirm email address</a></td></tr></table></td></tr></table></div></td></tr></table>"##, None, Some("https://www.example.com/e/9f2c7a?t=abc123")),
        ("Verify your email", r##"<table><tr><td style="font-size:15px;"><p>Please verify your email address to finish creating your account.</p></td></tr><tr><td align="center" style="font-size:0;line-height:0;"><a href="https://www.example.com/e/9f2c7a?t=abc123"><img src="https://cdn.example.com/btn.png" alt="Verify your email" width="240" height="48" style="display:block;border:0;"></a></td></tr></table>"##, None, Some("https://www.example.com/e/9f2c7a?t=abc123")),
        ("Verify your email", r##"<p style="display:none">Just one more step<p>Please verify your email address.</p><p><a href="https://www.example.com/e/9f2c7a?t=abc123">Verify email address</a></p>"##, None, Some("https://www.example.com/e/9f2c7a?t=abc123")),
        ("Verify your email", r##"<p>Please verify your email address:</p><a href="https://www.example.com/e/9f2c7a?t=abc123"><img src="https://cdn.example.com/btn.png"></a><p>Thanks,<br>The Example Team</p>"##, None, Some("https://www.example.com/e/9f2c7a?t=abc123")),
        ("Verify your email", r##"<p>Please verify your email address:</p><a href="https://www.example.com/e/9f2c7a?t=abc123"><img src="https://cdn.example.com/btn.png"></a>"##, None, Some("https://www.example.com/e/9f2c7a?t=abc123")),
        ("Example Weekly: Please Confirm Subscription", r##"<h3>Please Confirm Subscription</h3><a href="https://example.us1.list.example.net/subscribe/confirm?u=abc123&amp;id=def456&amp;e=ghi789">Yes, subscribe me to this list.</a><p>If you received this email by mistake, simply delete it. You won't be subscribed if you don't click the confirmation link above.</p>"##, None, Some("https://example.us1.list.example.net/subscribe/confirm?u=abc123&id=def456&e=ghi789")),
        ("Please verify your email address", r##"<p>Hi Alice, thanks for signing up!</p><p>Just click the link below and you're all set:</p><p><a href="https://www.example.com/e/9f2c7a?t=abc123">https://www.example.com/e/9f2c7a?t=abc123</a></p><p>Cheers,<br>The Example Team</p>"##, None, Some("https://www.example.com/e/9f2c7a?t=abc123")),
        ("欢迎注册示例网", r##"<p>感谢注册！请点击以下链接完成注册：</p><p><a href="https://www.example.com/e/9f2c7a?t=abc123">https://www.example.com/e/9f2c7a?t=abc123</a></p><p>链接 24 小时内有效。</p>"##, None, Some("https://www.example.com/e/9f2c7a?t=abc123")),
        ("【Example】仮登録完了のお知らせ", r##"<p>Example に仮登録いただきありがとうございます。<br>以下のボタンから本登録を完了してください。</p><p><a href="https://www.example.com/e/9f2c7a?t=abc123">本登録を完了する</a></p>"##, None, Some("https://www.example.com/e/9f2c7a?t=abc123")),
        ("Bevestig je e-mailadres", r##"<p>Bedankt voor je aanmelding. Bevestig je e-mailadres om te beginnen.</p><p><a href="https://www.example.com/e/9f2c7a?t=abc123">E-mailadres bevestigen</a></p>"##, None, Some("https://www.example.com/e/9f2c7a?t=abc123")),
        ("Bekräfta din e-postadress", r##"<p>Tack för att du registrerade dig. Bekräfta din e-postadress.</p><p><a href="https://www.example.com/e/9f2c7a?t=abc123">Bekräfta e-postadress</a></p>"##, None, Some("https://www.example.com/e/9f2c7a?t=abc123")),
    ]);
}

#[test]
fn 链接地址的各种写法() {
    const SUBJECT: &str = "Verify your email";
    expect_html(&[
        // 参数名里只是带着 cancel、unsubscribe 的不算退订地址
        (
            SUBJECT,
            r#"<p>Please verify your email address.</p><a href="https://www.example.com/verify?token=abc123&amp;cancel_url=https%3A%2F%2Fwww.example.com%2F">Verify email address</a>"#,
            None,
            Some("https://www.example.com/verify?token=abc123&cancel_url=https%3A%2F%2Fwww.example.com%2F"),
        ),
        (
            SUBJECT,
            r#"<p>Please verify your email address.</p><a href="https://click.example.net/track?u=https%3A%2F%2Fwww.example.com%2Fverify%3Ft%3Dabc&amp;list_unsubscribe=0">Verify email address</a>"#,
            None,
            Some("https://click.example.net/track?u=https%3A%2F%2Fwww.example.com%2Fverify%3Ft%3Dabc&list_unsubscribe=0"),
        ),
        // 省略了协议的地址按 https 算
        (SUBJECT, r#"<a href="//www.example.com/verify?t=abc123">Verify email address</a>"#, None, Some("https://www.example.com/verify?t=abc123")),
        // 带空格的地址不认：和"用浏览器打开"接受的地址保持一致
        (SUBJECT, r#"<a href="https://www.example.com/verify?name=Alice Smith&amp;t=abc123">Verify email address</a>"#, None, None),
        (SUBJECT, r#"<a href="https://www.example.com/e/1?t=abc">Click here in order to verify your email</a>"#, None, Some("https://www.example.com/e/1?t=abc")),
        (SUBJECT, r#"<p>欢迎加入示例论坛。</p><a href="https://bbs.example.com/e/1?t=abc">激活会员帐号</a>"#, None, Some("https://bbs.example.com/e/1?t=abc")),
        // 已知认不出来的两种：路径里的令牌碰巧有 deny 一段；链接文字里还带着"查看订单"
        (SUBJECT, r#"<a href="https://www.example.com/v/abc-deny-123">Verify email address</a>"#, None, None),
        (SUBJECT, r#"<a href="https://www.example.com/e/1?t=abc">Verify my email address &amp; view my order</a>"#, None, None),
    ]);
}
