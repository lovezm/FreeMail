//! 代理清单的管理，以及"这个邮箱联网走哪个代理"。

use std::io;
use std::time::{Duration, Instant};

use super::Core;
use crate::proxy::{MAX_IMPORT_BYTES, ProxyEntry, ProxyImportReport, ProxyRoute, ProxyScheme, ProxyTestReport, parse_lines};
use crate::{Error, Result, netroute};

/// 测试代理时经它去连的地方：微软邮箱的收信端口。只建立连接，不发任何数据。
const TEST_TARGET: (&str, u16) = ("outlook.office365.com", 993);
const TEST_TIMEOUT: Duration = Duration::from_secs(12);

impl Core {
    /// 这个邮箱联网要用的代理地址，带凭据；`None` 是直连。
    ///
    /// 先看邮箱自己的设置，跟随的话看所在分组，再跟随就看收发设置里的全局选项。
    /// 该走代理却没有可用的代理时报错，不会悄悄改成直连。
    pub fn proxy_for(&self, account_id: i64) -> Result<Option<String>> {
        let settings = self.receive_settings()?;
        self.store.resolve_proxy(account_id, settings.default_route())
    }

    /// 还没保存的邮箱做连接测试时走哪个代理：按它将要进的分组和全局设置来。
    pub fn proxy_for_new(&self, group_id: Option<i64>) -> Result<Option<String>> {
        let settings = self.receive_settings()?;
        self.store.resolve_new_proxy(group_id, settings.default_route())
    }

    /// 这个邮箱现在是不是经代理联网。
    pub fn account_uses_proxy(&self, account_id: i64) -> Result<bool> {
        let settings = self.receive_settings()?;
        self.store.account_uses_proxy(account_id, settings.default_route())
    }

    /// 这封邮件所属的邮箱现在是不是经代理联网。加载邮件里的远程图片是直连的，
    /// 走代理的邮箱不该因此把本机地址露给图片服务器。
    pub fn mail_uses_proxy(&self, mail_id: i64) -> Result<bool> {
        self.account_uses_proxy(self.store.mail_locator(mail_id)?.account_id)
    }

    pub fn proxy_list(&self) -> Result<Vec<ProxyEntry>> {
        self.store.list_proxies(self.receive_settings()?.proxy_pool)
    }

    /// 批量添加，一行一个。认得的加进去，看不懂的行在结果里报行号。
    pub fn proxy_import(&self, text: &str, default: ProxyScheme, in_pool: bool) -> Result<ProxyImportReport> {
        if text.len() > MAX_IMPORT_BYTES {
            return Err(Error::Invalid("一次粘贴的内容太多了，请分几次添加".into()));
        }
        let parsed = parse_lines(text, default);
        if parsed.urls.is_empty() && parsed.invalid_lines.is_empty() {
            return Err(Error::Invalid("请先粘贴代理地址，一行一个".into()));
        }
        let (added, existing) = self.store.add_proxies(&parsed.urls, in_pool)?;
        Ok(ProxyImportReport {
            added,
            duplicates: existing + parsed.repeated,
            invalid_lines: parsed.invalid_lines,
        })
    }

    pub fn proxy_update(&self, id: i64, note: Option<&str>, in_pool: bool) -> Result<()> {
        self.store.update_proxy(id, note, in_pool)
    }

    /// 删除一批代理。还被邮箱或分组指定着的不能删。
    pub fn proxy_remove(&self, ids: &[i64]) -> Result<usize> {
        self.store.delete_proxies(ids)
    }

    /// 让代理池把所有邮箱重新分一遍（各邮箱下次联网时生效）。
    pub fn proxy_pool_reset(&self) -> Result<usize> {
        self.store.reset_proxy_pool()
    }

    pub fn set_accounts_proxy(&self, ids: &[i64], route: ProxyRoute) -> Result<usize> {
        self.store.set_accounts_proxy(ids, route)
    }

    pub fn set_group_proxy(&self, id: i64, route: ProxyRoute) -> Result<()> {
        self.store.set_group_proxy(id, route)
    }

    /// 经清单里的一个代理连一次微软邮箱的收信端口，看通不通、要多久。
    pub async fn proxy_test(&self, id: i64) -> Result<ProxyTestReport> {
        self.proxy_test_to(id, TEST_TARGET.0, TEST_TARGET.1).await
    }

