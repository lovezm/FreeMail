//! 邮件收发与缓存。收取范围在启动时冻结，协议成功遍历后才清理对应类别的旧缓存。
use super::*;
use crate::auth::microsoft::Resource;
use crate::model::{Channel, SmtpEndpoint};
use crate::receive::{
    FetchedMail, FolderView, MailContent, MailPage, MailScope, ReceiveFolders, ReceiveSettings,
};

#[derive(Clone, Copy)]
enum RemoteRemoval {
    Trash,
    Permanent,
}

enum ReceiveRoute {
    Imap(ImapEndpoint, ImapAuth, Option<Resource>),
    Graph,
}

impl ReceiveRoute {
    /// UIDVALIDITY 的命名空间只在当前服务器、登录用户、邮箱内成立。
    fn source(&self, account: &Account) -> String {
        let identity = match self {
            Self::Imap(ep, auth, _) => {
                let login = match auth {
                    ImapAuth::Password { user, .. } | ImapAuth::XOAuth2 { user, .. } => user,
                };
                serde_json::json!([
                    "imap",
                    ep.host.to_ascii_lowercase(),
                    ep.port,
                    ep.security,
                    login
                ])
            }
            Self::Graph => serde_json::json!(["graph", account.email]),
        };
        identity.to_string()
    }
}

impl Core {
    pub fn receive_settings(&self) -> Result<ReceiveSettings> {
        self.store.receive_settings()
    }
    pub fn save_receive_settings(&self, settings: ReceiveSettings) -> Result<ReceiveSettings> {
        self.store.save_receive_settings(settings)
    }
    pub fn mail_list(
        &self,
        scope: &MailScope,
        folder: FolderView,
        offset: usize,
        limit: usize,
    ) -> Result<MailPage> {
        self.store.mail_list(scope, folder, offset, limit)
    }
    pub fn mail_body(&self, id: i64) -> Result<String> {
        self.store.mail_body(id)
    }
    pub fn mail_content(&self, id: i64) -> Result<MailContent> {
        self.store.mail_content(id)
    }
    pub fn mail_unread_counts(&self) -> Result<HashMap<i64, u32>> {
        self.store.mail_unread_counts()
    }
    pub fn receive_targets(&self, scope: &MailScope) -> Result<Vec<Account>> {
        let mut accounts = self.list_accounts()?;
        match scope {
            MailScope::All => {}
            MailScope::Group { group_id } => {
                if let Some(id) = group_id
                    && !self.list_groups()?.iter().any(|g| g.id == *id)
                {
                    return Err(Error::NotFound);
                }
                accounts.retain(|a| a.group_id == *group_id);
            }
            MailScope::Accounts { ids } => {
                let ids: HashSet<_> = ids.iter().copied().collect();
                accounts.retain(|a| ids.contains(&a.id));
                if accounts.len() != ids.len() {
                    return Err(Error::Invalid("部分选中账号已被移除，请重新选择".into()));
                }
            }
        }
        if accounts.is_empty() {
            return Err(Error::Invalid("当前范围没有可收取的邮箱账号".into()));
        }
        Ok(accounts)
    }

    async fn ms_channel(&self, account: &Account) -> Result<Channel> {
        if let Some(channel) = account.channel {
            return Ok(channel);
        }
        let outcome = self.probe_account(account.id).await?;
        if !outcome.is_ok() {
            return Err(Error::Protocol(
                outcome
                    .error
                    .unwrap_or_else(|| "尚未找到可用的微软邮箱通道".into()),
            ));
        }
        outcome
            .channel
            .ok_or_else(|| Error::Protocol("尚未找到可用的微软邮箱通道".into()))
    }

    fn password_login(&self, a: &Account) -> Result<(MailServer, ImapAuth)> {
        let server = self.store.get_server(
            a.server_id
                .ok_or_else(|| Error::Invalid("请先为账号选择邮局".into()))?,
        )?;
        let password = self
            .store
            .get_secret(a.id, SecretKind::Password)?
            .ok_or_else(|| Error::Auth("请先填写邮箱密码或授权码".into()))?;
        Ok((
            server,
            ImapAuth::Password {
                user: a.imap_user().to_string(),
                password,
            },
        ))
    }

