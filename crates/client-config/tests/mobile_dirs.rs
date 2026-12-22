use graffitty_client_config::config::Dirs;
use std::path::Path;

#[test]
fn mobile_dirs_expand_private_paths_and_keep_cache_separate() {
    for (support, cache) in [
        ("Library/Application Support", "Library/Caches"),
        ("files", "cache"),
    ] {
        let dirs = Dirs::mobile("home".into(), Path::new(support), cache.into());
        for kind in ["config", "data", "state"] {
            assert_eq!(
                dirs.expand(&format!("%({kind})")).unwrap(),
                format!("{support}/{kind}")
            );
        }
        assert_eq!(dirs.expand("%(cache)").unwrap(), cache);
    }
}
