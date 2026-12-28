//! Versioned wire contract shared by the session owner and its frontends.
//! This crate contains no terminal engine, transport, operating-system or UI code.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{error::Error, fmt};
pub mod clipboard;
pub mod agent_attention;
pub mod file_transfer;
pub mod controller;
pub mod layout;
pub mod osc;

/// Terminal outcomes of the owner's Codex cancellation worker. Worker errors
/// leave the provider outcome unresolved and eligible for retry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum CodexCancelOutcome {
    Deleted,
    Absent,
    ProcessEnded,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum CodexQueueStatus {
    Listed { submissions: std::collections::BTreeMap<String, String> },
    ProcessEnded,
}

pub const VERSION: u64 = 1;

/// Includes the JSON-escaped interactive shell arguments published for checkpoint restore.
pub const MAX_SERVER_DESCRIPTOR_BYTES: u64 = 2 * 1024 * 1024;

/// NativeActivity's private files directory. ART and native libraries may already
/// be reading the process environment when the app learns this path.
#[cfg(target_os = "android")]
static ANDROID_HOME: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

#[cfg(target_os = "android")]
pub fn set_android_home(path: std::path::PathBuf) {
    let _ = ANDROID_HOME.set(path);
}

/// The host's HOME value, including the private storage supplied by an Android frontend.
pub fn home_env() -> Option<std::ffi::OsString> {
    #[cfg(target_os = "android")]
    if let Some(home) = ANDROID_HOME.get() { return Some(home.as_os_str().to_owned()); }
    std::env::var_os("HOME")
}

/// The directory one user's session server keeps its descriptor, lock and
/// authentication in: `$XDG_STATE_HOME/graffitty`, else
/// `%LOCALAPPDATA%\graffitty` on Windows and `~/.local/state/graffitty`
/// elsewhere.
///
/// The server and everything that looks for it use this one rule. A server
/// started by hand and the app must find each other, or the app starts a
/// second server beside the first.
pub fn server_state_directory() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    let base = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).or_else(|| {
        if cfg!(windows) {
            std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
        } else {
            home_env().map(|home| PathBuf::from(home).join(".local/state"))
        }
    })?;
    Some(base.join("graffitty"))
}

/// The descriptor a server writes when no other is named: `server.json` in
/// `server_state_directory`.
pub fn default_server_descriptor() -> Option<std::path::PathBuf> {
    server_state_directory().map(|directory| directory.join("server.json"))
}
pub const DEFAULT_REMOTE_PORT: u16 = 7183;
pub const MAGIC: &[u8; 4] = b"GRT2";
pub const MAX_HEADER: usize = 65_536;
pub const MAX_COMMAND_PACKET: usize = 131_072;
/// One subscription replaces the entire visible pane set. Keep this bounded
/// independently of the number of active Chromium video decoders.
pub const MAX_SESSION_SUBSCRIPTIONS: usize = 128;

macro_rules! id {
    ($name:ident) => {
        #[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub u64);
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { self.0.fmt(f) }
        }
        impl From<u64> for $name { fn from(value: u64) -> Self { Self(value) } }
        impl From<$name> for u64 { fn from(value: $name) -> Self { value.0 } }
    };
}
id!(SessionId);
id!(TabId);
id!(ChromiumId);
id!(RequestId);
id!(FrontendId);

/// The part of a page a frame shows, in CSS pixels, and that page's size.
/// Without one a frame shows the whole page.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ChromiumRegion {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub page_width: u32,
    pub page_height: u32,
}

/// Encoded chromium frames always carry both encoded and original input dimensions.
/// Required fields deliberately have no deserialization defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename = "chromium", remote = "Self")]
pub struct ChromiumVideoHeader {
    pub session: u64,
    pub format: String,
    pub frame: u64,
    pub epoch: u64,
    pub sequence: u64,
    pub key: bool,
    pub width: u32,
    pub height: u32,
    pub source_width: u32,
    pub source_height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<ChromiumRegion>,
}

impl ChromiumVideoHeader {
    fn validate_dimensions(&self) -> Result<(), &'static str> {
        if [self.width, self.height, self.source_width, self.source_height].contains(&0) {
            return Err("Chromium video dimensions must be positive");
        }
        Ok(())
    }
}

impl Serialize for ChromiumVideoHeader {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.validate_dimensions().map_err(serde::ser::Error::custom)?;
        Self::serialize(self, serializer)
    }
}