    // 同一账号的远端移动与全量对账必须串行，其他账号的收取仍可并发。
    async fn lock_mailbox(&self, id: i64) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self.mailbox_locks.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(lock) = locks.get(&id).and_then(Weak::upgrade) {
                lock
            } else {
                locks.retain(|_, v| v.strong_count() != 0);
                let lock = Arc::new(tokio::sync::Mutex::new(()));
                locks.insert(id, Arc::downgrade(&lock));
                lock
            }
        };
        lock.lock_owned().await
    }

    async fn receive_route(&self, account: &Account) -> Result<ReceiveRoute> {
        Ok(match account.provider {
            Provider::Imap => {
                let (server, auth) = self.password_login(account)?;
                ReceiveRoute::Imap(server_endpoint(&server), auth, None)
            }
            Provider::Microsoft => match self.ms_channel(account).await? {
                Channel::Graph => ReceiveRoute::Graph,
                Channel::Imap => ReceiveRoute::Imap(
                    probe::microsoft_imap_endpoint(),
                    ImapAuth::XOAuth2 {
                        user: account.email.clone(),
                        access_token: self
                            .tokens
                            .access_token(account.id, Resource::Outlook)
                            .await?,
                    },
                    Some(Resource::Outlook),
                ),
            },
        })
    }

    pub async fn receive_account(
        &self,
        target: &Account,
        folders: ReceiveFolders,
        proxy: Option<&str>,
        mut progress: impl FnMut(usize) + Send,
    ) -> Result<()> {
        let _guard = self.lock_mailbox(target.id).await;
        crate::netroute::with_proxy(proxy, async {
            let account = self.get_account(target.id)?;
            if account.email != target.email || account.created_at != target.created_at {
                return Err(Error::NotFound);
            }
            let mut nonce = [0u8; 16];
            getrandom::fill(&mut nonce)
                .map_err(|_| Error::Protocol("生成本次同步标识失败".into()))?;
            let round = format!("{:032x}", u128::from_be_bytes(nonce));
            let route = self.receive_route(&account).await?;
            let source = route.source(&account);
            let mut save = |messages: &[FetchedMail]| {
                self.store
                    .save_mail_page(&account, &round, &source, messages)?;
                progress(messages.len());
                Ok(())
            };
            let (resource, result) = match route {
                ReceiveRoute::Imap(ep, auth, resource) => (
                    resource,
                    crate::imap::receive::fetch(&ep, &auth, folders, &mut save).await,
                ),
                ReceiveRoute::Graph => (
                    Some(Resource::Graph),
                    crate::graph::fetch_refreshing(
                        self.http.as_ref(),
                        || async {
                            Ok(self
                                .tokens
                                .access_token(account.id, Resource::Graph)
                                .await?)
                        },
                        folders,
                        &mut save,
                    )
                    .await,
                ),
            };
            if let Some(resource) = resource
                && matches!(&result, Err(Error::Auth(_)))
            {
                self.tokens.invalidate(account.id, resource);
            }
            result?;
            self.store.finish_mail_round(&account, &round, folders)
        })
        .await
    }

    // 不读取凭据，不建立网络连接。与同一账号正在进行的收信或远端删除串行。
    pub async fn delete_mail_local(&self, id: i64) -> Result<()> {
        let loc = self.store.mail_locator(id)?;
        let _guard = self.lock_mailbox(loc.account_id).await;
        self.store.delete_mail_local(id)
    }

    pub async fn purge_mail(&self, id: i64) -> Result<()> {
        self.remove_remote_mail(id, RemoteRemoval::Permanent).await
    }

    pub async fn trash_mail(&self, id: i64) -> Result<()> {
        self.remove_remote_mail(id, RemoteRemoval::Trash).await
    }

    async fn remove_remote_mail(&self, id: i64, mode: RemoteRemoval) -> Result<()> {
        let loc = self.store.mail_locator(id)?;
        let Some(source) = &loc.source_key else {
            return Err(Error::Invalid(
                "这封邮件来自旧版缓存，请重新收取后再操作服务器上的邮件".into(),
            ));
        };
        let _guard = self.lock_mailbox(loc.account_id).await;
        if self.store.mail_locator(id)? != loc {
            return Err(Error::Invalid("邮件位置已变化，请重新收取后再操作".into()));
        }
        let account = self.get_account(loc.account_id)?;
        let settings = self.receive_settings()?;
        crate::netroute::with_proxy(settings.proxy_url.as_deref(), async {
            let route = self.receive_route(&account).await?;
            if route.source(&account) != *source {
                return Err(Error::Invalid(
                    "收信服务器、登录名或通道已变化，请重新收取后再操作".into(),
                ));
            }
            let (resource, result) = match route {
                ReceiveRoute::Imap(ep, auth, resource) => (
                    resource,
                    match mode {
                        RemoteRemoval::Permanent => crate::imap::receive::permanent_delete(&ep, &auth, &loc.folder, loc.kind, &loc.remote_id).await,
                        RemoteRemoval::Trash => crate::imap::receive::trash(&ep, &auth, &loc.folder, loc.kind, &loc.remote_id).await,
                    },
                ),
                ReceiveRoute::Graph => {
                    let token = self
                        .tokens
                        .access_token(account.id, Resource::GraphWrite)
                        .await?;
                    (
                        Some(Resource::GraphWrite),
                        match mode {
                            RemoteRemoval::Permanent => crate::graph::permanent_delete(self.http.as_ref(), &token, loc.kind, &loc.remote_id).await,
                            RemoteRemoval::Trash => crate::graph::trash(self.http.as_ref(), &token, loc.kind, &loc.remote_id).await,
                        },
                    )
                }
            };
            if let Some(resource) = resource
                && matches!(&result, Err(Error::Auth(_)))
            {
                self.tokens.invalidate(account.id, resource);
            }
            result?;
            self.store.forget_removed(id, &loc)
        })
        .await
    }

    pub async fn send_mail(
        &self,
        id: i64,
        expected_from: &str,
        to: &str,
        subject: &str,
        body: &str,
    ) -> Result<()> {
        let account = self.get_account(id)?;
        if !account.email.eq_ignore_ascii_case(expected_from) {
            return Err(Error::Invalid(
                "发件账号已变化，请重新选择并核对发件地址".into(),
            ));
        }
        let to = to.trim();
        let draft = crate::smtp::submission::draft(&account.email, to, subject, body)?;
        let settings = self.receive_settings()?;
        crate::netroute::with_proxy(settings.proxy_url.as_deref(), async {
            match account.provider {
                Provider::Imap => {
                    let (server, auth) = self.password_login(&account)?;
                    let endpoint = server.smtp.ok_or_else(|| {
                        Error::Invalid(
                            "该邮局尚未配置 SMTP 发信服务器，请先在邮局管理中填写".into(),
                        )
                    })?;
                    crate::smtp::submission::submit(
                        &endpoint,
                        server.accept_invalid_certs,
                        &auth,
                        &draft,
                    )
                    .await
                }
                Provider::Microsoft => {
                    let channel = self.ms_channel(&account).await?;
                    let resource = match channel {
                        Channel::Imap => Resource::SmtpSend,
                        Channel::Graph => Resource::GraphSend,
                    };
                    let token =
                        self.tokens
                            .access_token(id, resource)
                            .await
                            .map_err(|e| match e.kind {
                                microsoft::TokenFailureKind::Scope => Error::Auth(format!(
                                    "此账号缺少 {} 发信权限，请重新授权",
                                    resource.label()
                                )),
                                _ => Error::from(e),
                            })?;
                    let result = match channel {
                        Channel::Graph => {
                            crate::graph::send(
                                self.http.as_ref(),
                                &token,
                                &account.email,
                                to,
                                subject,
                                body,
                            )
                            .await
                        }
                        Channel::Imap => {
                            crate::smtp::submission::submit(
                                &SmtpEndpoint {
                                    host: "smtp-mail.outlook.com".into(),
                                    port: 587,
                                    security: ImapSecurity::StartTls,
                                },
                                false,
                                &ImapAuth::XOAuth2 {
                                    user: account.email.clone(),
                                    access_token: token,
                                },
                                &draft,
                            )
                            .await
                        }
                    };
                    if matches!(&result, Err(Error::Auth(_))) {
                        self.tokens.invalidate(id, resource);
                    }
                    result
                }
            }
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::fake::{FakeHttp, json};
    use crate::probe::tests::FakeTester;
    use crate::store::tests::memory_store;

    #[test]
    fn 分组与多选在启动时固定且空选择不扩大范围() -> Result<()> {
        let store = Arc::new(memory_store());
        let core = Core::with_parts(
            store.clone(),
            Arc::new(FakeHttp::new(|_| unreachable!())),
            Arc::new(FakeTester::default()),
        );
        let g = core.create_group("测试组")?;
        let mut ids = Vec::new();
        for (i, group) in [Some(g.id), Some(g.id), None].into_iter().enumerate() {
            ids.push(store.insert_account(
                &NewAccount::microsoft(format!("{i}@example.test"), None).in_group(group),
                &[],
            )?);
        }
        let members = core.receive_targets(&MailScope::Group {
            group_id: Some(g.id),
        })?;
        store.set_accounts_group(&[ids[0]], None)?;
        assert_eq!(members.len(), 2);
        assert_eq!(
            core.receive_targets(&MailScope::Group { group_id: None })?
                .len(),
            2
        );
        assert_eq!(core.receive_targets(&MailScope::All)?.len(), 3);
        assert_eq!(
            core.receive_targets(&MailScope::Accounts {
                ids: vec![ids[2], ids[1], ids[1]]
            })?
            .len(),
            2
        );
        assert!(
            core.receive_targets(&MailScope::Accounts { ids: vec![] })
                .is_err()
        );
        assert!(
            core.receive_targets(&MailScope::Accounts {
                ids: vec![ids[2], -44]
            })
            .is_err()
        );
        assert!(
            core.receive_targets(&MailScope::Group {
                group_id: Some(-44)
            })
            .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    async fn 移动仅在远端确认后清理指定账号与文件夹的邮件() -> Result<()> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let store = Arc::new(memory_store());
        let mut ms = NewAccount::microsoft("fixture@example.invalid", None);
        ms.channel = Some(Channel::Graph);
        let id = store.insert_account(&ms, &[(SecretKind::RefreshToken, "fixture")])?;
        let moves = Arc::new(AtomicUsize::new(0));
        let called = moves.clone();
        let http = Arc::new(FakeHttp::new(move |c| {
            if !c.form.is_empty() {
                return json(
                    200,
                    r#"{"access_token":"ok","expires_in":3600,"scope":"Mail.ReadWrite"}"#,
                );
            }
            if c.url.ends_with("/move") {
                assert!(c.url.ends_with("/inbox/messages/inbox-id/move"));
                return if called.fetch_add(1, Ordering::Relaxed) == 0 {
                    json(403, "")
                } else {
                    json(201, r#"{"id":"inbox-id"}"#)
                };
            }
            let uid = if c.url.contains("/inbox/") {
                "inbox-id"
            } else {
                "junk-id"
            };
            json(200, &serde_json::json!({"value":[{"id":uid,"subject":"fixture","receivedDateTime":"2025-01-01T00:00:00Z",
                "isRead":false,"body":{"contentType":"html","content":"<b>原文</b>"}}]}).to_string())
        }));
        let core = Core::with_parts(store.clone(), http, Arc::new(FakeTester::default()));
        core.receive_account(
            &core.get_account(id)?,
            ReceiveFolders::Incoming,
            None,
            |_| {},
        )
        .await?;
        let inbox_id = core
            .mail_list(&MailScope::All, FolderView::Inbox, 0, 10)?
            .items[0]
            .id;
        assert!(matches!(
            core.trash_mail(inbox_id).await,
            Err(Error::Auth(_))
        ));
        assert_eq!(
            core.mail_content(inbox_id)?.html.as_deref(),
            Some("<b>原文</b>")
        );
        assert_eq!(core.mail_unread_counts()?[&id], 2);
        core.trash_mail(inbox_id).await?;
        assert!(matches!(core.mail_content(inbox_id), Err(Error::NotFound)));
        assert_eq!(core.mail_unread_counts()?[&id], 1);
        assert_eq!(
            core.mail_list(&MailScope::All, FolderView::Junk, 0, 10)?
                .total,
            1
        );
        assert!(matches!(
            core.trash_mail(inbox_id).await,
            Err(Error::NotFound)
        ));
        assert_eq!(moves.load(Ordering::Relaxed), 2);
        Ok(())
    }

    #[tokio::test]
    async fn 本地删除不鉴权不联系服务器_永久删除仅在远端确认后移除() -> Result<()> {
        use crate::receive::FolderKind;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let store = Arc::new(memory_store());
        let mut ms = NewAccount::microsoft("owner@example.invalid", None);
        ms.channel = Some(Channel::Graph);
        let aid = store.insert_account(&ms, &[(SecretKind::RefreshToken, "fixture")])?;
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let http = Arc::new(FakeHttp::new(move |c| {
            if !c.form.is_empty() {
                return json(200, r#"{"access_token":"ok","expires_in":3600,"scope":"Mail.ReadWrite"}"#);
            }
            assert!(c.url.ends_with("/inbox/messages/purge/permanentDelete"), "不应触及其他邮件");
            assert_eq!(c.bearer.as_deref(), Some("ok"));
            assert!(c.json.is_none());
            json(match counter.fetch_add(1, Ordering::SeqCst) { 0 => 403, 1 => 503, _ => 204 }, "")
        }));
        let core = Core::with_parts(store.clone(), http.clone(), Arc::new(FakeTester::default()));
        let a = core.get_account(aid)?;
        let mail = |uid: &str| FetchedMail {
            folder: "收件箱".into(), kind: FolderKind::Inbox, remote_id: uid.into(),
            subject: uid.into(), sender: String::new(), received_at: 1, seen: false,
            body: uid.into(), html: None, complete: true, inline_images: vec![],
        };
        let source = ReceiveRoute::Graph.source(&a);
        store.save_mail_page(&a, "r1", &source, &[mail("local"), mail("purge"), mail("keep")])?;
        let items = core.mail_list(&MailScope::All, FolderView::All, 0, 10)?.items;
        let id = |sub: &str| items.iter().find(|r| r.subject == sub).unwrap().id;
        core.delete_mail_local(id("local")).await?;
        assert!(http.calls().is_empty());
        assert!(matches!(core.mail_content(id("local")), Err(Error::NotFound)));
        assert_eq!(core.mail_unread_counts()?[&aid], 2);
        store.save_mail_page(&a, "r2", &source, &[mail("local"), mail("purge"), mail("keep")])?;
        assert_eq!(core.mail_list(&MailScope::All, FolderView::All, 0, 10)?.total, 2);
        for _ in 0..2 {
            assert!(core.purge_mail(id("purge")).await.is_err());
            assert_eq!(core.mail_content(id("purge"))?.text, "purge");
            assert_eq!(core.mail_unread_counts()?[&aid], 2);
        }
        core.purge_mail(id("purge")).await?;
        assert!(matches!(core.mail_content(id("purge")), Err(Error::NotFound)));
        assert_eq!(core.mail_unread_counts()?[&aid], 1);
        assert_eq!(core.mail_content(id("keep"))?.text, "keep");
        assert!(core.purge_mail(id("purge")).await.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        Ok(())
    }

    #[tokio::test]
    async fn 同一邮箱串行不阻塞其他邮箱且来源变化禁止远端移动() -> Result<()> {
        let store = Arc::new(memory_store());
        let core = Core::with_parts(
            store.clone(),
            Arc::new(FakeHttp::new(|_| panic!("来源变化时不应向 Graph 发出请求"))),
            Arc::new(FakeTester::default()),
        );
        let mut ms = NewAccount::microsoft("fixture@example.invalid", None);
        ms.channel = Some(Channel::Graph);
        let id = store.insert_account(&ms, &[])?;
        let guard = core.lock_mailbox(id).await;
        assert!(
            tokio::time::timeout(Duration::from_millis(2), core.lock_mailbox(id))
                .await
                .is_err()
        );
        let other = tokio::time::timeout(Duration::from_secs(1), core.lock_mailbox(id + 1))
            .await
            .unwrap();
        drop((guard, other));
        store.save_mail_page(
            &core.get_account(id)?,
            "old",
            "different-endpoint",
            &[FetchedMail {
                folder: "folder".into(),
                kind: crate::receive::FolderKind::Inbox,
                remote_id: "id".into(),
                subject: String::new(),
                sender: String::new(),
                received_at: 1,
                seen: true,
                body: "test".into(),
                html: None,
                complete: true, inline_images: vec![],
            }],
        )?;
        let row_id = core
            .mail_list(&MailScope::All, FolderView::All, 0, 1)?
            .items[0]
            .id;
        assert!(matches!(
            core.trash_mail(row_id).await,
            Err(Error::Invalid(_))
        ));
        assert_eq!(core.mail_body(row_id)?, "test");
        Ok(())
    }

    #[tokio::test]
    async fn 微软收取和发送各自使用对应权限并轮换令牌() -> Result<()> {
        let store = Arc::new(memory_store());
        let mut ms = NewAccount::microsoft("me@hotmail.com", None);
        ms.channel = Some(Channel::Graph);
        ms.state = AccountState::Ok;
        let id = store.insert_account(&ms, &[(SecretKind::RefreshToken, "initial")])?;
        let tester = Arc::new(FakeTester::default());
        let http = Arc::new(FakeHttp::new(|c| {
            if let Some(scope) = c.form.get("scope") {
                let send = scope.contains("Mail.Send");
                let expected = if send { "rotated-read" } else { "initial" };
                assert_eq!(c.form["refresh_token"], expected);
                let (token, rotated, scope) = if send {
                    ("send", "rotated-send", "Mail.Send")
                } else {
                    ("read", "rotated-read", "Mail.ReadWrite")
                };
                return json(200,&serde_json::json!({"access_token":token,"refresh_token":rotated,"expires_in":3600,"scope":scope}).to_string());
            }
            if c.url.ends_with("/sendMail") {
                assert_eq!(c.bearer.as_deref(), Some("send"));
                assert_eq!(
                    c.json.as_ref().unwrap()["message"]["toRecipients"][0]["emailAddress"]["address"],
                    "to@example.test"
                );
                return json(202, "");
            }
            assert_eq!(c.bearer.as_deref(), Some("read"));
            assert!(c.url.contains("/mailFolders/"));
            json(
                200,
                r#"{"value":[{"id":"m","subject":"test","receivedDateTime":"2025-01-01T00:00:00Z","isRead":false,"body":{"contentType":"text","content":"local fixture"}}]}"#,
            )
        }));
        let core = Core::with_parts(store.clone(), http.clone(), tester.clone());
        let a = core.get_account(id)?;
        let mut count = 0;
        core.receive_account(&a, ReceiveFolders::Incoming, None, |n| count += n)
            .await?;
        assert_eq!(count, 2);
        assert_eq!(
            core.mail_list(&MailScope::All, FolderView::Sent, 0, 20)?
                .total,
            0
        );
        assert!(
            core.send_mail(
                id,
                "different@example.test",
                "to@example.test",
                "hello",
                "test message"
            )
            .await
            .is_err()
        );
        core.send_mail(
            id,
            "me@hotmail.com",
            "to@example.test",
            "hello",
            "test message",
        )
        .await?;
        assert_eq!(
            core.mail_list(&MailScope::All, FolderView::Sent, 0, 20)?
                .total,
            0
        );
        core.receive_account(&a, ReceiveFolders::Sent, None, |_| {})
            .await?;
        let sent = core.mail_list(&MailScope::All, FolderView::Sent, 0, 20)?;
        assert_eq!(sent.total, 1);
        assert_eq!(core.mail_body(sent.items[0].id)?, "local fixture");
        assert_eq!(
            core.mail_list(&MailScope::All, FolderView::All, 0, 20)?
                .total,
            2
        );
        assert_eq!(
            store.get_secret(id, SecretKind::RefreshToken)?.as_deref(),
            Some("rotated-send")
        );
        assert!(tester.imap_calls.lock().unwrap().is_empty());
        assert_eq!(
            http.calls().iter().filter(|c| !c.form.is_empty()).count(),
            2
        );
        Ok(())
    }
}
