use super::Provider;
/// How every "no key is configured" error starts; a client offers its own key then.
pub(super) const NO_KEY: &str = "Microphone transcription has no server API key configured.";
pub fn select(
    candidates: &[(String, Provider)],
    lookup: impl Fn(&str, Option<&str>) -> Result<Option<String>, String>,
) -> Result<(String, Provider, String), String> {
    for (name, config) in candidates {
        if let Some(key) = lookup(super::default_key(name), config.credential.as_deref())?
            .filter(|key| !key.trim().is_empty())
        {
            if key.len() > 8192 || key.chars().any(char::is_control) {
                return Err(format!(
                    "The server API key in {} is malformed. Replace it in the server environment or credential source in secrets.toml, then restart the server.",
                    config
                        .credential
                        .as_deref()
                        .unwrap_or(super::default_key(name))
                ));
            }
            return Ok((name.clone(), config.clone(), key));
        }
    }
    let names: Vec<_> = candidates
        .iter()
        .map(|(n, c)| c.credential.as_deref().unwrap_or(super::default_key(n)))
        .collect();
    Err(format!(
        "{NO_KEY} Set {} in the Graffitty server's environment or credential source in secrets.toml, then restart the server. Provider settings are in server.toml; no API key is needed on this device.",
        names.join(" or ")
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_missing_key_error_starts_with_the_prefix_clients_are_told_about() {
        let config = super::super::Config::default();
        let candidates = vec![("openai".to_string(), config.providers["openai"].clone())];
        let missing = select(&candidates, |_, _| Ok(None)).unwrap_err();
        assert!(missing.starts_with(NO_KEY), "{missing}");
        // A key that exists but is unusable is a different problem.
        let malformed = select(&candidates, |_, _| Ok(Some("bad\nkey".into()))).unwrap_err();
        assert!(!malformed.starts_with(NO_KEY), "{malformed}");
    }
}
