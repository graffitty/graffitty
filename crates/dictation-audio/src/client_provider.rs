//! Live transcription providers supported by the device and server.

/// Providers a device key can be saved for, in the settings dialog's order.
pub const PROVIDERS: [&str; 2] = ["gemini", "openai"];

/// The first model is the default. Only include models with a live transport.
pub fn models(provider: &str) -> &'static [&'static str] {
    match provider {
        "gemini" => &["gemini-transcribe-live-1", "gemini-3.5-transcribe-live"],
        "openai" => &["gpt-live-transcribe"],
        _ => &[],
    }
}

// Catalog messages (frontends/godot/project/config/localization.json).
pub const BAD_KEY: &str = "Check the API key saved on this device.";
pub const QUOTA: &str = "Check your API quota and retry later.";
pub const MODEL: &str = "Check that your API key can access the transcription model.";
pub const FAILED: &str = "Client dictation failed";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_only_live_transcription_models() {
        assert_eq!(PROVIDERS, ["gemini", "openai"]);
        assert_eq!(models("gemini"), ["gemini-transcribe-live-1", "gemini-3.5-transcribe-live"]);
        assert_eq!(models("openai"), ["gpt-live-transcribe"]);
        assert!(models("openrouter").is_empty());
        assert!(models("unknown").is_empty());
    }
}
