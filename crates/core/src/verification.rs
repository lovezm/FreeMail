//! 从邮件里认出验证码和验证链接，不需要用户配置任何规则。
//!
//! 文字从哪来：有 HTML 正文时自己把它转成文字（块级标签处换行，单元格之间留空格），先看这份，
//! 再看纯文本正文。现成的转换结果只在 `<br>` 和 `</p>` 处换行，`<div>482913</div><p>This code…`
//! 会粘成 "482913This"，认不出来。
//!
//! 验证码只认几种固定的写法，不按"离提示词多近"给分：
//!   1. 提示词后面同一句里的第一个数字："验证码：482913""Your code is 482913"
//!   2. 数字在句首、后面跟着提示词："482913 is your Example code"
//!   3. 提示词那一行的下一行只有一个数字
//!   4. 提示词只在主题里，正文里有一个独占一行的数字，或者全文只有一个六位数字
//!
//! 提示词分三档：明确指验证码的（验证码、verification code、OTP）；带修饰但另有所指的
//! （confirmation code、安全码：订单、订房、会议邮件里不认）；泛指的（code、代码：要整封信在说
//! 登录或验证，而且不是促销邮件）。有提示词但对不上这几种写法的不认，宁可漏掉，也不把订单号、
//! 电话、尾号、年份、金额当成验证码。
//!
//! 验证链接：链接上的文字是"验证邮箱""Confirm your email"这类（动作加对象）；只写"验证"
//! "Confirm"的要全文在说这件事；"点击这里"、图片按钮、纯文本里的网址看它所在的那句话。
//! 取消、退订、"不是我"、订单和活动的确认都不算。

use std::cell::{Cell, OnceCell, RefCell};

use html5ever::tokenizer::{
    BufferQueue, CharacterTokens, StartTag, Tag, TagToken, Token, TokenSink, TokenSinkResult, Tokenizer, states::RawKind,
};
use serde::{Deserialize, Serialize};
use url::Url;

/// 一封邮件里认出的验证信息。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verification {
    pub code: Option<String>,
    pub link: Option<String>,
}

impl Verification {
    pub fn is_empty(&self) -> bool {
        self.code.is_none() && self.link.is_none()
    }
}

/// 认出一封邮件里的验证码和验证链接。`text` 是纯文本正文，`html` 是原始的 HTML 正文。
pub fn detect(subject: &str, text: &str, html: Option<&str>) -> Verification {
    let page = html.map(Page::read);
    Verification {
        code: code_in(subject, page.as_ref().map(|page| page.text.as_str()), text),
        link: link_in(subject, page.as_ref(), text),
    }
}

/// 正文只看开头这么多字符：验证码都写在前面，后面多是页脚和免责声明。
const SCAN_LIMIT: usize = 20_000;
/// 超过这个大小的 HTML 不看。
const HTML_LIMIT: usize = 4 * 1024 * 1024;

// ───────────────────────────── 验证码 ─────────────────────────────

/// 明确指验证码的说法。
const EXACT: &[&str] = &[
    "验证码", "校验码", "动态码", "动态密码", "动态口令", "认证码", "登录码", "验证代码", "一次性密码", "一次性代码", "短信码",
    "驗證碼", "校驗碼", "動態碼", "動態密碼", "動態口令", "認證碼", "登入碼", "驗證代碼", "一次性密碼", "一次性代碼",
    "verification code", "verify code", "verification pin", "authentication code", "login code", "log-in code",
    "sign-in code", "sign in code", "signin code", "one-time code", "one time code", "one-time password",
    "one time password", "one-time passcode", "one time passcode", "one-time pin", "single-use code", "temporary code",
    "2fa code", "two-factor code", "two-step code", "otp", "login pin",
    "認証コード", "確認コード", "検証コード", "ワンタイムパスワード", "ワンタイムコード", "認証番号", "暗証番号", "ログインコード",
    "인증번호", "인증 번호", "인증코드", "인증 코드", "확인 코드", "확인코드", "일회용 비밀번호",
    "código de verificación", "codigo de verificacion", "código de inicio de sesión", "código de un solo uso",
    "código de autenticación", "código de verificação", "codigo de verificacao", "código de autenticação",
    "código de uso único", "code de vérification", "code de verification", "code de connexion", "code à usage unique",
    "code d'authentification", "code de validation", "verifizierungscode", "einmalcode", "anmeldecode",
    "authentifizierungscode", "einmalpasswort", "einmalkennwort", "codice di verifica", "codice monouso",
    "codice di autenticazione", "verificatiecode", "inlogcode", "eenmalige code",
    "код подтверждения", "код проверки", "проверочный код", "код верификации", "одноразовый код", "код для входа",
    "kod weryfikacyjny", "kod jednorazowy", "kod logowania", "doğrulama kodu", "doğrulama kodunuz",
    "tek kullanımlık şifre", "mã xác minh", "mã xác nhận", "mã xác thực", "kode verifikasi", "kode masuk",
    "رمز التحقق", "كود التحقق", "รหัสยืนยัน", "รหัสผ่านครั้งเดียว",
];

/// 带修饰、多半是验证码但也常另有所指的说法（订房确认号、信用卡安全码、会议密码）。
const LOOSE: &[&str] = &[
    "确认码", "激活码", "安全码", "安全代码", "確認碼", "啟用碼", "安全碼", "安全代碼",
    "security code", "confirmation code", "access code", "passcode", "auth code", "authorization code", "activation code",
    "セキュリティコード", "보안 코드", "보안코드",
    "código de confirmación", "código de seguridad", "código de acceso", "clave de acceso", "código de confirmação",
    "código de segurança", "código de acesso", "code de confirmation", "code de sécurité", "code d'accès",
    "code d'activation", "bestätigungscode", "bestaetigungscode", "sicherheitscode", "zugangscode", "aktivierungscode",
    "codice di conferma", "codice di sicurezza", "codice di accesso", "bevestigingscode", "beveiligingscode",
    "код доступа", "код безопасности", "код активации", "kod potwierdzający", "kod dostępu", "onay kodu", "onay kodunuz",
    "güvenlik kodu", "kode keamanan", "kode konfirmasi", "رمز التأكيد",
];

/// 泛指的说法：单独出现时不知道指什么。
const VAGUE: &[&str] = &["code", "pin", "代码", "代碼", "コード", "코드", "código", "codigo", "codice", "kod", "kode", "код"];

/// 紧挨在后两档提示词前面的这些词说明它不是验证码（zip code、错误代码、hotel confirmation code）。
const NOT_BEFORE: &[&str] = &[
    "zip", "postal", "post", "promo", "promotional", "discount", "coupon", "voucher", "gift", "referral", "invite",
    "invitation", "offer", "redeem", "error", "status", "response", "exit", "return", "event", "area", "country", "dial",
    "dialing", "source", "qr", "bar", "tracking", "product", "order", "booking", "reservation", "hotel", "flight", "card",
    "currency", "color", "colour", "sort", "swift", "http", "html", "reference", "ref", "tax", "customer", "client",
    "member", "employee", "student", "item", "sku", "model", "part", "stock", "serial", "license", "licence", "pin", "vs",
    "of", "dress", "morse",
    "错误", "錯誤", "源", "邮政", "郵遞", "优惠", "優惠", "折扣", "兑换", "兌換", "邀请", "邀請", "推荐", "推薦", "区域", "區域",
    "国家", "國家", "产品", "產品", "订单", "訂單", "股票", "商品", "货品", "貨品", "客户", "客戶", "会员", "會員",
    "エラー", "クーポン", "割引", "プロモ", "招待", "紹介", "注文", "予約", "郵便", "에러", "오류", "쿠폰", "할인", "상품", "주문",
];

