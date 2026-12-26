//! Graffitty: the desktop's own scale. A monitor's millimeters describe
//! hardware, not what the user chose. GNOME also mixes text zoom into its
//! Xft DPI, which is taken out here.
use x11rb::{protocol::xproto::ConnectionExt as _, xcb_ffi::XCBConnection};

fn positive(value: Option<&str>) -> Option<f64> {
    value?.trim().parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.)
}

/// `GDK_SCALE` replaces the desktop's scale. `GDK_DPI_SCALE` and Qt's
/// multiply it: with all of GDK's 2, 0.5 and 192 DPI, GTK draws at 2.
fn scale(gdk: Option<&str>, gdk_dpi: Option<&str>, qt: Option<&str>, desktop: impl FnOnce() -> f64) -> f64 {
    let (gdk, gdk_dpi) = (positive(gdk), positive(gdk_dpi));
    match (gdk, gdk_dpi) {
        (Some(scale), None) => return scale,
        (scale, Some(dpi)) => return scale.unwrap_or(1.) * dpi * desktop(),
        (None, None) => {}
    }
    desktop() * positive(qt).unwrap_or(1.)
}

#[derive(Default)]
struct XSettings {
    window_scale: Option<f64>,
    xft_dpi: Option<f64>,
}

impl XSettings {
    fn device_scale(&self, resource_dpi: Option<f64>, text_scale: f64) -> Option<f64> {
        let from_dpi = |dpi: f64| dpi / (96. * text_scale);
        self.xft_dpi.map(from_dpi).or(self.window_scale).or_else(|| resource_dpi.map(from_dpi))
    }

    /// XSETTINGS v1: records on four-byte boundaries, in the manager's byte
    /// order. Strings and colors are skipped whole.
    fn parse(data: &[u8]) -> Option<Self> {
        let little = match data.first()? {
            0 => true,
            1 => false,
            _ => return None,
        };
        let u32_at = |bytes: &[u8]| -> Option<u32> {
            let bytes = bytes.get(..4)?.try_into().ok()?;
            Some(if little { u32::from_le_bytes(bytes) } else { u32::from_be_bytes(bytes) })
        };
        let count = u32_at(data.get(8..)?)?;
        let mut records = data.get(12..)?;
        let mut result = Self::default();
        for _ in 0..count {
            let kind = *records.first()?;
            let len = records.get(2..4)?.try_into().ok()?;
            let len = usize::from(if little { u16::from_le_bytes(len) } else { u16::from_be_bytes(len) });
            let name = records.get(4..4 + len)?;
            records = records.get(8 + len.next_multiple_of(4)..)?;
            let size = match kind {
                0 => {
                    let value = u32_at(records)? as i32;
                    if value > 0 {
                        match name {
                            b"Gdk/WindowScalingFactor" => result.window_scale = Some(f64::from(value)),
                            b"Xft/DPI" => result.xft_dpi = Some(f64::from(value) / 1024.),
                            _ => {}
                        }
                    }
                    4
                }
                1 => 4usize.checked_add(usize::try_from(u32_at(records)?).ok()?.checked_next_multiple_of(4)?)?,
                2 => 8,
                _ => return None,
            };
            records = records.get(size..)?;
        }
        Some(result)
    }

    /// What the running settings manager publishes; nothing without one.
    fn read(connection: &XCBConnection, screen: usize) -> Option<Self> {
        let atom = |name: &str| Some(connection.intern_atom(true, name.as_bytes()).ok()?.reply().ok()?.atom).filter(|a| *a != 0);
        let owner = connection.get_selection_owner(atom(&format!("_XSETTINGS_S{screen}"))?).ok()?.reply().ok()?.owner;
        let setting = atom("_XSETTINGS_SETTINGS")?;
        let reply = connection.get_property(false, owner, setting, setting, 0, 262_144).ok()?.reply().ok()?;
        Self::parse(&reply.value)
    }
}

fn gnome_setting(key: &str) -> Option<f64> {
    let session = std::env::var("XDG_CURRENT_DESKTOP").ok()?;
    if !session.split(':').any(|s| s.eq_ignore_ascii_case("GNOME")) {
        return None;
    }
    #[allow(clippy::disallowed_methods, reason = "once, before the first window")]
    let output = std::process::Command::new("gsettings").args(["get", "org.gnome.desktop.interface", key]).output().ok()?;
    if !output.status.success() {
        return None;
    }
    positive(std::str::from_utf8(&output.stdout).ok()?.split_whitespace().last())
}

/// The scale the desktop asks for; 1 when it asks for none.
pub(super) fn desktop_scale(connection: &XCBConnection, resource_dpi: Option<f32>, screen: usize) -> f32 {
    let variable = |name| std::env::var(name).ok();
    let asked = scale(
        variable("GDK_SCALE").as_deref(),
        variable("GDK_DPI_SCALE").as_deref(),
        variable("QT_SCALE_FACTOR").as_deref(),
        || {
            let resource = resource_dpi.map(f64::from).filter(|dpi| dpi.is_finite() && *dpi > 0.);
            XSettings::read(connection, screen)
                .unwrap_or_default()
                .device_scale(resource, gnome_setting("text-scaling-factor").unwrap_or(1.))
                .or_else(|| gnome_setting("scaling-factor"))
                .unwrap_or(1.)
        },
    );
    asked as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logical_dpi_and_toolkit_overrides() {
        let desktop = || XSettings::default().device_scale(Some(192.), 1.).unwrap();
        assert_eq!(scale(None, None, None, desktop), 2.);
        assert_eq!(scale(Some("2"), None, None, desktop), 2.);
        assert_eq!(scale(Some("2"), Some("0.5"), Some("2"), desktop), 2.);
        assert_eq!(scale(None, Some("0.75"), None, desktop), 1.5);
        assert_eq!(scale(Some("nan"), Some("0"), Some("1.25"), desktop), 2.5);
    }

    #[test]
    fn xsettings_fixed_point_dpi_and_separate_gnome_text_zoom() {
        for little in [false, true] {
            let word = |n: u32| if little { n.to_le_bytes() } else { n.to_be_bytes() };
            let mut data = vec![0; 8];
            data[0] = u8::from(!little);
            data.extend(word(1));
            data.extend(if little { [0, 0, 7, 0] } else { [0, 0, 0, 7] });
            data.extend(b"Xft/DPI\0");
            data.extend(word(0));
            data.extend(word(240 * 1024));
            let mut settings = XSettings::parse(&data).unwrap();
            assert_eq!(settings.device_scale(Some(96.), 1.25), Some(2.));
            settings.window_scale = Some(1.5);
            assert_eq!(settings.device_scale(None, 1.25), Some(2.));
            settings.xft_dpi = None;
            assert_eq!(settings.device_scale(None, 1.25), Some(1.5));
            assert!(XSettings::parse(&data[..data.len() - 1]).is_none());
        }
    }
}
