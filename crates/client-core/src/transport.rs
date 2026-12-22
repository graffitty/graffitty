//! Authenticated IPC/WebSocket connections shared by all frontends.
pub use graffitty_transport::client::*;
/// The OPAQUE verifier and Telegram credentials a local Remote Access dialog builds.
pub use graffitty_transport::auth;
