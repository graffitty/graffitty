//! The device vault: remembered server passwords (ClientAuthentication's
//! vault) and client-side dictation keys, both under `SERVICE`
//! (`"com.graffitty.remote"`).
//!
//! Desktop uses `keyring`'s platform store. `keyring` has no iOS or Android
//! store, so phones install their native one into `keyring-core` once:
//! the iOS protected keychain, or Android's Keystore-encrypted preferences.
pub(crate) use keyring_core::Error;

/// Shared credential store service for server passwords and client-side
/// dictation keys.
pub(crate) const SERVICE: &str = "com.graffitty.remote";

/// ClientAuthentication.account for an SSH destination (`"ssh:<dest>"`).
/// Strips any leading `"ssh://"` or `"ssh:"` prefix and surrounding whitespace.
#[allow(dead_code)]
pub(crate) fn ssh_account(dest: &str) -> String {
    let trimmed = dest.trim();
    let host = trimmed
        .strip_prefix("ssh://")
        .or_else(|| trimmed.strip_prefix("ssh:"))
        .unwrap_or(trimmed);
    format!("ssh:{host}")
}

/// ClientAuthentication.account: an explicit `credential_id` wins, `ssh://`
/// maps to `"ssh:<dest>"`, else the trimmed endpoint without a trailing slash.
#[allow(dead_code)]
pub(crate) fn account_for(url: &str, credential_id: &str) -> String {
    let id = credential_id.trim();
    if !id.is_empty() {
        return id.to_owned();
    }
    let trimmed = url.trim();
    if let Some(dest) = trimmed.strip_prefix("ssh://") {
        return ssh_account(dest);
    }
    trimmed.trim_end_matches('/').to_owned()
}

/// ClientAuthentication.account: `ssh://` maps to `"ssh:<dest>"`, else the
/// endpoint without a trailing slash.
pub(crate) fn account(url: &str) -> String {
    account_for(url, "")
}

// The Sessions panel, server chooser and checkpoint restore can all ask for
// the same item. Share successful reads and writes only within this Mac app
// process.
#[cfg(target_os = "macos")]
mod session {
    use std::collections::HashMap;
    use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
    use zeroize::Zeroizing;

    #[derive(Default)]
    struct Item {
        /// Held across a Keychain call, so the cache follows its order.
        keychain: Mutex<()>,
        /// Held only briefly: `invalidate` runs on the UI thread and must
        /// never wait for a Keychain dialog.
        cached: Mutex<Cached>,
    }

    #[derive(Default)]
    struct Cached {
        /// Changes on every clear, so a call already in flight cannot
        /// restore a password that was cleared meanwhile.
        generation: u64,
        password: Option<Zeroizing<String>>,
    }

    impl Item {
        fn cached(&self) -> MutexGuard<'_, Cached> {
            lock(&self.cached)
        }

        /// Wipes the cached password and returns the new generation.
        fn clear(&self) -> u64 {
            let mut cached = self.cached();
            cached.generation = cached.generation.wrapping_add(1);
            cached.password = None;
            cached.generation
        }