/// 整封信在说登录、验证这类事：泛指的"code"要靠它才算数。
const VERIFYING: &[&str] = &[
    "verif", "sign in", "sign-in", "signin", "signing in", "log in", "login", "log-in", "logging in", "authenticat",
    "expire", "valid for", "not share", "n't share", "n’t share", "never share", "2fa", "two-factor", "two-step",
    "one-time", "single-use", "reset your password", "password reset",
    "验证", "驗證", "登录", "登入", "登錄", "有效", "请勿", "請勿", "泄露", "洩露", "洩漏", "泄漏",
    "認証", "ログイン", "有効", "인증", "로그인", "유효",
    "anmeld", "gültig", "einloggen", "connexion", "connecter", "valable", "iniciar sesión", "inicio de sesión", "caduca",
    "válido", "expira", "vence", "accesso", "accedi", "scade", "вход", "действ", "подтвержд", "logowani", "ważny",
    "giriş", "geçerli", "đăng nhập", "hết hạn", "masuk", "berlaku",
];

/// 促销邮件：里面的"code"是折扣码。
const SELLING: &[&str] = &[
    "checkout", "discount", "coupon", "promo", "voucher", "shop now", "% off", "sale ends", "save up to",
    "优惠", "優惠", "折扣", "促销", "促銷", "满减", "滿減", "クーポン", "割引", "セール", "쿠폰", "할인",
    "gutschein", "rabatt", "réduction", "descuento", "desconto", "sconto", "скидк",
];

/// 订单、订房、会议这类邮件：里面的"确认码""安全码""passcode"指的是别的东西。
const ELSEWHERE: &[&str] = &[
    "booking", "reservation", "itinerary", "check-in", "hotel", "flight", "receipt", "invoice", "your order",
    "order number", "order #", "order confirmation", "order id", "meeting id", "meeting number", "join meeting",
    "join the meeting", "inviting you", "webinar",
    "预订", "預訂", "订单", "訂單", "酒店", "航班", "入住", "会议", "會議", "收据", "收據", "发票", "發票",
    "注文", "予約", "ミーティング", "주문", "예약", "회의",
    "pedido", "reserva", "bestellung", "buchung", "commande", "réservation", "prenotazione", "ordine", "заказ", "бронирован",
];

/// 提示词到数字之间出现这些词，说的是"验证码发到哪了""验证码失效了"，后面的数字不是验证码。
const GONE: &[&str] = &[
    "sent", "send", "sending", "resend", "expired", "invalid", "incorrect", "wrong",
    "发送", "發送", "已发", "已發", "发至", "發至", "送信", "전송", "발송", "enviado", "enviamos", "envoyé", "gesendet",
    "отправлен", "отправили",
];

/// 提示词和验证码之间只隔着这些词（或者什么都没有）时，两者是直接连着的。
const CONNECTORS: &[&str] = &[
    "", "is", "was", "are", "为", "為", "是", "如下", "est", "est le", "es", "es el", "é", "é o", "è", "ist", "lautet",
    "to", "jest", "là", "adalah", "هو", "は", "는", "은", "이", "가",
];
/// 连接词两边可以有的标点。
const JOINERS: &str = ":=-—–[(【「『\"'“‘#*>|`《<";

/// 数字后面跟着这些说法："482913 is your code""482913 是你的验证码"。
const OWNED: &[&str] = &[
    "is your", "is the", "as your", "as the", "your", "是你的", "是您的", "为你的", "为您的", "為你的", "為您的", "是你", "是您",
    "为您", "為您", "est votre", "es tu", "es su", "é o seu", "é o teu", "é seu", "ist dein", "ist ihr", "è il tuo",
    "to twój",
];

/// 提示词前面的"你的"：有它时泛指的"code"不用再看全文语境。
const POSSESSIVE: &[&str] = &[
    "your", "你的", "您的", "votre", "tu", "su", "seu", "sua", "teu", "dein", "deinen", "ihr", "ihren", "tuo", "twój",
    "ваш", "あなたの", "お客様の", "귀하의",
];

/// 提示词前面的指示词或"请输入"这类动词："the code""enter code""输入代码"。
const POINTERS: &[&str] = &[
    "the", "this", "that", "following", "use", "enter", "type", "input", "with", "using", "el", "la", "le", "ce", "der",
    "die", "das", "den", "diesen", "este", "esta", "il", "questo", "输入", "輸入", "使用", "以下", "下方", "下列", "此", "该",
    "該", "本",
];

/// 数字前面可以有的动词："Use 482913 as your code"。
const USE_VERBS: &[&str] = &["use", "enter", "type", "input", "输入", "輸入", "使用", "填写", "填寫"];

/// 紧挨在数字前面的这些词说明它是编号、尾号、电话或金额。
const LABELS: &[&str] = &[
    "order", "ticket", "request id", "request", "ref", "reference", "invoice", "id", "no.", "no", "number", "nr",
    "ending", "ending in", "ends in", "ends with", "last 4", "last four", "build", "line", "port", "amount", "total",
    "price", "tel", "phone", "call", "fax", "flight", "room", "case", "issue", "account", "acct", "card", "customer",
    "tracking", "zip", "postcode", "ext",
    "订单", "訂單", "工单", "工單", "单号", "單號", "编号", "編號", "尾号", "尾號", "末尾", "后四位", "後四位", "末四位", "客服",
    "电话", "電話", "热线", "熱線", "致电", "致電", "号码", "號碼", "卡号", "卡號", "账号", "賬號", "帳號", "金额", "金額",
    "邮编", "郵編", "航班", "房间", "注文番号", "電話番号", "受付番号", "주문번호", "전화번호", "전화",
];

/// 数字后面跟着这些单位时，它是时长、金额或数量。中间可以隔一个空格。
const UNITS: &[&str] = &[
    "分钟", "分鐘", "分間", "秒钟", "秒鐘", "小时", "小時", "時間", "天内", "天內", "个月", "個月",
    "minutes", "minute", "mins", "min", "seconds", "second", "secs", "sec", "hours", "hour", "hrs", "hr", "days",
    "weeks", "months", "years", "year", "digits", "digit", "characters", "chars", "times", "usd", "eur", "gbp", "cny",
    "rmb", "kb", "mb", "gb", "px", "am", "pm", "bytes", "lines", "issues", "tests", "files", "items", "points", "users",
    "people", "retries", "attempts", "minuten", "sekunden", "stunden", "tage", "heures", "jours", "minutos", "horas",
    "días", "dias", "minuti", "ore", "giorni", "минут", "секунд", "часов", "дней", "руб",
];
/// 单字的单位只在紧贴着数字时才算："2026年""30秒"。
const UNITS_NEXT: &[&str] = &["秒", "天", "年", "月", "元", "块", "塊", "次", "位", "封", "条", "條", "件", "名", "円", "원", "분", "초"];

/// 一行里除了验证码以外可以有的装饰："**482913**""【482913】"。
const DECOR: &str = "*_#>|~`\"'“”‘’()[]【】「」『』<>-—–:·•";

/// 提示词后面最多隔这么多字符。
const REACH: usize = 48;
/// 数字后面的"is your …"最多隔这么多字符；没有这类说法时只看 [`NEAR`] 这么远。
const BACK: usize = 30;
const NEAR: usize = 16;
/// 提示词所在那一行后面最多还有这么多字符，下一行的数字才算是它的。
const TAIL: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tier {
    Vague = 1,
    Loose = 2,
    Exact = 3,
}

#[derive(Clone, Copy)]
struct Hint {
    start: usize,
    end: usize,
    tier: Tier,
}

struct Candidate {
    start: usize,
    end: usize,
    code: String,
    /// 纯数字
    digits: bool,
    /// 像年份的四位数
    year: bool,
}

/// 整封信的语境。
struct Mood {
    verifying: bool,
    selling: bool,
    elsewhere: bool,
}

impl Mood {
    fn of(parts: &[&str]) -> Self {
        let any = |words: &[&str]| parts.iter().any(|part| contains_any(part, words));
        Self {
            verifying: any(VERIFYING),
            selling: any(SELLING) || parts.iter().any(|part| part.contains("save ") && part.contains('%')),
            elsewhere: any(ELSEWHERE),
        }
    }
}

/// 主题里的提示词对正文有多大的指向。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lead {
    None,
    /// 只够认独占一行的数字
    Soft,
    Firm,
}

