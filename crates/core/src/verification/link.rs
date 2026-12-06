//! 验证链接的识别规则。
//!
//! 一句话"在请人验证"：里面有验证、确认、激活这类动作，被验证的东西（邮箱、账号、注册）就在
//! 动作旁边，而且不是在说已经做完了、遇到问题怎么办、不想要就取消。链接按下面的顺序认：
//!   1. 链接上的文字本身就是这样一句话："验证邮箱""Confirm your email"
//!   2. 文字只有动作（"验证""Confirm now"）或者是"Yes, …"：要全文有哪句话在请人验证
//!   3. "点击这里"、写成网址的链接、没有文字的图片按钮：看它所在的那句话；自己占一行时看上面那句
//!   4. 上面那句话请人验证而且说了"点下面的按钮"：下面那个按钮写的是什么都算
//!   5. 主题在请人验证，正文只说"点下面的链接"
//!   6. 地址的路径里有 verify、confirm 一段，后面带着凭据；HTML 里看不见地址，还要全文提到了验证
//!
//! 取消、退订、停用、删除、"不是我"、帮助、订单和活动的确认都不算。

use std::cell::OnceCell;

use url::Url;

use super::page::Anchor;
use super::*;

/// 验证、确认、激活这类动作的词干。拉丁、希腊、西里尔字母的词要从词首开始匹配：
/// deactivate、creative 里的不算。
const ACTIONS: &[&str] = &[
    "verif", "confirm", "activat", "validat", "验证", "驗證", "激活", "啟用", "啓用", "認証", "有効化", "인증",
    "bestätig", "bestaetig", "aktivier", "verifizier", "vérifi", "activer", "activez", "valider", "validez",
    "activar", "activa", "ativar", "ative", "conferma", "attiva", "подтверд", "активир", "підтверд", "potwierd",
    "zweryfik", "doğrula", "onayla", "xác minh", "xác nhận", "konfirmasi", "bevestig", "bekräfta", "bekræft", "bekreft",
    "vahvista", "ověř", "potvr", "megerősít", "επιβεβαί", "επαλήθ", "تأكيد", "تحقق", "אמת", "אשר", "ยืนยัน",
];

/// 这几个词也当"查看""核对"讲（配送状況を確認、계정 활동 확인）：被验证的东西要紧挨着才算。
const WEAK_ACTIONS: &[&str] = &["确认", "確認", "확인"];

/// 本身就是"完成注册"的说法，不用再找动作和对象。
const WHOLE: &[&str] = &[
    "complete your registration", "complete registration", "complete the registration", "finish your registration",
    "complete your sign-up", "complete your signup", "complete your sign up", "finish signing up", "完成注册", "完成註冊",
    "本登録", "가입을 완료", "가입 완료",
];

/// 被验证的东西：邮箱、账号、注册、登录。单说"地址"的不算，那多半是收货地址。
const OBJECTS: &[&str] = &[
    "mail", "account", "identity", "registration", "sign-up", "signup", "sign up", "subscription", "device", "login",
    "log in", "sign-in", "sign in", "it's you", "it’s you",
    "邮箱", "郵箱", "邮件", "郵件", "账号", "帐号", "賬號", "帳號", "账户", "帐户", "帳戶", "賬戶", "注册", "註冊", "订阅", "訂閱",
    "身份", "身分", "是我", "本人", "设备", "裝置", "登录", "登入",
    "メール", "アカウント", "登録", "이메일", "메일", "계정", "가입",
    "konto", "anmeldung", "registrierung", "compte", "inscription", "courriel", "correo", "cuenta", "registro", "conta",
    "cadastro", "registrazione", "почт", "пошт", "аккаунт", "учетн", "учётн", "обліков", "регистрац", "e-post",
    "eposta", "sähköposti", "hesab", "účet", "fiók", "tài khoản", "akun", "البريد", "حساب", "חשבון", "อีเมล", "บัญชี",
];

