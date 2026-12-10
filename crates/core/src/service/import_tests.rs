//! 批量导入在服务层的行为：逐行预检、只导入勾选的行、更新已有账号的凭据、备注。

use super::*;
use crate::auth::microsoft::Resource;
use crate::http::fake::{FakeHttp, json};
use crate::model::Channel;
use crate::probe::tests::FakeTester;
use crate::store::tests::{memory_store, server_input};

const CID: &str = "9e5f94bc-e8a4-4e73-b8be-63364c29d753";
const NEW_CID: &str = "11111111-2222-3333-4444-555555555555";
const AUTO: ImportOptions = ImportOptions { server_id: None, group_id: None };

fn setup() -> (Core, Arc<Store>, Arc<FakeHttp>) {
    let store = Arc::new(memory_store());
    // 令牌端点一律成功，不轮换刷新令牌
    let http = Arc::new(FakeHttp::new(|_| json(200, r#"{"access_token":"AT","expires_in":3600}"#)));
    let core = Core::with_parts(store.clone(), http.clone(), Arc::new(FakeTester::default()));
    (core, store, http)
}

fn row(preview: &ImportPreview, line_no: usize) -> &PreviewRow {
    preview.rows.iter().find(|row| row.line_no == line_no).expect("预检里应有这一行")
}

fn statuses(preview: &ImportPreview) -> Vec<(usize, RowStatus)> {
    preview.rows.iter().map(|row| (row.line_no, row.status)).collect()
}

fn pick(line_no: usize, email: &str) -> ImportPick {
    ImportPick { line_no, email: email.into() }
}

fn update_all() -> ImportChoice {
    ImportChoice { picks: None, update_existing: true }
}

/// 公司邮局：负责 corp.example 这个域名。
fn corp(store: &Store) -> MailServer {
    store.save_server(&server_input("公司邮局", "mail.corp.example", &["corp.example"])).unwrap()
}

fn password_of(store: &Store, id: i64) -> Option<String> {
    store.get_secret(id, SecretKind::Password).unwrap()
}

fn token_of(store: &Store, id: i64) -> Option<String> {
    store.get_secret(id, SecretKind::RefreshToken).unwrap()
}

/// 造出"本机观察到过刷新"的记录；`rotated` 时同时记下轮换。
fn mark_refreshed(store: &Store, id: i64, rotated: bool) {
    let rotated = if rotated { "1" } else { "NULL" };
    store
        .execute_for_test(&format!(
            "UPDATE secrets SET last_refreshed_at = 1, last_rotated_at = {rotated} \
             WHERE account_id = {id} AND kind = 'refresh_token'"
        ))
        .unwrap();
}

#[tokio::test]
async fn 预检逐行给出邮箱类型目标邮局和状态() {
    let (core, store, _) = setup();
    let corp = corp(&store);
    let old = store
        .insert_account(&NewAccount::microsoft("old@example.net", Some(CID.into())), &[(SecretKind::RefreshToken, "T-OLD")])
        .unwrap();
    let text = [
        "u1@corp.example----pw-1".to_string(),
        "u2@sina.com----pw-2".to_string(),
        format!("ms@example.org----pw----{CID}----TOKEN----备用"),
        "u4@nowhere.example----pw-4".to_string(),
        "这一行不对".to_string(),
        "U1@corp.example,pw-6".to_string(),
        format!("old@example.net--------{CID}----T-OLD"),
    ]
    .join("\n");
    let preview = core.import_preview(&text, &AUTO).unwrap();

    use RowStatus::*;
    assert_eq!(
        statuses(&preview),
        vec![(1, New), (2, New), (3, New), (4, Unmatched), (5, Invalid), (6, Duplicate), (7, Same)]
    );
    let first = row(&preview, 1);
    assert_eq!((first.kind, first.delimiter), (Some(RowKind::Password), Some(import::Delimiter::Dashes)));
    assert_eq!((first.server_id, first.server_name.as_deref()), (Some(corp.id), Some("公司邮局")));
    // 内置预设还没保存成邮局：只有名称（主机名）
    assert_eq!((row(&preview, 2).server_id, row(&preview, 2).server_name.as_deref()), (None, Some("imap.sina.com")));
    let ms = row(&preview, 3);
    assert_eq!((ms.kind, ms.server_name.as_deref(), ms.note.as_deref()), (Some(RowKind::Microsoft), None, Some("备用")));
    assert!(row(&preview, 4).reason.as_deref().unwrap().contains("nowhere.example"));
    assert!(row(&preview, 5).reason.is_some() && row(&preview, 5).email.is_none());
    let duplicate = row(&preview, 6);
    assert_eq!((duplicate.first_line, duplicate.delimiter), (Some(1), Some(import::Delimiter::Comma)));
    assert_eq!(row(&preview, 7).account_id, Some(old));

    assert_eq!((preview.total, preview.valid, preview.microsoft), (7, 3, 1));
    assert_eq!((preview.existing, preview.duplicates, preview.updatable), (1, 1, 0));
    assert_eq!(preview.unmatched, vec![DomainCount { domain: "nowhere.example".into(), count: 1 }]);
    assert_eq!(preview.sample, vec!["ms@example.org", "u1@corp.example", "u2@sina.com"]);
    // 预检不写库
    assert_eq!(store.list_accounts().unwrap().len(), 1);
}

#[tokio::test]
async fn 已存在的账号区分凭据相同有变化类型不同和令牌已轮换() {
    let (core, store, _) = setup();
    let server = corp(&store);
    let imap = |email: &str, password: &str| {
        store
            .insert_account(&NewAccount::password(email, server.id, AccountState::Ok), &[(SecretKind::Password, password)])
            .unwrap()
    };
    let ms = |email: &str, client: Option<&str>, token: &str, password: Option<&str>| {
        let mut secrets = vec![(SecretKind::RefreshToken, token)];
        secrets.extend(password.map(|p| (SecretKind::Password, p)));
        store.insert_account(&NewAccount::microsoft(email, client.map(str::to_string)), &secrets).unwrap()
    };
    let same = imap("same@corp.example", "pw-same");
    let changed = imap("changed@corp.example", "pw-old");
    let ms_same = ms("ms-same@example.org", Some(CID), "T-1", Some("p-1"));
    let ms_client = ms("ms-client@example.org", None, "T-2", None);
    let rotated = ms("ms-rotated@example.org", Some(CID), "T-NEW", None);
    mark_refreshed(&store, rotated, true);
    let refreshed = ms("ms-refreshed@example.org", Some(CID), "T-4", None);
    mark_refreshed(&store, refreshed, false);
    let conflict = ms("conflict@corp.example", None, "T-5", None);
    let builtin = ms("ms-builtin@example.org", None, "T-6", Some("p-6"));

    let text = [
        "same@corp.example----pw-same".to_string(),
        "changed@corp.example----pw-new".to_string(),
        // 文件里没写密码：保留库里的，不算变化
        format!("ms-same@example.org--------{CID}----T-1"),
        format!("ms-client@example.org--------{NEW_CID}----T-2"),
        format!("ms-rotated@example.org--------{CID}----T-OLD"),
        format!("ms-refreshed@example.org--------{CID}----T-OTHER"),
        "conflict@corp.example----pw".to_string(),
        // 库里存的是空（内置应用），文件里写的是内置应用的标识：相同
        format!("ms-builtin@example.org----p-6----{}----T-6", BUILTIN_CLIENT_ID.to_uppercase()),
    ]
    .join("\n");
    let preview = core.import_preview(&text, &AUTO).unwrap();
    use RowStatus::*;
    assert_eq!(
        statuses(&preview),
        vec![(1, Same), (2, Changed), (3, Same), (4, Changed), (5, Rotated), (6, Changed), (7, Conflict), (8, Same)]
    );
    let ids: Vec<_> = preview.rows.iter().map(|row| row.account_id).collect();
    assert_eq!(
        ids,
        [same, changed, ms_same, ms_client, rotated, refreshed, conflict, builtin].map(Some).to_vec()
    );
    assert_eq!((preview.valid, preview.existing, preview.updatable), (0, 8, 4));
    assert!(row(&preview, 5).reason.as_deref().unwrap().contains("旧令牌"));
    assert!(row(&preview, 7).reason.as_deref().unwrap().contains("不能覆盖"));
}

#[tokio::test]
async fn 只导入勾选的行() {
    let (core, store, _) = setup();
    let server = corp(&store);
    let existing = store
        .insert_account(&NewAccount::password("old@corp.example", server.id, AccountState::Ok), &[(SecretKind::Password, "pw")])
        .unwrap();
    let text = "a@corp.example----pw-a\nb@corp.example----pw-b\nc@corp.example----pw-c\nold@corp.example----pw-new";
    let choice = ImportChoice {
        picks: Some(vec![pick(1, "a@corp.example"), pick(3, "C@Corp.Example")]),
        update_existing: false,
    };
    let result = core.import_apply(text, &AUTO, &choice).unwrap();
    assert_eq!(result.added.len(), 2);
    assert_eq!((result.unselected, result.skipped_existing, result.skipped_same), (1, 1, 0));
    assert!(result.updated.is_empty());
    assert!(store.find_account_by_email("b@corp.example").unwrap().is_none());
    assert!(store.find_account_by_email("c@corp.example").unwrap().is_some());
    assert_eq!(password_of(&store, existing).as_deref(), Some("pw"));

    // 打开更新、只勾新行：已有账号算作没勾选，不更新
    let text = "d@corp.example----pw-d\nold@corp.example----pw-new";
    let choice = ImportChoice { picks: Some(vec![pick(1, "d@corp.example")]), update_existing: true };
    let result = core.import_apply(text, &AUTO, &choice).unwrap();
    assert_eq!((result.added.len(), result.updated.len(), result.unselected), (1, 0, 1));
    assert_eq!(password_of(&store, existing).as_deref(), Some("pw"));
}

#[tokio::test]
async fn 勾选的行和文本对不上时整批拒绝() {
    let (core, store, _) = setup();
    corp(&store);
    let text = "a@corp.example----pw-a\nb@corp.example----pw-b\n坏掉的一行\nu@nowhere.example----pw\nA@corp.example----pw";
    let cases = [
        (vec![pick(1, "a@corp.example"), pick(9, "x@corp.example")], "预检"),
        (vec![pick(1, "a@corp.example"), pick(2, "c@corp.example")], "预检时不一致（第 2 行）"),
        (vec![pick(1, "a@corp.example"), pick(3, "")], "第 3 行现在不能导入"),
        (vec![pick(4, "u@nowhere.example")], "重新预检"),
        (vec![pick(5, "A@corp.example")], "重复"),
    ];
    for (picks, expected) in cases {
        let choice = ImportChoice { picks: Some(picks), update_existing: false };
        let error = core.import_apply(text, &AUTO, &choice).unwrap_err();
        assert!(matches!(&error, Error::Invalid(m) if m.contains(expected)), "期望提到“{expected}”，实际：{error}");
        assert!(!error.to_string().contains("pw"), "报错不应带出密码：{error}");
    }
    assert!(store.list_accounts().unwrap().is_empty(), "任何一条对不上都不写库");
}

#[tokio::test]
async fn 更新已存在账号的密码和令牌并标为未检测() {
    let (core, store, http) = setup();
    let server = corp(&store);
    let group = core.create_group("老号").unwrap();
    let imap = store
        .insert_account(
            &NewAccount::password("pw@corp.example", server.id, AccountState::Ok)
                .in_group(Some(group.id))
                .with_note(Some("原备注".into())),
            &[(SecretKind::Password, "pw-old")],
        )
        .unwrap();
    let ms = store
        .insert_account(
            &NewAccount::microsoft("ms@example.org", Some(CID.into()))
                .in_group(Some(group.id))
                .with_note(Some("微软备注".into())),
            &[(SecretKind::RefreshToken, "T-OLD"), (SecretKind::Password, "keep-me")],
        )
        .unwrap();
    store.set_probe_result(imap, Some(Channel::Imap), AccountState::Ok, None).unwrap();
    store.set_probe_result(ms, Some(Channel::Imap), AccountState::Error, Some("旧的错误")).unwrap();
    // 先换一次访问令牌：本机有了刷新记录和令牌端点，访问令牌也缓存下来了
    core.tokens.access_token(ms, Resource::Outlook).await.unwrap();
    assert!(store.refresh_history(ms).unwrap().0.is_some());
    assert!(store.get_account(ms).unwrap().oauth_token_endpoint.is_some());
    assert_eq!(http.calls().len(), 1);

    let text = format!("pw@corp.example----pw-new----新备注\nms@example.org--------{NEW_CID}----T-NEW");
    let preview = core.import_preview(&text, &AUTO).unwrap();
    assert_eq!(statuses(&preview), vec![(1, RowStatus::Changed), (2, RowStatus::Changed)]);
    assert_eq!(preview.updatable, 2);

    let result = core.import_apply(&text, &AUTO, &update_all()).unwrap();
    assert_eq!(result.updated, vec![imap, ms]);
    assert!(result.added.is_empty());

    let account = store.get_account(imap).unwrap();
    assert_eq!(password_of(&store, imap).as_deref(), Some("pw-new"));
    // 分组、邮局、备注不变；状态回到未检测
    assert_eq!((account.group_id, account.server_id, account.note.as_deref()), (Some(group.id), Some(server.id), Some("原备注")));
    assert_eq!((account.state, account.last_error), (AccountState::New, None));

    let account = store.get_account(ms).unwrap();
    assert_eq!(token_of(&store, ms).as_deref(), Some("T-NEW"));
    assert_eq!(account.oauth_client_id.as_deref(), Some(NEW_CID));
    // 文件里没写密码：保留原来的
    assert_eq!(password_of(&store, ms).as_deref(), Some("keep-me"));
    assert_eq!((account.group_id, account.note.as_deref()), (Some(group.id), Some("微软备注")));
    assert_eq!((account.state, account.last_error), (AccountState::New, None));
    // 换了应用：旧端点不再可信；换了令牌：刷新记录清空
    assert_eq!(account.oauth_token_endpoint, None);
    assert_eq!(store.refresh_history(ms).unwrap(), (None, None));

    // 缓存的访问令牌已丢弃：下次要用新令牌重新换
    core.tokens.access_token(ms, Resource::Outlook).await.unwrap();
    let calls = http.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].form.get("refresh_token").map(String::as_str), Some("T-NEW"));
    assert_eq!(calls[1].form.get("client_id").map(String::as_str), Some(NEW_CID));
}

#[tokio::test]
async fn 微软账号只改了存档密码时不重置状态也不重新测试() {
    let (core, store, http) = setup();
    let ms = store
        .insert_account(
            &NewAccount::microsoft("ms@example.org", Some(CID.into())),
            &[(SecretKind::RefreshToken, "T"), (SecretKind::Password, "p-old")],
        )
        .unwrap();
    core.tokens.access_token(ms, Resource::Outlook).await.unwrap();
    store.set_probe_result(ms, Some(Channel::Graph), AccountState::Error, Some("旧的错误")).unwrap();
    let history = store.refresh_history(ms).unwrap();

    let text = format!("ms@example.org----p-new----{CID}----T");
    let preview = core.import_preview(&text, &AUTO).unwrap();
    assert_eq!(statuses(&preview), vec![(1, RowStatus::Changed)]);
    assert!(row(&preview, 1).reason.as_deref().unwrap().contains("存档"));

    let result = core.import_apply(&text, &AUTO, &update_all()).unwrap();
    assert!(result.updated.is_empty(), "只换了存档密码，不交给探测");
    assert_eq!(result.archived, vec![ms]);
    assert_eq!(password_of(&store, ms).as_deref(), Some("p-new"));
    assert_eq!(token_of(&store, ms).as_deref(), Some("T"));
    // 状态、上次的错误、通道和刷新记录都不动
    let account = store.get_account(ms).unwrap();
    assert_eq!((account.state, account.last_error.as_deref()), (AccountState::Error, Some("旧的错误")));
    assert_eq!(account.channel, Some(Channel::Graph));
    assert_eq!(store.refresh_history(ms).unwrap(), history);
    // 缓存的访问令牌还能用，不用再联网换
    core.tokens.access_token(ms, Resource::Outlook).await.unwrap();
    assert_eq!(http.calls().len(), 1);

    // 令牌或 client_id 有变化时照旧重置状态
    let text = format!("ms@example.org----p-new----{NEW_CID}----T");
    let preview = core.import_preview(&text, &AUTO).unwrap();
    assert_eq!(row(&preview, 1).reason.as_deref(), Some("库里已有这个账号，和文件里不同的有：client_id"));
    let result = core.import_apply(&text, &AUTO, &update_all()).unwrap();
    assert_eq!((result.updated.clone(), result.archived.len()), (vec![ms], 0));
    assert_eq!(store.get_account(ms).unwrap().state, AccountState::New);
}

#[tokio::test]
async fn 域名归属微软收信服务器的行单独标出不影响其他行() {
    let (core, store, _) = setup();
    corp(&store);
    let ms_host = store
        .save_server(&server_input("自建微软", crate::auth::microsoft::IMAP_HOST, &["ms-corp.example"]))
        .unwrap();
    let text = "a@corp.example----pw-a\nb@ms-corp.example----pw-b\nc@ms-corp.example----pw-c";
    let preview = core.import_preview(text, &AUTO).unwrap();
    use RowStatus::*;
    assert_eq!(statuses(&preview), vec![(1, New), (2, Unmatched), (3, Unmatched)]);
    let reason = row(&preview, 2).reason.as_deref().unwrap();
    assert!(reason.contains("ms-corp.example") && reason.contains("自建微软") && reason.contains("微软收信服务器"), "{reason}");
    assert_eq!(preview.unmatched, vec![DomainCount { domain: "ms-corp.example".into(), count: 2 }]);

    // 勾了这一行就整批拒绝；默认勾选只导入能导入的
    let choice = ImportChoice { picks: Some(vec![pick(2, "b@ms-corp.example")]), update_existing: false };
    assert!(core.import_apply(text, &AUTO, &choice).is_err());
    let result = core.import_insert(text, &AUTO).unwrap();
    assert_eq!((result.added.len(), result.unmatched), (1, 2));
    assert!(store.find_account_by_email("b@ms-corp.example").unwrap().is_none());

    // 手动指定这个邮局：所有二段式的行都用它，仍然整批报错
    let manual = ImportOptions { server_id: Some(ms_host.id), group_id: None };
    let error = core.import_preview("d@corp.example----pw", &manual).unwrap_err();
    assert!(matches!(&error, Error::Invalid(m) if m.contains("微软授权")), "{error}");
}

#[tokio::test]
async fn 不更新时已存在的行一律跳过() {
    let (core, store, _) = setup();
    let server = corp(&store);
    let changed = store
        .insert_account(&NewAccount::password("changed@corp.example", server.id, AccountState::Ok), &[(SecretKind::Password, "old")])
        .unwrap();
    store
        .insert_account(&NewAccount::password("same@corp.example", server.id, AccountState::Ok), &[(SecretKind::Password, "same")])
        .unwrap();
    let rotated = store
        .insert_account(&NewAccount::microsoft("rotated@example.org", Some(CID.into())), &[(SecretKind::RefreshToken, "T-NEW")])
        .unwrap();
    mark_refreshed(&store, rotated, true);
    let text = format!(
        "changed@corp.example----new\nsame@corp.example----same\nrotated@example.org--------{CID}----T-OLD\nfresh@corp.example----pw"
    );
    let result = core.import_insert(&text, &AUTO).unwrap();
    assert_eq!((result.added.len(), result.updated.len()), (1, 0));
    assert_eq!((result.skipped_existing, result.skipped_same, result.unselected), (3, 1, 0));
    assert_eq!(password_of(&store, changed).as_deref(), Some("old"));
    assert_eq!(token_of(&store, rotated).as_deref(), Some("T-NEW"));

    // 打开更新但不勾选：轮换过令牌的默认不更新，算作没勾选；刚导入的那行现在凭据相同
    let result = core.import_apply(&text, &AUTO, &update_all()).unwrap();
    assert_eq!(result.updated, vec![changed]);
    assert_eq!((result.skipped_existing, result.skipped_same, result.unselected), (2, 2, 1));
    assert_eq!(token_of(&store, rotated).as_deref(), Some("T-NEW"));
    // 明确勾选了才用文件里的旧令牌覆盖
    let choice = ImportChoice { picks: Some(vec![pick(3, "rotated@example.org")]), update_existing: true };
    assert_eq!(core.import_apply(&text, &AUTO, &choice).unwrap().updated, vec![rotated]);
    assert_eq!(token_of(&store, rotated).as_deref(), Some("T-OLD"));
}

#[tokio::test]
async fn 凭据相同的行不写库() {
    let (core, store, _) = setup();
    let server = corp(&store);
    let imap = store
        .insert_account(&NewAccount::password("same@corp.example", server.id, AccountState::Ok), &[(SecretKind::Password, "same")])
        .unwrap();
    let ms = store
        .insert_account(&NewAccount::microsoft("ms@example.org", Some(CID.into())), &[(SecretKind::RefreshToken, "T")])
        .unwrap();
    store.set_probe_result(imap, Some(Channel::Imap), AccountState::Ok, None).unwrap();
    store.set_probe_result(ms, Some(Channel::Graph), AccountState::Ok, None).unwrap();
    mark_refreshed(&store, ms, true);
    let text = format!("same@corp.example----same\nms@example.org--------{CID}----T");
    let choice = ImportChoice {
        picks: Some(vec![pick(1, "same@corp.example"), pick(2, "ms@example.org")]),
        update_existing: true,
    };
    let result = core.import_apply(&text, &AUTO, &choice).unwrap();
    assert!(result.updated.is_empty() && result.added.is_empty());
    assert_eq!((result.skipped_existing, result.skipped_same), (2, 2));
    // 状态和刷新记录都没动，说明没有重写凭据
    assert_eq!(store.get_account(imap).unwrap().state, AccountState::Ok);
    assert_eq!(store.get_account(ms).unwrap().channel, Some(Channel::Graph));
    assert_eq!(store.refresh_history(ms).unwrap(), (Some(1), Some(1)));
}

#[tokio::test]
async fn 备注写进新账号() {
    let (core, store, _) = setup();
    corp(&store);
    let text = format!(
        "n1@corp.example----pw----工作号\n\
         n2@example.org----pw----{CID}----TOKEN----备用\n\
         n3@corp.example\tpw\t\n\
         n4@corp.example----pw----{}",
        "长".repeat(129)
    );
    let result = core.import_insert(&text, &AUTO).unwrap();
    assert_eq!((result.added.len(), result.invalid), (3, 1));
    let note = |email: &str| store.find_account_by_email(email).unwrap().unwrap().note;
    assert_eq!(note("n1@corp.example").as_deref(), Some("工作号"));
    assert_eq!(note("n2@example.org").as_deref(), Some("备用"));
    assert_eq!(note("n3@corp.example"), None);
}

#[tokio::test]
async fn 预检的任何文字都不带出密码和令牌() {
    let (core, store, _) = setup();
    let server = corp(&store);
    store
        .insert_account(&NewAccount::password("same@corp.example", server.id, AccountState::Ok), &[(SecretKind::Password, "SECRET-SAME")])
        .unwrap();
    store
        .insert_account(&NewAccount::password("changed@corp.example", server.id, AccountState::Ok), &[(SecretKind::Password, "SECRET-OLD")])
        .unwrap();
    store.insert_account(&NewAccount::microsoft("conflict@corp.example", None), &[(SecretKind::RefreshToken, "SECRET-T")]).unwrap();
    let token = "M.C5xx_BAY.0.U.-SECRETabcdef0123456789*value!";
    let texts = [
        [
            "new@corp.example----SECRET-P1".to_string(),
            format!("ms@example.org----SECRET-P2----{CID}----SECRET-T2"),
            format!("rev@example.org----SECRET-P3----SECRET-T3----{CID}"),
            "same@corp.example----SECRET-SAME".to_string(),
            "changed@corp.example----SECRET-NEW".to_string(),
            "conflict@corp.example----SECRET-P4".to_string(),
            "new@corp.example,SECRET-DUP".to_string(),
            "u@nowhere.example----SECRET-P5".to_string(),
            "SECRET-ONLY".to_string(),
            format!("SECRET-P6----x@example.org----{CID}----SECRET-T6"),
            format!("bad@example.org----SECRET-P7----{token}"),
            "x@example.org:SECRET:P8:note".to_string(),
            "y@example.org,SECRET,P9".to_string(),
            "z@example.org,SECRET-P10".to_string(),
            "\"w@example.org,SECRET-P11".to_string(),
        ]
        .join("\n"),
        "密码,邮箱\nSECRET-P1,not-an-email\nSECRET-P2,t@corp.example,SECRET-EXTRA\nSECRET-P3,t2@corp.example".to_string(),
    ];
    for text in &texts {
        let preview = core.import_preview(text, &AUTO).unwrap();
        assert!(!preview.rows.is_empty());
        let shown = format!("{preview:?}");
        assert!(!shown.contains("SECRET"), "预检里出现了密码或令牌：{shown}");
        let result = core.import_apply(text, &AUTO, &update_all()).unwrap();
        assert!(!format!("{result:?}").contains("SECRET"));
    }
}

#[tokio::test]
async fn 超过行数上限时报错() {
    let (core, store, _) = setup();
    corp(&store);
    let text = "a@corp.example----pw\n".repeat(import::MAX_LINES + 1);
    let error = core.import_preview(&text, &AUTO).unwrap_err();
    assert!(matches!(&error, Error::Invalid(m) if m.contains("20000")), "{error}");
    assert!(core.import_insert(&text, &AUTO).is_err());
    assert!(store.list_accounts().unwrap().is_empty());
    // 正好到上限可以预检
    let text = "a@corp.example----pw\n".repeat(import::MAX_LINES);
    assert_eq!(core.import_preview(&text, &AUTO).unwrap().duplicates, import::MAX_LINES - 1);
}