impl<'de> Deserialize<'de> for ChromiumVideoHeader {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // A tagged struct's derived deserializer ignores the tag's value. An
        // enum validates it, so obsolete frame types cannot enter this schema.
        #[derive(Deserialize)]
        #[serde(tag = "type")]
        enum Envelope {
            #[serde(rename = "chromium")]
            Chromium(#[serde(with = "ChromiumVideoHeader")] ChromiumVideoHeader),
        }
        let Envelope::Chromium(header) = Envelope::deserialize(deserializer)?;
        header.validate_dimensions().map_err(serde::de::Error::custom)?;
        Ok(header)
    }
}

/// Terminal presentation data. A frame is not a complete VT checkpoint.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Cell(pub u16, pub u16, pub String, pub String, pub String, pub u8);
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub columns: u16,
    pub rows: u16,
    pub foreground: String,
    pub background: String,
    pub title: String,
    pub exited: bool,
    pub font_size: u16,
    pub cursor: Vec<u16>,
    pub cursor_color: Option<String>,
    #[serde(default)]
    pub cursor_style: u8,
    pub input_modes: Vec<u16>,
    pub kitty_keys: u32,
    pub lines: Vec<Vec<Cell>>,
}

/// Command arguments are flattened alongside the type and request identifier.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Command {
    #[serde(rename = "type")]
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<RequestId>,
    #[serde(default, flatten)]
    pub fields: serde_json::Map<String, Value>,
}

#[derive(Debug)]
pub struct WireError(&'static str);
impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(self.0) }
}
impl Error for WireError {}

/// Encode the existing GRT2 envelope, including arbitrary binary payload bytes.
pub fn pack(header: &Value, payload: &[u8]) -> Result<Vec<u8>, WireError> {
    if !header.is_object() { return Err(WireError("Expected object")); }
    let header = serde_json::to_vec(header).map_err(|_| WireError("Invalid header"))?;
    if header.len() > MAX_HEADER { return Err(WireError("Invalid header")); }
    let capacity = 8usize.checked_add(header.len()).and_then(|n| n.checked_add(payload.len()))
        .ok_or(WireError("Oversized binary packet"))?;
    let mut bytes = Vec::with_capacity(capacity);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&(header.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&header);
    bytes.extend_from_slice(payload);
    Ok(bytes)
}

