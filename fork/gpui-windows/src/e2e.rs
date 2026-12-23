//! Graffitty: the windowless test app (feature `e2e`).
//!
//! It runs only where Windows cannot show a window: on a window station of its
//! own, which also has its own clipboard. Windows, messages and frames work
//! there as usual. What would still reach the person, such as their browser or
//! a notification, is skipped and noted.
use std::sync::Mutex;

static SKIPPED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Whether to skip a native action: always in the test app, never elsewhere.
pub(crate) fn skip(what: impl FnOnce() -> String) -> bool {
    if cfg!(feature = "e2e") {
        SKIPPED.lock().unwrap().push(what());
    }
    cfg!(feature = "e2e")
}

/// The native actions skipped since the last call.
pub fn take_skipped() -> Vec<String> {
    std::mem::take(&mut SKIPPED.lock().unwrap())
}

/// Whether this process's windows can reach a screen.
pub fn can_show_windows() -> bool {
    crate::platform::is_window_station_visible()
}