/// 动作和被验证的东西之间最多隔这么多字符；[`WEAK_ACTIONS`] 只看这么近。
const NEARBY: usize = 40;
const CLOSE: usize = 8;

/// 动作前面或后面紧挨着这些，说的是已经做完的事或者做完以后怎样："已激活""验证成功""确认后"。
const DONE_BEFORE: &[&str] = &["已", "已经", "已經", "成功"];
const DONE_AFTER: &[&str] = &["成功", "完成", "完毕", "完畢", "后", "後", "済", "しました", "されました", "完了", "되었", "완료"];
/// 拉丁、西里尔字母的词以这些结尾时是做完了的说法：verified、confirmé、confirmado、verificato、aktiviert、активирован。
const DONE_ENDINGS: &[&str] =
    &["ed", "é", "ée", "és", "ées", "ado", "ada", "ato", "ata", "iert", "tigt", "ован", "ована", "овано"];
/// "Thanks for confirming your email"：前面是这些时，-ing 说的也是做完了的事。
const DONE_LEADS: &[&str] = &["thanks for", "thank you for", "after", "upon", "since"];

/// [`WEAK_ACTIONS`] 旁边有这些时是"查看""核对"的意思：ご登録内容の確認、계정 내역 확인。
const VIEWED: &[&str] =
    &["内容", "內容", "状況", "状态", "狀態", "履歴", "明細", "明细", "詳細", "详情", "詳情", "내역", "현황", "상태"];

/// 链接文字里有这些的不是验证链接：取消、"不是我"、退订、停用和删除、查看和管理、出了问题、
/// 说明文档、订单和活动的确认、促销。拉丁字母的词要从词首开始匹配。
const LABEL_NOT: &[&str] = &[
    "cancel", "deny", "decline", "reject", "block", "not ", "wasn't", "wasn’t", "isn't", "isn’t", "didn't", "didn’t",
    "don't", "don’t", "unsubscribe", "opt out", "opt-out", "preferences", "privacy", "terms", "policy", "report", "why ",
    "how ", "what ", "learn more", "read more", "faq", "help", "trouble", "problem", "order", "payment", "purchase",
    "delivery", "shipping", "billing", "attendance", "rsvp", "appointment", "booking", "reservation", "discount", "offer",
    "coupon", "view ", "download", "track", "manage", "settings", "activity", "history", "delet", "remov", "clos",
    "disabl", "deactivat", "deaktiv", "lösch", "kündig", "désactiv", "supprim", "résili", "desactiv", "elimin", "desativ",
    "exclu", "disattiv", "деактив", "удал", "закры",
    "取消", "拒绝", "拒絕", "不是我", "不是你", "不是您", "非本人", "不是本人", "退订", "退訂", "订单", "訂單", "收货", "收貨", "付款",
    "支付", "参加", "參加", "出席", "预约", "預約", "折", "优惠", "優惠", "隐私", "隱私", "条款", "條款", "帮助", "幫助", "举报",
    "舉報", "为什么", "為什麼", "如何", "怎么", "怎麼", "删除", "刪除", "注销", "註銷", "停用", "关闭", "關閉",
    "注文", "予約", "配信停止", "解除", "キャンセル", "出欠", "内容", "状況", "履歴", "変更", "アクティビティ", "削除", "退会",
    "취소", "수신거부", "주문", "활동", "내역", "현황", "변경", "삭제", "탈퇴", "해지",
    "abmeld", "abbestell", "stornier", "désabonn", "desabonn", "annuler", "cancelar", "anular", "darse de baja", "annulla",
    "disdici", "отмен", "отпис",
];