        fn keep(&self, generation: u64, password: &str) {
            let mut cached = self.cached();
            if cached.generation == generation && !password.is_empty() {
                cached.password = Some(Zeroizing::new(password.to_owned()));
            }
        }
    }

    // Items stay for the life of the process: replacing one would let two
    // writes to the same account overlap.
    static ITEMS: LazyLock<Mutex<HashMap<String, Arc<Item>>>> = LazyLock::new(Default::default);

    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn item(key: &str) -> Arc<Item> {
        lock(&ITEMS).entry(key.to_owned()).or_default().clone()
    }

    pub(super) fn read(key: &str, fetch: impl FnOnce() -> keyring_core::Result<String>) -> keyring_core::Result<String> {
        let item = item(key);
        if let Some(password) = &item.cached().password {
            return Ok(password.to_string());
        }
        let _keychain = lock(&item.keychain);
        // Another read or write may have finished while this one waited.
        let generation = {
            let cached = item.cached();
            if let Some(password) = &cached.password {
                return Ok(password.to_string());
            }
            cached.generation
        };
        let password = fetch()?;
        item.keep(generation, &password);
        Ok(password)
    }

    /// Caches `password` once `store` succeeds. A failed write leaves nothing
    /// cached, so the next read asks the Keychain what it holds.
    pub(super) fn write(
        key: &str,
        password: &str,
        store: impl FnOnce() -> keyring_core::Result<()>,
    ) -> keyring_core::Result<()> {
        let item = item(key);
        let _keychain = lock(&item.keychain);
        let generation = item.clear();
        store()?;
        item.keep(generation, password);
        Ok(())
    }

    pub(super) fn forget(key: &str, delete: impl FnOnce() -> keyring_core::Result<()>) -> keyring_core::Result<()> {
        let item = item(key);
        let _keychain = lock(&item.keychain);
        item.clear();
        delete()
    }

    pub(super) fn invalidate(key: &str) {
        let item = lock(&ITEMS).get(key).cloned();
        if let Some(item) = item {
            item.clear();
        }
    }

    #[test]
    fn independent_accounts_retry_on_denial_and_forget_on_change() {
        let key = "test-account";
        assert!(read(key, || Err(keyring_core::Error::NoEntry)).is_err());
        assert_eq!(read(key, || Ok("first".into())).unwrap(), "first");
        assert_eq!(read(key, || panic!("duplicate Keychain read")).unwrap(), "first");
        assert_eq!(read("ssh:test-account", || Ok("second".into())).unwrap(), "second");
        invalidate(key);
        assert_eq!(read(key, || Ok("changed".into())).unwrap(), "changed");
        invalidate(key);
        invalidate("ssh:test-account");
    }

    #[test]
    fn a_write_is_cached_and_a_failure_or_forget_clears_it() {
        use keyring_core::Error;
        let key = "test-write";
        let locked = || Error::NoStorageAccess("locked".into());
        write(key, "first", || Ok(())).unwrap();
        assert_eq!(read(key, || panic!("read after a successful write")).unwrap(), "first");

        // The Keychain still holds the old password after a failed write.
        assert!(write(key, "second", || Err(locked())).is_err());
        assert_eq!(read(key, || Ok("first".into())).unwrap(), "first");

        assert!(forget(key, || Err(locked())).is_err());
        assert_eq!(read(key, || Ok("first".into())).unwrap(), "first");
        forget(key, || Ok(())).unwrap();
        assert!(matches!(read(key, || Err(Error::NoEntry)), Err(Error::NoEntry)));

        // An empty password is never cached.
        write(key, "", || Ok(())).unwrap();
        assert_eq!(read(key, || Ok("later".into())).unwrap(), "later");
        invalidate(key);
    }

    #[test]
    fn invalidating_during_a_call_does_not_wait_and_drops_its_result() {
        let key = "test-invalidate-in-flight";
        // Each closure holds the Keychain lock, as an open dialog would.
        write(key, "written", || {
            invalidate(key);
            Ok(())
        })
        .unwrap();
        let fetched = read(key, || {
            invalidate(key);
            Ok("read".into())
        });
        assert_eq!(fetched.unwrap(), "read");
        assert_eq!(read(key, || Ok("current".into())).unwrap(), "current");
        invalidate(key);
    }

    #[test]
    fn a_read_and_a_second_write_wait_for_the_write_in_flight() {
        use std::sync::mpsc::channel;
        use std::time::Duration;

        let key = "test-concurrent-write";
        let stored = Mutex::new(String::from("old"));
        write(key, "old", || Ok(())).unwrap();
        let (started, first_started) = channel();
        let (release, released) = channel::<()>();
        let (finished, results) = channel();
        std::thread::scope(|scope| {
            let stored = &stored;
            scope.spawn(move || {
                write(key, "first", || {
                    started.send(()).unwrap();
                    released.recv().unwrap();
                    *lock(stored) = "first".into();
                    Ok(())
                })
                .unwrap();
            });
            first_started.recv().unwrap();
            // Clearing the account must not let later calls overtake the write.
            invalidate(key);
            let read_finished = finished.clone();
            scope.spawn(move || {
                let password = read(key, || Ok(lock(stored).clone())).unwrap();
                read_finished.send(password).unwrap();
            });
            scope.spawn(move || {
                write(key, "second", || {
                    *lock(stored) = "second".into();
                    Ok(())
                })
                .unwrap();
                finished.send("second".into()).unwrap();
            });
            let early = results.recv_timeout(Duration::from_millis(50));
            release.send(()).unwrap();
            assert!(early.is_err(), "a call overtook the write in flight");
            for _ in 0..2 {
                assert_ne!(results.recv().unwrap(), "old");
            }
        });
        assert_eq!(*lock(&stored), "second");
        assert_eq!(read(key, || panic!("the last write is cached")).unwrap(), "second");
        invalidate(key);
    }
}