/// Each channel supplies its existing bound: commands are smaller than frames.
pub fn unpack(bytes: &[u8], maximum_packet: usize) -> Result<(Value, &[u8]), WireError> {
    if bytes.len() < 8 || bytes.len() > maximum_packet || &bytes[..4] != MAGIC {
        return Err(WireError("Invalid binary packet"));
    }
    let length = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    if length > MAX_HEADER || length > bytes.len() - 8 { return Err(WireError("Invalid header")); }
    let header: Value = serde_json::from_slice(&bytes[8..8 + length])
        .map_err(|_| WireError("Invalid header"))?;
    if !header.is_object() { return Err(WireError("Expected object")); }
    Ok((header, &bytes[8 + length..]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn existing_envelope_and_binary_payload_are_preserved() {
        let header = json!({"session": 7, "kind": "stream", "revision": 9});
        let payload = b"\0\xff\x1b[31m";
        let bytes = pack(&header, payload).unwrap();
        let (decoded, data) = unpack(&bytes, MAX_COMMAND_PACKET).unwrap();
        assert_eq!(decoded, header);
        assert_eq!(data, payload);
        assert_eq!(&bytes[..4], b"GRT2");
    }
    #[test]
    fn malformed_and_over_budget_packets_are_rejected() {
        let valid = pack(&json!({}), b"data").unwrap();
        assert!(unpack(&valid, valid.len() - 1).is_err());
        for bytes in [b"".as_slice(), b"GRT2\xff\xff\xff\xff", b"GRT2\x02\0\0\0[]", b"BAD2\x02\0\0\0{}"] {
            assert!(unpack(bytes, MAX_COMMAND_PACKET).is_err());
        }
        assert!(pack(&json!([]), b"").is_err());
        assert!(pack(&json!({"large": "x".repeat(MAX_HEADER)}), b"").is_err());
    }
    #[test]
    fn ids_remain_numeric_on_the_wire() {
        assert_eq!(serde_json::to_value(SessionId(42)).unwrap(), json!(42));
        assert_eq!(serde_json::from_value::<TabId>(json!(7)).unwrap(), TabId(7));
    }
    #[test]
    fn unpack_preserves_u64_revision_above_f64_mantissa_and_utf8_binary_input() {
        let metadata = r#"{"type":"terminal","session":7,"scene":{"revision":9007199254740993,"offset":0}}"#;
        let mut raw_packet = Vec::with_capacity(8 + metadata.len());
        raw_packet.extend_from_slice(MAGIC);
        raw_packet.extend_from_slice(&(metadata.len() as u32).to_le_bytes());
        raw_packet.extend_from_slice(metadata.as_bytes());
        let (decoded_raw, trailing) = unpack(&raw_packet, MAX_COMMAND_PACKET).unwrap();
        assert_eq!(decoded_raw["scene"]["revision"].as_u64(), Some(9007199254740993));
        assert_eq!(decoded_raw["session"].as_u64(), Some(7));
        assert!(trailing.is_empty());

        let packed = pack(
            &json!({"type": "terminal", "session": 7, "scene": {"revision": 9007199254740993u64, "offset": 0}}),
            b"",
        )
        .unwrap();
        let (decoded_packed, _) = unpack(&packed, MAX_COMMAND_PACKET).unwrap();
        assert_eq!(decoded_packed["scene"]["revision"].as_u64(), Some(9007199254740993));

        let mut input = "한글 e\u{0301}".as_bytes().to_vec();
        input.extend_from_slice(&[0, 27, 255]);
        let input_packet = pack(&json!({"type": "input", "session": 7}), &input).unwrap();
        let (input_header, payload) = unpack(&input_packet, MAX_COMMAND_PACKET).unwrap();
        assert_eq!(input_header["type"], "input");
        assert_eq!(input_header["session"].as_u64(), Some(7));
        assert_eq!(payload, input.as_slice());
        assert!(unpack(&input_packet[..7], MAX_COMMAND_PACKET).is_err());
    }
}
pub mod limits;
pub mod spawn;
pub mod terminal_scene;
pub mod terminal_theme;

#[cfg(test)]
mod chromium_video_header_tests {
    use super::*;
    #[test]
    fn chromium_dimensions_are_required_and_preserved() {
        let header = ChromiumVideoHeader {
            session: 7, format: "h264".into(), frame: 1, epoch: 2, sequence: 3,
            key: true, width: 640, height: 360, source_width: 1920, source_height: 1080, region: None,
        };
        let mut value = serde_json::to_value(&header).unwrap();
        assert_eq!(value["type"], "chromium");
        assert_eq!(serde_json::from_value::<ChromiumVideoHeader>(value.clone()).unwrap(), header);
        let mut obsolete = value.clone();
        obsolete["type"] = serde_json::json!("browser");
        assert!(serde_json::from_value::<ChromiumVideoHeader>(obsolete).is_err());
        for field in ["format", "epoch", "sequence", "key"] {
            let mut missing = value.clone();
            missing.as_object_mut().unwrap().remove(field);
            assert!(serde_json::from_value::<ChromiumVideoHeader>(missing).is_err(), "{field}");
        }
        for field in ["width", "height", "source_width", "source_height"] {
            let mut missing = value.clone();
            missing.as_object_mut().unwrap().remove(field);
            assert!(serde_json::from_value::<ChromiumVideoHeader>(missing).is_err(), "{field}");
            for invalid in [serde_json::json!(0), serde_json::json!(-1), serde_json::json!(1.5),
                            serde_json::json!(true), serde_json::json!("1920")] {
                let mut bad = value.clone();
                bad[field] = invalid.clone();
                assert!(serde_json::from_value::<ChromiumVideoHeader>(bad).is_err(), "{field}={invalid}");
            }
            value[field] = serde_json::json!(1);
        }
        assert!(serde_json::from_value::<ChromiumVideoHeader>(value.clone()).is_ok());
        assert!(value.get("region").is_none(), "Whole pages name no region");
        let part = ChromiumVideoHeader { region: Some(ChromiumRegion {
            x: 10.5, y: 20.0, width: 300.0, height: 200.0, page_width: 1200, page_height: 800 }), ..header.clone() };
        assert_eq!(serde_json::from_value::<ChromiumVideoHeader>(serde_json::to_value(&part).unwrap()).unwrap(), part);
        assert!(serde_json::to_value(ChromiumVideoHeader { source_height: 0, ..header }).is_err());
    }
}

pub mod graph;
pub mod pane_id;
pub mod storage;
