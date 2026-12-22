//! Live microphone capture, streaming Opus transport and transcription.
#[cfg(target_os = "android")]
pub mod android;
// Test the Android capture worker with fake streams on other hosts.
#[cfg(all(test, not(target_os = "android")))]
mod android;
#[cfg(feature = "attention-output")]
pub mod attention_output;
pub mod capture;
pub mod client_provider;
#[cfg(all(
    feature = "device-capture",
    any(
        target_os = "macos",
        target_os = "windows",
        target_os = "linux",
        target_os = "ios"
    )
))]
pub mod device;
pub mod live;
pub mod realtime;
// Its ownership/permission policy is host-testable; only the bridge needs iOS.
#[cfg(all(feature = "device-capture", any(target_os = "ios", test)))]
mod ios;

pub const RATE: usize = 48_000;
pub const MAX_RECORDING_SAMPLES: usize = RATE * 600;
pub const FRAME: usize = 960;
pub type Result<T> = std::result::Result<T, String>;

fn codec_error(error: opus::Error) -> String {
    format!("Opus codec: {error}")
}