pub(crate) struct ServerEntry {
    inner: keyring_core::Entry,
    #[cfg(target_os = "macos")]
    key: String,
}

impl ServerEntry {
    pub(crate) fn get_password(&self) -> keyring_core::Result<String> {
        #[cfg(target_os = "macos")]
        return session::read(&self.key, || self.inner.get_password());
        #[cfg(not(target_os = "macos"))]
        self.inner.get_password()
    }

    pub(crate) fn set_password(&self, password: &str) -> keyring_core::Result<()> {
        #[cfg(target_os = "macos")]
        return session::write(&self.key, password, || self.inner.set_password(password));
        #[cfg(not(target_os = "macos"))]
        self.inner.set_password(password)
    }

    pub(crate) fn delete_credential(&self) -> keyring_core::Result<()> {
        #[cfg(target_os = "macos")]
        return session::forget(&self.key, || self.inner.delete_credential());
        #[cfg(not(target_os = "macos"))]
        self.inner.delete_credential()
    }
}

pub(crate) fn invalidate(url: &str) {
    #[cfg(target_os = "macos")]
    session::invalidate(&account(url));
    #[cfg(not(target_os = "macos"))]
    let _ = url;
}

fn server_entry(key: String) -> keyring_core::Result<ServerEntry> {
    Ok(ServerEntry {
        inner: service_entry(SERVICE, &key)?,
        #[cfg(target_os = "macos")]
        key,
    })
}

pub(crate) fn entry(url: &str) -> keyring_core::Result<ServerEntry> {
    server_entry(account(url))
}

/// A server's remembered password, scoped by `credential_id` when present.
#[allow(dead_code)]
pub(crate) fn entry_for(url: &str, credential_id: &str) -> keyring_core::Result<keyring_core::Entry> {
    service_entry(SERVICE, &account_for(url, credential_id))
}

/// An SSH destination's remembered password entry (`"ssh:<dest>"`).
#[allow(dead_code)]
pub(crate) fn ssh_entry(dest: &str) -> keyring_core::Result<ServerEntry> {
    server_entry(ssh_account(dest))
}

/// Load a remembered password from an opened vault entry (`Ok(None)` when absent),
/// propagating storage and platform errors instead of treating them as missing.
#[cfg(test)]
fn load_password_with(open: impl FnOnce() -> keyring_core::Result<keyring_core::Entry>) -> keyring_core::Result<Option<String>> {
    optional(open()?.get_password())
}

