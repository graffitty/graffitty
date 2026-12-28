//! Operating-system adapters shared by native frontends.
//! Permission policy and headless/native selection stay with the caller.
#[cfg(feature = "clipboard")]
pub mod clipboard;
#[cfg(unix)]
pub mod chromium_host;
pub mod checkout;
pub mod checkpoint_paths;
pub mod install;
pub mod spawn;
#[cfg(all(feature = "clipboard-mime", target_os = "macos"))]
pub mod clipboard_macos;
#[cfg(all(feature = "clipboard-mime", windows))]
pub mod clipboard_windows;
#[cfg(all(feature = "clipboard-mime", any(target_os = "linux", target_os = "freebsd")))]
pub mod clipboard_linux;
#[cfg(all(feature = "clipboard-mime", target_os = "ios"))]
pub mod clipboard_ios;
#[cfg(all(
    feature = "clipboard-mime",
    any(feature = "clipboard", target_os = "macos", target_os = "linux", target_os = "freebsd", target_os = "ios")
))]
use graffitty_terminal_core::clipboard_core;
pub mod port_owner;
pub mod process_cwd;
pub mod process_env;
pub mod service;
