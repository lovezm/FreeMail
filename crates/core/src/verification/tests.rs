mod samples;

use super::*;
use std::time::{Duration, Instant};

fn code(subject: &str, text: &str) -> Option<String> {
    code_in(subject, None, text)
}

fn link(text: &str, html: Option<&str>) -> Option<String> {
    link_in("", html.map(Page::read).as_ref(), text)
}

/// 只有 HTML 的邮件：纯文本那一份和程序里一样，用收信时现成的转换结果。
fn html_mail(subject: &str, html: &str) -> Verification {
    detect(subject, &mail_parser::decoders::html::html_to_text(html), Some(html))
}

/// 每一项是（主题，正文，应该认出的验证码）。
#[track_caller]
fn expect_codes(cases: &[(&str, &str, Option<&str>)]) {
    for (subject, text, wanted) in cases {
        assert_eq!(code(subject, text).as_deref(), *wanted, "主题 {subject:?}，正文 {text:?}");
    }
}

#[track_caller]
fn expect_none(texts: &[&str]) {
    for text in texts {
        assert_eq!(code("", text), None, "正文 {text:?}");
    }
}

#[test]
fn 提示词后面跟着的数字是验证码() {
    expect_codes(&[
        ("", "您的验证码是 482913，10 分钟内有效，请勿告诉他人。", Some("482913")),
        ("", "【示例】验证码：7391，5分钟内有效", Some("7391")),
        ("", "Your verification code is 204817.", Some("204817")),
        ("", "Use the security code 55120394 to finish signing in.", Some("55120394")),
        ("", "驗證碼為 660128", Some("660128")),
        ("", "認証コード: 381904", Some("381904")),
        ("", "인증번호 [718293] 를 입력해 주세요", Some("718293")),
        ("", "Your verification code for your Example account is 482913", Some("482913")),
        ("", "Verification Code #482913", Some("482913")),
        ("", "Your verification code, 482913, expires in 10 minutes.", Some("482913")),
        ("", "Your Example ID Verification Code is: 482913", Some("482913")),
        ("", "Dear customer, your Example Bank OTP is 482913. Valid for 5 minutes.", Some("482913")),
        ("", "Example Bank验证码：482913，请勿泄露。", Some("482913")),
        ("", "您的订单验证码为 482913，请在取货时出示。", Some("482913")),
        // 零宽字符是藏在数字中间的，不是分隔
        ("", "Your verification code is 48\u{200b}2913", Some("482913")),
        ("", "全角数字的验证码：１２３４５６", Some("123456")),
    ]);
}

#[test]
fn 数字在句首后面跟着提示词() {
    expect_codes(&[
        ("", "738204 is your Example verification code", Some("738204")),
        ("", "G-510283 is your verification code.", Some("510283")),
        ("", "582931 是你的验证码，请在页面中输入", Some("582931")),
        ("", "482913 is your Example Bank OTP. Do not share it with anyone.", Some("482913")),
        ("", "【示例】482913（验证码），5 分钟内有效", Some("482913")),
        ("482913 is your Example code", "", Some("482913")),
        ("482913 is your Example code", "482913 is your Example code. Don't share it.", Some("482913")),
        ("", "X7K9P2 is your verification code", Some("X7K9P2")),
        // 句子中间的数字后面碰巧有提示词，不算
        ("", "We charged 482913 points before the verification code step.", None),
    ]);
}

#[test]
fn 验证码另起一行() {
    expect_codes(&[
        ("", "Hi,\n\nYour verification code is:\n\n   847291\n\nThis code expires in 15 minutes.\n", Some("847291")),
        ("", "Below is your verification code.\n482913\n", Some("482913")),
        ("", "您好，您的验证码是：\n482913（10 分钟内有效）", Some("482913")),
        ("Sign in to Example", "Enter this code to sign in\n\n482913\n\nThis code expires in 10 minutes.", Some("482913")),
        (
            "Your Example account: Access from new computer",
            "Here is the Example Guard code you need to login to account alice:\n\nF4R7K\n\nThis email was generated because of a login attempt from a computer located at 203.0.113.45 (US).",
            Some("F4R7K"),
        ),
        // 像年份的四位数独占一行时也认
        ("", "Your verification code is:\n\n2031\n\nThis code expires in 10 minutes.", Some("2031")),
        // 下一行不是单独一个数字
        ("", "Your verification code is: kx7-p2m\n\n© 2026 Example Inc., 1600 Example Parkway, CA 94105", None),
        ("", "Here is the code:\n\n    for (int i = 0; i < 1000; i++) {\n        total += i;\n    }\n", None),
    ]);
}

