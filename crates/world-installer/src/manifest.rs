use graffitty_world_core::settings::Settings;
use crate::{MAX_CUSTOM_ID, custom_id, id_shape, invalid};
use js_semver::{Range, Version};
use serde::Deserialize;
use std::{
    fs,
    io::{self, Read},
    path::Path,
};

pub(crate) const LIMIT: u64 = 64 * 1024;

/// Metadata shared by personal ZIP imports and installed worlds.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    engines: Engines,
    #[serde(default = "default_thumbnail")]
    pub thumbnail: String,
    #[serde(default, deserialize_with = "parse_presets")]
    pub presets: Vec<Preset>,
    /// What the world reads from its `[worlds.<id>]` table.
    #[serde(default)]
    pub settings: Settings,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    pub id: String,
    pub name: String,
    pub entry: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct Engines {
    graffitty: String,
}

fn parse_presets<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Vec<Preset>, D::Error> {
    let presets = Vec::<Preset>::deserialize(input).map_err(|e| serde::de::Error::custom(format!("invalid presets: {e}")))?;
    if presets.is_empty() {
        return Err(serde::de::Error::custom("empty presets"));
    }
    Ok(presets)
}

fn default_thumbnail() -> String {
    "thumbnail.jpg".into()
}

impl Manifest {
    pub(crate) fn parse(bytes: &[u8]) -> io::Result<Self> {
        Self::parse_for(bytes, None)
    }

    pub(crate) fn parse_for(bytes: &[u8], catalog: Option<&str>) -> io::Result<Self> {
        if bytes.len() as u64 > LIMIT {
            return Err(invalid("world.json exceeds 64 KiB"));
        }
        let data: Self = serde_json::from_slice(bytes)
            .map_err(|e| invalid(format!("invalid world.json: {e}")))?;
        data.validate(catalog)?;
        Ok(data)
    }