fn code_in(subject: &str, rendered: Option<&str>, text: &str) -> Option<String> {
    let title = Text::new(subject);
    let bodies: Vec<Text> = rendered.into_iter().chain([text]).filter(|body| !body.trim().is_empty()).map(Text::new).collect();
    let parts: Vec<&str> = std::iter::once(&title).chain(&bodies).map(|part| part.low.as_str()).collect();
    let mood = Mood::of(&parts);
    // 主题里提示词和数字都有：最可信，不再看正文
    if let Some(code) = title.best(&mood) {
        return Some(code);
    }
    let lead = title.lead(&mood);
    bodies.iter().find_map(|body| body.best(&mood).or_else(|| body.standout(lead)))
}

/// 一段整理过的文字，连同从中找到的提示词和可能是验证码的数字。下标都是字节位置。
struct Text {
    /// 原文：去掉了零宽字符，各种空格、全角字符换成了半角
    raw: String,
    /// 小写的副本，字节位置与 `raw` 一一对应
    low: String,
    /// 每一行的起止（不含换行符）
    lines: Vec<(usize, usize)>,
    hints: Vec<Hint>,
    found: Vec<Candidate>,
}

impl Text {
    fn new(source: &str) -> Self {
        let mut raw = String::new();
        let mut low = String::new();
        for c in source.chars().filter_map(normalize).take(SCAN_LIMIT) {
            raw.push(c);
            low.push(lowercase(c));
        }
        let mut lines = Vec::new();
        let mut start = 0;
        for (at, _) in raw.match_indices('\n') {
            lines.push((start, at));
            start = at + 1;
        }
        lines.push((start, raw.len()));
        let mut text = Self { raw, low, lines, hints: Vec::new(), found: Vec::new() };
        // 网址和邮箱地址里的字不是提示词，里面的数字也不是验证码
        let skip = addresses(&text.low);
        text.hints = text.find_hints(&skip);
        text.found = text.find_candidates(&skip);
        text
    }

    fn line_of(&self, at: usize) -> usize {
        self.lines.partition_point(|(start, _)| *start <= at) - 1
    }

    fn find_hints(&self, skip: &[(usize, usize)]) -> Vec<Hint> {
        let mut all = Vec::new();
        for (words, tier) in [(EXACT, Tier::Exact), (LOOSE, Tier::Loose), (VAGUE, Tier::Vague)] {
            for word in words {
                for (start, _) in self.low.match_indices(word) {
                    let end = start + word.len();
                    if bounded(&self.low, start, end) && !inside(skip, start, end) {
                        all.push(Hint { start, end, tier });
                    }
                }
            }
        }
        // 落在更长的说法里面的不单算：verification code 里的 code
        all.sort_by_key(|hint| (hint.start, std::cmp::Reverse(hint.end)));
        let mut covered = 0;
        all.retain(|hint| {
            let outer = hint.end > covered;
            covered = covered.max(hint.end);
            outer
        });
        all.retain(|hint| hint.tier == Tier::Exact || !self.negated(hint.start));
        all
    }

    /// 提示词前面紧挨着 zip、promo、错误 之类的词。
    fn negated(&self, start: usize) -> bool {
        let lead = tail(&self.low[..start], 24);
        let lead = lead.rsplit('\n').next().unwrap_or_default().trim_end_matches([' ', '-', '_']);
        ends_with_word(lead, NOT_BEFORE)
    }

    fn find_candidates(&self, skip: &[(usize, usize)]) -> Vec<Candidate> {
        let bytes = self.raw.as_bytes();
        // 先切出连续的字母数字
        let mut tokens: Vec<(usize, usize, bool)> = Vec::new();
        let mut at = 0;
        while at < bytes.len() {
            if !bytes[at].is_ascii_alphanumeric() {
                at += 1;
                continue;
            }
            let start = at;
            let mut digits = true;
            while at < bytes.len() && bytes[at].is_ascii_alphanumeric() {
                digits &= bytes[at].is_ascii_digit();
                at += 1;
            }
            tokens.push((start, at, digits));
        }
        let size = |index: usize| tokens[index].1 - tokens[index].0;
        // 两组数字之间只隔一个字符时，返回那个字符
        let joint = |index: usize| -> Option<u8> {
            let (left, right) = (tokens.get(index)?, tokens.get(index + 1)?);
            (left.2 && right.2 && right.0 == left.1 + 1).then(|| bytes[left.1])
        };
        let glue = |index: usize| joint(index).filter(|c| b"-./:,".contains(c));
        let mut found = Vec::new();
        let mut index = 0;
        while index < tokens.len() {
            let (start, end, digits) = tokens[index];
            if !digits {
                if mixed_shape(&bytes[start..end]) && self.fits(start, end, skip, true) {
                    found.push(Candidate { start, end, code: self.raw[start..end].to_owned(), digits: false, year: false });
                }
                index += 1;
                continue;
            }
            // 用标点粘在一起的几组数字：日期、时间、小数、电话、地址
            let mut last = index;
            while glue(last).is_some() {
                last += 1;
            }
            if last > index {
                let pair = last == index + 1;
                let counted = self.unit_after(tokens[last].1);
                match glue(index) {
                    // "482913,5分钟内有效"：后面那个是时长，标点只是标点
                    Some(b'.' | b',') if pair && counted => self.offer(&mut found, skip, &tokens[index..=index]),
                    // 分两组写的验证码："123-456"
                    Some(b'-') if pair && !counted && size(index) == size(last) && matches!(size(index), 3 | 4) => {
                        self.offer(&mut found, skip, &tokens[index..=last]);
                    }
                    _ => {}
                }
                index = last + 1;
                continue;
            }
            if self.unit_after(end) {
                index += 1;
                continue;
            }
            // 用空格隔开的几组短数字：要么是分开写的验证码，要么是电话、会议号
            let mut last = index;
            while size(last) <= 4
                && joint(last) == Some(b' ')
                && size(last + 1) <= 4
                && glue(last + 1).is_none()
                && !self.unit_after(tokens[last + 1].1)
            {
                last += 1;
            }
            let each = size(index);
            let even = (index..=last).all(|group| size(group) == each);
            let whole = match last - index + 1 {
                1 => true,
                2 => even && matches!(each, 3 | 4),
                3 => even && each == 2,
                4..=8 => even && each == 1,
                _ => false,
            };
            if whole {
                self.offer(&mut found, skip, &tokens[index..=last]);
            }
            index = last + 1;
        }
        found
    }

    /// 把一组或几组数字当成一个验证码收下：长度和前后文都得说得过去。
    fn offer(&self, found: &mut Vec<Candidate>, skip: &[(usize, usize)], groups: &[(usize, usize, bool)]) {
        let (start, end) = (groups[0].0, groups[groups.len() - 1].1);
        let code: String = groups.iter().map(|(from, to, _)| &self.raw[*from..*to]).collect();
        if !(4..=8).contains(&code.len()) || dated(&code) || !self.fits(start, end, skip, false) {
            return;
        }
        let year = code.len() == 4 && matches!(code.parse::<u32>(), Ok(1900..=2099));
        found.push(Candidate { start, end, code, digits: true, year });
    }

