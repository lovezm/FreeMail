//! IMAP：建立连接、文件夹名解码、常见邮箱预设。

pub mod check;
pub mod conn;
pub(crate) mod inline;
pub mod presets;
pub mod receive;
pub mod utf7;