/// 一句话里有这些，说的是"不想要就点这里取消""遇到问题怎么办""货发出去了"，而不是"请验证"。
const CONTEXT_NOT: &[&str] = &[
    "cancel", "unsubscribe", "opt out", "opt-out", "deny", "decline", "did not", "didn't", "didn’t", "not you", "wasn't",
    "wasn’t", "report", "trouble", "problem", "for help", "need help", "get help", "help center", "help centre",
    "questions", "contact us", "contact support", "doesn't work", "doesn’t work", "does not work", "can't", "can’t",
    "cannot", "unable", "shipped", "shipment", "delivery",
    "取消", "退订", "退訂", "拒绝", "拒絕", "举报", "舉報", "不是你", "不是您", "非本人", "不是本人", "如非", "无法", "無法",
    "遇到问题", "遇到問題", "如有疑问", "如有疑問", "联系客服", "聯繫客服", "发货", "發貨", "配信停止", "キャンセル", "配送",
    "発送", "취소", "수신거부", "배송", "abmeld", "abbestell", "stornier", "désabonn", "annuler", "cancelar",
    "darse de baja", "annulla", "отмен", "отпис",
];

/// 网址的路径和参数值里有这些词（整段）的不要。
const PATH_NOT: &[&str] = &["unsubscribe", "unsub", "optout", "cancel", "deny", "decline", "reject", "abmelden", "abbestellen"];

/// 网址路径里完整的一段是这些时，它多半是验证链接（比较前先去掉连字符和下划线）。
const PATH_VERIFY: &[&str] = &[
    "verify", "verification", "confirm", "confirmation", "activate", "activation", "validate", "verifyemail",
    "confirmemail", "emailverification", "emailconfirmation", "emailverify", "emailconfirm", "confirmaccount",
    "activateaccount", "verifyaccount", "accountactivation", "accountverification", "confirmsignup", "confirmregistration",
];
/// 路径里还有这些段时，确认的是别的事：重置密码、订单、登录。
const PATH_OTHER: &[&str] = &[
    "reset", "password", "resetpassword", "passwordreset", "order", "orders", "checkout", "login", "signin", "logon",
    "magiclink", "magic",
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
    "подтвердить", "активировать", "potwierdź", "doğrula", "onayla", "bevestigen", "bevestig", "bekräfta", "bekræft",
    "bekreft", "vahvista",
];

/// 一句话提到了链接或按钮。
const POINTING: &[&str] = &[
    "link", "url", "button", "链接", "連結", "鏈接", "网址", "網址", "按钮", "按鈕", "リンク", "ボタン", "링크", "버튼", "lien",
    "bouton", "enlace", "botón", "botão", "pulsante", "schaltfläche", "ссылк", "кнопк", "bağlantı", "liên kết", "tautan",
];
/// "下面的按钮""以下链接"：说的是紧跟在这句话后面的那个。
const BELOW: &[&str] = &[
    "below", "following", "下面", "下方", "以下", "下列", "下記", "아래", "ci-dessous", "unten", "folgend", "a continuación",
    "siguiente", "abaixo", "seguinte", "qui sotto", "ниже",
];

const MAX_LINK_LEN: usize = 2048;
/// 主题只看开头这么多字符。
const SUBJECT_LIMIT: usize = 1000;
/// 找"哪句话在请人验证"时最多看这么多句：这句话都写在前面。
const MAX_SENTENCES: usize = 500;
/// 链接所在的那句话最多往两边各看这么多字符。
const SENTENCE: usize = 200;
/// 纯文本里网址前面的话最多往前看这么多字符。
const LEAD: usize = 400;
/// 纯文本里的长网址被折行时，上一行至少有这么长。
const WRAPPED: usize = 70;

/// 找出验证、确认、激活用的链接；没有返回 `None`。只认 http 和 https。把握一样时取先出现的。
pub(super) fn link_in(subject: &str, page: Option<&Page>, text: &str) -> Option<String> {
    let title = head(subject, SUBJECT_LIMIT).to_lowercase();
    let (title_asks, title_acts) = (any_asks(&title), acts(&title));
    let mut best: Option<(u8, Url)> = None;
    let mut offer = |score: u8, url: Url| {
        if best.as_ref().is_none_or(|(top, _)| score > *top) {
            best = Some((score, url));
        }
    };
    if let Some(page) = page {
        // 全文有没有哪句话在请人验证：只写"验证""Confirm"的按钮靠它
        let low = OnceCell::new();
        let low = || low.get_or_init(|| page.text.to_lowercase()).as_str();
        let (talk, mention) = (OnceCell::new(), OnceCell::new());
        let said = Said {
            title_asks,
            talking: &|| *talk.get_or_init(|| title_asks || any_asks(low())),
            mentioned: &|| *mention.get_or_init(|| title_acts || acts(low())),
        };
        for anchor in &page.anchors {
            if let Some(url) = anchor_url(&anchor.href).filter(|url| !dodgy(url))
                && let Some(score) = judge(page, anchor, &url, &said)
            {
                offer(score, url);
            }
        }
    }
    plain_links(title_asks, text, &mut offer);
    best.map(|(_, url)| url.into())
}

