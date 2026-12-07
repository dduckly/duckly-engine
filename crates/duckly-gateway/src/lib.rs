//! duckly-gateway: a loopback HTTP server that lets an external player open a byte source
//! the engine produced (for example a file inside a torrent), with range requests for
//! seeking. Implements `GatewayPort`; see engine decisions 033-035.
//!
//! Security: listens on `127.0.0.1` only, serves `GET`/`HEAD` only, requires the loopback
//! `Host` of its own port (against DNS rebinding), and addresses each session by a
//! 128-bit random token in the path. No directory listing, no CORS headers.

mod names;
mod range;
mod server;

#[cfg(test)]
mod tests;

pub use range::{RangeResult, parse_range};
pub use server::{GatewayConfig, LoopbackGateway};