fn optional(result: keyring_core::Result<String>) -> keyring_core::Result<Option<String>> {
    match result {
        Ok(password) => Ok(Some(password)),
        Err(Error::NoEntry) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Remove a remembered password from an opened vault entry, treating `NoEntry`
/// as already cleared while propagating storage and platform errors.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn delete_password_with(
    open: impl FnOnce() -> keyring_core::Result<keyring_core::Entry>,
) -> keyring_core::Result<()> {
    match open()?.delete_credential() {
        Ok(()) | Err(Error::NoEntry) => Ok(()),
        Err(error) => Err(error),
    }
}

/// Load a remembered password for `url` (`Ok(None)` when absent).
pub(crate) fn load_password(url: &str) -> keyring_core::Result<Option<String>> {
    optional(entry(url)?.get_password())
}

/// Load a remembered SSH password for `dest` (`Ok(None)` when absent).
#[allow(dead_code)]
pub(crate) fn load_ssh_password(dest: &str) -> keyring_core::Result<Option<String>> {
    optional(ssh_entry(dest)?.get_password())
}

/// Store a remembered SSH password for `dest` in the device vault.
#[allow(dead_code)]
pub(crate) fn store_ssh_password(dest: &str, password: &str) -> keyring_core::Result<()> {
    ssh_entry(dest)?.set_password(password)
}

/// Remove any remembered SSH password for `dest` from the device vault.
#[allow(dead_code)]
pub(crate) fn delete_ssh_password(dest: &str) -> keyring_core::Result<()> {
    match ssh_entry(dest)?.delete_credential() {
        Ok(()) | Err(Error::NoEntry) => Ok(()),
        Err(error) => Err(error),
    }
}

/// Account name for a client-side dictation provider
/// (`"client-dictation-<provider>"`).
pub(crate) fn dictation_account(provider: &str) -> String {
    format!("client-dictation-{provider}")
}

/// The client-side dictation key saved for `provider`.
pub(crate) fn dictation_entry(provider: &str) -> keyring_core::Result<keyring_core::Entry> {
    service_entry(SERVICE, &dictation_account(provider))
}

fn service_entry(service: &str, account: &str) -> keyring_core::Result<keyring_core::Entry> {
    // The windowless test app never reaches the person's saved logins.
    #[cfg(all(any(target_os = "macos", windows), feature = "e2e"))]
    {
        static STORE: std::sync::Once = std::sync::Once::new();
        STORE.call_once(|| keyring_core::set_default_store(keyring_core::mock::Store::new().expect("an in-memory store")));
        keyring_core::Entry::new(service, account)
    }
    #[cfg(not(any(target_os = "ios", target_os = "android", all(any(target_os = "macos", windows), feature = "e2e"))))]
    return keyring::Entry::new(service, account).map(|entry| entry.inner);
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        mobile_store()?;
        keyring_core::Entry::new(service, account)
    }
}

#[cfg(any(target_os = "ios", target_os = "android"))]
fn mobile_store() -> keyring_core::Result<()> {
    static INSTALLED: std::sync::Mutex<bool> = std::sync::Mutex::new(false);
    install_mobile_store(&INSTALLED, || {
        #[cfg(target_os = "ios")]
        let store = apple_native_keyring_store::protected::Store::new();
        #[cfg(target_os = "android")]
        let store = android_native_keyring_store::Store::new();
        let store = store.map_err(|error| Error::NoStorageAccess(error.to_string().into()))?;
        keyring_core::set_default_store(store);
        Ok(())
    })
}

