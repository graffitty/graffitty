//! A private scenery world's own settings (`[worlds.<id>]`): weather, lighting and the
//! order of its spaces. Matches the Graffitty world's settings field for field, with
//! its defaults and messages. Frontends type-check their config format, then call
//! [`LandscapeSettings::validate`].

/// Weather kinds the hill can show.
pub const WEATHER_KINDS: [&str; 3] = ["none", "snow", "rain"];

/// The highest space number `surface_order` may name.
pub const MAX_SPACE: i64 = 10;

/// Falling snow or rain over the hill.
#[derive(Clone, Debug, PartialEq)]
pub struct Weather {
    /// One of [`WEATHER_KINDS`].
    pub kind: String,
    /// 0 to 10.
    pub intensity: f32,
    /// 0 to 1.
    pub opacity: f32,
}

impl Default for Weather {
    fn default() -> Self {
        Self { kind: "snow".into(), intensity: 1.4, opacity: 0.4 }
    }
}

/// `scene.lighting` options.
#[derive(Clone, Debug, PartialEq)]
pub struct Lighting {
    /// 0 to 10.
    pub strength: f32,
    /// 0 to `maximum`.
    pub minimum: f32,
    /// 0 to 10.
    pub maximum: f32,
}

impl Default for Lighting {
    fn default() -> Self {
        Self { strength: 0.6, minimum: 0., maximum: 1.4 }
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct LandscapeSettings {
    pub weather: Weather,
    pub lighting: Lighting,
    /// One-based space numbers shown first; the rest follow in authored order.
    pub surface_order: Vec<i64>,
}

/// script's `%s` for a float: whole numbers keep `.0`.
fn gd_float(value: f32) -> String {
    if value.is_nan() { "nan".into() } else { format!("{value:?}") }
}

impl LandscapeSettings {
    /// The Graffitty world settings' own validation errors, in the order and
    /// wording. Ranges are checked only once `surface_order` is valid.
    pub fn validate(&self) -> Vec<String> {
        let mut errors = Vec::new();
        let mut seen = Vec::new();
        for &number in &self.surface_order {
            if !(1..=MAX_SPACE).contains(&number) {
                errors.push(format!("surface_order entries must be between 1 and {MAX_SPACE}"));
            }
            if seen.contains(&number) {
                errors.push("surface_order must not repeat a space".into());
            }
            seen.push(number);
        }
        if !errors.is_empty() {
            return errors;
        }
        let (weather, lighting) = (&self.weather, &self.lighting);
        let max = gd_float(lighting.maximum);
        for (name, value, low, high, label) in [
            ("weather.intensity", weather.intensity, 0., 10., "10".to_owned()),
            ("weather.opacity", weather.opacity, 0., 1., "1".to_owned()),
            ("lighting.strength", lighting.strength, 0., 10., "10".to_owned()),
            ("lighting.minimum", lighting.minimum, 0., lighting.maximum, max),
            ("lighting.maximum", lighting.maximum, 0., 10., "10".to_owned()),
        ] {
            if !value.is_finite() || value < low || value > high {
                errors.push(format!("{name} must be between 0 and {label}"));
            }
        }
        if !WEATHER_KINDS.contains(&weather.kind.as_str()) {
            errors.push("Invalid weather.kind".into());
        }
        errors
    }

    /// Zero-based indices of `count` spaces: valid `surface_order` numbers
    /// first, without repeats, then the others in authored order.
    pub fn ordered_space_indices(&self, count: usize) -> Vec<usize> {
        let mut result = Vec::with_capacity(count);
        for &number in &self.surface_order {
            if let Ok(number) = usize::try_from(number)
                && (1..=count).contains(&number)
                && !result.contains(&(number - 1))
            {
                result.push(number - 1);
            }
        }
        for index in 0..count {
            if !result.contains(&index) {
                result.push(index);
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_reference_and_are_valid() {
        let settings = LandscapeSettings::default();
        assert_eq!(settings.weather, Weather { kind: "snow".into(), intensity: 1.4, opacity: 0.4 });
        assert_eq!(settings.lighting, Lighting { strength: 0.6, minimum: 0., maximum: 1.4 });
        assert!(settings.surface_order.is_empty());
        assert!(settings.validate().is_empty());
    }

    #[test]
    fn out_of_range_values_report_reference_messages() {
        let mut settings = LandscapeSettings::default();
        settings.weather = Weather { kind: "hail".into(), intensity: 11., opacity: f32::NAN };
        settings.lighting = Lighting { strength: -1., minimum: 2., maximum: 1.4 };
        assert_eq!(
            settings.validate(),
            [
                "weather.intensity must be between 0 and 10",
                "weather.opacity must be between 0 and 1",
                "lighting.strength must be between 0 and 10",
                "lighting.minimum must be between 0 and 1.4",
                "Invalid weather.kind",
            ]
        );
        settings = LandscapeSettings::default();
        settings.lighting = Lighting { strength: 0.6, minimum: 3., maximum: 2. };
        assert_eq!(settings.validate(), ["lighting.minimum must be between 0 and 2.0"]);
        settings.lighting.maximum = 12.;
        assert_eq!(settings.validate(), ["lighting.maximum must be between 0 and 10"]);
    }

    #[test]
    fn a_bad_surface_order_is_reported_before_ranges() {
        let settings = LandscapeSettings {
            surface_order: vec![0, 3, 3, 11],
            weather: Weather { kind: "hail".into(), ..Weather::default() },
            ..LandscapeSettings::default()
        };
        assert_eq!(
            settings.validate(),
            [
                "surface_order entries must be between 1 and 10",
                "surface_order must not repeat a space",
                "surface_order entries must be between 1 and 10",
            ]
        );
    }

    #[test]
    fn spaces_follow_surface_order_then_authored_order() {
        let settings = LandscapeSettings { surface_order: vec![3, 1, 9], ..LandscapeSettings::default() };
        assert_eq!(settings.ordered_space_indices(4), [2, 0, 1, 3]);
        assert_eq!(LandscapeSettings::default().ordered_space_indices(3), [0, 1, 2]);
        assert!(LandscapeSettings::default().ordered_space_indices(0).is_empty());
    }
}

/// Preserve the authored horizontal framing when the viewport rotates.
pub fn vertical_fov(horizontal: f32, aspect: f32) -> f32 {
    2.0 * ((horizontal * 0.5).tan() / aspect).atan()
}

#[test]
fn horizontal_framing_survives_rotation() {
    let horizontal = 1.36;
    for aspect in [0.5, 1.0, 2.0] {
        let vertical = vertical_fov(horizontal, aspect);
        assert!(((vertical * 0.5).tan() * aspect - (horizontal * 0.5).tan()).abs() < 1e-5);
    }
}
