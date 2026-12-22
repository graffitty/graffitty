use std::borrow::Cow;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use schemars::{JsonSchema, json_schema};

/// OpenType variation axis settings (`(4-char tag, finite coordinate value)`)
/// applied to a variable font.
#[derive(Default, Clone)]
pub struct FontVariations(pub Arc<Vec<(String, f32)>>);

impl FontVariations {
    /// Returns the list of `(tag, value)` variation axis settings.
    pub fn tag_value_list(&self) -> &[(String, f32)] {
        self.0.as_slice()
    }

    /// Returns whether no variation axes are configured.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

fn canonical_bits(v: f32) -> u32 {
    // Normalize -0.0 to +0.0 so PartialEq, Eq, and Hash agree.
    (v + 0.0).to_bits()
}

impl PartialEq for FontVariations {
    fn eq(&self, other: &Self) -> bool {
        self.0.len() == other.0.len()
            && self
                .0
                .iter()
                .zip(other.0.iter())
                .all(|((ta, va), (tb, vb))| ta == tb && canonical_bits(*va) == canonical_bits(*vb))
    }
}

impl Eq for FontVariations {}

impl Hash for FontVariations {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.len().hash(state);
        for (tag, value) in self.tag_value_list() {
            tag.hash(state);
            canonical_bits(*value).hash(state);
        }
    }
}

impl std::fmt::Debug for FontVariations {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut debug = f.debug_struct("FontVariations");
        for (tag, value) in self.tag_value_list() {
            debug.field(tag, value);
        }
        debug.finish()
    }
}

impl<'de> serde::Deserialize<'de> for FontVariations {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        use serde::de::{MapAccess, Visitor};
        use std::fmt;

        struct FontVariationsVisitor;

        impl<'de> Visitor<'de> for FontVariationsVisitor {
            type Value = FontVariations;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a map of OpenType font variation axes")
            }

            fn visit_map<M>(self, mut access: M) -> Result<Self::Value, M::Error>
            where
                M: MapAccess<'de>,
            {
                let mut list = Vec::new();
                while let Some((key, value)) = access.next_entry::<String, Option<f64>>()? {
                    if !is_valid_variation_tag(&key) {
                        log::error!("Incorrect font variation tag: {}", key);
                        continue;
                    }
                    if let Some(value) = value {
                        let value = value as f32;
                        if value.is_finite() {
                            list.push((key, value));
                        } else {
                            log::error!(
                                "Non-finite font variation value {} for axis {}",
                                value,
                                key
                            );
                        }
                    }
                }
                Ok(FontVariations(Arc::new(list)))
            }
        }

        deserializer.deserialize_map(FontVariationsVisitor)
    }
}

impl serde::Serialize for FontVariations {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeMap;

        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (tag, value) in self.tag_value_list() {
            map.serialize_entry(tag, value)?;
        }
        map.end()
    }
}

impl JsonSchema for FontVariations {
    fn schema_name() -> Cow<'static, str> {
        "FontVariations".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        json_schema!({
            "type": "object",
            "patternProperties": {
                "^[ -~]{4}$": {
                    "type": "number"
                }
            },
            "additionalProperties": false
        })
    }
}

fn is_valid_variation_tag(tag: &str) -> bool {
    tag.len() == 4 && tag.bytes().all(|b| (0x20..=0x7e).contains(&b))
}
