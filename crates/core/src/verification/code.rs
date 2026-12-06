//! 验证码的识别规则。
//!
//! 只认几种固定的写法，不按"离提示词多近"给分：
//!   1. 提示词后面紧跟着数字，或者同一句里由"is""为""："引出来的数字：
//!      "验证码：482913""Your code for Example is 482913"。夹在中间的金额、用户号不算
//!   2. 数字在句首、后面是"is your …"："482913 is your Example code"
//!   3. 提示词那句话说完了，下面紧接着的一行是一个数字
//!   4. 提示词只在主题里，正文里有一个独占一行的数字，或者全文只有一个数字
//!
//! 提示词分三档：明确指验证码的（验证码、verification code、OTP）；带修饰但另有所指的
//! （confirmation code、安全码）；泛指的（code、代码）。后两档要看语境：订单、订房、会议、
//! 促销邮件里，只有句子本身在说"你的…码"而且旁边提到登录、验证或别告诉别人时才认。

use super::*;

/// 明确指验证码的说法。
const EXACT: &[&str] = &[
    "验证码", "校验码", "动态码", "动态密码", "动态口令", "认证码", "登录码", "验证代码", "一次性密码", "一次性代码", "短信码",
    "驗證碼", "校驗碼", "動態碼", "動態密碼", "動態口令", "認證碼", "登入碼", "驗證代碼", "一次性密碼", "一次性代碼",
    "verification code", "verify code", "verification pin", "authentication code", "login code", "log-in code",
    "sign-in code", "sign in code", "signin code", "one-time code", "one time code", "one-time password",
    "one time password", "one-time passcode", "one time passcode", "one-time pin", "single-use code", "temporary code",
    "2fa code", "two-factor code", "two-step code", "otp", "login pin", "reset code", "recovery code", "sign-up code",
    "signup code", "sign up code",
    "認証コード", "確認コード", "検証コード", "ワンタイムパスワード", "ワンタイムコード", "認証番号", "暗証番号", "ログインコード",
    "인증번호", "인증 번호", "인증코드", "인증 코드", "확인 코드", "확인코드", "일회용 비밀번호",
    "código de verificación", "codigo de verificacion", "código de inicio de sesión", "código de un solo uso",
    "código de autenticación", "código de verificação", "codigo de verificacao", "código de autenticação",
    "código de uso único", "code de vérification", "code de verification", "code de connexion", "code à usage unique",
    "code d'authentification", "code de validation", "verifizierungscode", "verifikationscode", "einmalcode",
    "anmeldecode", "login-code", "authentifizierungscode", "einmalpasswort", "einmalkennwort", "codice di verifica",
    "codice monouso", "codice di autenticazione", "verificatiecode", "inlogcode", "eenmalige code",
    "код подтверждения", "код для подтверждения", "код проверки", "проверочный код", "код верификации",
    "код авторизации", "одноразовый код", "одноразовый пароль", "код для входа", "код підтвердження", "код перевірки",
    "одноразовий код", "kod weryfikacyjny", "kod jednorazowy", "kod logowania", "doğrulama kodu", "doğrulama kodunuz",
    "tek kullanımlık şifre", "tek kullanımlık şifreniz", "giriş kodu", "giriş kodunuz", "mã xác minh", "mã xác nhận",
    "mã xác thực", "kode verifikasi", "kode masuk", "رمز التحقق", "كود التحقق", "รหัสยืนยัน", "รหัสผ่านครั้งเดียว",
    "verifieringskod", "engångskod", "verifikationskode", "engangskode", "verifiseringskode", "vahvistuskoodi",
    "vahvistuskoodisi", "kertakäyttökoodi", "todennuskoodi", "ověřovací kód", "jednorázový kód", "cod de verificare",
    "codul de verificare", "codul tău de verificare", "κωδικός επαλήθευσης", "κωδικός επιβεβαίωσης", "קוד האימות",
    "קוד אימות", "ellenőrző kód", "ellenőrző kódja", "ellenőrzőkód", "hitelesítő kód", "megerősítő kód", "megerősítő kódja",
];

