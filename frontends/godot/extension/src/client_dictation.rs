//! Device-local live transcription. The socket and credentials stay on the device.
use godot::prelude::*;
use graffitty_dictation_audio::{
    client_provider::{self as provider, FAILED},
    realtime::Session,
};

#[derive(GodotClass)]
#[class(base=RefCounted, init)]
pub struct ClientDictationProtocol {
    base: Base<RefCounted>,
    session: Option<Session>,
}

fn error(result: Result<(), String>) -> GString {
    result
        .err()
        .map_or_else(GString::new, |message| GString::from(message.as_str()))
}

#[godot_api]
impl ClientDictationProtocol {
    #[func]
    fn models(&self, provider: GString) -> PackedStringArray {
        provider::models(&provider.to_string())
            .iter()
            .map(|&id| GString::from(id))
            .collect()
    }

    #[func]
    fn begin_live(&mut self, provider: GString, model: GString, key: GString) -> GString {
        self.session = None;
        error(
            Session::new(
                &provider.to_string(),
                &model.to_string(),
                &key.to_string(),
                "",
            )
            .map(|session| self.session = Some(session)),
        )
    }

    #[func]
    fn append_live(&mut self, pcm: PackedByteArray) -> GString {
        let Some(session) = self.session.as_mut() else {
            return GString::from(FAILED);
        };
        error(session.append_pcm16(pcm.as_slice()))
    }

    #[func]
    fn finish_live(&mut self) -> GString {
        let Some(session) = self.session.as_mut() else {
            return GString::from(FAILED);
        };
        error(session.finish())
    }

    #[func]
    fn poll_live(&self) -> VarDictionary {
        let mut result = VarDictionary::new();
        if let Some(session) = &self.session {
            let snapshot = session.snapshot();
            result.set("text", snapshot.text.as_str());
            result.set("done", snapshot.done);
            if let Some(message) = snapshot.error {
                result.set("error", message.as_str());
            }
        } else {
            result.set("error", FAILED);
        }
        result
    }

    #[func]
    fn cancel_live(&mut self) {
        self.session = None;
    }
}
