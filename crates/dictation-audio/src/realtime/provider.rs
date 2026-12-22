use serde_json::Value;
pub(super) const KEY_REJECTED: &str = "The transcription provider rejected the server's API key. Set a valid key in the server environment or credential source in secrets.toml, using the provider's credential setting in server.toml, and check that the key can access the configured model. Then restart the server and try the microphone again. No API key is needed on this device.";

pub(super) const RATE_LIMITED: &str = "The transcription provider's quota or rate limit was reached. Check the server API key's quota, then retry.";
pub(super) const UNKNOWN_MODEL: &str = "The transcription model is unavailable. Check the server's live model in server.toml and that its API key can use it, then retry.";
pub(super) fn http_error(status: u16) -> String {
    match status {
        401 | 403 => KEY_REJECTED.into(),
        429 => RATE_LIMITED.into(),
        _ => format!(
            "Transcription failed (HTTP {status}). Check the server's provider URL and model in server.toml, then retry."
        ),
    }
}

pub(super) fn response_error(value: &Value) -> String {
    let error = &value["error"];
    let rejected = matches!(error["code"].as_u64(), Some(401 | 403))
        || matches!(
            error["code"].as_str(),
            Some("invalid_api_key" | "401" | "403")
        )
        || error["type"] == "authentication_error"
        || matches!(
            error["status"].as_str(),
            Some("UNAUTHENTICATED" | "PERMISSION_DENIED")
        )
        || error["details"].as_array().is_some_and(|details| {
            details.iter().any(|item| {
                matches!(
                    item["reason"].as_str(),
                    Some("API_KEY_INVALID" | "API_KEY_EXPIRED")
                )
            })
        });
    if rejected {
        KEY_REJECTED.into()
    } else if matches!(
        error["code"].as_str(),
        Some("insufficient_quota" | "rate_limit_exceeded" | "429")
    ) || error["code"] == 429
    {
        http_error(429)
    } else if error["code"] == "model_not_found" {
        UNKNOWN_MODEL.into()
    } else {
        "Live transcription failed. Check the server's provider model and quota in server.toml, then retry. The preview is preserved.".into()
    }
}

pub fn valid_url(value: &str) -> Result<(), String> {
    let url = url::Url::parse(value).map_err(|_| "Invalid dictation provider URL")?;
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if (url.scheme() != "https" && !(url.scheme() == "http" && local))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("Dictation provider URL must use HTTPS (HTTP is allowed on loopback) without credentials or a query".into());
    }
    Ok(())
}
pub(super) fn language_code(language: &str) -> &str {
    match language {
        "en" => "en-US",
        "fr" => "fr-FR",
        "pt" => "pt-BR",
        "es" => "es-419",
        "it" => "it-IT",
        "ko" => "ko-KR",
        "ja" => "ja-JP",
        "de" => "de-DE",
        "no" | "nb" => "nb-NO",
        "sv" => "sv-SE",
        "da" => "da-DK",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::{KEY_REJECTED, RATE_LIMITED, UNKNOWN_MODEL, http_error, response_error};
    use serde_json::json;

    #[test]
    fn http_and_response_errors_cover_auth_quota_model_and_never_leak_details() {
        let assert_no_leak = |msg: &str| {
            assert!(!msg.contains("invalid-test-key"), "leaked API key: {msg}");
            assert!(
                !msg.contains("Sensitive provider detail"),
                "leaked raw provider detail: {msg}"
            );
        };

        // HTTP status mapping (401/403 bad-key, 429 rate-limit, 500 generic).
        for status in [401, 403] {
            let msg = http_error(status);
            assert_eq!(msg, KEY_REJECTED);
            assert!(msg.contains("rejected the server's API key"));
            assert!(msg.contains("valid key"));
            assert!(msg.contains("server.toml"));
            assert!(msg.to_ascii_lowercase().contains("restart"));
            assert_no_leak(&msg);
        }
        let rate = http_error(429);
        assert_eq!(rate, RATE_LIMITED);
        assert!(rate.contains("quota") && rate.contains("retry"));
        assert_no_leak(&rate);

        let generic_http = http_error(500);
        assert!(generic_http.contains("failed") && generic_http.contains("server.toml"));
        assert_no_leak(&generic_http);

        // OpenAI and Gemini authentication/key rejection shapes.
        let auth_payloads = [
            json!({"error": {"code": 401, "message": "invalid-test-key Sensitive provider detail"}}),
            json!({"error": {"code": 403, "message": "invalid-test-key Sensitive provider detail"}}),
            json!({"error": {"code": "401", "message": "invalid-test-key Sensitive provider detail"}}),
            json!({"error": {"code": "403", "message": "invalid-test-key Sensitive provider detail"}}),
            json!({"error": {"code": "invalid_api_key", "message": "invalid-test-key Sensitive provider detail"}}),
            json!({"error": {"type": "authentication_error", "message": "invalid-test-key Sensitive provider detail"}}),
            json!({"error": {"status": "UNAUTHENTICATED", "message": "invalid-test-key Sensitive provider detail"}}),
            json!({"error": {"status": "PERMISSION_DENIED", "message": "invalid-test-key Sensitive provider detail"}}),
            json!({"error": {"message": "Sensitive provider detail invalid-test-key", "details": [{"reason": "API_KEY_INVALID"}]}}),
            json!({"error": {"message": "Sensitive provider detail invalid-test-key", "details": [{"reason": "API_KEY_EXPIRED"}]}}),
        ];
        for payload in &auth_payloads {
            let msg = response_error(payload);
            assert_eq!(msg, KEY_REJECTED, "payload: {payload}");
            assert_no_leak(&msg);
        }

        // OpenAI and Gemini quota / rate-limit shapes.
        let quota_payloads = [
            json!({"error": {"code": "insufficient_quota", "message": "invalid-test-key Sensitive provider detail"}}),
            json!({"error": {"code": "rate_limit_exceeded", "message": "invalid-test-key Sensitive provider detail"}}),
            json!({"error": {"code": "429", "message": "invalid-test-key Sensitive provider detail"}}),
            json!({"error": {"code": 429, "message": "invalid-test-key Sensitive provider detail"}}),
        ];
        for payload in &quota_payloads {
            let msg = response_error(payload);
            assert_eq!(msg, RATE_LIMITED, "payload: {payload}");
            assert!(msg.contains("quota") && msg.contains("retry"));
            assert_no_leak(&msg);
        }

        // Model unavailability.
        let model_msg = response_error(&json!({
            "error": {"code": "model_not_found", "message": "invalid-test-key Sensitive provider detail"}
        }));
        assert_eq!(model_msg, UNKNOWN_MODEL);
        assert!(model_msg.contains("model") && model_msg.contains("server.toml"));
        assert_no_leak(&model_msg);

        // Generic live failure preserves preview and never leaks provider details.
        let fallback_msg = response_error(&json!({
            "error": {"code": "server_error", "message": "invalid-test-key Sensitive provider detail"}
        }));
        assert!(fallback_msg.contains("failed"));
        assert_no_leak(&fallback_msg);
    }
}