#[test]
fn 提示词只在主题里() {
    let text = "你好，\n\n请在页面上输入下面的数字：\n\n620418\n\n如果不是你本人操作，请忽略这封邮件。";
    expect_codes(&[
        ("你的登录验证码", text, Some("620418")),
        ("没有提示词的主题", text, None),
        ("Your Example verification code", "Hi Alice,\n\nPlease use 482913 to complete your sign in.\n\nThanks,\nThe Example Team", Some("482913")),
        ("Your Example verification code", "Hello,\n\n482913 — enter this number on the sign-in page.\n", Some("482913")),
        ("Your Example verification code", "Hi,\n\n**482913**\n\nThanks", Some("482913")),
        ("Your Example code", "Hi,\n\n482913\n\nThanks", Some("482913")),
        ("Your verification code", "Hi,\n\n1987\n\nEnter it to continue.", Some("1987")),
        // 两个不同的数字说不准是哪个
        ("Your Example verification code", "Use 482913 or 771204.", None),
        // 回复和转发的邮件不是系统发来的验证码
        ("Re: Your verification code", "Hi,\n\n482913\n\nThanks", None),
        ("验证码", "🙂", None),
    ]);
}

#[test]
fn 主题里有验证码时优先用主题() {
    expect_codes(&[
        ("390127 is your confirmation code", "Enter 390127 to continue. Order 5521 shipped.", Some("390127")),
        ("你的验证码：118822", "正文里另有数字 553311 和验证码字样", Some("118822")),
    ]);
}

#[test]
fn 分组写的和带字母的验证码() {
    expect_codes(&[
        ("", "Your login code is 123 456", Some("123456")),
        ("", "验证码：8821-0934", Some("88210934")),
        ("", "Your verification code is 4 8 2 9 1 3", Some("482913")),
        ("", "Votre code de vérification : 48 29 13", Some("482913")),
        ("", "Your verification code: X7K9P2", Some("X7K9P2")),
        // 带连字符的字母组合、小写和全字母的不猜
        ("", "Your access code is 9F3K-22", None),
        ("", "Your verification code is ABX-7Q2", None),
        ("", "Your verification code is: a8k2m9", None),
        ("", "Your verification code is QWERTY", None),
    ]);
}

#[test]
fn 旁边还有别的数字时不认错() {
    expect_codes(&[
        ("", "订单 20391 已创建。您的验证码是 771204，客服电话 400-812-3456，有效期 30 分钟。", Some("771204")),
        ("", "Your code is valid for 15 minutes.\nVerification code: 660417\nRequest ID 99812", Some("660417")),
        ("", "482913 is your Example verification code.\nRequest ID: 20391", Some("482913")),
        ("", "582931 是你的验证码，请在页面中输入。工单 20391 已为你保留。", Some("582931")),
        ("", "482913（示例验证码），请勿告知他人。客服 95188", Some("482913")),
        ("", "482913 is your Example verification code. Example Inc, 1600 Example Parkway, CA 94105", Some("482913")),
        ("", "Your Example verification code: X7K9P2\nRequest ID: 20391", Some("X7K9P2")),
        ("", "Your verification code is X7K9P2 (ref 5521).", Some("X7K9P2")),
        ("", "Your verification code for WIN10 login is 482913", Some("482913")),
    ]);
}

#[test]
fn 有提示词但没有验证码时不乱抓() {
    expect_none(&[
        "验证码已发送至尾号 4821 的手机，请查收。",
        "验证码已发送至 138****4821，请注意查收。",
        "We sent a verification code to your phone number ending in 4821.",
        "Your verification code has been sent by SMS.\n\nExample Inc.\n548 Market St\nSan Francisco, CA\n94104",
        "Never share your card number, expiry date or 3-digit security code. Your statement for card ending 8842 is ready.",
        "Enter the security code from your authenticator. Amount: 4500. Merchant: Example Store.",
        "如果没有收到验证码，请致电客服 400 800 1234。",
        "未能收到驗證碼？請致電 2345 6789。",
        "点击链接完成验证：https://example.com/verify?code=482913&uid=7781",
        "verification code sent to user1234@example.com",
        "验证码有效期至 2026 年 12 月 31 日",
        "验证码登录功能将于 20261231 下线。",
        "Your verification code service is listening on mail.example.com:8080",
        "验证码已发送，祝你 2027 新年快乐",
        // 逗号后面说的是另一件事
        "收到验证码后，凭 482913 号码牌到窗口办理。",
        "To get a verification code, open app 482913 first.",
        "本月账单 4821 已出，请及时还款",
        "验证码",
        "1234",
        "",
    ]);
    let alert = "为保障账号安全，请勿向任何人提供验证码。\n登录时间：2026-12-06 10:30\n登录地点：浙江杭州\n登录设备：Windows 11（设备尾号 4821）";
    assert_eq!(code("新设备登录提醒", alert), None);
}