    /// 前后文说得过去：不是金额、网址、打了码的号码、带连字符的编号，前面也没有"订单""尾号"这类词。
    fn fits(&self, start: usize, end: usize, skip: &[(usize, usize)], mixed: bool) -> bool {
        let before = self.raw[..start].chars().next_back();
        let after = self.raw[end..].chars().next();
        if before.is_some_and(|c| "$¥€£+@_%&=/\\~^".contains(c)) || after.is_some_and(|c| "@%_/\\°".contains(c)) {
            return false;
        }
        // "138****4821"：三个以上的星号，或者星号另一边还连着字。一两个星号是加粗。
        let star = |c: char| matches!(c, '*' | '•' | '×');
        let masked = |run: usize, beyond: Option<char>| run >= 3 || (run > 0 && beyond.is_some_and(char::is_alphanumeric));
        let left = self.raw[..start].trim_end_matches(star);
        let right = self.raw[end..].trim_start_matches(star);
        if masked(self.raw[left.len()..start].chars().count(), left.chars().next_back())
            || masked(self.raw[end..self.raw.len() - right.len()].chars().count(), right.chars().next())
        {
            return false;
        }
        if before == Some('-') {
            let lead = &self.raw[..start - 1];
            let glued = lead.chars().next_back().is_some_and(char::is_alphanumeric);
            // "G-482913"：一两个大写字母的前缀不算编号
            let letters = lead.bytes().rev().take(3).take_while(u8::is_ascii_uppercase).count();
            let prefix = !mixed
                && matches!(letters, 1 | 2)
                && !lead[..lead.len() - letters].chars().next_back().is_some_and(char::is_alphanumeric);
            if glued && !prefix {
                return false;
            }
        }
        if after == Some('-') && self.raw[end + 1..].chars().next().is_some_and(char::is_alphanumeric) {
            return false;
        }
        // "mail.example.com:8080"：主机名后面的端口
        if before == Some(':') {
            let host = tail(&self.low[..start - 1], 64);
            let host = host.rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '-')).next().unwrap_or_default();
            if host.contains('.') && host.ends_with(|c: char| c.is_ascii_alphanumeric()) {
                return false;
            }
        }
        !inside(skip, start, end) && !self.labelled(start)
    }

    /// 数字前面紧挨着"订单""尾号""Request ID"这类词。
    fn labelled(&self, start: usize) -> bool {
        let lead = tail(&self.low[..start], 24);
        let lead = lead.rsplit('\n').next().unwrap_or_default().trim_end_matches([' ', ':', '#', '(', '[', '=', '-']);
        ends_with_word(lead, LABELS)
    }

    fn unit_after(&self, end: usize) -> bool {
        let rest = head(&self.low[end..], 14);
        let near = rest.strip_prefix(' ').unwrap_or(rest);
        UNITS_NEXT.iter().any(|unit| rest.starts_with(unit))
            || UNITS.iter().any(|unit| near.starts_with(unit) && bounded(near, 0, unit.len()))
    }

    /// 按固定的几种写法找验证码；几处都对得上时取提示词最明确的，再取靠前的。
    fn best(&self, mood: &Mood) -> Option<String> {
        let mut best: Option<(u8, &Candidate)> = None;
        for hint in &self.hints {
            if let Some((rank, found)) = self.read(hint, mood)
                && best.is_none_or(|(top, _)| rank > top)
            {
                best = Some((rank, found));
            }
        }
        best.map(|(_, found)| found.code.clone())
    }

    /// 一个提示词能认出的验证码，连同把握有多大。
    fn read(&self, hint: &Hint, mood: &Mood) -> Option<(u8, &Candidate)> {
        let base = hint.tier as u8 * 10;
        let vague = hint.tier == Tier::Vague;
        // 这个提示词在这封信里信不信得过
        let trusted = match hint.tier {
            Tier::Exact => true,
            Tier::Loose => !mood.elsewhere,
            Tier::Vague => !mood.selling && (self.possessed(hint) || (mood.verifying && self.pointed(hint))),
        };
        let before = self.before(hint);
        // "482913 is your Example code"：这种说法本身就够明确
        if let Some((found, true)) = before
            && !(vague && mood.selling)
        {
            return Some((base + 4, found));
        }
        if trusted && let Some(found) = self.after(hint, vague) {
            return Some((base + 3, found));
        }
        if trusted
            && !vague
            && let Some((found, false)) = before
        {
            return Some((base + 3, found));
        }
        let below = if vague { mood.verifying && !mood.selling } else { trusted };
        if below && let Some(found) = self.below(hint) {
            return Some((base + 2, found));
        }
        None
    }

    /// 写法一：提示词后面同一句里的第一个数字。`strict` 时两者必须直接连着。
    fn after(&self, hint: &Hint, strict: bool) -> Option<&Candidate> {
        let line_end = self.lines[self.line_of(hint.end)].1;
        let first = self.found.partition_point(|found| found.start < hint.end);
        for found in &self.found[first..] {
            if found.end > line_end {
                break;
            }
            let between = &self.low[hint.end..found.start];
            // "Your code, 482913, expires soon"：只隔一个逗号的是同位语，不算断句
            let aside = between.trim() == ",";
            if too_long(between, REACH) || (broken(between) && !aside) || GONE.iter().any(|word| has_word(between, word)) {
                break;
            }
            let close = connector(between);
            if strict && !close {
                break;
            }
            // 带字母的组合和像年份的四位数容易是别的东西，只在紧跟着提示词时才认
            if (found.year || !found.digits) && !close {
                continue;
            }
            return Some(found);
        }
        None
    }

    /// 写法二：数字在句首，后面跟着提示词。第二项说明中间是不是"is your""是你的"这类说法。
    fn before(&self, hint: &Hint) -> Option<(&Candidate, bool)> {
        let line_start = self.lines[self.line_of(hint.start)].0;
        let last = self.found.partition_point(|found| found.end <= hint.start);
        for found in self.found[..last].iter().rev().take(3) {
            if found.start < line_start {
                break;
            }
            let between = &self.low[found.end..hint.start];
            if too_long(between, BACK) || broken(between) {
                break;
            }
            if found.year || !self.opens(found) {
                continue;
            }
            let middle = between.trim_start_matches(|c: char| c.is_whitespace() || "-—–:(".contains(c));
            let owned = OWNED.iter().any(|phrase| middle.starts_with(phrase));
            if owned || (found.digits && !too_long(between, NEAR)) {
                return Some((found, owned));
            }
        }
        None
    }

    /// 写法三：提示词那一行说完了，下一行只有一个数字。
    fn below(&self, hint: &Hint) -> Option<&Candidate> {
        let line = self.line_of(hint.end);
        let line_end = self.lines[line].1;
        let rest = self.low[hint.end..line_end].trim_end();
        let colon = rest.ends_with(':');
        let said = rest.trim_end_matches(['.', '。', '!']);
        if too_long(said, TAIL) || broken(said) || GONE.iter().any(|word| has_word(said, word)) {
            return None;
        }
        let next = self.found.partition_point(|found| found.start < hint.end);
        if self.found.get(next).is_some_and(|found| found.start < line_end) {
            return None;
        }
        // 只看紧接着的那个非空行，中间最多隔两个空行
        let (start, end) =
            self.lines.iter().skip(line + 1).take(3).copied().find(|(from, to)| !self.raw[*from..*to].trim().is_empty())?;
        let found = self.found.get(next).filter(|found| found.end <= end)?;
        let (lead, trail) = (&self.raw[start..found.start], &self.raw[found.end..end]);
        // 上一行以冒号结尾时，数字后面可以接着说别的："482913（10 分钟内有效）"
        let trailing = plain(trail) || (colon && !trail.starts_with(spaced));
        (plain(lead) && trailing).then_some(found)
    }

    /// 写法四：提示词只在主题里。正文里独占一行的数字只有一个时取它；主题说得明确时，
    /// 全文只有一个六位数字也算。
    fn standout(&self, lead: Lead) -> Option<String> {
        if lead == Lead::None {
            return None;
        }
        let mut alone = self.found.iter().filter(|found| self.alone(found)).map(|found| found.code.as_str()).peekable();
        if alone.peek().is_some() {
            return only(alone);
        }
        let six = self.found.iter().filter(|found| found.digits && found.code.len() == 6).map(|found| found.code.as_str());
        if lead == Lead::Firm { only(six) } else { None }
    }

    /// 主题对正文的指向：回复和转发的邮件不算；泛指的"code"要在主题末尾，而且有"your"或全文在说验证。
    fn lead(&self, mood: &Mood) -> Lead {
        const REPLIES: &[&str] = &["re:", "fw:", "fwd:", "aw:", "wg:", "tr:", "rv:", "回复:", "答复:", "转发:", "回覆:", "轉寄:"];
        if REPLIES.iter().any(|prefix| self.low.trim_start().starts_with(prefix)) {
            return Lead::None;
        }
        let firm = |hint: &Hint| match hint.tier {
            Tier::Exact => true,
            Tier::Loose => !mood.elsewhere,
            Tier::Vague => false,
        };
        let soft = |hint: &Hint| {
            hint.tier == Tier::Vague
                && !mood.selling
                && plain(&self.raw[hint.end..])
                && (mood.verifying || self.possessed(hint))
        };
        if self.hints.iter().any(firm) {
            Lead::Firm
        } else if self.hints.iter().any(soft) {
            Lead::Soft
        } else {
            Lead::None
        }
    }

    /// 提示词前面同一句里的那几个字。
    fn lead_in(&self, hint: &Hint) -> &str {
        let line_start = self.lines[self.line_of(hint.start)].0;
        clause(tail(&self.low[line_start..hint.start], 32))
    }

    /// 前面有"your""你的"。
    fn possessed(&self, hint: &Hint) -> bool {
        let lead = self.lead_in(hint);
        POSSESSIVE.iter().any(|word| has_word(lead, word))
    }

    /// 提示词在句首，或者前面是"the""enter""输入"这类词。
    fn pointed(&self, hint: &Hint) -> bool {
        let lead = self.lead_in(hint).trim_end();
        plain(lead) || ends_with_word(lead, POINTERS)
    }

    /// 数字在句首：前面什么都没有，或者是标点、"Use""输入"这类词。
    fn opens(&self, found: &Candidate) -> bool {
        let line_start = self.lines[self.line_of(found.start)].0;
        let lead = tail(&self.low[line_start..found.start], 24);
        // "G-482913" 的前缀
        let lead = lead.strip_suffix('-').map_or(lead, |cut| cut.trim_end_matches(|c: char| c.is_ascii_alphabetic()));
        let lead = lead.trim_end_matches(|c: char| c.is_whitespace() || "*_\"'“‘[(【「<#".contains(c));
        lead.is_empty()
            || lead.ends_with(['.', '!', '?', ';', ':', ',', '。', '、', ']', ')', '】', '」', '>'])
            || ends_with_word(lead, USE_VERBS)
    }

    /// 这一行除了它只有空白和装饰。
    fn alone(&self, found: &Candidate) -> bool {
        let (start, end) = self.lines[self.line_of(found.start)];
        found.end <= end && plain(&self.raw[start..found.start]) && plain(&self.raw[found.end..end])
    }
}

