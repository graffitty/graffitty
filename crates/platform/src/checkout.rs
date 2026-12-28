//! The source checkout a development build came from.
use std::path::PathBuf;

/// A release names its version when it is built. It has no checkout, so it does
/// not carry the folders of the computer that built it.
const MANIFEST: Option<&str> = match option_env!("GRAFFITTY_BUILD_VERSION") {
    Some(_) => None,
    None => Some(env!("CARGO_MANIFEST_DIR")),
};

pub fn checkout() -> Option<PathBuf> {
    Some(PathBuf::from(MANIFEST?).parent()?.parent()?.to_path_buf())
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_development_build_has_a_checkout() {
        let checkout = super::checkout();
        assert_eq!(checkout.is_none(), option_env!("GRAFFITTY_BUILD_VERSION").is_some());
        assert!(checkout.is_none_or(|path| path.join("mise.toml").is_file()));
    }
}
