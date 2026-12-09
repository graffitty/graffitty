//! Keep macOS user services working after logout.
//!
//! A process inherits the Mach bootstrap port of the login session that
//! started it, and `setsid()` does not change that. When the login session
//! ends, user lookup (`id -un`, `getpwuid`, git signing) and DNS stop working
//! for the holder and every pane it started, and logging back in does not
//! repair them ("No user exists for uid 501"). Servers and holders select the
//! per-user bootstrap port, which survives logout, before they start anything.
//!
//! Adapted from herdr `src/platform/macos/bootstrap.rs`
//! (https://github.com/herdrdev/herdr, Apache-2.0; see
//! `licenses/herdr-Apache-2.0.txt`; herdr issue #4100). Changed for Graffitty:
//! every server and holder adopts the context; there is no launch marker.

use libc::{c_char, c_int, c_void, mach_port_t, uid_t};
use std::ffi::CStr;
use std::io;

const TASK_BOOTSTRAP_PORT: c_int = 4;

type GetRoot = unsafe extern "C" fn(mach_port_t, *mut mach_port_t) -> c_int;
type LookupUser = unsafe extern "C" fn(mach_port_t, *const c_char, uid_t, *mut mach_port_t) -> c_int;
type SetSpecialPort = unsafe extern "C" fn(mach_port_t, c_int, mach_port_t) -> c_int;
type Deallocate = unsafe extern "C" fn(mach_port_t, mach_port_t) -> c_int;

unsafe extern "C" {
    static mut mach_task_self_: mach_port_t;
    fn task_set_special_port(task: mach_port_t, which: c_int, port: mach_port_t) -> c_int;
    fn mach_port_deallocate(task: mach_port_t, port: mach_port_t) -> c_int;
}

/// Call first in a server or holder, before threads or children. On failure
/// the process keeps its inherited context; `role` names it in the log line.
pub fn adopt_user_context(role: &str) {
    if let Err(e) = BootstrapApi::load().and_then(|api| api.adopt()) {
        eprintln!("{role}: could not select the persistent user service context: {e}");
    }
}

struct BootstrapApi {
    bootstrap: *mut mach_port_t,
    task: mach_port_t,
    get_root: GetRoot,
    lookup_user: LookupUser,
    set_special_port: SetSpecialPort,
    deallocate: Deallocate,
}

impl BootstrapApi {
    fn load() -> io::Result<Self> {
        // Private macOS interfaces, also used by tmux. Resolve every symbol
        // before changing anything, so a missing one only keeps the old context.
        let bootstrap = symbol(c"bootstrap_port")?.cast::<mach_port_t>();
        let get_root = symbol(c"bootstrap_get_root")?;
        let lookup_user = symbol(c"bootstrap_look_up_per_user")?;
        Ok(Self {
            bootstrap,
            task: unsafe { mach_task_self_ },
            get_root: unsafe { std::mem::transmute::<*mut c_void, GetRoot>(get_root) },
            lookup_user: unsafe { std::mem::transmute::<*mut c_void, LookupUser>(lookup_user) },
            set_special_port: task_set_special_port,
            deallocate: mach_port_deallocate,
        })
    }

    fn adopt(&self) -> io::Result<()> {
        let inherited = unsafe { *self.bootstrap };
        let mut root = SendRight::new(self);
        check("bootstrap_get_root", unsafe { (self.get_root)(inherited, &mut root.port) })?;
        root.validate()?;
        let mut user = SendRight::new(self);
        check("bootstrap_look_up_per_user", unsafe {
            (self.lookup_user)(root.port, std::ptr::null(), libc::getuid(), &mut user.port)
        })?;
        user.validate()?;
        // Children inherit the task's port; this process's own lookups use the global.
        check("task_set_bootstrap_port", unsafe { (self.set_special_port)(self.task, TASK_BOOTSTRAP_PORT, user.port) })?;
        unsafe { *self.bootstrap = user.port };
        // The global now owns the user right. Release the old one only after both moved.
        user.port = 0;
        drop(SendRight { api: self, port: inherited });
        Ok(())
    }
}