/// 这些验证码其实是同一个时返回它；有两个不同的就说不准是哪个。
fn only<'a>(mut codes: impl Iterator<Item = &'a str>) -> Option<String> {
    let first = codes.next()?;
    codes.all(|code| code == first).then(|| first.to_owned())
}

/// 整理成便于比较的字符：零宽字符和改变方向的控制符去掉，各种空格换成普通空格，
/// 全角字符和阿拉伯文数字换成半角。
fn normalize(c: char) -> Option<char> {
    let digit = |offset: u32| char::from_digit(offset, 10);
    match c {
        '\r' | '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' => None,
        '\t' | '\u{a0}' | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}' => Some(' '),
        '\u{b}' | '\u{c}' | '\u{2028}' | '\u{2029}' => Some('\n'),
        '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0),
        '\u{660}'..='\u{669}' => digit(c as u32 - 0x660),
        '\u{6f0}'..='\u{6f9}' => digit(c as u32 - 0x6f0),
        other => Some(other),
    }
}

/// 只处理一对一而且不改变字节长度的小写映射，保证下标不变。
fn lowercase(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(only), None) if only.len_utf8() == c.len_utf8() => only,
        _ => c,
    }
}

/// 用空格分词的文字（拉丁、西里尔、阿拉伯字母等）里的字母或数字。中日韩文和泰文不在此列。
fn spaced(c: char) -> bool {
    c.is_alphanumeric() && (c as u32) < 0x0e00
}

/// `low[start..end]` 是一个完整的词：decode 里的 code 不算。
fn bounded(low: &str, start: usize, end: usize) -> bool {
    let word = &low[start..end];
    let glued_before = word.starts_with(spaced) && low[..start].ends_with(spaced);
    let glued_after = word.ends_with(spaced) && low[end..].starts_with(spaced);
    !glued_before && !glued_after
}

fn has_word(low: &str, word: &str) -> bool {
    low.match_indices(word).any(|(at, _)| bounded(low, at, at + word.len()))
}

fn ends_with_word(low: &str, words: &[&str]) -> bool {
    words.iter().any(|word| low.ends_with(word) && bounded(low, low.len() - word.len(), low.len()))
}

fn contains_any(low: &str, words: &[&str]) -> bool {
    words.iter().any(|word| low.contains(word))
}

/// 最后 `chars` 个字符。
fn tail(text: &str, chars: usize) -> &str {
    let start = text.char_indices().rev().nth(chars.saturating_sub(1)).map_or(0, |(at, _)| at);
    &text[start..]
}

/// 开头 `chars` 个字符。
fn head(text: &str, chars: usize) -> &str {
    let end = text.char_indices().nth(chars).map_or(text.len(), |(at, _)| at);
    &text[..end]
}

fn too_long(piece: &str, chars: usize) -> bool {
    piece.len() > 4 * chars || piece.chars().count() > chars
}

/// 句子在这里断开了：逗号、分号、句末标点、换行。句点只在后面是空白时才算，"example.com" 里的不算。
fn breaks(c: char, next: Option<char>) -> bool {
    matches!(c, '\n' | ',' | ';' | '!' | '?' | '。' | '、') || (c == '.' && next.is_none_or(char::is_whitespace))
}

fn broken(piece: &str) -> bool {
    let mut chars = piece.chars().peekable();
    while let Some(c) = chars.next() {
        if breaks(c, chars.peek().copied()) {
            return true;
        }
    }
    false
}

/// 最后一处断句之后的部分。冒号在这里也算断句："Re: 你的 code"。
fn clause(piece: &str) -> &str {
    let mut from = 0;
    let mut chars = piece.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if c == ':' || breaks(c, chars.peek().map(|(_, next)| *next)) {
            from = at + c.len_utf8();
        }
    }
    &piece[from..]
}

fn connector(between: &str) -> bool {
    CONNECTORS.contains(&between.trim_matches(|c: char| c.is_whitespace() || JOINERS.contains(c)))
}

/// 只有空白和装饰。
fn plain(piece: &str) -> bool {
    piece.len() <= 64 && piece.chars().all(|c| c.is_whitespace() || DECOR.contains(c))
}

/// 带数字的大写字母组合，像一个验证码："X7K9P2"。掩码（XXXX4821）和带单位的数量（100MB、1080P）不算。
fn mixed_shape(token: &[u8]) -> bool {
    let digits = token.iter().filter(|b| b.is_ascii_digit()).count();
    let upper = token.iter().filter(|b| b.is_ascii_uppercase()).count();
    if !(4..=8).contains(&token.len()) || digits == 0 || upper == 0 || digits + upper != token.len() {
        return false;
    }
    let masked = token.iter().filter(|b| b.is_ascii_uppercase()).all(|b| *b == b'X');
    let number = token.iter().take_while(|b| b.is_ascii_digit()).count();
    let quantity = number > 0 && token.len() - number <= 3 && token[number..].iter().all(u8::is_ascii_uppercase);
    !masked && !quantity
}

/// 八位数字其实是一个日期：20261231。
fn dated(code: &str) -> bool {
    code.len() == 8
        && matches!(code[..4].parse::<u32>(), Ok(1900..=2099))
        && matches!(code[4..6].parse::<u32>(), Ok(1..=12))
        && matches!(code[6..].parse::<u32>(), Ok(1..=31))
}

fn url_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&b)
}

