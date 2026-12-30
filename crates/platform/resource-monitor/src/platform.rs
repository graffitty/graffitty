use super::Reading;
pub(super) struct Backend;
impl Backend {
    pub fn labels(&self) -> (&'static str, &'static str) {
        ("unavailable", "Memory")
    }
    pub fn new(_pid: u32) -> Result<Self, String> {
        Err(
            "Native accounting boundary must be established before PTY launch on this platform"
                .into(),
        )
    }
    pub fn sample(&mut self) -> Result<Reading, String> {
        Err("No accounting boundary".into())
    }
}