    async fn proxy_test_to(&self, id: i64, host: &str, port: u16) -> Result<ProxyTestReport> {
        let url = self.store.proxy_url(id)?;
        let started = Instant::now();
        let attempt = netroute::with_proxy(Some(&url), async {
            Ok(netroute::connect(host, port).await.map(drop))
        });
        let error = match tokio::time::timeout(TEST_TIMEOUT, attempt).await {
            Ok(Ok(Ok(()))) => None,
            Ok(Ok(Err(error))) => Some(describe(&error)),
            Ok(Err(error)) => Some(error.to_string()),
            Err(_) => Some(format!("{} 秒内没有连上，代理没有响应或太慢", TEST_TIMEOUT.as_secs())),
        };
        Ok(ProxyTestReport {
            ok: error.is_none(),
            millis: started.elapsed().as_millis().try_into().unwrap_or(u64::MAX),
            error,
        })
    }
}

/// 把连接错误说成人话。`netroute` 自己给出的说明原样用，系统给的英文前面加一句。
fn describe(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::ConnectionRefused => "连不上代理服务器：连接被拒绝，请检查地址和端口".into(),
        io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe => {
            "代理服务器中途断开了连接".into()
        }
        io::ErrorKind::Other if !error.to_string().is_ascii() => error.to_string(),
        _ => format!("连不上代理服务器：{error}"),
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use std::sync::Arc;

    use super::*;
    use crate::http::fake::{FakeHttp, json};
    use crate::model::NewAccount;
    use crate::probe::tests::FakeTester;
    use crate::receive::ReceiveSettings;
    use crate::store::tests::memory_store;

    fn core() -> Core {
        Core::with_parts(
            Arc::new(memory_store()),
            Arc::new(FakeHttp::new(|_| json(200, "{}"))),
            Arc::new(FakeTester::default()),
        )
    }

    fn only_proxy(core: &Core) -> ProxyEntry {
        let mut list = core.proxy_list().unwrap();
        assert_eq!(list.len(), 1);
        list.remove(0)
    }

    #[test]
    fn 批量添加报出新加重复和看不懂的行() -> Result<()> {
        let core = core();
        let report = core.proxy_import(
            "10.0.0.1:1080\n这一行不是代理 secret-word\n10.0.0.2:1080:user:pw\n10.0.0.1:1080\n",
            ProxyScheme::Socks5,
            true,
        )?;
        assert_eq!(report, ProxyImportReport { added: 2, duplicates: 1, invalid_lines: vec![2] });
        assert!(!serde_json::to_string(&report).unwrap().contains("secret-word"));
        // 再粘一次：都是已经有的
        let again = core.proxy_import("socks5://10.0.0.1:1080", ProxyScheme::Http, false)?;
        assert_eq!((again.added, again.duplicates), (0, 1));
        assert_eq!(core.proxy_list()?.len(), 2);

        assert!(core.proxy_import("  \n# 只有注释\n", ProxyScheme::Socks5, true).is_err());
        assert!(core.proxy_import(&"x".repeat(MAX_IMPORT_BYTES + 1), ProxyScheme::Socks5, true).is_err());
        // 整段都看不懂：不报错，行号照样给出来
        let nothing = core.proxy_import("看不懂", ProxyScheme::Socks5, true)?;
        assert_eq!((nothing.added, nothing.invalid_lines), (0, vec![1]));
        Ok(())
    }

    #[test]
    fn 全局设置改成代理池后没单独设置的邮箱从池里分() -> Result<()> {
        let core = core();
        let id = core.store.insert_account(&NewAccount::microsoft("a@example.com", None), &[])?;
        assert_eq!(core.proxy_for(id)?, None);
        assert!(!core.account_uses_proxy(id)?);

        core.save_receive_settings(ReceiveSettings { proxy_url: Some("http://127.0.0.1:3128".into()), ..Default::default() })?;
        assert_eq!(core.proxy_for(id)?.as_deref(), Some("http://127.0.0.1:3128"));

        // 开了代理池以后固定地址不再用；池是空的时候报错而不是直连
        core.save_receive_settings(ReceiveSettings {
            proxy_url: Some("http://127.0.0.1:3128".into()),
            proxy_pool: true,
            ..Default::default()
        })?;
        assert!(core.account_uses_proxy(id)?);
        assert!(core.proxy_for(id).is_err());
        core.proxy_import("10.0.0.9:1080", ProxyScheme::Socks5, true)?;
        assert_eq!(core.proxy_for(id)?.as_deref(), Some("socks5h://10.0.0.9:1080"));
        assert_eq!(only_proxy(&core).accounts, 1);

        // 邮箱自己设成直连，盖过全局
        core.set_accounts_proxy(&[id], ProxyRoute::Direct)?;
        assert_eq!(core.proxy_for(id)?, None);
        assert_eq!(only_proxy(&core).accounts, 0);
        assert_eq!(core.proxy_pool_reset()?, 1);
        Ok(())
    }

    /// 一个一律拒绝的假 HTTP 代理，记下每次要它连的目标。
    async fn refusing_proxy() -> (u16, Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    match socket.read_u8().await {
                        Ok(byte) => head.push(byte),
                        Err(_) => break,
                    }
                }
                let first = String::from_utf8_lossy(&head).lines().next().unwrap_or_default().to_owned();
                log.lock().unwrap().push(first);
                let _ = socket.write_all(b"HTTP/1.1 407 Denied\r\n\r\n").await;
            }
        });
        (port, seen)
    }

    #[tokio::test]
    async fn 收信和探测都走各自邮箱的代理() -> Result<()> {
        use crate::model::{AccountState, SecretKind};
        use crate::probe::LiveTester;
        use crate::receive::{ReceiveFolders, ReceiveMode};
        use crate::store::tests::server_input;

        let store = Arc::new(memory_store());
        let http: Arc<dyn crate::http::HttpClient> = Arc::new(FakeHttp::new(|_| json(200, "{}")));
        let core = Core::with_parts(store.clone(), http.clone(), Arc::new(LiveTester::new(http)));
        let (first_port, first_seen) = refusing_proxy().await;
        let (second_port, second_seen) = refusing_proxy().await;
        core.proxy_import(
            &format!("http://127.0.0.1:{first_port}\nhttp://127.0.0.1:{second_port}"),
            ProxyScheme::Http,
            false,
        )?;
        let proxies = core.proxy_list()?;

        let mut ids = Vec::new();
        for (name, host) in [("一号邮局", "imap-one.invalid"), ("二号邮局", "imap-two.invalid")] {
            let server = store.save_server(&server_input(name, host, &[]))?;
            ids.push(store.insert_account(
                &NewAccount::password(format!("box@{host}"), server.id, AccountState::Ok),
                &[(SecretKind::Password, "fixture-password")],
            )?);
        }
        // 一号邮箱自己指定第一个代理；二号邮箱跟随分组，分组指定第二个
        core.set_accounts_proxy(&[ids[0]], ProxyRoute::Fixed { proxy_id: proxies[0].id })?;
        let group = core.create_group("走二号代理")?;
        core.set_accounts_group(&[ids[1]], Some(group.id))?;
        core.set_group_proxy(group.id, ProxyRoute::Fixed { proxy_id: proxies[1].id })?;

        let account = core.get_account(ids[0])?;
        let received = core.receive_account_with(&account, ReceiveFolders::Incoming, ReceiveMode::Sync, |_| {}).await;
        assert!(received.is_err(), "代理拒绝了，收取应当失败而不是改走直连");
        assert_eq!(*first_seen.lock().unwrap(), ["CONNECT imap-one.invalid:993 HTTP/1.1"]);
        assert!(second_seen.lock().unwrap().is_empty());
        // 代理坏了不是凭据失效：状态灯不变，原因记在账号上
        let after = core.get_account(ids[0])?;
        assert_eq!((after.state, after.last_error.as_deref()), (AccountState::Ok, None));
        assert!(after.last_receive_error.is_some() && after.last_receive_ok_at.is_none(), "{after:?}");

        let outcome = core.probe_account(ids[1]).await?;
        assert!(outcome.error.is_some());
        assert_eq!(*second_seen.lock().unwrap(), ["CONNECT imap-two.invalid:993 HTTP/1.1"]);
        assert_eq!(first_seen.lock().unwrap().len(), 1, "二号邮箱的探测没有经过第一个代理");

        // 往那个分组里手动添加邮箱：保存前的连接测试走分组的代理
        let server = store.find_server_by_domain("imap-one.invalid")?.or(store.list_servers()?.into_iter().next()).unwrap();
        let input = crate::service::ImapConfigInput {
            email: "new@imap-one.invalid".into(),
            password: "fixture-password".into(),
            login_name: None,
            server_id: Some(server.id),
            host: String::new(),
            port: 993,
            security: crate::model::ImapSecurity::Tls,
            accept_invalid_certs: false,
            group_id: Some(group.id),
        };
        assert!(!core.test_imap(&input).await?.ok);
        assert!(core.add_imap(&input).await.is_err());
        assert_eq!(second_seen.lock().unwrap().len(), 3, "测试和添加各经过一次分组的代理");
        assert_eq!(first_seen.lock().unwrap().len(), 1);
        assert!(core.find_account_by_email("new@imap-one.invalid")?.is_none());
        Ok(())
    }

    #[tokio::test]
    async fn 该走代理却没有可用的代理时探测记在账号上而不往外报() -> Result<()> {
        let core = core();
        let id = core.store.insert_account(&NewAccount::microsoft("a@example.com", None), &[])?;
        core.save_receive_settings(ReceiveSettings { proxy_pool: true, ..Default::default() })?;
        // 微软登录收尾和导入后的探测都走这里：账号已经存下了，探测不成只记状态
        let outcome = core.probe_or_record(id).await;
        assert_eq!(outcome.state, crate::model::AccountState::Error);
        assert!(outcome.error.as_deref().is_some_and(|e| e.contains("代理池")), "{outcome:?}");
        let account = core.store.get_account(id)?;
        assert_eq!(account.state, crate::model::AccountState::Error);
        assert_eq!(account.last_error, outcome.error);

        // 收取也一样：取不到代理时不联网直接失败，原因记在账号上，状态仍以检测为准
        use crate::receive::{ReceiveFolders, ReceiveMode};
        let received = core.receive_account_with(&account, ReceiveFolders::Incoming, ReceiveMode::Sync, |_| {}).await;
        let reason = received.expect_err("没有代理可用时收取应当失败").to_string();
        assert!(reason.contains("代理池"), "{reason}");
        let after = core.store.get_account(id)?;
        assert_eq!(after.last_receive_error.as_deref(), Some(reason.as_str()));
        assert!(after.last_receive_at.is_some());
        assert_eq!((after.state, after.last_error), (crate::model::AccountState::Error, outcome.error));
        Ok(())
    }

    #[tokio::test]
    async fn 测试代理报出通不通且不把凭据带出来() -> Result<()> {
        let core = core();
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        // 一个只认 CONNECT 的假代理：第一次放行，第二次拒绝
        let proxy = tokio::spawn(async move {
            for reply in ["HTTP/1.1 200 OK\r\n\r\n", "HTTP/1.1 407 Denied\r\n\r\n"] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    head.push(socket.read_u8().await.unwrap());
                }
                assert!(String::from_utf8(head).unwrap().starts_with("CONNECT mail.invalid:993 HTTP/1.1\r\n"));
                socket.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        core.proxy_import(&format!("http://tester:secret-proxy-word@127.0.0.1:{port}"), ProxyScheme::Http, true)?;
        let id = only_proxy(&core).id;

        let passed = core.proxy_test_to(id, "mail.invalid", 993).await?;
        assert!(passed.ok && passed.error.is_none(), "{passed:?}");
        let refused = core.proxy_test_to(id, "mail.invalid", 993).await?;
        assert!(!refused.ok);
        let reason = refused.error.unwrap();
        assert!(reason.contains("HTTP 代理拒绝建立隧道") && !reason.contains("secret-proxy-word"), "{reason}");
        proxy.await.unwrap();

        // 代理已经关了：连接被拒绝
        let gone = core.proxy_test_to(id, "mail.invalid", 993).await?;
        assert!(!gone.ok && gone.error.unwrap().contains("连不上代理服务器"));
        assert!(matches!(core.proxy_test(999).await, Err(Error::NotFound)));
        Ok(())
    }
}
