//! The settings a world declares in `world.json`, and their values.
//!
//! ```json
//! "settings": {
//!   "fog.density": { "type": "number", "default": 0.3, "min": 0, "max": 1 },
//!   "time": { "type": "string", "default": "day", "choices": ["day", "night"] }
//! }
//! ```
//!
//! A dotted key is a key inside a table: `[worlds.<id>.fog] density = 0.5`.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Keys every world may use in `[worlds.<id>]`; Graffitty reads them itself.
const RESERVED: [&str; 13] = [
    "terminal", "terminal_window", "tab_switch", "session_switch", "backdrop", "render_scale", "motion_render_scale",
    "backdrop_dof", "sheet", "window", "weather", "lighting", "surface_order",
];
const MAX_SETTINGS: usize = 64;
const MAX_CHOICES: usize = 64;
const MAX_KEY: usize = 128;
/// Bytes in a string value.
const MAX_TEXT: usize = 1024;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Boolean,
    Integer,
    Number,
    String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(untagged)]
pub enum Value {
    Boolean(bool),
    Integer(i64),
    Number(f64),
    String(String),
}

impl Value {
    fn number(&self) -> Option<f64> {
        match self {
            Self::Integer(value) => Some(*value as f64),
            Self::Number(value) => Some(*value),
            _ => None,
        }
    }
}

impl std::fmt::Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Boolean(value) => value.fmt(f),
            Self::Integer(value) => value.fmt(f),
            Self::Number(value) => value.fmt(f),
            Self::String(value) => write!(f, "{value:?}"),
        }
    }
}

/// Every declared setting's value, by dotted key.
pub type Values = BTreeMap<String, Value>;

/// One declared setting.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    #[serde(rename = "type")]
    pub kind: Kind,
    pub default: Value,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    #[serde(default)]
    pub choices: Vec<Value>,
}

impl Setting {
    /// `value` as this setting's type, or what it must be instead.
    pub fn accept(&self, value: &Value) -> Result<Value, String> {
        let value = match (self.kind, value) {
            (Kind::Boolean, Value::Boolean(_)) | (Kind::Integer, Value::Integer(_)) | (Kind::String, Value::String(_)) => value.clone(),
            (Kind::Number, value) if value.number().is_some_and(f64::is_finite) => Value::Number(value.number().unwrap()),
            (Kind::Boolean, _) => return Err("must be true or false".into()),
            (Kind::Integer, _) => return Err("must be a whole number".into()),
            (Kind::Number, _) => return Err("must be a number".into()),
            (Kind::String, _) => return Err("must be a string".into()),
        };
        if matches!(&value, Value::String(text) if text.len() > MAX_TEXT) {
            return Err(format!("must be at most {MAX_TEXT} bytes"));
        }
        if let Some(number) = value.number() {
            match (self.min.filter(|min| number < *min), self.max.filter(|max| number > *max), self.min, self.max) {
                (None, None, ..) => {}
                (.., Some(min), Some(max)) => return Err(format!("must be between {min} and {max}")),
                (.., Some(min), None) => return Err(format!("must be at least {min}")),
                (.., max) => return Err(format!("must be at most {}", max.unwrap_or_default())),
            }
        }
        let same = |choice: &Value| match (choice.number(), value.number()) {
            (Some(a), Some(b)) => a == b,
            _ => *choice == value,
        };
        if !self.choices.is_empty() && !self.choices.iter().any(same) {
            let choices: Vec<_> = self.choices.iter().map(Value::to_string).collect();
            return Err(format!("must be one of {}", choices.join(", ")));
        }
        Ok(value)
    }

    fn validate(&self) -> Result<(), String> {
        let numeric = matches!(self.kind, Kind::Integer | Kind::Number);
        if !numeric && (self.min.is_some() || self.max.is_some()) {
            return Err("min and max need a number or integer".into());
        }
        if self.min.zip(self.max).is_some_and(|(min, max)| min > max) {
            return Err("min is above max".into());
        }
        if self.choices.len() > MAX_CHOICES {
            return Err(format!("has more than {MAX_CHOICES} choices"));
        }
        for choice in &self.choices {
            self.accept(choice).map_err(|error| format!("choice {choice} {error}"))?;
        }
        self.accept(&self.default).map(drop).map_err(|error| format!("default {error}"))
    }
}

/// `world.json`'s `settings`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(transparent)]
pub struct Settings(BTreeMap<String, Setting>);

impl Settings {
    pub fn get(&self, key: &str) -> Option<&Setting> {
        self.0.get(key)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Setting)> {
        self.0.iter().map(|(key, setting)| (key.as_str(), setting))
    }

    /// Whether `table` holds declared settings: `fog` in `fog.density`.
    pub fn has_table(&self, table: &str) -> bool {
        self.0.keys().any(|key| key.strip_prefix(table).is_some_and(|rest| rest.starts_with('.')))
    }