/// 用空格分词、词首不带前缀的文字：拉丁、希腊、西里尔字母。希伯来文和阿拉伯文的词前面会粘着冠词和介词。
fn lettered(c: char) -> bool {
    spaced(c) && (c as u32) < 0x0590
}

/// `low[at..]` 处的动作是在请人去做：不是别的词的一部分，不是已经做完的事，也不是一封"确认函"。
/// 返回它所在的整个词。
fn live<'a>(low: &'a str, at: usize, stem: &str) -> Option<&'a str> {
    let rest = &low[at..];
    if !stem.starts_with(lettered) {
        let done = DONE_BEFORE.iter().any(|mark| low[..at].ends_with(mark))
            || DONE_AFTER.iter().any(|mark| rest[stem.len()..].starts_with(mark));
        return (!done).then_some(&rest[..stem.len()]);
    }
    if low[..at].ends_with(lettered) {
        return None;
    }
    let end = rest.find(|c: char| !lettered(c)).unwrap_or(rest.len()).max(stem.len());
    let word = &rest[..end];
    let done = DONE_ENDINGS.iter().any(|ending| word.ends_with(ending))
        || matches!(word, "confirmation" | "confirmations")
        || (word.ends_with("ing") && ends_with_word(low[..at].trim_end(), DONE_LEADS));
    (!done).then_some(word)
}

/// 名词形式的动作："verification""Bestätigung"。标题里常见，按钮上少见。
fn noun(word: &str) -> bool {
    ["tion", "tions", "ción", "ção", "zione", "ung"].iter().any(|ending| word.ends_with(ending))
}

/// 这段话里有请人去做的动作，被验证的东西就在它旁边。`label` 是链接上的文字时，
/// 名词形式的动作只在很短的文字里才算："Email verification" 算，一个带着这几个字的标题不算。
fn requests(low: &str, label: bool) -> bool {
    let titled = label && low.split_whitespace().count() > 3;
    let near = |from: usize, to: usize, reach: usize| {
        contains_any(tail(&low[..from], reach), OBJECTS) || contains_any(head(&low[to..], reach), OBJECTS)
    };
    let strong = |stem: &&str| {
        low.match_indices(*stem).any(|(at, _)| {
            live(low, at, stem).is_some_and(|word| !(titled && noun(word)) && near(at, at + word.len(), NEARBY))
        })
    };
    let viewed = |from: usize, to: usize| contains_any(tail(&low[..from], CLOSE), VIEWED) || contains_any(head(&low[to..], CLOSE), VIEWED);
    let weak = |stem: &&str| {
        low.match_indices(*stem).any(|(at, _)| {
            let end = at + stem.len();
            live(low, at, stem).is_some() && near(at, end, CLOSE) && !viewed(at, end)
        })
    };
    ACTIONS.iter().any(strong) || WEAK_ACTIONS.iter().any(weak)
}

/// 这段话里有请人去做的动作，不管有没有说验证什么。网址和邮箱地址里的字不算：
/// `https://example.com/login/verify` 不能给自己作证。
fn acts(low: &str) -> bool {
    let skip = addresses(low);
    let live = |stem: &str, at: usize| !inside(&skip, at, at + stem.len()) && live(low, at, stem).is_some();
    ACTIONS.iter().chain(WEAK_ACTIONS).any(|stem| low.match_indices(stem).any(|(at, _)| live(stem, at)))
}

