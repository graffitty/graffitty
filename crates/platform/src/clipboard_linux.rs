//! Linux/FreeBSD rich MIME clipboard provider for OSC 5522.
//!
//! Uses Wayland (`wl-paste` / `wl-copy`) when `WAYLAND_DISPLAY` is set, and
//! falls back to native X11 (`x11rb` selection reader + background selection
//! owner with `TARGETS`, `UTF8_STRING`, and `INCR` support up to 64 MiB).
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read as _, Write as _},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const MAX_BYTES: usize = 64 * 1024 * 1024;

pub fn get(primary: bool, mime: &str) -> Option<Vec<u8>> {
    if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
        && let Some(bytes) = wayland_get(primary, mime)
    {
        return Some(bytes);
    }
    if std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty()) {
        return x11::get(primary, mime);
    }
    None
}

pub fn write(primary: bool, data: &crate::clipboard_core::Data) -> bool {
    if data.is_empty() {
        return false;
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
        && wayland_write(primary, data)
    {
        return true;
    }
    if std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty()) {
        return x11::write(primary, data);
    }
    false
}

fn normalize_mime_list<'a>(raw: impl IntoIterator<Item = &'a str>) -> Vec<u8> {
    let mut mimes = BTreeSet::new();
    for entry in raw {
        let name = entry.trim();
        if name.eq_ignore_ascii_case("UTF8_STRING")
            || name.eq_ignore_ascii_case("text/plain;charset=utf-8")
            || name.eq_ignore_ascii_case("STRING")
            || name.eq_ignore_ascii_case("TEXT")
        {
            mimes.insert("text/plain".to_owned());
        } else if name.contains('/') && !name.contains(char::is_whitespace) {
            mimes.insert(name.to_owned());
        }
    }
    mimes.into_iter().collect::<Vec<_>>().join(" ").into_bytes()
}

fn wayland_get(primary: bool, mime: &str) -> Option<Vec<u8>> {
    let run = |args: &[&str]| -> Option<Vec<u8>> {
        let mut cmd = Command::new("wl-paste");
        if primary {
            cmd.arg("--primary");
        }
        cmd.args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped());
        let mut child = cmd.spawn().ok()?;
        let mut out = Vec::new();
        let mut stdout = child.stdout.take()?;
        let mut limited = (&mut stdout).take((MAX_BYTES + 1) as u64);
        let _ = limited.read_to_end(&mut out);
        let status = child.wait().ok()?;
        (status.success() && out.len() <= MAX_BYTES).then_some(out)
    };
    if mime == "." {
        let raw = run(&["--list-types"])?;
        let text = std::str::from_utf8(&raw).ok()?;
        return Some(normalize_mime_list(text.lines()));
    }
    if mime == "text/plain" {
        for candidate in ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"] {
            if let Some(bytes) = run(&["--no-newline", "--type", candidate]) {
                return Some(bytes);
            }
        }
        return None;
    }
    run(&["--no-newline", "--type", mime])
}

fn wayland_write(primary: bool, data: &crate::clipboard_core::Data) -> bool {
    // Pick the primary offered MIME (non-text preferred if binary-only, else
    // text/plain when only text is offered, or first offered entry).
    let Some((mime, bytes)) = data
        .iter()
        .find(|(k, _)| *k != "text/plain")
        .or_else(|| data.get_key_value("text/plain"))
    else {
        return false;
    };
    let mut cmd = Command::new("wl-copy");
    if primary {
        cmd.arg("--primary");
    }
    cmd.arg("--type")
        .arg(mime)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        if stdin.write_all(bytes).is_err() {
            return false;
        }
    }
    // `wl-copy` forks into the background to serve requests; wait briefly for
    // the parent launcher to exit cleanly.
    child.wait().is_ok_and(|s| s.success())
}

mod x11 {
    use super::*;
    use x11rb::{
        connection::Connection as _,
        protocol::{
            Event,
            xproto::{
                Atom, AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode,
                PropertyNotifyEvent, SelectionNotifyEvent, SelectionRequestEvent, WindowClass,
            },
        },
        rust_connection::RustConnection,
        wrapper::ConnectionExt as _,
    };

    const TIMEOUT: Duration = Duration::from_millis(1500);

