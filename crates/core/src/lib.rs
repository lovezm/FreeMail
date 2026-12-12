//! FreeMail 核心库：数据存储、授权、邮件收取。不依赖任何界面框架。

pub mod alias;
pub mod attachment;
pub mod auth;
pub mod backup;
pub mod error;
pub mod export;
pub mod forward;
pub mod http;
pub mod graph;
mod html;
pub mod mail_images;
pub mod local_translate;
pub mod netroute;
pub mod receive;
pub mod imap;
pub mod import;
pub mod local_api;
pub mod model;
pub mod probe;
pub mod proxy;
pub mod secrets;
pub mod service;
pub mod smtp;
pub mod store;
pub mod take;
pub mod verification;

pub use error::{Error, Result};
