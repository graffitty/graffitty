use std::path::PathBuf;

pub fn root() -> PathBuf {
    std::env::var_os("GRAFFITTY_CHECKPOINT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("XDG_STATE_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| {
                    PathBuf::from(
                        graffitty_protocol::home_env()
                            .or_else(|| std::env::var_os("USERPROFILE"))
                            .unwrap_or_default(),
                    )
                    .join(".local/state")
                })
                .join("graffitty/checkpoints")
        })
}
pub fn directory(tag: &str) -> Result<PathBuf, std::io::Error> {
    if tag.is_empty() || tag.len() > 100 || tag.chars().any(char::is_control) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "tag must contain 1–100 printable bytes",
        ));
    }
    // Hex is injective even on case-insensitive filesystems; never interpret tag as a path.
    Ok(root().join(
        tag.as_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
    ))
}