fn symbol(name: &CStr) -> io::Result<*mut c_void> {
    let address = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
    if address.is_null() {
        Err(io::Error::new(io::ErrorKind::Unsupported, format!("macOS service-context API unavailable: {}", name.to_string_lossy())))
    } else {
        Ok(address)
    }
}

fn check(operation: &str, status: c_int) -> io::Result<()> {
    if status == 0 { Ok(()) } else { Err(io::Error::other(format!("{operation} failed (Mach error {status})"))) }
}

struct SendRight<'a> {
    api: &'a BootstrapApi,
    port: mach_port_t,
}

impl<'a> SendRight<'a> {
    fn new(api: &'a BootstrapApi) -> Self { Self { api, port: 0 } }
    fn validate(&self) -> io::Result<()> {
        if self.port == 0 || self.port == mach_port_t::MAX { Err(io::Error::other("macOS returned an invalid bootstrap port")) } else { Ok(()) }
    }
}

impl Drop for SendRight<'_> {
    fn drop(&mut self) {
        if self.port != 0 && self.port != mach_port_t::MAX {
            unsafe { (self.api.deallocate)(self.api.task, self.port) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Calls { fail: Option<&'static str>, installed: Vec<mach_port_t>, released: Vec<mach_port_t> }
    thread_local! { static CALLS: RefCell<Calls> = RefCell::default(); }

    unsafe extern "C" fn get_root(_: mach_port_t, out: *mut mach_port_t) -> c_int {
        if CALLS.with(|c| c.borrow().fail == Some("root")) { return 5; }
        unsafe { *out = 20 };
        0
    }
    unsafe extern "C" fn lookup_user(_: mach_port_t, _: *const c_char, _: uid_t, out: *mut mach_port_t) -> c_int {
        let failure = CALLS.with(|c| c.borrow().fail);
        if failure == Some("lookup") { return 5; }
        unsafe { *out = if failure == Some("invalid") { 0 } else { 30 } };
        0
    }
    unsafe extern "C" fn set_special_port(_: mach_port_t, _: c_int, port: mach_port_t) -> c_int {
        CALLS.with(|c| {
            let mut c = c.borrow_mut();
            if c.fail == Some("install") { 5 } else { c.installed.push(port); 0 }
        })
    }
    unsafe extern "C" fn deallocate(_: mach_port_t, port: mach_port_t) -> c_int {
        CALLS.with(|c| c.borrow_mut().released.push(port));
        0
    }
    fn fake(bootstrap: &mut mach_port_t) -> BootstrapApi {
        BootstrapApi { bootstrap, task: 1, get_root, lookup_user, set_special_port, deallocate }
    }

    #[test]
    fn adoption_installs_the_user_port_and_releases_the_old_and_root_rights() {
        CALLS.with(|c| *c.borrow_mut() = Calls::default());
        let mut bootstrap = 10;
        fake(&mut bootstrap).adopt().unwrap();
        assert_eq!(bootstrap, 30);
        CALLS.with(|c| {
            assert_eq!(c.borrow().installed, [30]);
            assert_eq!(c.borrow().released, [10, 20]);
        });
    }

    #[test]
    fn failed_adoption_keeps_the_inherited_context_and_releases_temporary_rights() {
        for (failure, released) in [("root", vec![]), ("lookup", vec![20]), ("invalid", vec![20]), ("install", vec![30, 20])] {
            CALLS.with(|c| *c.borrow_mut() = Calls { fail: Some(failure), ..Calls::default() });
            let mut bootstrap = 10;
            assert!(fake(&mut bootstrap).adopt().is_err());
            assert_eq!(bootstrap, 10, "{failure}");
            CALLS.with(|c| {
                assert!(c.borrow().installed.is_empty(), "{failure}");
                assert_eq!(c.borrow().released, released, "{failure}");
            });
        }
    }

    #[test]
    fn the_real_apis_exist_and_a_missing_symbol_is_recoverable() {
        assert!(BootstrapApi::load().is_ok());
        assert_eq!(symbol(c"graffitty_nonexistent_symbol").unwrap_err().kind(), io::ErrorKind::Unsupported);
    }
}
