//! Handle server BEL notifications independently of terminal scene replay.
use super::*;
use std::time::{Duration, Instant};

pub(super) struct Flash {
    start: Instant,
    duration: Duration,
    color: Rgba,
}

impl Flash {
    pub(super) fn tint(&self) -> Option<Rgba> {
        let remaining = self.duration.checked_sub(self.start.elapsed())?;
        let mut color = self.color;
        color.a *= remaining.as_secs_f32() / self.duration.as_secs_f32();
        Some(color)
    }
}

impl Desktop {
    pub(super) fn bell_preferences(&self) -> (i64, String, bool) {
        let terminal = self.settings.settings.terminal.as_ref();
        let color = terminal
            .and_then(|settings| settings.visual_bell_color.as_ref())
            .map(|color| color.as_str())
            .unwrap_or("#ffffff40");
        (
            terminal
                .and_then(|t| t.visual_bell_duration_ms)
                .unwrap_or(0)
                .clamp(0, 60000),
            color.to_owned(),
            terminal.and_then(|t| t.audible_bell).unwrap_or(false),
        )
    }

    /// Flashes the pane; an unfocused window asks for attention and the
    /// audible bell beeps (TerminalIntegrationUI._bell/_audible_bell).
    pub(super) fn ring_bell(&mut self, id: u64, _cx: &mut App) {
        let (ms, color, audible) = self.bell_preferences();
        if ms > 0
            && let Ok(color) = Rgba::try_from(color.as_str())
        {
            self.bell_flashes.insert(
                id,
                Flash {
                    start: Instant::now(),
                    duration: Duration::from_millis(ms as u64),
                    color,
                },
            );
        }
        #[cfg(target_os = "macos")]
        if !self.looked_at(_cx) {
            use objc2_app_kit::{NSApplication, NSRequestUserAttentionType};
            if let Some(main) = objc2::MainThreadMarker::new() {
                NSApplication::sharedApplication(main)
                    .requestUserAttention(NSRequestUserAttentionType::InformationalRequest);
            }
        }
        // The windowless test app (`e2e`) stays silent.
        if audible && !cfg!(feature = "e2e") {
            #[cfg(target_os = "macos")]
            objc2_app_kit::NSBeep();
        }
        // Linux and Windows: the window's own attention request (X11
        // urgency, FlashWindowEx) and system bell. Deferred: the poll that
        // rings may run inside this window's update.
        #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "android")))]
        {
            let attention = !self.looked_at(_cx);
            if attention || audible {
                let window = self.host_window;
                _cx.defer(move |cx| {
                    let _ = window.update(cx, |_, window, _| {
                        if attention {
                            window.request_attention();
                        }
                        if audible {
                            window.play_system_bell();
                        }
                    });
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    // Explicit imports: `use super::*` would shadow `#[test]` with `gpui::test`.
    use super::Flash;
    use gpui::Rgba;
    use std::time::{Duration, Instant};

    #[test]
    fn flash_tint_fades_over_duration_and_stops_when_expired() {
        let color = Rgba { r: 1.0, g: 0.5, b: 0.25, a: 0.4 };
        let active = Flash {
            start: Instant::now(),
            duration: Duration::from_secs(10),
            color,
        };
        let tint = active.tint().expect("active bell flash produces a tint");
        assert_eq!((tint.r, tint.g, tint.b), (color.r, color.g, color.b));
        assert!(tint.a > 0.0 && tint.a <= color.a);

        if let Some(earlier) = Instant::now().checked_sub(Duration::from_secs(5)) {
            let faded = Flash {
                start: earlier,
                duration: Duration::from_secs(10),
                color,
            };
            let faded_tint = faded.tint().expect("mid-duration bell flash still tints");
            assert!(faded_tint.a > 0.0 && faded_tint.a < tint.a, "alpha fades over duration");
        }

        if let Some(past) = Instant::now().checked_sub(Duration::from_millis(50)) {
            let expired = Flash {
                start: past,
                duration: Duration::from_millis(10),
                color,
            };
            assert!(expired.tint().is_none(), "expired bell flash stops tinting");
        }
    }
}