/// 网址和邮箱地址占的范围，按位置排好、互不重叠。
fn addresses(low: &str) -> Vec<(usize, usize)> {
    let bytes = low.as_bytes();
    let mut spans = Vec::new();
    for scheme in ["http://", "https://", "www."] {
        let mut covered = 0;
        for (start, _) in low.match_indices(scheme) {
            if start >= covered {
                covered = start + bytes[start..].iter().take_while(|b| url_byte(**b)).count();
                spans.push((start, covered));
            }
        }
    }
    let local = |b: &&u8| b.is_ascii_alphanumeric() || b"._%+-".contains(b);
    for (at, _) in low.match_indices('@') {
        let left = bytes[..at].iter().rev().take(64).take_while(local).count();
        let right = bytes[at + 1..].iter().take(64).take_while(local).count();
        if left > 0 && right > 0 {
            spans.push((at - left, at + 1 + right));
        }
    }
    spans.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in spans {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

fn inside(spans: &[(usize, usize)], start: usize, end: usize) -> bool {
    let next = spans.partition_point(|(from, _)| *from <= start);
    next > 0 && spans[next - 1].1 >= end
}

// ───────────────────────────── 验证链接 ─────────────────────────────

/// 验证、确认、激活这类动作（词干，按子串匹配）。
const ACTIONS: &[&str] = &[
    "verif", "confirm", "activat", "validat", "验证", "驗證", "确认", "確認", "激活", "啟用", "啓用", "認証", "有効化", "인증",
    "확인", "bestätig", "bestaetig", "aktivier", "verifizier", "vérifi", "activer", "activez", "valider", "validez",
    "activar", "activa", "ativar", "ative", "conferma", "attiva", "подтверд", "активир", "potwierd", "zweryfik", "doğrula",
    "onayla", "xác minh", "xác nhận", "konfirmasi", "تأكيد", "تحقق", "ยืนยัน",
];

/// 被验证的东西：邮箱、账号、注册、登录。
const OBJECTS: &[&str] = &[
    "mail", "address", "account", "identity", "registration", "sign-up", "signup", "sign up", "subscription", "device",
    "login", "log in", "sign-in", "sign in", "it's you", "it’s you",
    "邮箱", "郵箱", "邮件", "郵件", "账号", "帐号", "賬號", "帳號", "账户", "帐户", "帳戶", "賬戶", "注册", "註冊", "订阅", "訂閱",
    "身份", "身分", "是我", "本人", "设备", "裝置", "登录", "登入",
    "メール", "アドレス", "アカウント", "登録", "이메일", "메일", "계정", "가입",
    "konto", "adresse", "anmeldung", "registrierung", "compte", "inscription", "courriel", "correo", "cuenta", "registro",
    "conta", "cadastro", "indirizzo", "registrazione", "почт", "адрес", "аккаунт", "учетн", "учётн", "регистрац",
    "e-posta", "eposta", "hesab", "tài khoản", "akun", "alamat", "البريد", "حساب", "อีเมล", "บัญชี",
];

/// 链接文字里有这些的不是验证链接：取消、"不是我"、退订、说明文档、订单和活动的确认、促销。
/// 拉丁字母的词要从词首开始匹配。
const LABEL_NOT: &[&str] = &[
    "cancel", "deny", "decline", "reject", "block", "not me", "not you", "wasn't", "wasn’t", "isn't", "isn’t", "didn't",
    "didn’t", "did not", "don't", "don’t", "do not", "unsubscribe", "opt out", "opt-out", "preferences", "privacy", "terms",
    "policy", "report", "why ", "how ", "what ", "learn more", "read more", "faq", "help", "order", "payment", "purchase",
    "delivery", "shipping", "billing", "attendance", "rsvp", "appointment", "booking", "reservation", "discount", "offer",
    "coupon", "view ", "download", "track",
    "取消", "拒绝", "拒絕", "不是我", "不是你", "不是您", "非本人", "不是本人", "退订", "退訂", "订单", "訂單", "收货", "收貨", "付款",
    "支付", "参加", "參加", "出席", "预约", "預約", "折", "优惠", "優惠", "会员", "會員", "隐私", "隱私", "条款", "條款", "帮助",
    "幫助", "举报", "舉報", "为什么", "為什麼", "如何", "怎么", "怎麼",
    "注文", "予約", "配信停止", "解除", "キャンセル", "出欠", "취소", "수신거부", "주문",
    "abmeld", "abbestell", "stornier", "désabonn", "desabonn", "annuler", "cancelar", "anular", "darse de baja", "annulla",
    "disdici", "отмен", "отпис",
];

/// 一句话里有这些，说的是"不想要就点这里取消"而不是"请验证"。
const CONTEXT_NOT: &[&str] = &[
    "cancel", "unsubscribe", "opt out", "opt-out", "deny", "decline", "did not", "didn't", "didn’t", "not you", "wasn't",
    "wasn’t", "report",
    "取消", "退订", "退訂", "拒绝", "拒絕", "举报", "舉報", "不是你", "不是您", "非本人", "不是本人", "如非", "配信停止",
    "キャンセル", "취소", "수신거부", "abmeld", "abbestell", "stornier", "désabonn", "annuler", "cancelar", "darse de baja",
    "annulla", "отмен", "отпис",
];

/// 网址的路径和参数里有这些词（整段）的不要。
const PATH_NOT: &[&str] = &["unsubscribe", "unsub", "optout", "cancel", "deny", "decline", "reject", "abmelden", "abbestellen"];

/// 网址路径里完整的一段是这些时，它多半是验证链接（比较前先去掉连字符和下划线）。
const PATH_VERIFY: &[&str] = &[
    "verify", "verification", "confirm", "confirmation", "activate", "activation", "validate", "verifyemail",
    "confirmemail", "emailverification", "emailconfirmation", "emailverify", "emailconfirm", "confirmaccount",
    "activateaccount", "verifyaccount", "accountactivation", "accountverification", "confirmsignup", "confirmregistration",
];

/// 本身不说明去向的链接文字。
const GENERIC: &[&str] = &[
    "click here", "here", "this link", "the link", "link", "click", "tap here", "click this link", "follow this link",
    "点击这里", "点击此处", "点击链接", "点击此链接", "这里", "此处", "此链接", "点此", "點擊這裡", "點擊此處", "點此", "這裡",
    "こちら", "ここをクリック", "こちらをクリック", "여기", "여기를 클릭", "hier klicken", "hier", "cliquez ici", "ici",
    "haz clic aquí", "aquí", "clique aqui", "aqui", "clicca qui", "qui", "нажмите здесь", "здесь",
];

/// 只有动作的链接文字里可以出现的字（不用空格分词的文字）。
const BARE_GLUED: &[&str] = &[
    "验证", "驗證", "确认", "確認", "激活", "啟用", "啓用", "立即", "点击", "點擊", "马上", "馬上", "请", "請", "现在", "現在", "完成",
    "去", "前往", "認証", "有効化", "今すぐ", "인증하기", "확인하기", "인증", "확인", "지금",
];
/// 只有动作的链接文字里可以出现的词。
const BARE_WORDS: &[&str] = &[
    "verify", "confirm", "activate", "validate", "now", "here", "click", "tap", "to", "please", "yes",
    "bestätigen", "aktivieren", "verifizieren", "jetzt", "hier", "confirmer", "vérifier", "activer", "valider", "maintenant",
    "confirmar", "verificar", "activar", "ativar", "ahora", "agora", "conferma", "verifica", "attiva", "ora",
    "подтвердить", "активировать", "potwierdź", "doğrula", "onayla",
];

/// 一封邮件里最多看这么多个链接。
const MAX_LINKS: usize = 200;
const MAX_LINK_LEN: usize = 2048;
const LABEL_LIMIT: usize = 400;
/// 链接所在的那句话最多往两边各看这么多字符。
const SENTENCE: usize = 200;
/// 纯文本里的长网址被折行时，上一行至少有这么长。
const WRAPPED: usize = 70;

/// 找出验证、确认、激活用的链接；没有返回 `None`。只认 http 和 https。把握一样时取先出现的。
fn link_in(subject: &str, page: Option<&Page>, text: &str) -> Option<String> {
    let mut best: Option<(u8, Url)> = None;
    let mut offer = |score: u8, url: Url| {
        if best.as_ref().is_none_or(|(top, _)| score > *top) {
            best = Some((score, url));
        }
    };
    if let Some(page) = page {
        // 全文有没有哪句话在请人验证：只写"验证""Confirm"的按钮靠它
        let talk = OnceCell::new();
        let talking = || *talk.get_or_init(|| any_asks(&subject.to_lowercase()) || any_asks(&page.text.to_lowercase()));
        for anchor in &page.anchors {
            if let Some(url) = web_url(&anchor.href).filter(|url| !dodgy(url))
                && let Some(score) = page.judge(anchor, &url, &talking)
            {
                offer(score, url);
            }
        }
    }
    plain_links(text, &mut offer);
    best.map(|(_, url)| url.into())
}

/// 这句话在请人验证邮箱或账号。
fn asks(low: &str) -> bool {
    contains_any(low, ACTIONS) && contains_any(low, OBJECTS) && !contains_any(low, CONTEXT_NOT)
}

fn any_asks(low: &str) -> bool {
    low.split(['\n', '.', '!', '?', '。', '！', '？']).any(asks)
}

/// 链接文字属于取消、退订、说明、订单这一类。
fn refuses(label: &str) -> bool {
    let from_word_start = |word: &str, at: usize| !(word.starts_with(spaced) && label[..at].ends_with(spaced));
    label.ends_with(['?', '？'])
        || label.contains('%')
        || LABEL_NOT.iter().any(|word| label.match_indices(word).any(|(at, _)| from_word_start(word, at)))
}

/// 链接文字只有"验证""Confirm now"这样的动作，没说验证什么。
fn bare_action(label: &str) -> bool {
    let mut rest = label.to_owned();
    for word in BARE_GLUED {
        rest = rest.replace(word, " ");
    }
    rest.split(|c: char| !c.is_alphanumeric()).all(|word| word.is_empty() || BARE_WORDS.contains(&word))
}

fn generic(label: &str) -> bool {
    let core = label.trim_end_matches(|c: char| c.is_whitespace() || ".!。>»→:".contains(c));
    core.is_empty() || ["http://", "https://", "www."].iter().any(|scheme| core.starts_with(scheme)) || GENERIC.contains(&core)
}

/// 规范成可以直接打开的网址；不是 http、https 或太长的不要。
///
/// 和界面上"用浏览器打开"接受的地址保持一致：带登录信息、空白、反斜杠或改变文字方向的字符的
/// 地址看着像一个网站、打开的却可能是另一个，一律不认。
fn web_url(raw: &str) -> Option<Url> {
    let raw = raw.trim();
    let odd = |c: char| {
        c.is_whitespace() || c.is_control() || c == '\\' || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    if raw.is_empty() || raw.len() > MAX_LINK_LEN || raw.chars().any(odd) {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    let plain = url.has_host() && url.username().is_empty() && url.password().is_none();
    (matches!(url.scheme(), "http" | "https") && plain).then_some(url)
}

/// 路径或参数表明这是取消、退订用的地址。
fn dodgy(url: &Url) -> bool {
    let rest = format!("{}?{}", url.path(), url.query().unwrap_or_default()).to_ascii_lowercase();
    rest.contains("opt-out")
        || rest.contains("opt_out")
        || rest.split(|c: char| !c.is_ascii_alphanumeric()).any(|part| PATH_NOT.contains(&part))
}

/// 路径里有完整的一段是 verify、confirm-email 这类。域名和参数里碰巧有这些词的不算。
fn verify_path(url: &Url) -> bool {
    url.path_segments().is_some_and(|mut segments| {
        segments.any(|segment| {
            let key = segment.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
            PATH_VERIFY.contains(&key.as_str())
        })
    })
}

/// 纯文本正文里的网址：没有"链接文字"，看它前面的那句话；独占一行时看上一行。
fn plain_links(text: &str, offer: &mut impl FnMut(u8, Url)) {
    let limit = text.char_indices().nth(SCAN_LIMIT).map_or(text.len(), |(at, _)| at);
    let lines: Vec<&str> = text[..limit].lines().collect();
    let mut seen = 0;
    for (index, line) in lines.iter().enumerate() {
        let low = line.to_ascii_lowercase();
        let mut from = 0;
        while let Some(start) = low[from..].find("http").map(|at| from + at) {
            if !(low[start..].starts_with("http://") || low[start..].starts_with("https://")) {
                from = start + 4;
                continue;
            }
            from = start + line.as_bytes()[start..].iter().take_while(|b| url_byte(**b)).count();
            seen += 1;
            if seen > MAX_LINKS {
                return;
            }
            let mut raw = line[start..from].to_owned();
            // 一直写到行尾的长网址可能被折了行：下一行整行都是网址里的字符时接上
            if from == line.len() && line.len() >= WRAPPED {
                for next in lines[index + 1..].iter().take(8) {
                    let wrapped = !next.is_empty()
                        && next.len() <= 100
                        && !next.starts_with("http")
                        && next.bytes().all(url_byte)
                        && next.bytes().any(|b| b.is_ascii_digit() || b"=&%_/-".contains(&b));
                    if !wrapped {
                        break;
                    }
                    raw.push_str(next);
                    if next.len() < WRAPPED {
                        break;
                    }
                }
            }
            let trimmed = raw.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '>', '\'', '"']);
            let Some(url) = web_url(trimmed).filter(|url| !dodgy(url)) else { continue };
            let lead = line[..start].trim_end_matches(|c: char| c.is_whitespace() || "<([\"'".contains(c)).trim_start();
            let asked = if lead.is_empty() {
                let above = lines[..index].iter().rev().take(4).find(|above| !above.trim().is_empty());
                above.is_some_and(|above| any_asks(&above.to_lowercase()))
            } else {
                asks(&last_sentence(lead).to_lowercase())
            };
            if asked {
                offer(60, url);
            } else if verify_path(&url) {
                offer(50, url);
            }
        }
    }
}

/// 句末标点：句点后面要是空白才算。
fn ends_sentence(c: char, next: Option<char>) -> bool {
    matches!(c, '\n' | '!' | '?' | '。' | '！' | '？') || (c == '.' && next.is_none_or(char::is_whitespace))
}

/// 最后一句。结尾的标点不算断句：这句话还没说完，后面就是网址。
fn last_sentence(piece: &str) -> &str {
    let mut from = 0;
    let mut chars = piece.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let next = chars.peek().map(|(_, next)| *next);
        if next.is_some() && ends_sentence(c, next) {
            from = at + c.len_utf8();
        }
    }
    &piece[from..]
}

/// HTML 里的一个链接。
struct Anchor {
    href: String,
    /// 链接上的文字；图片按钮取 alt，都没有时取 title
    label: String,
    /// 在 [`Page::text`] 里的起止；正文太长被截断之后的链接没有
    at: Option<(usize, usize)>,
}

/// HTML 正文转出来的文字和里面的链接。
#[derive(Default)]
struct Page {
    text: String,
    anchors: Vec<Anchor>,
}

impl Page {
    fn read(html: &str) -> Self {
        if html.len() > HTML_LIMIT {
            return Self::default();
        }
        let queue = BufferQueue::default();
        queue.push_back(html.into());
        let tokenizer = Tokenizer::new(PageSink::default(), Default::default());
        let _ = tokenizer.feed(&queue);
        tokenizer.end();
        let sink = tokenizer.sink;
        sink.close();
        Self { text: sink.text.into_inner(), anchors: sink.anchors.into_inner() }
    }

    /// 一个链接像不像验证链接，有多大把握。
    fn judge(&self, anchor: &Anchor, url: &Url, talking: &dyn Fn() -> bool) -> Option<u8> {
        let label = anchor.label.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
        if refuses(&label) {
            return None;
        }
        if contains_any(&label, ACTIONS) {
            if contains_any(&label, OBJECTS) {
                return Some(100);
            }
            if bare_action(&label) {
                return talking().then_some(90);
            }
        }
        // 别的文字说明了它的去向，不是验证
        if !generic(&label) {
            return None;
        }
        if let Some((start, end)) = anchor.at {
            let (before, after) = sentence(&self.text, start, end);
            if asks(&format!("{before} {after}").to_lowercase()) {
                return Some(70);
            }
            // 这句话里只有它自己（图片按钮、单独一行的"点击这里"）：看上一句
            let bare = |piece: &str| piece.chars().all(|c| c.is_whitespace() || c.is_ascii_punctuation());
            if bare(before) && bare(after) {
                let above = self.text[..start - before.len()].trim_end();
                let above = tail(above.rsplit('\n').next().unwrap_or_default(), 300);
                if any_asks(&above.to_lowercase()) {
                    return Some(65);
                }
            }
        }
        verify_path(url).then_some(50)
    }
}

/// `text[start..end]` 所在的那句话里，它前面和后面的部分。
fn sentence(text: &str, start: usize, end: usize) -> (&str, &str) {
    let mut from = start;
    let mut next = text[start..].chars().next();
    for (at, c) in text[..start].char_indices().rev().take(SENTENCE) {
        if ends_sentence(c, next) {
            break;
        }
        from = at;
        next = Some(c);
    }
    let mut to = end;
    let mut chars = text[end..].char_indices().take(SENTENCE).peekable();
    while let Some((at, c)) = chars.next() {
        if ends_sentence(c, chars.peek().map(|(_, next)| *next)) {
            break;
        }
        to = end + at + c.len_utf8();
    }
    (&text[from..start], &text[end..to])
}

/// 在这些标签的前后换行。
const BLOCKS: &[&str] = &[
    "address", "article", "aside", "blockquote", "body", "br", "caption", "center", "dd", "details", "dialog", "div", "dl",
    "dt", "fieldset", "figcaption", "figure", "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hr", "html",
    "li", "main", "nav", "ol", "option", "p", "pre", "section", "summary", "table", "tbody", "tfoot", "thead", "tr", "ul",
];
/// 没有内容、也就没有结束标签的元素。
const VOID: &[&str] = &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr"];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Gap {
    #[default]
    None,
    Space,
    Line,
}