/// 带修饰、多半是验证码但也常另有所指的说法（订房确认号、信用卡安全码、会议密码）。
const LOOSE: &[&str] = &[
    "确认码", "激活码", "安全码", "安全代码", "確認碼", "啟用碼", "安全碼", "安全代碼",
    "security code", "confirmation code", "access code", "passcode", "auth code", "authorization code", "activation code",
    "registration code",
    "セキュリティコード", "確認番号", "パスコード", "보안 코드", "보안코드",
    "código de confirmación", "código de seguridad", "código de acceso", "clave de acceso", "código de confirmação",
    "código de segurança", "código de acesso", "code de confirmation", "code de sécurité", "code d'accès",
    "code d'activation", "bestätigungscode", "bestaetigungscode", "sicherheitscode", "zugangscode", "aktivierungscode",
    "codice di conferma", "codice di sicurezza", "codice di accesso", "bevestigingscode", "beveiligingscode",
    "код доступа", "код безопасности", "код активации", "kod potwierdzający", "kod dostępu", "onay kodu", "onay kodunuz",
    "güvenlik kodu", "kode keamanan", "kode konfirmasi", "رمز التأكيد", "bekräftelsekod", "säkerhetskod",
    "bekræftelseskode", "bekreftelseskode", "potvrzovací kód", "cod de confirmare",
];

/// 泛指的说法：单独出现时不知道指什么。
const VAGUE: &[&str] = &["code", "pin", "代码", "代碼", "コード", "코드", "código", "codigo", "codice", "kod", "kode", "код"];

/// 紧挨在后两档提示词前面的这些词说明它不是验证码（zip code、错误代码、pickup code、door code）。
const NOT_BEFORE: &[&str] = &[
    "zip", "postal", "post", "promo", "promotional", "discount", "coupon", "voucher", "gift", "referral", "invite",
    "invitation", "offer", "redeem", "error", "status", "response", "exit", "return", "event", "area", "country", "dial",
    "dialing", "source", "qr", "bar", "tracking", "product", "order", "booking", "reservation", "hotel", "flight", "card",
    "currency", "color", "colour", "sort", "swift", "http", "html", "reference", "ref", "tax", "customer", "client",
    "member", "employee", "student", "item", "sku", "model", "part", "stock", "serial", "license", "licence", "pin", "vs",
    "of", "dress", "morse", "pickup", "pick-up", "collection", "locker", "door", "gate", "entry", "lock", "participant",
    "host", "meeting", "wifi", "wi-fi", "parcel",
    "错误", "錯誤", "源", "邮政", "郵遞", "优惠", "優惠", "折扣", "兑换", "兌換", "邀请", "邀請", "推荐", "推薦", "区域", "區域",
    "国家", "國家", "产品", "產品", "订单", "訂單", "股票", "商品", "货品", "貨品", "客户", "客戶", "会员", "會員", "取件", "取货",
    "取貨", "提货", "提貨", "门禁", "門禁", "开门", "開門", "会议", "會議",
    "エラー", "クーポン", "割引", "プロモ", "招待", "紹介", "注文", "予約", "郵便", "에러", "오류", "쿠폰", "할인", "상품", "주문",
];

/// 在说登录、验证、别告诉别人：出现在提示词旁边时，订单和促销邮件里的后两档提示词也算数。
const ASSURING: &[&str] = &[
    "verif", "vérifi", "sign in", "sign-in", "signin", "signing in", "log in", "login", "log-in", "logging in",
    "authenticat", "share", "2fa", "two-factor", "two-step", "one-time", "single-use", "reset your password",
    "password reset",
    "验证", "驗證", "登录", "登入", "登錄", "请勿", "請勿", "泄露", "洩露", "洩漏", "泄漏", "認証", "ログイン", "인증", "로그인",
    "anmeld", "einloggen", "connexion", "connecter", "iniciar sesión", "inicio de sesión", "entrar", "accesso", "accedi",
    "вход", "войти", "подтвержд", "logowani", "giriş", "đăng nhập", "masuk",
];

/// 在说多久有效：和 [`ASSURING`] 一起说明整封信在说登录、验证这类事，泛指的"code"要靠它才算数。
const EXPIRING: &[&str] = &[
    "expire", "valid for", "有效", "有効", "유효", "gültig", "valable", "caduca", "válido", "expira", "vence", "scade",
    "действ", "ważny", "geçerli", "hết hạn", "berlaku",
];

/// 促销邮件：里面的"code"是折扣码。
const SELLING: &[&str] = &[
    "checkout", "discount", "coupon", "promo", "voucher", "shop now", "% off", " off your", " off any", "sale ends",
    "save up to", "free shipping",
    "优惠", "優惠", "折扣", "促销", "促銷", "满减", "滿減", "立减", "包邮", "クーポン", "割引", "セール", "쿠폰", "할인",
    "gutschein", "rabatt", "réduction", "descuento", "desconto", "sconto", "скидк",
];

