//! Asks in the terminal for the password of a server that has its own. Such a
//! server sends no sign-in token over SSH.
use super::Error;
use graffitty_transport::client::{load_connections, rejected_login};
use std::{io::IsTerminal, path::Path};

const ATTEMPTS: usize = 3;

/// Only the app can read the password it saved, so it signs in by itself then.
pub(super) fn can_ask(host: &str, stdio: bool, no_gui: bool) -> bool {
    !stdio && std::io::stdin().is_terminal()
        && (no_gui || !graffitty_protocol::server_state_directory()
            .is_some_and(|state| saved_in_app(&state.join("remote-connections.json"), host)))
}

fn saved_in_app(path: &Path, host: &str) -> bool {
    let url = format!("ssh://{host}");
    load_connections(path).is_ok_and(|saved| saved.iter().any(|entry| entry.url == url && entry.remember))
}

/// Asks until the server accepts the password, three times at most.
pub(super) fn ask(host: &str, url: &str) -> Result<String, Error> {
    for attempt in 1..=ATTEMPTS {
        let password = rpassword::prompt_password(format!("Graffitty password for {host}: "))?;
        if password.is_empty() { return Err("No password entered".into()); }
        match graffitty_transport::authenticate(url, &password, None) {
            Ok(_) => return Ok(password),
            Err(error) if rejected_login(&error) && attempt < ATTEMPTS => eprintln!("Wrong password. Try again."),
            Err(error) if rejected_login(&error) => return Err("Wrong password".into()),
            Err(error) => return Err(error.to_string().into()),
        }
    }
    unreachable!("the last attempt returns")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_password_saved_for_this_host_is_left_to_the_app() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("remote-connections.json");
        assert!(!saved_in_app(&path, "box"));
        std::fs::write(&path, r#"[{"name":"","url":"ssh://box","remember":true},{"name":"","url":"ssh://other","remember":false}]"#).unwrap();
        assert!(saved_in_app(&path, "box"));
        assert!(!saved_in_app(&path, "other"));
        assert!(!saved_in_app(&path, "new"));
    }
}