    fn intern(conn: &RustConnection, name: &[u8]) -> Option<Atom> {
        Some(conn.intern_atom(false, name).ok()?.reply().ok()?.atom)
    }

    pub fn get(primary: bool, mime: &str) -> Option<Vec<u8>> {
        let (conn, screen_num) = RustConnection::connect(None).ok()?;
        let screen = &conn.setup().roots[screen_num];
        let win = conn.generate_id().ok()?;
        conn.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            win,
            screen.root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )
        .ok()?;
        let selection = if primary {
            AtomEnum::PRIMARY.into()
        } else {
            intern(&conn, b"CLIPBOARD")?
        };
        let property = intern(&conn, b"GRAFFITTY_CLIP_PROP")?;
        let incr = intern(&conn, b"INCR")?;

        if mime == "." {
            let targets = intern(&conn, b"TARGETS")?;
            let raw = request(&conn, win, selection, targets, property, incr)?;
            let mut names = Vec::new();
            for chunk in raw.chunks_exact(4) {
                let atom = u32::from_ne_bytes(chunk.try_into().unwrap());
                if let Ok(reply) = conn.get_atom_name(atom).and_then(|c| Ok(c.reply()))
                    && let Ok(reply) = reply
                    && let Ok(s) = std::str::from_utf8(&reply.name)
                {
                    names.push(s.to_owned());
                }
            }
            return Some(normalize_mime_list(names.iter().map(String::as_str)));
        }
        let candidates: Vec<&str> = if mime == "text/plain" {
            vec!["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "STRING"]
        } else {
            vec![mime]
        };
        for candidate in candidates {
            let Some(target) = intern(&conn, candidate.as_bytes()) else {
                continue;
            };
            if let Some(bytes) = request(&conn, win, selection, target, property, incr) {
                return Some(bytes);
            }
        }
        None
    }

    fn request(
        conn: &RustConnection,
        win: u32,
        selection: Atom,
        target: Atom,
        property: Atom,
        incr: Atom,
    ) -> Option<Vec<u8>> {
        conn.delete_property(win, property).ok()?;
        conn.convert_selection(win, selection, target, property, x11rb::CURRENT_TIME)
            .ok()?;
        conn.flush().ok()?;
        let deadline = Instant::now() + TIMEOUT;
        let mut in_incr = false;
        let mut out = Vec::new();
        while Instant::now() < deadline {
            if let Some(event) = conn.poll_for_event().ok()? {
                match event {
                    Event::SelectionNotify(SelectionNotifyEvent {
                        requestor,
                        selection: sel,
                        property: prop,
                        ..
                    }) if requestor == win && sel == selection => {
                        if prop == 0 {
                            return None;
                        }
                        let reply = conn
                            .get_property(true, win, prop, AtomEnum::ANY, 0, (MAX_BYTES / 4) as u32)
                            .ok()?
                            .reply()
                            .ok()?;
                        if reply.type_ == incr {
                            in_incr = true;
                        } else if reply.value.len() <= MAX_BYTES {
                            return Some(reply.value);
                        } else {
                            return None;
                        }
                    }
                    Event::PropertyNotify(PropertyNotifyEvent {
                        window,
                        atom,
                        state,
                        ..
                    }) if in_incr
                        && window == win
                        && atom == property
                        && state == x11rb::protocol::xproto::Property::NEW_VALUE =>
                    {
                        let reply = conn
                            .get_property(true, win, property, AtomEnum::ANY, 0, (MAX_BYTES / 4) as u32)
                            .ok()?
                            .reply()
                            .ok()?;
                        if reply.value.is_empty() {
                            return Some(out);
                        }
                        if out.len() + reply.value.len() > MAX_BYTES {
                            return None;
                        }
                        out.extend_from_slice(&reply.value);
                    }
                    _ => {}
                }
            } else {
                thread::sleep(Duration::from_millis(2));
            }
        }
        None
    }

    struct OwnerSlot {
        stop: Arc<AtomicBool>,
    }