/// 订单、订房、会议、付款、取件这类邮件：里面的"确认码""安全码""passcode"多半指的是别的东西。
const ELSEWHERE: &[&str] = &[
    "booking", "reservation", "itinerary", "check-in", "check-out", "hotel", "flight", "receipt", "invoice", "your order",
    "order number", "order #", "order confirmation", "order id", "meeting id", "meeting number", "join meeting",
    "join the meeting", "inviting you", "webinar", "dial-in", "dial in", "conference call", "payment", "merchant",
    "parcel", "package", "locker", "courier", "shipment",
    "预订", "預訂", "订单", "訂單", "酒店", "航班", "入住", "会议", "會議", "收据", "收據", "发票", "發票", "付款", "支付", "交易",
    "快递", "快遞", "包裹", "取件",
    "注文", "予約", "ミーティング", "決済", "주문", "예약", "회의", "결제", "택배",
    "pedido", "reserva", "bestellung", "buchung", "commande", "réservation", "prenotazione", "ordine", "заказ", "бронирован",
];

/// 提示词后面出现这些词，说的是"验证码发到哪了""验证码失效了"，后面的数字不是验证码。
const GONE: &[&str] = &[
    "sent", "send", "sending", "resend", "expired", "invalid", "incorrect", "wrong",
    "发送", "發送", "已发", "已發", "发至", "發至", "送信", "전송", "발송", "enviado", "enviamos", "envoyé", "gesendet",
    "отправлен", "отправили",
];

/// 提示词和验证码之间只隔着这些词时，两者是直接连着的。
const COPULAS: &[&str] = &[
    "is", "was", "are", "为", "為", "是", "如下", "est", "est le", "es", "es el", "é", "é o", "è", "ist", "lautet", "jest",
    "là", "adalah", "คือ", "هو", "הוא", "är", "er", "je", "este", "είναι", "は", "는", "은", "이", "가",
];
/// 隔着别的话时，数字前面最后一个词是这些才算是被引出来的。单个假名和韩文助词太常见，不在此列。
const INTRODUCERS: &[&str] = &[
    "is", "was", "are", "为", "為", "是", "est", "est le", "es", "es el", "é", "é o", "è", "ist", "lautet", "jest", "là",
    "adalah", "คือ", "هو", "הוא", "är", "er", "je", "este", "είναι",
];
/// 连接词两边可以有的标点。
const JOINERS: &str = ":=-—–#[(【「『\"'“‘*>|`《<";
/// 验证码前面可以有的引号和括号。
const OPENERS: &str = "[(【「『\"'“‘*`《<";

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
    "die", "das", "den", "diesen", "folgenden", "este", "esta", "o", "il", "questo", "этот", "введите",
    "输入", "輸入", "使用", "以下", "下方", "下列", "此", "该", "該", "本", "次の", "下記の", "以下の",
];