    pub(crate) fn validate(&self, catalog: Option<&str>) -> io::Result<()> {
        let data = self;
        if !id_shape(&data.id) {
            return Err(invalid(format!(
                "world.json id must be 1 to {MAX_CUSTOM_ID} lowercase letters, digits and inner hyphens"
            )));
        }
        if let Some(id) = catalog {
            if id != data.id {
                return Err(invalid("world.json id does not match catalog"));
            }
        } else if !custom_id(&data.id) {
            return Err(invalid(format!("world.json: {} is reserved", data.id)));
        }
        if data.name.trim().is_empty() || data.name.chars().any(char::is_control) {
            return Err(invalid("invalid world.json name"));
        }
        if !Version::parse(&data.version).is_ok_and(|v| v.to_string() == data.version) {
            return Err(invalid("invalid world.json version"));
        }
        data.range()?;
        if data.presets.len() > 32 {
            return Err(invalid("world.json supports up to 32 presets"));
        }
        let mut seen = std::collections::HashSet::new();
        for preset in &data.presets {
            if !id_shape(&preset.id)
                || !seen.insert(&preset.id)
                || preset.name.trim().is_empty()
                || preset.name.chars().any(char::is_control)
                || !crate::archive::safe_root(&preset.entry)
                || !preset
                    .entry
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphanumeric)
                || !preset.entry.strip_suffix(".lua").is_some_and(|stem| {
                    !stem.is_empty()
                        && stem.bytes().all(|b| {
                            b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b)
                        })
                })
            {
                return Err(invalid("invalid world.json preset"));
            }
        }
        data.settings.validate().map_err(|error| invalid(format!("invalid world.json: {error}")))?;
        let file = &data.thumbnail;
        if file.starts_with('.')
            || file.contains(['/', '\\', ':'])
            || file.chars().any(char::is_control)
            || !matches!(
                file.rsplit_once('.')
                    .map(|(_, ext)| ext.to_ascii_lowercase())
                    .as_deref(),
                Some("jpg" | "jpeg" | "png" | "webp")
            )
        {
            return Err(invalid(
                "world.json thumbnail must name a JPG, PNG or WebP beside world.json",
            ));
        }
        Ok(())
    }

    pub(crate) fn verify(&self, other: &Self) -> io::Result<()> {
        if self.id != other.id
            || self.name != other.name
            || self.version != other.version
            || self.engines != other.engines
            || self.presets != other.presets
            || self.settings != other.settings
        {
            return Err(invalid(
                "ZIP world.json does not match published world.json",
            ));
        }
        Ok(())
    }

    fn range(&self) -> io::Result<Range> {
        let spec = self.engines.graffitty.trim();
        if spec.split("||").any(|s| s.trim().is_empty()) {
            return Err(invalid("empty world.json engines.graffitty range"));
        }
        Range::parse(spec).map_err(|_| invalid("invalid world.json engines.graffitty range"))
    }

    pub fn read(folder: &Path) -> io::Result<Self> {
        Self::read_for(folder, None)
    }

    pub fn read_for(folder: &Path, catalog: Option<&str>) -> io::Result<Self> {
        let bytes = Self::bytes(folder)?;
        let data = Self::parse_for(&bytes, catalog)?;
        for preset in &data.presets {
            if !folder
                .join(&preset.entry)
                .symlink_metadata()
                .is_ok_and(|meta| meta.is_file())
            {
                return Err(invalid(format!("world.json preset entry {} is missing or not a regular file",preset.entry)));
            }
        }
        Ok(data)
    }

    pub(crate) fn bytes(folder: &Path) -> io::Result<Vec<u8>> {
        let path = folder.join("world.json");
        if !folder.symlink_metadata()?.is_dir() || !path.symlink_metadata()?.is_file() {
            return Err(invalid("expected a regular world.json"));
        }
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > LIMIT {
            return Err(invalid("world.json exceeds 64 KiB"));
        }
        Ok(bytes)
    }

    pub fn check_compatibility(&self) -> io::Result<()> {
        let version = Version::parse(env!("GRAFFITTY_VERSION"))
            .map_err(|_| invalid("invalid Graffitty build version"))?;
        if self.range()?.satisfies(&version) {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("world.json is incompatible with Graffitty {version}"),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn npm_ranges_and_local_thumbnails() {
        let mut json = serde_json::json!({"id":"harbor","name":"Harbor","version":"1.2.3","engines":{"graffitty":"^0.0.16 || >=1.0.0 <2"}});
        let data = Manifest::parse(json.to_string().as_bytes()).unwrap();
        assert_eq!(data.thumbnail, "thumbnail.jpg");
        for (v, ok) in [
            ("0.0.16", true),
            ("0.0.17", false),
            ("1.1.0", true),
            ("2.0.0", false),
            ("1.1.0-beta", false),
        ] {
            assert_eq!(
                data.range().unwrap().satisfies(&Version::parse(v).unwrap()),
                ok,
                "{v}"
            );
        }
        for file in [
            "../x.jpg",
            "a/b.png",
            "x\\b.jpg",
            "https://x.png",
            "a.svg",
            ".hidden.webp",
        ] {
            json["thumbnail"] = file.into();
            assert!(Manifest::parse(json.to_string().as_bytes()).is_err());
        }
    }

    #[test]
    fn declared_settings_are_read_checked_and_compared() {
        let parse = |settings: serde_json::Value| Manifest::parse(serde_json::json!({
            "id": "harbor", "name": "Harbor", "version": "1.0.0", "engines": {"graffitty": "*"}, "settings": settings,
        }).to_string().as_bytes());
        let fog = |default: f64| serde_json::json!({"fog.density": {"type": "number", "default": default, "min": 0, "max": 1}});
        let manifest = parse(fog(0.3)).unwrap();
        assert_eq!(manifest.settings.get("fog.density").unwrap().max, Some(1.));
        assert!(manifest.verify(&parse(fog(0.3)).unwrap()).is_ok());
        assert!(manifest.verify(&parse(fog(0.4)).unwrap()).is_err());
        for bad in [
            fog(2.),
            serde_json::json!([]),
            serde_json::json!({"window": {"type": "boolean", "default": true}}),
            serde_json::json!({"a": {"type": "color", "default": "red"}}),
            serde_json::json!({"a": {"type": "boolean", "default": true, "label": "A"}}),
        ] {
            assert!(parse(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn developer_doc_world_manifests_pass_validation() {
        let docs = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/developers/worlds-and-plugins");
        let mut inner_checked = 0usize;
        let mut published_checked = 0usize;
        for entry in fs::read_dir(&docs).expect("read world developer docs") {
            let path = entry.expect("doc entry").path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("md") {
                continue;
            }
            let text = fs::read_to_string(&path).expect("read markdown doc");
            let mut rest = text.as_str();
            while let Some(start) = rest.find("```json") {
                let after = &rest[start + "```json".len()..];
                let Some(newline) = after.find('\n') else {
                    break;
                };
                let body = &after[newline + 1..];
                let Some(end) = body.find("\n```") else {
                    break;
                };
                let block = &body[..end];
                rest = &body[end + "\n```".len()..];
                let Ok(value) = serde_json::from_str::<serde_json::Value>(block) else {
                    continue;
                };
                let Some(obj) = value.as_object() else {
                    continue;
                };
                if !obj.contains_key("id") || !obj.contains_key("engines") {
                    continue;
                }
                let manifest = Manifest::parse(block.as_bytes())
                    .unwrap_or_else(|err| panic!("{}: {err}", path.display()));
                // Settings came in 0.0.20: a world with them must not install on 0.0.19.
                let range = manifest.range().expect("valid engines.graffitty range");
                let accepts = |version: &str| range.satisfies(&Version::parse(version).unwrap());
                let settings = obj.contains_key("settings");
                assert!(accepts(if settings { "0.0.20" } else { "0.0.16" }), "{}: engines.graffitty", path.display());
                assert!(!settings || !accepts("0.0.19"), "{}: settings need 0.0.20", path.display());
                for preset in &manifest.presets {
                    assert!(
                        preset.entry.ends_with(".lua")
                            && !preset.entry.contains(['/', '\\'])
                            && !preset.entry.contains(".."),
                        "{}: invalid preset entry {}",
                        path.display(),
                        preset.entry
                    );
                }
                if obj.contains_key("dist") {
                    let filled = block.replace("<64 hex digits>", &"a".repeat(64));
                    let url = format!("https://example.com/worlds/{}/world.json", manifest.id);
                    let release = match crate::Release::parse(&filled, &url, None) {
                        Ok(release) => release,
                        Err(err)
                            if err.kind() == io::ErrorKind::Unsupported
                                && manifest.check_compatibility().is_err() =>
                        {
                            // Pre-tag dev builds report < 0.0.16 when GRAFFITTY_BUILD_VERSION
                            // is unset; still verify dist and URL validation via Release::parse.
                            let mut patched = serde_json::from_str::<serde_json::Value>(&filled)
                                .expect("valid published world.json");
                            patched["engines"]["graffitty"] = "*".into();
                            crate::Release::parse(&patched.to_string(), &url, None)
                                .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
                        }
                        Err(err) => panic!("{}: Release::parse failed: {err}", path.display()),
                    };
                    assert_eq!(release.manifest.id, manifest.id);
                    assert!(release.url.starts_with("https://example.com/worlds/"));
                    assert!(release.thumbnail_url.starts_with("https://example.com/worlds/"));
                    assert!(release.size > 0);
                    published_checked += 1;
                } else {
                    inner_checked += 1;
                }
            }
        }
        assert!(
            inner_checked >= 2,
            "expected at least 2 inner world.json samples in docs, found {inner_checked}"
        );
        assert!(
            published_checked >= 1,
            "expected at least 1 published world.json sample in docs, found {published_checked}"
        );
    }
}
