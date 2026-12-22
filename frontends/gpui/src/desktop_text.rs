//! Linux: GNOME's text-scaling factor scales UI text, not the terminal
//! (Godot's DesktopText.install, ClientConfig.linux_text_scale).

/// Sets [`gpui::UiTextScale`] when the desktop scales text.
pub(crate) fn install(cx: &mut gpui::App) {
    let factor = factor();
    if factor != 1. {
        cx.set_global(gpui::UiTextScale(factor));
    }
}

#[cfg(target_os = "linux")]
fn factor() -> f32 {
    gnome_setting("text-scaling-factor").unwrap_or(1.)
}

#[cfg(not(target_os = "linux"))]
fn factor() -> f32 {
    1.
}

/// x11_scale.gnome_setting: `gsettings get org.gnome.desktop.interface
/// <key>`, in a GNOME session only.
#[cfg(target_os = "linux")]
fn gnome_setting(key: &str) -> Option<f32> {
    if !gnome(&std::env::var("XDG_CURRENT_DESKTOP").ok()?) {
        return None;
    }
    let output = std::process::Command::new("gsettings").args(["get", "org.gnome.desktop.interface", key]).output().ok()?;
    if !output.status.success() {
        return None;
    }
    positive(std::str::from_utf8(&output.stdout).ok()?)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn gnome(session: &str) -> bool {
    session.split(':').any(|s| s.eq_ignore_ascii_case("GNOME"))
}

/// The last word of gsettings' answer (`1.25`, `double 1.25`), when a
/// finite positive number.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn positive(output: &str) -> Option<f32> {
    output.split_whitespace().last()?.parse::<f32>().ok().filter(|n| n.is_finite() && *n > 0.)
}

#[cfg(test)]
mod tests {
    #[test]
    fn gsettings_answers_a_positive_factor() {
        assert_eq!(super::positive("1.25\n"), Some(1.25));
        assert_eq!(super::positive("double 1.5"), Some(1.5));
        assert_eq!(super::positive("0.0"), None);
        assert_eq!(super::positive("nan"), None);
        assert_eq!(super::positive(""), None);
    }

    #[test]
    fn only_a_gnome_session_asks() {
        assert!(super::gnome("ubuntu:GNOME"));
        assert!(super::gnome("gnome"));
        assert!(!super::gnome("KDE"));
    }
}