/// 这句话在请人验证邮箱或账号。
fn asks(low: &str) -> bool {
    (contains_any(low, WHOLE) || requests(low, false)) && !contains_any(low, CONTEXT_NOT)
}

fn any_asks(low: &str) -> bool {
    low.split(['\n', '.', '!', '?', '。', '！', '？']).filter(|sentence| !sentence.trim().is_empty()).take(MAX_SENTENCES).any(asks)
}

/// 链接文字属于取消、退订、停用、说明、订单这一类。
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
    acts(label) && rest.split(|c: char| !c.is_alphanumeric()).all(|word| word.is_empty() || BARE_WORDS.contains(&word))
}

/// 链接文字是对邮件里那句问话的肯定回答："Yes, subscribe me to this list."
fn affirms(label: &str) -> bool {
    ["yes", "是的", "はい"].iter().any(|word| label.strip_prefix(word).is_some_and(|rest| !rest.starts_with(spaced)))
}

fn generic(label: &str) -> bool {
    let core = label.trim_end_matches(|c: char| c.is_whitespace() || ".!。>»→:".contains(c));
    core.is_empty() || ["http://", "https://", "www."].iter().any(|scheme| core.starts_with(scheme)) || GENERIC.contains(&core)
}

/// 整封信说了些什么。后两项用到时才算。
struct Said<'a> {
    /// 主题在请人验证
    title_asks: bool,
    /// 主题或正文里有哪句话在请人验证
    talking: &'a dyn Fn() -> bool,
    /// 主题或正文里提到了验证、确认、激活
    mentioned: &'a dyn Fn() -> bool,
}

/// 一个链接像不像验证链接，有多大把握。
fn judge(page: &Page, anchor: &Anchor, url: &Url, said: &Said) -> Option<u8> {
    let label = anchor.label.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase().replace("in order to", "to");
    if refuses(&label) {
        return None;
    }
    if contains_any(&label, WHOLE) || requests(&label, true) {
        return Some(100);
    }
    if bare_action(&label) || affirms(&label) {
        return (said.talking)().then_some(90);
    }
    let by_path = || (verify_path(url) && (said.mentioned)()).then_some(50);
    let Some((start, end)) = anchor.at else { return by_path() };
    // 没有文字的是图片按钮：它后面的内容和它无关，只看前面
    let image = label.is_empty();
    let vague = image || generic(&label);
    let (before, after) = sentence(&page.text, start, end);
    let around = if image { before.to_lowercase() } else { format!("{before} {after}").to_lowercase() };
    if vague && asks(&around) {
        return Some(70);
    }
    // 这句话里只有它自己（按钮、单独一行的"点击这里"）：看它上面的话
    let bare = |piece: &str| piece.chars().all(|c| c.is_whitespace() || c.is_ascii_punctuation());
    let alone = bare(before) && (image || bare(after));
    let context = if alone { above(&page.text, start - before.len()) } else { around };
    // 别的文字说明了它的去向；除非它自己写着验证（"Подтвердить адрес"），或者上面那句话明说了"点下面的按钮"
    if alone && any_asks(&context) && (vague || acts(&label) || contains_any(&context, BELOW)) {
        return Some(65);
    }
    if vague && said.title_asks && points(&context) {
        return Some(60);
    }
    by_path()
}

/// `position` 前面的话，小写：同一行里前面还有话时是紧挨着的那一句（"Not your account? 点击这里"），
/// 否则是上面离它最近的那一行里的最后两句。
fn above(text: &str, position: usize) -> String {
    let before = &text[..position];
    let same_line = before.rsplit('\n').next().unwrap_or_default().trim_end();
    if !same_line.is_empty() {
        return last_sentences(tail(same_line, 300), 1).to_lowercase();
    }
    let line = before.trim_end().rsplit('\n').next().unwrap_or_default();
    last_sentences(tail(line, 300), 2).to_lowercase()
}