#[test]
fn 泛指的提示词要看语境() {
    expect_codes(&[
        ("", "Your code is 482913 day or night, enter it within 10 minutes.", Some("482913")),
        ("", "Use code 482913 to log in.", Some("482913")),
        ("Sign in to Example", "Code: 9042", Some("9042")),
        ("", "Your login PIN is 4821", Some("4821")),
        ("", "Votre code est 482913", Some("482913")),
        // 没有任何迹象说明它是验证码
        ("", "Code: 9042", None),
        // 技术邮件
        ("", "Thanks for pushing your code. Build 48213 passed in 3m 12s.", None),
        ("", "We scanned your code and found 1203 issues in 48 files.", None),
        ("", "Your code is failing 1284 tests on main.", None),
        ("", "I think the code on line 1234 needs a fix before we merge.", None),
        ("", "This week: how we cut our code size by 4096 bytes.", None),
        ("", "The process returned code 4001 after 3 retries.", None),
        ("", "Windows logged event code 4625 on host web-01.", None),
        ("[example/repo] Fix code 4021 handling (PR #12)", "", None),
        ("", "You can decode 482913 with this encoder", None),
        ("", "The code is valid for 1440 minutes", None),
        // 折扣码
        ("", "Use code 482913 at checkout to save 20%.", None),
        ("", "This weekend only. Use code: SPRING25 at checkout.", None),
        ("", "Your exclusive code is VIP2026. Shop now and save 30%.", None),
        ("", "Black Friday! Offer code 482913 valid until 12/31.", None),
        ("", "© 2026 Example Inc. All rights reserved. Promo code SAVE2026 for 20% off.", None),
        ("", "您的订单金额 1299.00 元，优惠码 889900 可在结算时使用", None),
        // 名字里带 Code 的东西
        ("Advent of Code 2026 starts tomorrow", "", None),
        ("", "Summer of Code 2026 applications are open.", None),
        ("VS Code 2026 roadmap", "", None),
    ]);
}

#[test]
fn 别的东西的代码不是验证码() {
    expect_none(&[
        "Error code 50031 occurred at 2026-12-06 10:30:00",
        "ZIP code 94105, area code 4155",
        "Adresse de livraison : 12 rue de l'Exemple\nCode postal : 75008\nVille : Paris",
        "Dirección: Calle Ejemplo 12\nCódigo postal: 28001 Madrid",
        "Gracias por tu compra. Código de pedido: 48291",
        "処理に失敗しました。エラーコード: 5001",
        "今だけ20%オフ！クーポンコード：482913",
        "商品コード：482913\u{3000}数量：1",
        "Код товара: 482913. Цена: 1299 руб.",
        "贵州示例（股票代码：600519）今日发布公告。",
        "Shipping to: 12 Example Road, Bengaluru. PIN code: 560001",
        "Invoice INV-2026-00412 for USD 1299 is due. Customer code: 482913",
        "Thanks for staying with us. Hotel confirmation code: 48291037. Check-in Dec 20.",
        // 会议号和会议密码
        "Meeting number (access code): 2551 234 5678\nMeeting password: abcDEF12\n\nJoin by phone\n+1-555-010-0199 United States Toll",
        "Meeting ID: 234 567 890 12\nPasscode: aB3xYz\n\nDial in by phone\n+1 555-010-0199,,482913207# United States\nPhone conference ID: 482 913 207#",
    ]);
    expect_codes(&[
        (
            "Alice is inviting you to a scheduled meeting",
            "Alice is inviting you to a scheduled Example meeting.\n\nJoin: https://meet.example.com/j/84291372210?pwd=abc\n\nMeeting ID: 842 9137 2210\nPasscode: 482913\n\nDial by your location\n+1 555 010 0199 US",
            None,
        ),
        ("Receipt from Example Store", "Approved. Auth code: 048213. Amount: $25.00. Card ending 4242.", None),
        (
            "Your trip is confirmed",
            "Your booking is confirmed.\nConfirmation code: K7X2QP\nFlight EX 1234, Dec 20, 2026",
            None,
        ),
        // 这些说法在普通的登录邮件里仍然是验证码
        ("", "Security code: 1234567\n\nIf you didn't request this code, you can safely ignore this email.", Some("1234567")),
        ("", "보안코드 718293 을 입력하세요", Some("718293")),
    ]);
}

#[test]
fn 主题里的编号不是验证码() {
    expect_codes(&[
        ("Re: [Ticket 48291] Didn't receive verification code", "Hi, I still haven't received it. Can you resend?", None),
        ("工单 48291：收不到验证码", "你好，我一直收不到，请帮忙看看。", None),
    ]);
}

#[test]
fn 多组数字不截取其中一段() {
    expect_none(&[
        "Your verification code is 123 456 789",
        "Your access code is 1234 5678 9012",
        "Passcode protected meeting.\nMeeting ID: 842 9137 2210",
    ]);
}

