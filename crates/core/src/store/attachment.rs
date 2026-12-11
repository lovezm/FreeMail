//! 附件清单在数据库这一侧：加密保存、读出、给旧缓存补上。清单格式见 `crate::attachment::Manifest`，
//! 两列的含义见升级脚本 0019。

use rusqlite::{OptionalExtension, params};

use super::Store;
use super::mail::body_context;
use crate::attachment::Manifest;
use crate::receive::MailLocator;
use crate::secrets::Sealed;
use crate::{Error, Result};

/// 清单的关联数据：和账号、文件夹、远端标识绑在一起，挪到别的邮件上解不开。
pub(super) fn attachments_context(account_id: i64, folder: &str, remote_id: &str) -> Vec<u8> {
    let mut ctx = b"mail-attachments:1:".to_vec();
    ctx.extend(body_context(account_id, folder, remote_id));
    ctx
}

/// 一封邮件的附件清单现在是什么情况。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum AttachmentState {
    Known(Manifest),
    /// 还不知道：升级前的旧缓存、收取时没取到、清单解不开
    Unknown,
    /// 很早版本的缓存，没有服务器身份，补不了
    Legacy,
}

impl Store {
    /// 把清单变成要写进库里的两列：附件个数（明文），以及加密后的清单。没有清单时两列都空。
    pub(super) fn seal_attachments(
        &self,
        account_id: i64,
        folder: &str,
        remote_id: &str,
        manifest: Option<&Manifest>,
    ) -> Result<(Option<i64>, Option<String>)> {
        let Some(manifest) = manifest else { return Ok((None, None)) };
        let count = i64::from(manifest.count);
        if manifest.items.is_empty() {
            return Ok((Some(count), None));
        }
        let plain = serde_json::to_vec(manifest).map_err(|_| Error::Crypto)?;
        let sealed = self.cipher.seal(&attachments_context(account_id, folder, remote_id), &plain)?;
        Ok((Some(count), Some(sealed.to_text())))
    }

    /// 解开一行的清单。个数为空、或者清单解不开时是 `None`（当作不知道）。
    fn open_attachments(
        &self,
        account_id: i64,
        folder: &str,
        remote_id: &str,
        count: Option<i64>,
        sealed: Option<&str>,
    ) -> Option<Manifest> {
        match (count, sealed) {
            (None, _) => None,
            (Some(0), None) => Some(Manifest::default()),
            (Some(_), None) => None,
            (Some(_), Some(text)) => Sealed::from_text(text)
                .and_then(|sealed| self.cipher.open(&attachments_context(account_id, folder, remote_id), &sealed).ok())
                .and_then(|plain| serde_json::from_slice(&plain).ok()),
        }
    }

    /// 一封邮件的附件清单。清单解不开（换过密钥、数据损坏）时把两列清空，当作不知道，打开时重新补。
    pub(crate) fn attachment_state(&self, id: i64) -> Result<AttachmentState> {
        type Row = (i64, String, String, Option<String>, Option<i64>, Option<String>);
        let row: Row = self
            .conn()
            .query_row(
                "SELECT account_id, folder, remote_id, source_key, attachment_count, attachments FROM received_mail WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        let (account_id, folder, remote_id, source, count, sealed) = row;
        if source.is_none() {
            return Ok(AttachmentState::Legacy);
        }
        if let Some(manifest) = self.open_attachments(account_id, &folder, &remote_id, count, sealed.as_deref()) {
            return Ok(AttachmentState::Known(manifest));
        }
        if count.is_some() {
            self.conn().execute(
                "UPDATE received_mail SET attachment_count=NULL, attachments=NULL WHERE id=?1 AND attachments IS ?2",
                params![id, sealed],
            )?;
        }
        Ok(AttachmentState::Unknown)
    }

    /// 给还不知道清单的邮件补上。邮件身份变了（重新收取换了行、来源变了）或者已经被别处补上时返回 false。
    pub(crate) fn record_attachments(&self, id: i64, loc: &MailLocator, manifest: &Manifest) -> Result<bool> {
        let (count, sealed) = self.seal_attachments(loc.account_id, &loc.folder, &loc.remote_id, Some(manifest))?;
        let changed = self.conn().execute(
            "UPDATE received_mail SET attachment_count=?1, attachments=?2
             WHERE id=?3 AND account_id=?4 AND folder=?5 AND remote_id=?6 AND source_key IS ?7 AND attachment_count IS NULL",
            params![count, sealed, id, loc.account_id, loc.folder, loc.remote_id, loc.source_key],
        )?;
        Ok(changed == 1)
    }
}
