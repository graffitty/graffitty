//! Live transcription over authenticated workspace RPC.
//! Provider calls run off the session-owner thread; keys never enter replies.
mod live;
mod provider;
use crate::{Error, api};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const MAX_BATCH_BYTES: usize = graffitty_dictation_audio::live::MAX_BATCH_BYTES;
const MAX_SESSIONS: usize = 8;
const MAX_WORKERS: usize = 2;
const DISABLED_MESSAGE: &str = "Microphone transcription is disabled on this server. On the server, edit ~/.config/graffitty/server.toml (or its --config file): set enabled = true under [dictation] and configure the provider API key. Then restart the server and try again. No API key is needed on this device.";
/// `provider = "auto"` uses the first of these whose key is available.
const AUTO: [&str; 2] = graffitty_dictation_audio::client_provider::PROVIDERS;

fn default_key(provider: &str) -> &str {
    match provider {
        "gemini" => "GRAFFITTY_GEMINI_API_KEY",
        "openai" => "GRAFFITTY_OPENAI_API_KEY",
        _ => "",
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Provider {
    pub credential: Option<String>,
    pub model: String,
    pub base_url: String,
}
impl Default for Provider {
    fn default() -> Self {
        Self {
            credential: None,
            model: String::new(),
            base_url: String::new(),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub enabled: bool,
    pub provider: String,
    pub language: String,
    pub providers: BTreeMap<String, Provider>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: "auto".into(),
            language: String::new(),
            providers: AUTO
                .into_iter()
                .map(|id| {
                    let model = graffitty_dictation_audio::client_provider::models(id)[0];
                    let base = graffitty_dictation_audio::realtime::endpoint(id)
                        .expect("known live provider");
                    (
                        id.into(),
                        Provider {
                            credential: None,
                            model: model.into(),
                            base_url: base.into(),
                        },
                    )
                })
                .collect(),
        }
    }
}
impl Config {
    /// Providers to try in order: the named one, or every configured provider
    /// for auto, Gemini first.
    fn candidates(&self, name: &str) -> Vec<(String, Provider)> {
        let name = if name.is_empty() || name == "auto" {
            self.provider.as_str()
        } else {
            name
        };
        let names: Vec<&str> = if name == "auto" {
            AUTO.to_vec()
        } else {
            vec![name]
        };
        names
            .into_iter()
            .filter_map(|id| self.providers.get(id).map(|p| (id.to_owned(), p.clone())))
            .collect()
    }
    pub fn validate(&self) -> Result<(), String> {
        if !self.language.is_empty() {
            valid_text(&self.language, 32)?;
        }
        if self.provider != "auto" && !self.providers.contains_key(&self.provider) {
            return Err("dictation.provider must be auto or name a configured provider".into());
        }
        for (id, config) in &self.providers {
            if !AUTO.contains(&id.as_str()) {
                return Err("Unsupported dictation provider".into());
            }
            if config
                .credential
                .as_ref()
                .is_some_and(|name| !graffitty_secrets::valid_name(name))
            {
                return Err("dictation credential must name a secret in secrets.toml".into());
            }
            graffitty_dictation_audio::realtime::valid_url(&config.base_url)?;
            if !graffitty_dictation_audio::client_provider::models(id)
                .contains(&config.model.as_str())
            {
                return Err(format!("Unsupported live transcription model for {id}"));
            }
        }
        Ok(())
    }
}
fn valid_text(text: &str, max: usize) -> Result<(), String> {
    if text.is_empty() || text.len() > max || text.chars().any(char::is_control) {
        Err("Invalid dictation model or language".into())
    } else {
        Ok(())
    }
}
struct Work {
    owner: u64,
    canceled: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
}
pub struct Service {
    workers: BTreeMap<String, Work>,
    live: BTreeMap<String, live::Session>,
    /// Provider key lookup; tests replace it to stay off the user's credential sources.
    secret: fn(&str, Option<&str>) -> Result<Option<String>, String>,
}
impl Default for Service {
    fn default() -> Self {
        Self {
            workers: BTreeMap::new(),
            live: BTreeMap::new(),
            // Resolve on this host; clients never supply a source or receive keys.
            secret: graffitty_secrets::lookup,
        }
    }
}
impl Service {
    pub fn poll(&mut self) {
        self.live.retain(|_, session| !session.expired());
        for session in self.live.values_mut() {
            session.deliver_finish();
        }
        self.workers
            .retain(|_, work| !work.done.load(Ordering::Acquire));
    }
    pub fn request(
        &mut self,
        config: &Config,
        owner: u64,
        method: &str,
        params: &Value,
        bytes: Option<&[u8]>,
    ) -> Result<api::Reply, Error> {
        self.poll();
        if method.starts_with("dictation.live.") {
            return self.live_request(config, owner, method, params, bytes);
        }
        let ready = |value| Ok(api::Reply::Ready(json!({"result":value})));
        if method == "dictation.settings" {
            if !config.enabled {
                // Disabled means no credential lookup, including credential helpers.
                return ready(json!({"enabled":false,"provider":config.provider,
                    "default":null,"providers":{},"message":DISABLED_MESSAGE,
                    "max_batch_bytes":MAX_BATCH_BYTES,"audio_format":"opus","sample_rate":graffitty_dictation_audio::RATE}));
            }
            // Key lookups may run a credential helper, which can take seconds on a cold
            // lookup: answer from a bounded worker, never the owner thread.
            if self.workers.len() >= MAX_WORKERS {
                return Err(api::error("busy", "Dictation is busy; retry shortly"));
            }
            let (config, secret) = (config.clone(), self.secret);
            let done = Arc::new(AtomicBool::new(false));
            let (tx, rx) = mpsc::sync_channel(1);
            let done_worker = done.clone();
            std::thread::Builder::new()
                .name("dictation-settings".into())
                .spawn(move || {
                    let default = provider::select(&config.candidates("auto"), secret)
                        .ok()
                        .map(|(name, _, _)| name);
                    let providers: BTreeMap<_, _> = config
                        .providers
                        .iter()
                        .map(|(name, p)| {
                            let configured = secret(default_key(name), p.credential.as_deref()).is_ok_and(|value| value.is_some());
                            (name.clone(), json!({"model":p.model,"configured":configured}))
                        })
                        .collect();
                    let _ = tx.send(json!({"result":{"enabled":config.enabled,"provider":config.provider,
                        "default":default,"providers":providers,"max_batch_bytes":MAX_BATCH_BYTES,"audio_format":"opus","sample_rate":graffitty_dictation_audio::RATE}}));
                    done_worker.store(true, Ordering::Release);
                })?;
            let canceled = Arc::new(AtomicBool::new(false));
            self.workers.insert(
                uuid::Uuid::new_v4().to_string(),
                Work {
                    owner,
                    canceled,
                    done,
                },
            );
            return Ok(api::Reply::Pending(rx));
        }
        if !config.enabled {
            return Err(api::error("dictation_disabled", DISABLED_MESSAGE));
        }
        if method == "dictation.cancel" {
            let job = params["job"].as_str().ok_or("Expected dictation job")?;
            if self.live.get(job).is_some_and(|s| s.owner == owner) {
                self.live.remove(job);
            }
            if let Some(work) = self.workers.get(job).filter(|w| w.owner == owner) {
                work.canceled.store(true, Ordering::Release);
            }
            return ready(json!({"canceled":true}));
        }
        Err(api::error("unknown_method", "Unknown dictation method"))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn enabled_config() -> Config {
        Config {
            enabled: true,
            ..Config::default()
        }
    }
    fn result(reply: api::Reply) -> Value {
        match reply {
            api::Reply::Ready(value) => value["result"].clone(),
            _ => panic!("Expected immediate reply"),
        }
    }
    fn later(reply: api::Reply) -> Value {
        match reply {
            api::Reply::Pending(rx) => {
                rx.recv_timeout(Duration::from_secs(5)).unwrap()["result"].clone()
            }
            _ => panic!("Expected a worker reply"),
        }
    }
    /// Only the Gemini key exists, from the configured source.
    fn gemini_only() -> Service {
        Service {
            secret: |name, _| Ok((name == "GRAFFITTY_GEMINI_API_KEY").then(|| "gemini-key".into())),
            ..Service::default()
        }
    }
    #[test]
    fn disabled_by_default_never_resolves_credentials_or_accepts_audio() {
        let config = Config::default();
        assert!(!config.enabled);
        let mut service = Service {
            secret: |_, _| panic!("Disabled dictation must not access credentials"),
            ..Service::default()
        };
        let settings = result(
            service
                .request(&config, 1, "dictation.settings", &json!({}), None)
                .unwrap(),
        );
        assert_eq!(settings["enabled"], false);
        assert!(
            settings["message"]
                .as_str()
                .unwrap()
                .contains("server.toml")
        );
        for method in [
            "dictation.begin",
            "dictation.append",
            "dictation.transcribe",
            "dictation.live.begin",
            "dictation.live.append",
            "dictation.live.finish",
            "dictation.live.poll",
        ] {
            let error = match service.request(
                &config,
                1,
                method,
                &json!({"enabled":true,"size":100,"format":"opus","sample_rate":48000}),
                Some(&[0, 0]),
            ) {
                Err(error) => error,
                Ok(_) => panic!("Disabled request succeeded: {method}"),
            };
            assert_eq!(api::error_details(&error)["code"], "dictation_disabled");
        }
        assert!(service.workers.is_empty() && service.live.is_empty());
    }
    #[test]
    fn gemini_defaults_to_live_1_and_accepts_explicit_35() {
        let mut config = Config::default();
        assert_eq!(config.providers["gemini"].model, "gemini-transcribe-live-1");
        config.validate().unwrap();
        config.providers.get_mut("gemini").unwrap().model = "gemini-3.5-transcribe-live".into();
        config.validate().unwrap();
    }

    #[test]
    fn settings_never_disclose_urls_key_names_or_keys() {
        let mut service = gemini_only();
        let value = later(
            service
                .request(&enabled_config(), 1, "dictation.settings", &json!({}), None)
                .unwrap(),
        );
        assert_eq!(
            value["providers"]["gemini"]["model"],
            "gemini-transcribe-live-1"
        );
        assert!(!value.to_string().contains("GRAFFITTY_"));
        assert!(!value.to_string().contains("OPENROUTER_API_KEY"));
        assert!(!value.to_string().contains("https://"));
        assert!(!value.to_string().contains("gemini-key"));
        assert_eq!(value["audio_format"], "opus");
        assert_eq!(value["sample_rate"], 48000);
        assert_eq!(value["max_batch_bytes"], MAX_BATCH_BYTES);
        assert_eq!(value["providers"].as_object().unwrap().len(), 2);
        assert_eq!(value["provider"], "auto");
        assert_eq!(
            value["default"], "gemini",
            "Auto uses the provider that has a key"
        );
        assert_eq!(value["providers"]["gemini"]["configured"], true);
        assert_eq!(value["providers"]["openai"]["configured"], false);
    }
    #[test]
    fn auto_prefers_gemini_and_explicit_providers_keep_their_model() {
        let config = enabled_config();
        let names =
            |list: Vec<(String, Provider)>| list.into_iter().map(|(n, _)| n).collect::<Vec<_>>();
        assert_eq!(names(config.candidates("")), ["gemini", "openai"]);
        assert_eq!(names(config.candidates("auto")), ["gemini", "openai"]);
        assert_eq!(names(config.candidates("openai")), ["openai"]);
        let pinned = Config {
            provider: "openai".into(),
            ..enabled_config()
        };
        assert_eq!(
            names(pinned.candidates("auto")),
            ["openai"],
            "server.toml can pin a provider"
        );
    }
    #[test]
    fn only_live_providers_and_requests_are_accepted() {
        let config = enabled_config();
        let mut service = gemini_only();
        for method in [
            "dictation.begin",
            "dictation.append",
            "dictation.transcribe",
        ] {
            assert!(
                service
                    .request(&config, 1, method, &json!({"size":100,"job":"x"}), None)
                    .is_err()
            );
        }
        assert!(service.workers.is_empty());
        assert!(service.live.is_empty());
    }
    #[test]
    fn keys_come_from_the_first_available_provider() {
        let config = enabled_config();
        let found = |key: &'static str| {
            provider::select(&config.candidates("auto"), move |name, _| {
                Ok((name == key).then(|| "k".to_owned()))
            })
            .map(|(name, _, _)| name)
        };
        assert_eq!(found("GRAFFITTY_GEMINI_API_KEY").unwrap(), "gemini");
        assert_eq!(found("GRAFFITTY_OPENAI_API_KEY").unwrap(), "openai");
        assert!(found("OPENROUTER_API_KEY").is_err());
        assert!(found("GRAFFITTY_OPENROUTER_API_KEY").is_err());
        let missing = found("UNRELATED").unwrap_err();
        assert!(
            missing.contains("GRAFFITTY_GEMINI_API_KEY") && missing.contains("secrets.toml"),
            "{missing}"
        );
    }
    #[test]
    fn selected_source_is_exclusive_and_errors_stop_auto_selection() {
        let mut config = enabled_config();
        config.providers.get_mut("gemini").unwrap().credential = Some("microphone".into());
        let selected = provider::select(&config.candidates("auto"), |env, credential| {
            assert_eq!(env, "GRAFFITTY_GEMINI_API_KEY");
            assert_eq!(credential, Some("microphone"));
            Ok(Some("synthetic-key".into()))
        })
        .unwrap();
        assert_eq!(selected.0, "gemini");
        let error = provider::select(&config.candidates("auto"), |_, credential| {
            assert_eq!(credential, Some("microphone"));
            Err("source unavailable".into())
        })
        .unwrap_err();
        assert_eq!(error, "source unavailable");
        let mut service = Service {
            secret: |_, credential| Ok(credential.map(|_| "synthetic-key".into())),
            ..Service::default()
        };
        let value = later(
            service
                .request(&config, 1, "dictation.settings", &json!({}), None)
                .unwrap(),
        );
        assert_eq!(value["providers"]["gemini"]["configured"], true);
        assert!(!value.to_string().contains("microphone"));
        assert!(!value.to_string().contains("synthetic-key"));
    }
    #[test]
    fn obsolete_dictation_source_field_is_rejected() {
        assert!(serde_json::from_value::<Provider>(json!({"key_env":"OLD_KEY"})).is_err());
    }
}
