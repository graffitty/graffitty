//! Acknowledged upload state shared by every frontend. Never retry a mutation:
//! a lost final receipt can mean the attachment was already pasted.
use anyhow::{Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use graffitty_protocol::file_transfer::{MAX_CHUNK_BYTES, Chunk, MAX_BYTES, Receipt};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const FIRST_CHUNK: usize = 4 * 1024;

// Adapted from herdr-core's next_piece (see NOTICE).
fn next_size(size: usize, elapsed: Duration, quickest: Duration) -> usize {
    let sending = elapsed.saturating_sub(quickest).max(Duration::from_millis(1));
    let fits = size as f64 * 0.350 / sending.as_secs_f64();
    (fits as usize).clamp(FIRST_CHUNK, (size * 2).min(MAX_CHUNK_BYTES))
}

pub struct Upload {
    id: String,
    name: String,
    bytes: Vec<u8>,
    paste: bool,
    offset: usize,
    awaiting: Option<(usize, Instant)>,
    chunk_size: usize,
    quickest: Duration,
    pane: Option<String>,
    complete: bool,
}
impl Upload {
    pub fn new(name: String, bytes: Vec<u8>, paste: bool) -> Result<Self> {
        ensure!(bytes.len() <= MAX_BYTES, "File exceeds the 32 MiB upload limit");
        ensure!(!name.is_empty() && name.len() <= 255 && !name.chars().any(char::is_control), "Invalid attachment name");
        Ok(Self { id: uuid::Uuid::new_v4().to_string(), name, bytes, paste,
            offset: 0, awaiting: None, chunk_size: FIRST_CHUNK, quickest: Duration::MAX, pane: None, complete: false })
    }
    pub fn next(&mut self) -> Option<Value> {
        if self.complete || self.awaiting.is_some() { return None; }
        let end = self.bytes.len().min(self.offset + self.chunk_size);
        let chunk = Chunk { id: self.id.clone(), name: self.name.clone(), size: self.bytes.len(),
            offset: self.offset, data: STANDARD.encode(&self.bytes[self.offset..end]), paste: self.paste };
        self.awaiting = Some((end, Instant::now()));
        let mut params = json!({"upload":chunk});
        if let Some(pane) = &self.pane { params["target"] = json!(pane); }
        Some(params)
    }
    pub fn accept(&mut self, response: &Value) -> Result<Option<String>> {
        if let Some(error) = response.get("error") { bail!("{}", error["message"].as_str().unwrap_or("File upload failed")); }
        // A lost connection or timeout answers with a transport error, not a receipt.
        if response["type"] == "error" { bail!("{}", response["message"].as_str().unwrap_or("File upload failed")); }
        let Some(result) = response.get("result").filter(|result| !result.is_null()) else { bail!("File upload was not acknowledged") };
        let receipt: Receipt = serde_json::from_value(result.clone())?;
        let (end, sent) = self.awaiting.ok_or_else(|| anyhow::anyhow!("Unexpected file upload acknowledgment"))?;
        ensure!(receipt.id == self.id && end == receipt.received
            && receipt.pane.starts_with('t') && graffitty_protocol::pane_id::parse(&receipt.pane).is_some()
            && self.pane.as_ref().is_none_or(|p| p == &receipt.pane), "Invalid file upload acknowledgment");
        ensure!(receipt.path.is_some() == (receipt.received == self.bytes.len()), "Incomplete file upload acknowledgment");
        let elapsed = sent.elapsed();
        self.quickest = self.quickest.min(elapsed);
        self.chunk_size = next_size(self.chunk_size, elapsed, self.quickest);
        self.offset = receipt.received;
        self.awaiting = None;
        self.pane = Some(receipt.pane);
        self.complete = receipt.path.is_some();
        Ok(receipt.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fast_receipts_reach_one_mib_and_slow_receipts_shrink() {
        let base = Duration::from_millis(80);
        let mut size = FIRST_CHUNK;
        for _ in 0..10 { size = next_size(size, base, base); }
        assert_eq!(size, 1024 * 1024);
        assert_eq!(next_size(size, base + Duration::from_millis(700), base), size / 2);
        assert_eq!(next_size(FIRST_CHUNK, Duration::from_secs(5), base), FIRST_CHUNK);
    }

    #[test]
    fn receipts_pin_the_resolved_pane() {
        let bytes = vec![0xa5; FIRST_CHUNK + 1];
        let mut upload = Upload::new("image.png".into(), bytes.clone(), true).unwrap();
        let first = upload.next().unwrap();
        assert!(upload.next().is_none());
        assert_eq!(STANDARD.decode(first["upload"]["data"].as_str().unwrap()).unwrap(), bytes[..FIRST_CHUNK]);
        let receipt = |received, path: Option<&str>| json!({"result":{"id":first["upload"]["id"],"pane":"t7","received":received,"path":path}});
        assert!(upload.accept(&receipt(FIRST_CHUNK-1, None)).is_err());
        assert!(upload.accept(&receipt(FIRST_CHUNK, None)).unwrap().is_none());
        let last = upload.next().unwrap();
        assert_eq!(last["target"], "t7");
        assert_eq!(last["upload"]["offset"], FIRST_CHUNK);
        assert_eq!(upload.accept(&receipt(bytes.len(), Some("/fixture/image.png"))).unwrap().as_deref(), Some("/fixture/image.png"));
        assert!(upload.next().is_none());
    }

    #[test]
    fn transport_errors_report_their_message() {
        let mut upload = Upload::new("image.png".into(), vec![1; 8], true).unwrap();
        upload.next().unwrap();
        let lost = json!({"type":"error","code":"owner_unavailable","message":"Session owner disconnected or timed out"});
        assert_eq!(upload.accept(&lost).unwrap_err().to_string(), "Session owner disconnected or timed out");
        assert_eq!(upload.accept(&json!({"type":"ack"})).unwrap_err().to_string(), "File upload was not acknowledged");
    }
}