/// 正在读的那个链接。
struct Draft {
    href: String,
    label: String,
    title: String,
    start: Option<usize>,
    /// 文字之间有空白，下一个字前面要补一个空格
    space: bool,
    /// 文字后面已经到了另一块内容，不再往里加
    sealed: bool,
}

/// 把 HTML 读成文字和链接。只做分词，不建文档树：邮件里的 HTML 常常残缺，分词不会出错。
#[derive(Default)]
struct PageSink {
    text: RefCell<String>,
    /// 已经写了多少个字符
    count: Cell<usize>,
    /// 下一个字前面要补的空白
    gap: Cell<Gap>,
    /// 正在跳过的原样文本（脚本、样式、标题）：等它自己的结束标签
    mute: RefCell<Option<String>>,
    /// 正在跳过的隐藏元素和它的嵌套层数
    veil: RefCell<Option<(String, usize)>>,
    open: RefCell<Option<Draft>>,
    anchors: RefCell<Vec<Anchor>>,
}

impl PageSink {
    /// 把欠着的空白写进去，返回当前写到的位置。
    fn settle(&self) -> usize {
        let mut text = self.text.borrow_mut();
        let gap = self.gap.replace(Gap::None);
        if self.count.get() < SCAN_LIMIT && !text.is_empty() {
            match gap {
                Gap::Line if !text.ends_with('\n') => text.push('\n'),
                Gap::Space if !text.ends_with([' ', '\n']) => text.push(' '),
                _ => {}
            }
        }
        text.len()
    }