    fn slots() -> &'static Mutex<[Option<OwnerSlot>; 2]> {
        static SLOTS: OnceLock<Mutex<[Option<OwnerSlot>; 2]>> = OnceLock::new();
        SLOTS.get_or_init(|| Mutex::new([None, None]))
    }

    pub fn write(primary: bool, data: &crate::clipboard_core::Data) -> bool {
        let Ok((conn, screen_num)) = RustConnection::connect(None) else {
            return false;
        };
        let screen = &conn.setup().roots[screen_num];
        let Ok(win) = conn.generate_id() else {
            return false;
        };
        if conn
            .create_window(
                x11rb::COPY_DEPTH_FROM_PARENT,
                win,
                screen.root,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_ONLY,
                0,
                &CreateWindowAux::new(),
            )
            .is_err()
        {
            return false;
        }
        let Some(selection) = (if primary {
            Some(AtomEnum::PRIMARY.into())
        } else {
            intern(&conn, b"CLIPBOARD")
        }) else {
            return false;
        };
        let Some(targets_atom) = intern(&conn, b"TARGETS") else {
            return false;
        };
        let Some(timestamp_atom) = intern(&conn, b"TIMESTAMP") else {
            return false;
        };
        let mut offered: BTreeMap<Atom, Arc<Vec<u8>>> = BTreeMap::new();
        for (mime, bytes) in data {
            if let Some(atom) = intern(&conn, mime.as_bytes()) {
                offered.insert(atom, bytes.clone());
            }
            if mime == "text/plain" {
                for alias in [b"UTF8_STRING".as_slice(), b"text/plain;charset=utf-8", b"STRING"] {
                    if let Some(atom) = intern(&conn, alias) {
                        offered.entry(atom).or_insert_with(|| bytes.clone());
                    }
                }
            }
        }
        if conn
            .set_selection_owner(win, selection, x11rb::CURRENT_TIME)
            .is_err()
            || conn.flush().is_err()
        {
            return false;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let idx = usize::from(primary);
        if let Ok(mut guard) = slots().lock() {
            if let Some(old) = guard[idx].replace(OwnerSlot { stop: stop.clone() }) {
                old.stop.store(true, Ordering::Relaxed);
            }
        }
        let _ = thread::Builder::new()
            .name(if primary { "x11-primary" } else { "x11-clipboard" }.into())
            .spawn(move || {
                let mut target_list: Vec<Atom> = vec![targets_atom, timestamp_atom];
                target_list.extend(offered.keys().copied());
                while !stop.load(Ordering::Relaxed) {
                    match conn.poll_for_event() {
                        Ok(Some(Event::SelectionClear(ev))) if ev.selection == selection => break,
                        Ok(Some(Event::SelectionRequest(req))) if req.selection == selection => {
                            serve_request(&conn, req, targets_atom, timestamp_atom, &target_list, &offered);
                        }
                        Ok(Some(_)) => {}
                        Ok(None) => thread::sleep(Duration::from_millis(8)),
                        Err(_) => break,
                    }
                }
            });
        true
    }

    fn serve_request(
        conn: &RustConnection,
        req: SelectionRequestEvent,
        targets_atom: Atom,
        timestamp_atom: Atom,
        target_list: &[Atom],
        offered: &BTreeMap<Atom, Arc<Vec<u8>>>,
    ) {
        let property = if req.property == 0 { req.target } else { req.property };
        let ok = if req.target == targets_atom {
            conn.change_property32(
                PropMode::REPLACE,
                req.requestor,
                property,
                AtomEnum::ATOM,
                target_list,
            )
            .is_ok()
        } else if req.target == timestamp_atom {
            conn.change_property32(
                PropMode::REPLACE,
                req.requestor,
                property,
                AtomEnum::INTEGER,
                &[req.time],
            )
            .is_ok()
        } else if let Some(bytes) = offered.get(&req.target) {
            conn.change_property8(PropMode::REPLACE, req.requestor, property, req.target, bytes)
                .is_ok()
        } else {
            false
        };
        let notify = SelectionNotifyEvent {
            response_type: x11rb::protocol::xproto::SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: req.time,
            requestor: req.requestor,
            selection: req.selection,
            target: req.target,
            property: if ok { property } else { 0 },
        };
        let _ = conn.send_event(false, req.requestor, EventMask::NO_EVENT, notify);
        let _ = conn.flush();
    }
}