#[test]
fn 后面紧跟标点或别的字的验证码() {
    expect_codes(&[
        ("", "您的验证码是482913,5分钟内有效,请勿泄露。", Some("482913")),
        ("", "验证码：482913.10分钟内有效。", Some("482913")),
        ("", "Verification code: 482913.5 minutes left before it expires.", Some("482913")),
        ("", "【示例】验证码482913分享给他人将导致账号被盗，请勿泄露。", Some("482913")),
        ("", "验证码：482913 个人信息请妥善保管。", Some("482913")),
        ("", "認証コード：381904 日本時間 12月6日 10:30 まで有効", Some("381904")),
    ]);
}

#[test]
fn 像年份的四位数只有紧跟在提示词后面才算() {
    expect_codes(&[
        ("", "验证码：2024", Some("2024")),
        ("", "Your code is 2031", Some("2031")),
        ("", "Your verification code for 2026 is ready", None),
    ]);
}

#[test]
fn 各种语言的说法() {
    for text in [
        "您的动态口令：482913，请勿泄露。",
        "您的认证码：482913，请勿泄露。",
        "ワンタイム暗証番号：482913",
        "認証番号: 482913",
        "확인 코드: 482913",
        "Ihr Einmalcode: 482913",
        "Ihr Anmeldecode lautet 482913",
        "Authentifizierungscode: 482913",
        "Ihr Einmalpasswort lautet 482913",
        "Votre code de confirmation est : 482913",
        "Votre code de validation est le 482913",
        "Votre code à usage unique est 482913",
        "Voici votre code de connexion :\n\n482913\n\nCe code expire dans 10 minutes.",
        "Tu código de verificación es 482913",
        "Su código de confirmación es 482913",
        "Tu código de inicio de sesión es 482913",
        "Tu clave de acceso es 482913",
        "Usa este código para iniciar sesión:\n\n482913\n",
        "O seu código de confirmação é 482913",
        "Ваш код подтверждения: 482913",
        "Twój kod weryfikacyjny to 482913",
        "Doğrulama kodunuz: 482913",
        "Mã xác minh của bạn là 482913",
        "Kode verifikasi Anda adalah 482913",
        "رمز التحقق الخاص بك هو 482913",
        "รหัสยืนยันของคุณคือ 482913",
    ] {
        assert_eq!(code("", text).as_deref(), Some("482913"), "{text:?}");
    }
}

#[test]
fn 只有网页正文的邮件按排版分行() {
    let page = Page::read(
        "<html><head><title>482913</title><style>p { margin: 0 }</style></head><body>\n  <p>Hi Alice,</p>\n  <p>Your verification code is:</p>\n  <div style=\"font-size:32px\">482913</div>\n  <p>This code expires in 10 minutes.</p>\n<div style=\"display:none\">999999 <div>hidden</div> still hidden</div><script>var x = '<p>888888</p>';</script></body></html>",
    );
    assert_eq!(page.text, "Hi Alice,\nYour verification code is:\n482913\nThis code expires in 10 minutes.");
    let cells = Page::read("<table><tr><td>4</td><td>8</td></tr><tr><td>next   row</td></tr></table>tail");
    assert_eq!(cells.text, "4 8\nnext row\ntail");

    for (subject, html, wanted) in [
        (
            "Sign in to Example",
            "<html><body>\n  <p>Hi Alice,</p>\n  <p>Your verification code is:</p>\n  <div style=\"font-size:32px;font-weight:bold\">482913</div>\n  <p>This code expires in 10 minutes.</p>\n</body></html>",
            "482913",
        ),
        (
            "Sign in to Example",
            "<p>Your verification code is:</p>\n<h1>482913</h1>\n<p>Enter it on the sign-in page. It expires in 10 minutes.</p>",
            "482913",
        ),
        (
            "Example sign-in",
            "<table><tr><td>Your verification code is</td></tr><tr><td><span style=\"font-size:24px\">482913</span></td></tr><tr><td>It expires in 10 minutes.</td></tr></table>",
            "482913",
        ),
        ("Example sign-in", "<div>Your code</div><div>482913</div><div>Expires in 10 minutes</div>", "482913"),
        ("示例账号登录", "<p>您好，您的验证码是：</p>\n<div class=\"code\">482913</div>\n<p>10 分钟内有效，请勿泄露。</p>", "482913"),
        ("示例账号登录", "<p>您好，您的验证码是：</p>\n<div class=\"code\">482913</div>\n<p>Example 团队</p>", "482913"),
        (
            "Your Example verification code",
            "Your verification code is:<br>\n<table><tr><td style=\"font-size:28px\">482913</td></tr></table>\n<div>Do not share this code. Example Inc, 1600 Example Parkway, CA 94105</div>",
            "482913",
        ),
        // 每个数字一个格子
        (
            "Your Example verification code",
            "<p>Your verification code:</p><table><tr><td>4</td><td>8</td><td>2</td><td>9</td><td>1</td><td>3</td></tr></table><p>Expires in 10 minutes.</p>",
            "482913",
        ),
        ("", "<p>Your verification code is <strong>4829</strong><strong>13</strong>.</p>", "482913"),
    ] {
        assert_eq!(html_mail(subject, html).code.as_deref(), Some(wanted), "{html}");
    }
}