    /// Checks the declaration itself.
    pub fn validate(&self) -> Result<(), String> {
        if self.0.len() > MAX_SETTINGS {
            return Err(format!("more than {MAX_SETTINGS} settings"));
        }
        for (key, setting) in &self.0 {
            // The keys a `SetWorldSetting` menu entry can name.
            let part = |part: &str| {
                part.starts_with(|c: char| c.is_ascii_lowercase())
                    && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            };
            if key.len() > MAX_KEY || !key.split('.').all(part) {
                return Err(format!("setting {key:?} must be a dotted lowercase key such as \"fog.density\""));
            }
            if RESERVED.contains(&key.split('.').next().unwrap_or_default()) {
                return Err(format!("setting {key:?} uses a name Graffitty reads itself"));
            }
            if self.has_table(key) {
                return Err(format!("setting {key:?} is also a table of settings"));
            }
            setting.validate().map_err(|error| format!("setting {key:?} {error}"))?;
        }
        Ok(())
    }

    /// Every setting's value: the accepted one of `chosen`, else its default.
    pub fn resolve(&self, chosen: &Values) -> Values {
        self.0.iter().map(|(key, setting)| {
            let default = || setting.accept(&setting.default).unwrap_or_else(|_| setting.default.clone());
            (key.clone(), chosen.get(key).and_then(|value| setting.accept(value).ok()).unwrap_or_else(default))
        }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setting(kind: Kind, default: Value) -> Setting {
        Setting { kind, default, min: None, max: None, choices: Vec::new() }
    }

    fn settings(list: Vec<(&str, Setting)>) -> Settings {
        Settings(list.into_iter().map(|(key, setting)| (key.to_owned(), setting)).collect())
    }

    #[test]
    fn values_are_checked_by_type_range_and_choices() {
        let density = Setting { min: Some(0.), max: Some(1.), ..setting(Kind::Number, Value::Number(0.3)) };
        assert_eq!(density.accept(&Value::Integer(1)), Ok(Value::Number(1.)));
        assert_eq!(density.accept(&Value::Number(1.5)), Err("must be between 0 and 1".into()));
        assert_eq!(density.accept(&Value::Number(f64::NAN)), Err("must be a number".into()));
        let count = Setting { min: Some(1.), ..setting(Kind::Integer, Value::Integer(2)) };
        assert_eq!(count.accept(&Value::Number(2.)), Err("must be a whole number".into()));
        assert_eq!(count.accept(&Value::Integer(0)), Err("must be at least 1".into()));
        let few = Setting { max: Some(3.), ..setting(Kind::Integer, Value::Integer(2)) };
        assert_eq!(few.accept(&Value::Integer(4)), Err("must be at most 3".into()));
        let text = |text: &str| Value::String(text.into());
        let time = Setting { choices: vec![text("day"), text("night")], ..setting(Kind::String, text("day")) };
        assert_eq!(time.accept(&text("night")), Ok(text("night")));
        assert_eq!(time.accept(&text("dusk")), Err("must be one of \"day\", \"night\"".into()));
        assert_eq!(time.accept(&Value::Boolean(true)), Err("must be a string".into()));
    }

    #[test]
    fn a_declaration_must_have_usable_keys_and_defaults() {
        let on = || setting(Kind::Boolean, Value::Boolean(true));
        assert_eq!(settings(vec![("lanterns", on()), ("fog.density_2", setting(Kind::Number, Value::Integer(1)))]).validate(), Ok(()));
        for key in ["", "Fog", "fog..density", "fog.", "2nd", "fog-density", "weather.kind", "terminal.font_size", "window"] {
            assert!(settings(vec![(key, on())]).validate().is_err(), "{key}");
        }
        assert!(settings(vec![("fog", on()), ("fog.density", on())]).validate().is_err());
        for bad in [
            setting(Kind::Boolean, Value::Integer(1)),
            Setting { min: Some(0.), ..on() },
            Setting { min: Some(2.), max: Some(1.), ..setting(Kind::Number, Value::Number(1.5)) },
            Setting { choices: vec![Value::Integer(1)], ..setting(Kind::Integer, Value::Integer(2)) },
            Setting { choices: vec![Value::Boolean(true)], ..setting(Kind::Integer, Value::Integer(2)) },
        ] {
            assert!(settings(vec![("a", bad.clone())]).validate().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn unaccepted_and_undeclared_values_leave_the_defaults() {
        let declared = settings(vec![("size", Setting { max: Some(5.), ..setting(Kind::Number, Value::Integer(2)) }), ("on", setting(Kind::Boolean, Value::Boolean(false)))]);
        let chosen = Values::from([("size".into(), Value::Integer(9)), ("on".into(), Value::Boolean(true)), ("old".into(), Value::Integer(1))]);
        assert_eq!(declared.resolve(&chosen), Values::from([("size".into(), Value::Number(2.)), ("on".into(), Value::Boolean(true))]));
    }
}
