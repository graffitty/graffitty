use crate::{MAX_DOWNLOAD, Manifest, invalid, manifest, public};
use serde::Deserialize;
use std::io;
use url::Url;

#[derive(Debug)]
pub(crate) struct MissingAsset(String);

impl std::fmt::Display for MissingAsset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for MissingAsset {}

pub(crate) const MAX_METADATA: u64 = manifest::LIMIT;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub manifest: Manifest,
    pub size: u64,
    pub sha256: String,
    pub url: String,
    pub thumbnail_url: String,
}

#[derive(Deserialize)]
struct Published {
    #[serde(flatten)]
    manifest: Manifest,
    dist: Option<serde_json::Value>,
}

impl Release {
    pub fn parse(body: &str, url: &str, catalog: Option<&str>) -> io::Result<Self> {
        if body.len() as u64 > MAX_METADATA {
            return Err(invalid("world.json exceeds 64 KiB"));
        }
        public::check_url(url)?;
        let base = Url::parse(url).map_err(|_| invalid("invalid world.json URL"))?;
        let resolve = |link: &str| -> io::Result<String> {
            if link.trim().is_empty() || link.chars().any(char::is_control) {
                return Err(invalid("empty or invalid world.json URL"));
            }
            let target = base
                .join(link)
                .map_err(|_| invalid("invalid world.json URL"))?;
            if target.fragment().is_some() {
                return Err(invalid("expected https URL without fragment"));
            }
            public::check_url(target.as_str())?;
            Ok(target.into())
        };
        let Published { mut manifest, dist } =
            serde_json::from_str(body).map_err(|e| invalid(format!("invalid world.json: {e}")))?;
        let thumbnail_url = resolve(&manifest.thumbnail)?;
        manifest.thumbnail = "thumbnail.jpg".into();
        manifest.validate(catalog)?;
        manifest.check_compatibility()?;
        let dist = dist.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                MissingAsset("world.json has no dist".into()),
            )
        })?;
        let url = resolve(
            dist["url"]
                .as_str()
                .ok_or_else(|| invalid("invalid world.json dist.url"))?,
        )?;
        let size = dist["size"]
            .as_u64()
            .filter(|n| (1..=MAX_DOWNLOAD).contains(n))
            .ok_or_else(|| invalid("invalid world.json dist.size"))?;
        let sha256 = dist["sha256"]
            .as_str()
            .filter(|s| {
                s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            })
            .ok_or_else(|| invalid("invalid world.json dist.sha256"))?
            .to_owned();
        Ok(Self {
            manifest,
            size,
            sha256,
            url,
            thumbnail_url,
        })
    }
}