#[test]
fn 看不见的内容不算正文() {
    for (html, wanted) in [
        // 字号设成 0 只是让文字看不见，里层重新设了字号的又看得见
        (r#"<table><tr><td style="font-size:0px;padding:10px"><div style="font-size:13px">shown</div>gone</td></tr></table>"#, "shown"),
        (r#"<div style="font-size:0">gone<span style="font-size:1em">shown</span><span style="font-size:0.0em">gone</span></div>"#, "shown"),
        // 藏起来的段落、单元格、列表项没写结束标签：到下一个同类标签为止
        (r#"<p style="display:none">preview<p>shown</p>"#, "shown"),
        (r#"<table><tr><td style="display:none">preview<td>shown</td></tr></table>"#, "shown"),
        (r#"<ul><li style="display:none">gone<li>shown</ul><p hidden>gone</p>"#, "shown"),
        // 同一个属性写了两次时后写的算数
        (r#"<div style="display:none;display:block">shown</div><div style="display:block;display:none">gone</div>"#, "shown"),
        (
            r#"<span style="visibility:hidden">gone</span><span style="opacity:0">gone</span><span style="max-height:0;overflow:hidden">gone</span>shown"#,
            "shown",
        ),
    ] {
        assert_eq!(Page::read(html).text, wanted, "{html}");
    }
}

#[test]
fn 很长或刻意构造的内容也很快返回() {
    let mut long = "x".repeat(SCAN_LIMIT + 10);
    long.push_str(" 验证码 482913");
    assert_eq!(code("", &long), None, "只看开头");
    let heavy = [
        "otp 1234 ".repeat(2223),
        "验证码1234".repeat(2858),
        "code 1234 ".repeat(2000),
        "Code: AB12C3\n".repeat(1500),
        "1 2 3 4 ".repeat(2500),
        "http://a.b/1234 ".repeat(1200),
        "a@b.c1234@".repeat(2000),
        "*".repeat(20_000),
        "验证码\n".repeat(5000),
        format!("{}482913", "\n".repeat(19_000)),
        "Your verification code was requested. Ticket 482913 and 771204 and 55120394 are pending review today. ".repeat(200),
        "<a href=\"https://example.com/verify\">Verify email</a><div>".repeat(3000),
        // 链接的 title 当文字用时也有长度上限
        format!("<a href=\"https://example.com/t\" title=\"{}\"><img src=x></a>", "verify ".repeat(500_000)),
        format!("<a href=\"https://example.com/t\" title=\"{}\"><img src=x></a>", "verify ".repeat(2_500)).repeat(200),
        // 一行里很多网址：每个网址只往前看一小段
        format!("verify {}", format!("{}http://a.b ", "验证 ".repeat(30)).repeat(200)),
    ];
    for text in &heavy {
        let started = Instant::now();
        detect(text, text, Some(text));
        assert!(started.elapsed() < Duration::from_secs(3), "耗时 {:?}：{}", started.elapsed(), head(text, 40));
    }
}

#[test]
fn 随机拼出来的内容不会出错() {
    const PIECES: &[&str] = &[
        "验证码", "verification code", "code", "otp", "安全码", "passcode", "your", "is your", "是你的", "482913", "1234", "2026",
        "X7K9P2", "123 456", "8821-0934", "4 8 2 9", "138****4821", "G-", "-", ":", "：", "，", ",", ".", "。", "\n", "\r\n", " ",
        "\u{200b}", "\u{a0}", "🙂", "é", "İ", "ǅ", "１２３４", "٤٨٢٩", "分钟", "年", "$", "@", "example.com", "https://example.com/verify?t=1",
        "http://", "www.", "<a href=\"https://example.com/confirm\">", "</a>", "<p>", "</p>", "<td>", "<div style=\"display:none\">",
        "</div>", "<script>", "</script>", "<img alt=\"Verify email\">", "Verify email", "点击这里", "click here", "取消", "?", "*", "**",
        "(", ")", "【", "】", "#", "尾号", "order", "\t", "\u{202e}", "<", ">", "&amp;", "\"", "'", "\0",
    ];
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for _ in 0..1500 {
        let mut make = |pieces: u64| -> String { (0..next() % pieces).map(|_| PIECES[(next() % PIECES.len() as u64) as usize]).collect() };
        let (subject, text, html) = (make(8), make(60), make(60));
        let found = detect(&subject, &text, Some(&html));
        if let Some(code) = &found.code {
            assert!((4..=8).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_alphanumeric()), "{code:?}");
        }
        if let Some(link) = &found.link {
            assert!(link.starts_with("http://") || link.starts_with("https://"), "{link:?}");
        }
    }
}

#[test]
fn 按链接上的文字认出验证链接() {
    let html = r#"<p>欢迎注册。</p>
        <a href="https://example.com/">首页</a>
        <a href="https://example.com/u/9f2c?t=abc123">验证邮箱地址</a>
        <a href="https://example.com/unsubscribe?u=1">退订</a>"#;
    assert_eq!(link("", Some(html)).as_deref(), Some("https://example.com/u/9f2c?t=abc123"));
    let html = r#"<a href="https://click.example.net/ls/click?upn=AbC-_123"><span>Confirm</span> <b>your email</b></a>"#;
    assert_eq!(link("", Some(html)).as_deref(), Some("https://click.example.net/ls/click?upn=AbC-_123"));
    // 图片按钮：文字在 alt 里；地址里的 &amp; 要还原
    let html = r#"<a href="https://example.com/go?a=1&amp;b=2"><img src="cid:btn" alt="Activate account"></a>"#;
    assert_eq!(link("", Some(html)).as_deref(), Some("https://example.com/go?a=1&b=2"));
    // 按钮画在表格里
    let html = r#"<a href="https://example.com/b/1"><table><tr><td>Verify your contact email</td></tr></table></a>"#;
    assert_eq!(link("", Some(html)).as_deref(), Some("https://example.com/b/1"));
    for html in [
        r#"<a href="https://example.com/support-portal/confirm?t=1">Confirm email</a>"#,
        r#"<a href="https://example.com/account/verify-email?token=abc&amp;utm_campaign=contact_verification">Verify email</a>"#,
        r#"<a href="https://example.com/c/1">确认订阅</a>"#,
        r#"<map><area href="https://example.com/a/1" alt="Verify email address"></map>"#,
        r#"<noscript><a href="https://example.com/n/1">Verify email address</a></noscript>"#,
    ] {
        assert!(link("", Some(html)).is_some(), "{html}");
    }
    // 同样的按钮出现两次时取先出现的，不因为地址里多一个词就换成后面的
    let html = r#"<a href="https://example.com/help/confirm-faq">Help</a>
        <a href="https://example.com/track/1">Confirm email</a>
        <a href="https://example.com/account/confirm?token=xyz">Confirm email</a>"#;
    assert_eq!(link("", Some(html)).as_deref(), Some("https://example.com/track/1"));
}

#[test]
fn 只写了动作的按钮要全文在说验证() {
    let button = r#"<a href="https://example.com/x/1">Confirm</a>"#;
    assert_eq!(link("", Some(&format!("<p>Please confirm your email address to finish signing up.</p>{button}"))).as_deref(), Some("https://example.com/x/1"));
    assert_eq!(link("", Some("<p>请验证你的邮箱。</p><a href=\"https://example.com/x/2\">立即验证</a>")).as_deref(), Some("https://example.com/x/2"));
    assert_eq!(link("", Some(&format!("<p>Team dinner on Friday, are you coming?</p>{button}"))), None);
    assert_eq!(link("", Some(button)), None);
    // 主题在说也算
    let page = Page::read(button);
    assert_eq!(link_in("Confirm your email address", Some(&page), "").as_deref(), Some("https://example.com/x/1"));
}

#[test]
fn 取消退订和不是本人的链接不算() {
    let html = r#"<a href="https://example.com/verify/unsubscribe">Unsubscribe</a>
        <a href="https://example.com/p">Privacy: how we verify data</a>
        <a href="https://example.com/x">If this wasn't you, confirm here</a>
        <a href="https://confirm.example.com/">Home</a>
        <a href="mailto:verify@example.com">Verify by mail</a>
        <a href="javascript:alert(1)">Verify email</a>
        <a href="https://example.com@evil.test/verify">Verify email</a>
        <a href="https://user:secret@example.com/verify">Verify email</a>
        <a href="https://example.com\@evil.test/verify">Verify email</a>
        <a href="https://example.com/ver ify">Verify email</a>
        <script>var a = '<a href="https://example.com/verify">Verify email</a>';</script>"#;
    assert_eq!(link("", Some(html)), None);
    assert_eq!(link("没有任何链接的正文，只是提到了验证。", None), None);
    for (html, wanted) in [
        (
            r#"<a href="https://click.example.net/t/abc">Verify email address</a><p>Didn't sign up?</p><a href="https://example.com/verification/cancel?t=abc">Cancel verification</a>"#,
            Some("https://click.example.net/t/abc"),
        ),
        (
            r#"<a href="https://example.com/confirm-login?d=deny&amp;t=1">This wasn't me</a> <a href="https://example.com/confirm-login?d=allow&amp;t=1">Yes, allow</a>"#,
            None,
        ),
        (
            r#"<a href="https://example.com/v?t=1&amp;a=no">不是我本人操作，取消验证</a><a href="https://example.com/v?t=1&amp;a=ok">验证邮箱</a>"#,
            Some("https://example.com/v?t=1&a=ok"),
        ),
        (
            r#"<a href="https://example.com/s?a=no">这不是我，冻结账号并取消确认</a><a href="https://example.com/s?a=ok">确认是我</a>"#,
            Some("https://example.com/s?a=ok"),
        ),
        // 说明文档
        (
            r#"<a href="https://click.example.net/t/abc">Verify email</a><p>Questions?</p><a href="https://example.com/docs/email-verification">Why do I need to verify my email?</a>"#,
            Some("https://click.example.net/t/abc"),
        ),
        (
            r#"<a href="https://t.example.net/c/abc">验证邮箱</a><a href="https://example.com/faq/verify-email">为什么需要验证邮箱？</a>"#,
            Some("https://t.example.net/c/abc"),
        ),
        // 看不见的链接
        (
            r#"<a href="https://other.example.org/verify" style="display:none">verify email</a><a href="https://example.com/e/abc">Verify email</a>"#,
            Some("https://example.com/e/abc"),
        ),
        (
            r#"<div style="font-size: 0px"><a href="https://other.example.org/verify">verify email</a></div><a href="https://example.com/e/abc">Verify email</a>"#,
            Some("https://example.com/e/abc"),
        ),
        // 退订
        (r#"<p>Weekly news</p><a href="https://example.com/newsletter/optout/confirm?u=77">Opt out</a>"#, None),
        (r#"<a href="https://example.com/mail/stop?u=1">配信停止の確認はこちら</a>"#, None),
        (r#"<a href="https://example.com/nl/abmelden?u=1">Abmeldung bestätigen</a>"#, None),
        (r#"<p>To verify your email, ignore this. To stop, <a href="https://example.com/account/unsubscribe/confirm">click here</a>.</p>"#, None),
    ] {
        assert_eq!(link("", Some(html)).as_deref(), wanted, "{html}");
    }
}

#[test]
fn 订单活动和促销的确认不是验证链接() {
    for html in [
        r#"<a href="https://example.com/orders/48291">View order confirmation</a>"#,
        r#"<a href="https://shop.example.com/order/48291/receive">确认收货</a>"#,
        r#"<a href="https://shop.example.com/orders/48291">注文内容を確認する</a>"#,
        r#"<a href="https://shop.example.com/sale?c=bf">Activate your 20% discount</a>"#,
        r#"<a href="https://cal.example.com/rsvp?e=1&amp;r=yes">Confirm attendance</a>"#,
        r#"<a href="https://event.example.com/rsvp?y=1">确认参加</a>"#,
        r#"<a href="https://edu.example.com/course/12">获得专业认证，限时八折</a>"#,
        r#"<a href="https://shop.example.com/vip">立即激活会员权益，享 8 折</a>"#,
        r#"<a href="https://shop.example.com/address">Confirm shipping address</a>"#,
        // 只是地址里有这些词
        r#"<a href="https://blog.example.com/posts/email-verification-best-practices">Read more</a>"#,
        r#"<a href="https://shop.example.com/?utm_campaign=order_confirmation">Shop now</a>"#,
        r#"<a href="https://example.com/account/verify">Manage account</a>"#,
    ] {
        assert_eq!(link("", Some(html)), None, "{html}");
    }
}

#[test]
fn 点击这里和图片按钮看它所在的那句话() {
    for (html, wanted) in [
        (r#"<p>To verify your email address, <a href="https://example.com/e/abc123">click here</a>.</p>"#, Some("https://example.com/e/abc123")),
        (r#"<p>请<a href="https://example.com/e/abc123">点击这里</a>完成邮箱验证。</p>"#, Some("https://example.com/e/abc123")),
        // 没有 alt 的图片按钮：看上一句
        (r#"<p>Please verify your email address:</p><a href="https://example.com/e/abc"><img src="https://example.com/btn.png"></a>"#, Some("https://example.com/e/abc")),
        (r#"<p>Please verify your email address:</p><a href="https://example.com/e/abc" title="Verify your email"><img src="https://example.com/btn.png"></a>"#, Some("https://example.com/e/abc")),
        // 把网址本身当文字的链接
        (r#"<p>Confirm your account by opening this address:</p><p><a href="https://example.com/t/9">https://example.com/t/9</a></p>"#, Some("https://example.com/t/9")),
        // 同一句话在说别的事
        (r#"<p>Thanks for verifying your email last week. Read our blog <a href="https://example.com/blog">here</a>.</p>"#, None),
        (r#"<p>To cancel the verification of your email, <a href="https://example.com/e/no">click here</a>.</p>"#, None),
        (r#"<p>See you soon!</p><a href="https://example.com/e/abc"><img src="https://example.com/btn.png"></a>"#, None),
    ] {
        assert_eq!(link("", Some(html)).as_deref(), wanted, "{html}");
    }
}

#[test]
fn 残缺的网页也读得出链接() {
    // 没闭合的链接不把后文算成它的文字
    let html = r#"<a href="https://example.com/verify?t=1">Verify email<p>If you didn't request this email, ignore it.</p>"#;
    assert_eq!(link("", Some(html)).as_deref(), Some("https://example.com/verify?t=1"));
    // 地址被折了行
    let html = "<a href=\"https://example.com/verify?\n   t=abc\">Verify email</a>";
    assert_eq!(link("", Some(html)).as_deref(), Some("https://example.com/verify?t=abc"));
    // 太大的不看
    let huge = format!("<a href=\"https://example.com/v\">Verify email</a>{}", " ".repeat(HTML_LIMIT));
    assert_eq!(link("", Some(&huge)), None);
}

#[test]
fn 纯文本邮件按网址前面的话认() {
    for (text, wanted) in [
        (
            "你好，\n\n请点击下面的链接验证你的邮箱：\nhttps://example.com/t/8a7b6c5d\n\n如果不是你本人操作，请忽略。\n官网 https://example.com/",
            Some("https://example.com/t/8a7b6c5d"),
        ),
        (
            "你好，\n\n请点击下面的链接验证你的邮箱：\n\nhttps://example.com/t/8a7b6c5d\n\n如果不是你本人操作，请忽略。",
            Some("https://example.com/t/8a7b6c5d"),
        ),
        (
            "Please confirm your email address by clicking the link below:\n\nhttps://example.com/t/8a7b6c5d4e3f\n\nThanks",
            Some("https://example.com/t/8a7b6c5d4e3f"),
        ),
        (
            "Thanks for signing up for Example Support Portal! Please confirm your email address:\nhttps://example.com/confirm/abc123",
            Some("https://example.com/confirm/abc123"),
        ),
        (
            "Please verify your email by clicking the link below. If you didn't sign up, ignore this email.\nhttps://example.com/t/abc123",
            Some("https://example.com/t/abc123"),
        ),
        (
            "Hi Alice,\r\n\r\nThanks for signing up for Example Help Center! Please verify your email address by clicking the link below.\r\n\r\nhttps://example.com/verify?token=abc123\r\n",
            Some("https://example.com/verify?token=abc123"),
        ),
        ("Verify your email: <https://example.com/t/1>", Some("https://example.com/t/1")),
        // 前面没有话可看时，路径里完整的一段是 activate 也算
        ("Open https://example.com/account/activate?key=abc123. Thanks!", Some("https://example.com/account/activate?key=abc123")),
        // 被折行的长网址要接回去
        (
            "Verify your email:\nhttps://example.com/verify?token=abcdefghijklmnopqrstuvwxyz0123456789abcdefghijklmnop\nqrstuvwxyz0123456789",
            Some("https://example.com/verify?token=abcdefghijklmnopqrstuvwxyz0123456789abcdefghijklmnopqrstuvwxyz0123456789"),
        ),
        // 上一段说的是别的事
        ("Thanks for verifying your identity last week.\r\n\r\nVisit our store: https://example.com/store", None),
        ("Thanks for verifying your email last week.\nRead our blog: https://example.com/blog/1", None),
        ("Use the link to reset: https://example.com/reset?confirm=1&token=abc", None),
        ("Visit https://example.com/blog/2026 for news", None),
        ("To stop these emails confirm here: https://example.com/unsubscribe/confirm?u=1", None),
    ] {
        assert_eq!(link(text, None).as_deref(), wanted, "{text:?}");
    }
    // 网页正文里有带文字的验证链接时，以它为准
    let text = "Open https://example.com/account/activate?key=abc123. Thanks!";
    let html = r#"<a href="https://example.com/c/1">确认订阅</a>"#;
    assert_eq!(link(text, Some(html)).as_deref(), Some("https://example.com/c/1"));
}

#[test]
fn 验证码和链接一起认() {
    let found = detect("你的验证码", "验证码：482913\n或者打开 https://example.com/verify?c=482913", None);
    assert_eq!(found.code.as_deref(), Some("482913"));
    assert_eq!(found.link.as_deref(), Some("https://example.com/verify?c=482913"));
    assert!(!found.is_empty());
    let html = r#"<p>你的验证码是 <b>482913</b></p><a href="https://example.test/verify?t=tok">验证邮箱</a>"#;
    let found = detect("请验证你的邮箱", "你的验证码是 482913，10 分钟内有效。", Some(html));
    assert_eq!((found.code.as_deref(), found.link.as_deref()), (Some("482913"), Some("https://example.test/verify?t=tok")));
    assert!(detect("周报", "本周没有新的事项。", Some("<p>本周没有新的事项。</p>")).is_empty());
}