#[cfg(any(test, target_os = "ios", target_os = "android"))]
fn install_mobile_store(
    installed: &std::sync::Mutex<bool>,
    install: impl FnOnce() -> keyring_core::Result<()>,
) -> keyring_core::Result<()> {
    let mut installed = installed.lock().unwrap_or_else(|error| error.into_inner());
    if !*installed {
        install()?;
        *installed = true;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{SERVICE, account, account_for, dictation_account, ssh_account};

    #[test]
    fn concurrent_mobile_store_callers_retry_after_failure_and_install_once() {
        use std::sync::{Barrier, Mutex, atomic::{AtomicUsize, Ordering}};

        let installed = Mutex::new(false);
        let attempts = AtomicUsize::new(0);
        let start = Barrier::new(8);
        let failures = std::thread::scope(|scope| {
            let callers: Vec<_> = (0..8).map(|_| scope.spawn(|| {
                start.wait();
                super::install_mobile_store(&installed, || {
                    if attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                        return Err(keyring_core::Error::NoStorageAccess("unavailable".into()));
                    }
                    Ok(())
                }).is_err()
            })).collect();
            callers.into_iter().map(|caller| usize::from(caller.join().unwrap())).sum::<usize>()
        });
        assert_eq!(failures, 1);
        assert_eq!(attempts.into_inner(), 2);
        assert!(installed.into_inner().unwrap());
    }

    #[test]
    fn ssh_and_endpoint_accounts_match_client_authentication() {
        assert_eq!(SERVICE, "com.graffitty.remote");
        assert_eq!(ssh_account("user@box"), "ssh:user@box");
        assert_eq!(ssh_account("ssh://user@box"), "ssh:user@box");
        assert_eq!(ssh_account("ssh:user@box"), "ssh:user@box");
        assert_eq!(account("ssh://user@box"), "ssh:user@box");
        assert_eq!(account(" ws://example.com:7183/ "), "ws://example.com:7183");
        assert_eq!(
            account_for("ws://127.0.0.1:5000", "ssh:user@box"),
            "ssh:user@box"
        );
        assert_eq!(
            account_for("ws://127.0.0.1:10001", "ssh:work"),
            account_for("ws://127.0.0.1:29999", "ssh:work")
        );
        assert_ne!(
            account_for("ws://127.0.0.1:10001", "ssh:work"),
            account_for("ws://127.0.0.1:10001", "ssh:home")
        );
        assert_eq!(dictation_account("gemini"), "client-dictation-gemini");
        assert_eq!(dictation_account("openai"), "client-dictation-openai");
    }

    #[test]
    fn vault_round_trip_and_error_classification_in_mock_store() {
        use keyring_core::{Error, api::CredentialStoreApi, mock};

        let store = mock::Store::new().unwrap();
        let ws_account = account("ws://example.com:7183/");
        let ssh_acc = ssh_account("ssh://user@box");
        let open_ws = || store.build(SERVICE, &ws_account, None);
        let open_ssh = || store.build(SERVICE, &ssh_acc, None);

        // Missing entries return Ok(None) on load and Ok(()) on delete.
        assert_eq!(super::load_password_with(open_ws).unwrap(), None);
        assert!(super::delete_password_with(open_ws).is_ok());

        // Store -> load -> delete -> reload round-trip for WebSocket and SSH accounts.
        open_ws().unwrap().set_password("ws-secret").unwrap();
        open_ssh().unwrap().set_password("ssh-secret").unwrap();
        assert_eq!(super::load_password_with(open_ws).unwrap().as_deref(), Some("ws-secret"));
        assert_eq!(super::load_password_with(open_ssh).unwrap().as_deref(), Some("ssh-secret"));

        // Non-NoEntry errors (e.g. locked store) propagate instead of reading as absent.
        let ws_entry = open_ws().unwrap();
        let ws_mock: &mock::Cred = ws_entry.as_any().downcast_ref().unwrap();
        ws_mock.set_error(Error::NoStorageAccess("locked".into()));
        assert!(matches!(
            super::load_password_with(open_ws),
            Err(Error::NoStorageAccess(_))
        ));
        assert!(matches!(
            super::load_password_with(|| Err(Error::NoStorageAccess("unavailable".into()))),
            Err(Error::NoStorageAccess(_))
        ));

        // Delete errors propagate without dropping the stored credential.
        ws_mock.set_error(Error::NoStorageAccess("busy".into()));
        assert!(matches!(
            super::delete_password_with(open_ws),
            Err(Error::NoStorageAccess(_))
        ));
        assert_eq!(super::load_password_with(open_ws).unwrap().as_deref(), Some("ws-secret"));

        // Deleting removes only the targeted account; reloading returns Ok(None).
        super::delete_password_with(open_ws).unwrap();
        assert_eq!(super::load_password_with(open_ws).unwrap(), None);
        assert_eq!(super::load_password_with(open_ssh).unwrap().as_deref(), Some("ssh-secret"));
        super::delete_password_with(open_ssh).unwrap();
        assert_eq!(super::load_password_with(open_ssh).unwrap(), None);
    }

    #[test]
    fn utf8_password_round_trip_and_self_test_account_in_mock_store() {
        use keyring_core::{api::CredentialStoreApi, mock};
        use sha2::{Digest, Sha256};

        let store = mock::Store::new().unwrap();
        let self_test_account = account("graffitty-credential-store-self-test");
        assert_eq!(self_test_account, "graffitty-credential-store-self-test");
        let open = || store.build(SERVICE, &self_test_account, None);

        // Credential store: Hangul, 4-byte emoji, accented Latin, and 32-byte hex.
        let password = "한글 🔑 café 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        open().unwrap().set_password(password).unwrap();

        let loaded = super::load_password_with(open).unwrap().expect("stored UTF-8 password");
        assert_eq!(loaded, password);
        assert_eq!(
            Sha256::digest(loaded.as_bytes()),
            Sha256::digest(password.as_bytes())
        );

        super::delete_password_with(open).unwrap();
        assert_eq!(super::load_password_with(open).unwrap(), None);
        assert!(super::delete_password_with(open).is_ok());
    }
}
