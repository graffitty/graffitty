//! Graffitty bench: where a frame's CPU time goes, split into off-screen
//! work (layer captures, headless frames) and the on-screen window draw.
//! Only `render-counts` builds record anything; other builds compile the
//! hooks to nothing.

/// One profile entry. `*Nanos` are CPU nanoseconds; the rest are counts.
#[derive(Clone, Copy)]
#[cfg_attr(not(feature = "render-counts"), allow(dead_code))]
pub(crate) enum Profile {
    /// Whole `record_frame`, including the parts below that run inside it.
    RecordNanos,
    /// Instance bank growth (`grow_instance_data`): new buffer or texture.
    GrowNanos,
    Grows,
    /// `write_buffer_with`: wgpu's staging allocation.
    StageNanos,
    /// Copying instance records into staging (or the WebGL texture).
    WriteNanos,
    /// Dropping the staging view: wgpu queues the copy to the bank.
    CommitNanos,
    UploadBytes,
    /// `prepare_texture_bind_groups`.
    PrepareNanos,
    /// Pass encoding, from after `prepare_texture_bind_groups` to `finish`.
    /// Mid-frame path uploads land here as well as in the upload entries.
    EncodeNanos,
    /// `CommandEncoder::finish`.
    FinishNanos,
    /// `queue.submit`, in the bank active when it runs.
    SubmitNanos,
    /// Surface texture acquisition (on-screen only).
    AcquireNanos,
    /// `queue.present` (on-screen only).
    PresentNanos,
    /// Uploads written straight into a mapped slot (`direct_upload.rs`).
    DirectUploads,
    /// Unmapping direct slots before submit and mapping them after.
    RemapNanos,
}

/// Entries per bank.
#[cfg_attr(not(feature = "render-counts"), allow(dead_code))]
pub const PROFILE_LEN: usize = Profile::RemapNanos as usize + 1;

/// JSON keys for [`take_profile`], in [`Profile`] order.
#[cfg(feature = "render-counts")]
pub const PROFILE_NAMES: [&str; PROFILE_LEN] = [
    "record_ns", "grow_ns", "grows", "stage_ns", "write_ns", "commit_ns", "upload_bytes",
    "prepare_ns", "encode_ns", "finish_ns", "submit_ns", "acquire_ns", "present_ns",
    "direct_uploads", "remap_ns",
];

#[cfg(feature = "render-counts")]
thread_local! {
    static PROFILE: std::cell::Cell<[[u64; PROFILE_LEN]; 2]> =
        const { std::cell::Cell::new([[0; PROFILE_LEN]; 2]) };
    static ON_SCREEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[inline(always)]
pub(crate) fn profile(kind: Profile, n: u64) {
    #[cfg(feature = "render-counts")]
    PROFILE.with(|banks| {
        let mut all = banks.get();
        all[ON_SCREEN.get() as usize][kind as usize] += n;
        banks.set(all);
    });
    #[cfg(not(feature = "render-counts"))]
    let _ = (kind, n);
}

/// This thread's profile since the last call: `[off_screen, on_screen]`,
/// each in [`Profile`] order. Reading resets it.
#[cfg(feature = "render-counts")]
pub fn take_profile() -> [[u64; PROFILE_LEN]; 2] {
    PROFILE.with(|banks| banks.replace([[0; PROFILE_LEN]; 2]))
}

/// A started timer; [`Clock::stop`] adds the elapsed time to an entry.
pub(crate) struct Clock(#[cfg(feature = "render-counts")] std::time::Instant);

impl Clock {
    #[inline(always)]
    pub(crate) fn start() -> Self {
        #[cfg(feature = "render-counts")]
        return Self(std::time::Instant::now());
        #[cfg(not(feature = "render-counts"))]
        Self()
    }

    #[inline(always)]
    pub(crate) fn stop(self, kind: Profile) {
        #[cfg(feature = "render-counts")]
        profile(kind, self.0.elapsed().as_nanos() as u64);
        #[cfg(not(feature = "render-counts"))]
        let _ = kind;
    }
}

/// While alive, entries go to the on-screen bank. The window draw holds
/// one after committing pending captures, so their submit stays off-screen.
#[must_use]
pub(crate) struct OnScreen(#[cfg(feature = "render-counts")] bool);

impl OnScreen {
    #[inline(always)]
    pub(crate) fn begin() -> Self {
        #[cfg(feature = "render-counts")]
        return Self(ON_SCREEN.replace(true));
        #[cfg(not(feature = "render-counts"))]
        Self()
    }
}

impl Drop for OnScreen {
    #[inline(always)]
    fn drop(&mut self) {
        #[cfg(feature = "render-counts")]
        ON_SCREEN.set(self.0);
    }
}