/// 这几句话只是指着一个链接（"点下面的链接"），没说别的去向。
fn points(context: &str) -> bool {
    contains_any(context, POINTING) && !contains_any(context, CONTEXT_NOT) && !refuses(context)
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

/// HTML 里的链接地址。省略了协议的（`//example.com/…`）按 https 算。
fn anchor_url(href: &str) -> Option<Url> {
    let href = href.trim();
    if href.starts_with("//") { web_url(&format!("https:{href}")) } else { web_url(href) }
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

/// 这是取消、退订用的地址：路径里、参数的值里有这类词，或者有个参数就叫这个名字。
/// 名字里只是带着这些词的参数（`cancel_url=`、`list_unsubscribe=0`）不算。
fn dodgy(url: &Url) -> bool {
    let unwanted = |piece: &str| {
        let low = piece.to_ascii_lowercase();
        low.contains("opt-out")
            || low.contains("opt_out")
            || low.split(|c: char| !c.is_ascii_alphanumeric()).any(|part| PATH_NOT.contains(&part))
    };
    unwanted(url.path())
        || url.query_pairs().any(|(name, value)| PATH_NOT.contains(&name.to_ascii_lowercase().as_str()) || unwanted(&value))
}

/// 路径里有完整的一段是 verify、confirm-email 这类，后面带着凭据（再有一段，或者有参数），而且没有
/// reset、order 这类段。域名和参数里碰巧有这些词的不算，`/pricing/verify` 这样的说明页也不算。
fn verify_path(url: &Url) -> bool {
    let keys: Vec<String> = url
        .path_segments()
        .into_iter()
        .flatten()
        .filter(|segment| !segment.is_empty())
        .map(|segment| segment.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase())
        .collect();
    let is = |key: &String, words: &[&str]| words.contains(&key.as_str());
    let carried = |index: usize| index + 1 < keys.len() || url.query().is_some_and(|query| !query.is_empty());
    keys.iter().enumerate().any(|(index, key)| is(key, PATH_VERIFY) && carried(index)) && !keys.iter().any(|key| is(key, PATH_OTHER))
}

/// 纯文本正文里的网址：没有"链接文字"，看它前面的那句话；独占一行时看上面那一段。
fn plain_links(title_asks: bool, text: &str, offer: &mut impl FnMut(u8, Url)) {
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
            let context = if let Some(cited) = cited(lead, &lines[..index]) {
                cited.to_lowercase()
            } else if lead.is_empty() {
                paragraph_above(&lines[..index])
            } else {
                last_sentences(tail(lead, LEAD), 1).to_lowercase()
            };
            if any_asks(&context) {
                offer(60, url);
            } else if title_asks && points(&context) {
                offer(55, url);
            } else if verify_path(&url) {
                // 网址就写在正文里，路径自己说明了去向
                offer(50, url);
            }
        }
    }
}

/// 网址前面只有一个编号（"[1] https://…"）：正文里引用这个编号的那一行。
fn cited<'a>(lead: &str, earlier: &[&'a str]) -> Option<&'a str> {
    let number = lead.strip_prefix('[')?.strip_suffix(']')?;
    if number.is_empty() || number.len() > 3 || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    earlier.iter().rev().find(|line| line.contains(lead) && !line.trim_start().starts_with(lead)).map(|line| head(line, 400))
}

/// 上面那一段的最后两句话，小写。按七十多列折行的邮件里，一句话会分在几行上。
fn paragraph_above(earlier: &[&str]) -> String {
    let blank = |line: &&&str| line.trim().is_empty();
    let lines: Vec<&str> = earlier.iter().rev().skip_while(blank).take_while(|line| !blank(line)).take(6).copied().collect();
    // 中间隔了太多空行的不是说它的
    if earlier.iter().rev().take_while(blank).count() > 3 {
        return String::new();
    }
    let joined = lines.iter().rev().map(|line| line.trim()).collect::<Vec<_>>().join(" ");
    last_sentences(tail(&joined, LEAD), 2).to_lowercase()
}
