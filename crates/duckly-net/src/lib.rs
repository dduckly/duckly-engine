//! HTTP transport (reqwest + rustls) with limits and SSRF protection, and the default
//! `UrlVetter`.

mod transport;
mod vetter;

pub use transport::{NetConfig, NetSetupError, ReqwestTransport};
pub use vetter::{DefaultUrlVetter, is_blocked_ip};
