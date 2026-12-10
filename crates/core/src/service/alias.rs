//! 通用别名簿：只是本机的对应关系，不联网，不在服务商那里创建或修改别名。

use super::Core;
use crate::alias::{AliasInput, DISCOVER_LIMIT, DiscoverOptions, Discovery, MailAlias, Resolution};
use crate::model::Account;
use crate::{Error, Result};

impl Core {
    pub fn alias_list(&self) -> Result<Vec<MailAlias>> {
        self.store.list_aliases()
    }

    /// 登记或修改一条别名。地址已登记到别的邮箱时，只有 `allow_move`（在别名簿里编辑）才改过去。
    pub fn alias_save(&self, input: &AliasInput, allow_move: bool) -> Result<MailAlias> {
        self.store.save_alias(input, allow_move)
    }

    pub fn alias_remove(&self, address: &str) -> Result<()> {
        self.store.remove_alias(address)
    }

    /// 自动发现：邮件里出现过、还没登记的收件地址。`account_id` 为空表示所有邮箱；
    /// 已被认出的、已忽略的只在 `show` 打开对应开关时列出。
    pub fn alias_discover(&self, account_id: Option<i64>, show: DiscoverOptions) -> Result<Discovery> {
        self.store.discover_addresses(account_id, show, DISCOVER_LIMIT)
    }

    /// 在自动发现里忽略这个地址（只对这个邮箱），或者恢复。
    pub fn alias_dismiss(&self, account_id: i64, address: &str, dismissed: bool) -> Result<()> {
        self.store.set_address_dismissed(account_id, address, dismissed)
    }

    /// 这个地址的邮件在哪个邮箱里收，以及只看寄给谁的。优先级见 `Store::resolve_address`。
    pub fn resolve_address(&self, address: &str) -> Result<Option<(Account, Resolution)>> {
        let Some(found) = self.store.resolve_address(address)? else { return Ok(None) };
        match self.store.get_account(found.account_id) {
            Ok(account) => Ok(Some((account, found))),
            // 查完以后邮箱刚好被删掉了
            Err(Error::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }
}