    fn write(&self, piece: &str) {
        if self.mute.borrow().is_some() || self.veil.borrow().is_some() {
            return;
        }
        for c in piece.chars() {
            if c.is_ascii_whitespace() {
                if self.gap.get() == Gap::None {
                    self.gap.set(Gap::Space);
                }
                if let Some(draft) = self.open.borrow_mut().as_mut() {
                    draft.space = true;
                }
                continue;
            }
            self.settle();
            if self.count.get() < SCAN_LIMIT {
                self.text.borrow_mut().push(c);
                self.count.set(self.count.get() + 1);
            }
            if let Some(draft) = self.open.borrow_mut().as_mut()
                && !draft.sealed
                && draft.label.len() < LABEL_LIMIT
            {
                if std::mem::take(&mut draft.space) && !draft.label.is_empty() {
                    draft.label.push(' ');
                }
                draft.label.push(c);
            }
        }
    }

    fn close(&self) {
        let Some(draft) = self.open.borrow_mut().take() else { return };
        let end = self.text.borrow().len();
        let label = if draft.label.trim().is_empty() { draft.title } else { draft.label };
        let mut anchors = self.anchors.borrow_mut();
        if anchors.len() < MAX_LINKS {
            anchors.push(Anchor { href: draft.href, label, at: draft.start.map(|start| (start, end)) });
        }
    }

    fn tag(&self, tag: &Tag) -> TokenSinkResult<()> {
        let name = tag.name.as_ref();
        let start = tag.kind == StartTag;
        let attr = |wanted: &str| tag.attrs.iter().find(|a| a.name.local.as_ref() == wanted).map(|a| &*a.value);
        if self.mute.borrow().is_some() {
            if !start && self.mute.borrow().as_deref() == Some(name) {
                *self.mute.borrow_mut() = None;
            }
            return TokenSinkResult::Continue;
        }
        // 脚本、样式、标题里的内容按原样文本分词，而且不是正文
        if start {
            let raw = match name {
                "script" => Some(RawKind::ScriptData),
                "style" | "xmp" | "iframe" | "noembed" | "noframes" => Some(RawKind::Rawtext),
                "textarea" | "title" => Some(RawKind::Rcdata),
                _ => None,
            };
            if let Some(kind) = raw {
                *self.mute.borrow_mut() = Some(name.to_owned());
                return TokenSinkResult::RawData(kind);
            }
            if name == "plaintext" {
                return TokenSinkResult::Plaintext;
            }
        }
        // 看不见的那一块：等同名的标签配平
        {
            let mut veil = self.veil.borrow_mut();
            if let Some((element, depth)) = veil.as_mut() {
                if element == name {
                    *depth = if start { *depth + 1 } else { *depth - 1 };
                }
                if *depth == 0 {
                    *veil = None;
                }
                return TokenSinkResult::Continue;
            }
            let concealed = name == "template" || attr("hidden").is_some() || attr("style").is_some_and(hidden);
            if start && concealed && !VOID.contains(&name) {
                *veil = Some((name.to_owned(), 1));
                return TokenSinkResult::Continue;
            }
        }
        match name {
            "a" => {
                self.close();
                if start && let Some(href) = attr("href") {
                    let position = self.settle();
                    *self.open.borrow_mut() = Some(Draft {
                        // 浏览器会去掉地址里的换行；折行后的缩进一起去掉
                        href: href.lines().map(str::trim).collect(),
                        label: String::new(),
                        title: attr("title").unwrap_or_default().to_owned(),
                        start: (self.count.get() < SCAN_LIMIT).then_some(position),
                        space: false,
                        sealed: false,
                    });
                }
            }
            "area" if start => {
                if let Some(href) = attr("href")
                    && self.anchors.borrow().len() < MAX_LINKS
                {
                    let label = attr("alt").or(attr("title")).unwrap_or_default().to_owned();
                    self.anchors.borrow_mut().push(Anchor { href: href.lines().map(str::trim).collect(), label, at: None });
                }
            }
            // 图片按钮的文字写在 alt 里
            "img" if start => {
                if let Some(draft) = self.open.borrow_mut().as_mut()
                    && !draft.sealed
                    && draft.label.len() < LABEL_LIMIT
                    && let Some(alt) = attr("alt").or(attr("title")).map(str::trim).filter(|alt| !alt.is_empty())
                {
                    if !draft.label.is_empty() {
                        draft.label.push(' ');
                    }
                    draft.label.push_str(head(alt, LABEL_LIMIT));
                    draft.space = true;
                }
            }
            "td" | "th" => {
                if self.gap.get() == Gap::None {
                    self.gap.set(Gap::Space);
                }
            }
            _ if BLOCKS.contains(&name) => {
                self.gap.set(Gap::Line);
                // 链接里的文字后面又起了一块：那是没闭合的链接把后文吞进来了
                if let Some(draft) = self.open.borrow_mut().as_mut()
                    && !draft.label.trim().is_empty()
                {
                    draft.sealed = true;
                }
            }
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

impl TokenSink for PageSink {
    type Handle = ();
    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        match token {
            TagToken(tag) => self.tag(&tag),
            CharacterTokens(piece) => {
                self.write(&piece);
                TokenSinkResult::Continue
            }
            _ => TokenSinkResult::Continue,
        }
    }
}

/// 行内样式把元素藏起来了。
fn hidden(style: &str) -> bool {
    let style = style.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    let zero = |property: &str| {
        style.match_indices(property).any(|(at, _)| {
            let number: String = style[at + property.len()..].chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
            number.parse::<f32>() == Ok(0.0)
        })
    };
    style.contains("display:none") || style.contains("visibility:hidden") || zero("font-size:") || zero("opacity:") || zero("max-height:")
}

#[cfg(test)]
mod tests;