/// "验证码在下面"：提示词旁边有这些词时，下面那行数字就是它。
const DOWN: &[&str] = &[
    "below", "following", "as follows", "如下", "以下", "下方", "下面", "下列", "次の", "下記", "ci-dessous", "suivant",
    "unten", "folgend", "siguiente", "a continuación", "abaixo", "seguinte", "seguente", "qui sotto", "ниже", "следующ",
    "아래", "다음",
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

/// 本身就指一个号码或数目的词："…and your ticket number is 48213" 里被引出来的是它，不是验证码。
const NUMBERS: &[&str] = &[
    "number", "no.", "no", "nr", "id", "amount", "total", "price", "balance", "号码", "號碼", "编号", "編號", "单号", "單號",
    "尾号", "尾號", "卡号", "卡號", "金额", "金額", "余额", "餘額", "番号", "번호",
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

/// 提示词和被引出来的数字之间最多隔这么多字符。
const REACH: usize = 100;
/// 数字后面的"is your …"最多隔这么多字符。
const BACK: usize = 30;
/// 提示词所在那一行后面最多还有这么多字符，下一行的数字才算是它的；以冒号结尾或写了"如下"的不限。
const TAIL: usize = 64;
/// 看提示词旁边有没有在说登录、验证时，从它那一行开头往后看这么多字符。
const AROUND: usize = 320;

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
            verifying: any(ASSURING) || any(EXPIRING),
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

pub(super) fn code_in(subject: &str, rendered: Option<&str>, text: &str) -> Option<String> {
    let title = Text::new(subject);
    let bodies: Vec<Text> = rendered.into_iter().chain([text]).filter(|body| !body.trim().is_empty()).map(Text::new).collect();
    let parts: Vec<&str> = std::iter::once(&title).chain(&bodies).map(|part| part.low.as_str()).collect();
    let mood = Mood::of(&parts);
    // 主题里提示词和数字都有：最可信，不再看正文
    if let Some(code) = title.best(&mood) {
        return Some(code);
    }
    let lead = title.lead(&mood);
    bodies.iter().find_map(|body| body.best(&mood)).or_else(|| bodies.iter().find_map(|body| body.standout(lead)))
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

    /// 前后文说得过去：不是金额、网址、编号（#4821）、打了码的号码、带连字符的编号，前面也没有"订单""尾号"这类词。
    fn fits(&self, start: usize, end: usize, skip: &[(usize, usize)], mixed: bool) -> bool {
        let before = self.raw[..start].chars().next_back();
        let after = self.raw[end..].chars().next();
        if before.is_some_and(|c| "$¥€£+@_%&=/\\~^".contains(c)) || after.is_some_and(|c| "@%_/\\°#".contains(c)) {
            return false;
        }
        // "#4821" 是编号；"Verification Code #482913" 里紧跟在提示词后面的不是
        if before == Some('#') {
            let lead = self.low[..start - 1].trim_end_matches([' ', ':']);
            if self.hints.binary_search_by_key(&lead.len(), |hint| hint.end).is_err() {
                return false;
            }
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

    /// 数字前面紧挨着"订单""尾号""Request ID""Ref."这类词。
    fn labelled(&self, start: usize) -> bool {
        let lead = tail(&self.low[..start], 24);
        let lead = lead.rsplit('\n').next().unwrap_or_default().trim_end_matches([' ', ':', '(', '[', '=', '-', '.']);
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
        // "482913 is your Example code"：这种说法本身就够明确
        if let Some(found) = self.before(hint)
            && !(hint.tier == Tier::Vague && mood.selling)
        {
            return Some((base + 4, found));
        }
        let trusted = self.trusted(hint, mood);
        if trusted && let Some(found) = self.after(hint) {
            return Some((base + 3, found));
        }
        // 另起一行的数字本身就是一种明确的排版：泛指的"code"前面不用再有"your""the"
        let plainly = hint.tier == Tier::Vague && mood.verifying && !mood.selling && !mood.elsewhere;
        if trusted || plainly { self.below(hint).map(|found| (base + 2, found)) } else { None }
    }

    /// 这个提示词在这封信里信不信得过。
    fn trusted(&self, hint: &Hint, mood: &Mood) -> bool {
        // 订单、促销邮件里：句子本身在说"你的…码"，旁边还提到登录、验证或别告诉别人
        let vouched = || self.possessed(hint) && self.assured(hint);
        match hint.tier {
            Tier::Exact => true,
            Tier::Loose => !mood.elsewhere || vouched(),
            Tier::Vague if mood.selling || mood.elsewhere => vouched(),
            Tier::Vague => self.possessed(hint) || (mood.verifying && self.pointed(hint)),
        }
    }

    /// 提示词所在的那几行在说登录、验证、别告诉别人。
    fn assured(&self, hint: &Hint) -> bool {
        let start = self.lines[self.line_of(hint.start)].0;
        contains_any(head(&self.low[start..], AROUND), ASSURING)
    }

    /// 只有某种语言的提示词后面才当连接词用的词：波兰语 "Twój kod to 482913"、芬兰语 "Koodisi on 482913"。
    fn own_copula(&self, hint: &Hint) -> Option<&'static str> {
        let word = &self.low[hint.start..hint.end];
        if word.starts_with("kod") && !word.starts_with("kode") {
            Some("to")
        } else if word.contains("koodi") {
            Some("on")
        } else {
            None
        }
    }

    /// 提示词和数字直接连着：中间什么都没有，或者只有"is""为"这类词和标点。
    fn direct(&self, hint: &Hint, between: &str) -> bool {
        let core = between.trim_matches(|c: char| c.is_whitespace() || JOINERS.contains(c));
        core.is_empty() || COPULAS.contains(&core) || self.own_copula(hint) == Some(core)
    }

    /// 中间隔着别的话，但数字是被"is""："引出来的："Your code for Example is 482913"。
    fn introduced(&self, hint: &Hint, between: &str) -> bool {
        let lead = between.trim_end_matches(|c: char| c.is_whitespace() || OPENERS.contains(c));
        let cut = if let Some(cut) = lead.strip_suffix([':', '=', '—', '–']).or_else(|| lead.strip_suffix(" -")) {
            cut
        } else if let Some(word) =
            INTRODUCERS.iter().copied().chain(self.own_copula(hint)).find(|word| ends_with_word(lead, &[word]))
        {
            &lead[..lead.len() - word.len()]
        } else {
            return false;
        };
        // "…and your ticket number is 48213"：引出来的是另一样东西
        !ends_with_word(cut.trim_end(), NUMBERS)
    }

    /// 写法一：提示词后面紧跟着的数字，或者同一句里被"is""："引出来的数字。
    fn after(&self, hint: &Hint) -> Option<&Candidate> {
        let line_end = self.lines[self.line_of(hint.end)].1;
        let first = self.found.partition_point(|found| found.start < hint.end);
        for found in &self.found[first..] {
            if found.end > line_end {
                break;
            }
            let between = &self.low[hint.end..found.start];
            if too_long(between, REACH)
                || finished(&self.raw[hint.end..found.start])
                || GONE.iter().any(|word| has_word(between, word))
            {
                break;
            }
            // "Your code, 482913, expires soon"：只隔一个逗号的是同位语
            if between.trim() == "," || self.direct(hint, between) || self.introduced(hint, between) {
                return Some(found);
            }
        }
        None
    }

    /// 写法二：数字在句首，后面是"is your …""是你的…"加提示词、括号里的提示词，或者紧贴着的中文提示词。
    fn before(&self, hint: &Hint) -> Option<&Candidate> {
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
            // "482913（示例验证码）"：数字后面的括号里说明它是什么
            let noted = between.trim_start().starts_with(['(', '[', '【'])
                && self.low[hint.end..].trim_start().starts_with([')', ']', '】']);
            // "482913短信登录验证码，5分钟内有效"：不用空格分词的文字里，数字后面直接写着它是什么，后面接着说别的。
            // 四五位的不算，那多半是名字（"1688验证码"）
            let glued = found.code.len() >= 6
                && between.chars().count() <= 6
                && between.chars().all(|c| c.is_alphanumeric() && !spaced(c))
                && self.low[hint.start..].starts_with(|c: char| !spaced(c))
                && self.low[hint.end..].starts_with([',', '。', '、', ';']);
            if noted || glued || OWNED.iter().any(|phrase| middle.starts_with(phrase)) {
                return Some(found);
            }
        }
        None
    }

    /// 写法三：提示词那句话说完了，下面紧接着的一行是一个数字。
    fn below(&self, hint: &Hint) -> Option<&Candidate> {
        let line = self.line_of(hint.end);
        let line_end = self.lines[line].1;
        let rest = self.low[hint.end..line_end].trim_end();
        // 这一行里提示词后面还有数字，或者还有一大段话：说的不是下面那个
        let next = self.found.partition_point(|found| found.start < hint.end);
        if self.found.get(next).is_some_and(|found| found.start < line_end)
            || too_long(rest, AROUND)
            || GONE.iter().any(|word| has_word(rest, word))
        {
            return None;
        }
        // 这句话很短，或者以冒号结尾，或者写明了"如下""below"
        let said = rest.trim_end_matches(['.', '。', '!']);
        let short = !too_long(said, TAIL) && !broken(said);
        let down = contains_any(rest, DOWN) || contains_any(self.lead_in(hint), DOWN);
        if !(short || rest.ends_with(':') || down) {
            return None;
        }
        // 只看紧接着的那个非空行，中间最多隔两个空行
        let (start, end) =
            self.lines.iter().skip(line + 1).take(3).copied().find(|(from, to)| !self.raw[*from..*to].trim().is_empty())?;
        let found = self.found.get(next).filter(|found| found.end <= end)?;
        let (lead, trail) = (&self.raw[start..found.start], &self.raw[found.end..end]);
        // 数字后面可以接着说别的，但要先有标点："482913（10 分钟内有效）""482913. Enter it…"
        let aside = trail.strip_prefix(' ').unwrap_or(trail).starts_with(|c: char| !c.is_alphanumeric() && !c.is_whitespace());
        (plain(lead) && (plain(trail) || (aside && !found.year))).then_some(found)
    }

    /// 写法四：提示词只在主题里。正文里独占一行的数字只有一个时取它；主题说得明确、正文里
    /// 一个提示词都没有时，被"："引出来的数字或者全文唯一的六位数字也算。
    fn standout(&self, lead: Lead) -> Option<String> {
        // 正文自己说了验证码发到别处去了（"已发送至您的手机"），下面的数字不是它
        let away = |hint: &Hint| {
            let rest = head(&self.low[hint.end..self.lines[self.line_of(hint.end)].1], AROUND);
            GONE.iter().any(|word| has_word(rest, word))
        };
        if lead == Lead::None || self.hints.iter().any(away) {
            return None;
        }
        let codes = |keep: &dyn Fn(&Candidate) -> bool| {
            let mut kept = self.found.iter().filter(|found| keep(found)).map(|found| found.code.as_str()).peekable();
            kept.peek().is_some().then(|| only(kept))
        };
        if let Some(alone) = codes(&|found| self.alone(found)) {
            return alone;
        }
        if lead != Lead::Firm || !self.hints.is_empty() {
            return None;
        }
        let number = |found: &Candidate| found.digits && !found.year;
        // "Use 482913 or 771204"：同一行里还有别的数字时说不准是哪个
        let rivalled = |found: &Candidate| {
            let line = self.line_of(found.start);
            self.found.iter().any(|other| number(other) && other.code != found.code && self.line_of(other.start) == line)
        };
        if let Some(shown) = codes(&|found| number(found) && self.shown(found) && !rivalled(found)) {
            return shown;
        }
        codes(&number).flatten().filter(|code| code.len() == 6)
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
                && !mood.elsewhere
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
        let lead = lead.trim_end_matches(|c: char| c.is_whitespace() || "*_\"'“‘[(【「<".contains(c));
        lead.is_empty()
            || lead.ends_with(['.', '!', '?', ';', ':', ',', '。', '、', ']', ')', '】', '」', '>'])
            || ends_with_word(lead, USE_VERBS)
    }

    /// 数字是摆出来给人看的：在句首，或者前面是"is""："。
    fn shown(&self, found: &Candidate) -> bool {
        let line_start = self.lines[self.line_of(found.start)].0;
        let lead = self.low[line_start..found.start].trim_end_matches(|c: char| c.is_whitespace() || OPENERS.contains(c));
        self.opens(found) || ends_with_word(lead, INTRODUCERS)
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

/// 这句话说完了：句末标点、分号、换行。逗号不算；句点后面接着小写字母或数字的是缩写（"Ref. 20391"）。
/// 要用没转小写的原文来看。
fn finished(piece: &str) -> bool {
    piece.char_indices().any(|(at, c)| {
        let rest = &piece[at + c.len_utf8()..];
        match c {
            '\n' | ';' | '!' | '?' | '。' => true,
            '.' if rest.is_empty() || rest.starts_with(char::is_whitespace) => {
                !rest.trim_start().starts_with(|next: char| next.is_lowercase() || next.is_ascii_digit())
            }
            _ => false,
        }
    })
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

/// 只有空白和装饰。
fn plain(piece: &str) -> bool {
    piece.len() <= 64 && piece.chars().all(|c| c.is_whitespace() || DECOR.contains(c))
}

/// 带数字的大写字母组合，像一个验证码："X7K9P2"。掩码（XXXX4821）、带单位的数量（100MB、1080P）
/// 和一个词后面跟着两三位数的折扣码（TREAT10、HELLO15）不算。
fn mixed_shape(token: &[u8]) -> bool {
    let digits = token.iter().filter(|b| b.is_ascii_digit()).count();
    let upper = token.iter().filter(|b| b.is_ascii_uppercase()).count();
    if !(4..=8).contains(&token.len()) || digits == 0 || upper == 0 || digits + upper != token.len() {
        return false;
    }
    let masked = token.iter().filter(|b| b.is_ascii_uppercase()).all(|b| *b == b'X');
    let number = token.iter().take_while(|b| b.is_ascii_digit()).count();
    let quantity = number > 0 && token.len() - number <= 3 && token[number..].iter().all(u8::is_ascii_uppercase);
    let word = token.iter().take_while(|b| b.is_ascii_uppercase()).count();
    let coupon = word >= 4 && token.len() - word <= 3 && token[word..].iter().all(u8::is_ascii_digit);
    !masked && !quantity && !coupon
}

/// 八位数字其实是一个日期：20261231。
fn dated(code: &str) -> bool {
    code.len() == 8
        && matches!(code[..4].parse::<u32>(), Ok(1900..=2099))
        && matches!(code[4..6].parse::<u32>(), Ok(1..=12))
        && matches!(code[6..].parse::<u32>(), Ok(1..=31))
}
