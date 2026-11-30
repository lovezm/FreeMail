//! FreeMail 核心库：数据存储、授权、邮件收取。不依赖任何界面框架。

pub mod auth;
pub mod error;
pub mod http;
pub mod imap;
pub mod import;
pub mod model;
pub mod probe;
pub mod secrets;
pub mod service;
pub mod store;

pub use error::{Error, Result};
