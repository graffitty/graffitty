//! Compare foreground timer service with identical redraw demand before, during and after PTY output.
use super::*;

#[derive(Default)]
pub(super) struct Trial {
    started: Option<Instant>,
    previous_poll: Option<Instant>,
    gaps: [Vec<Duration>; 3],
    last_counter: Option<u32>,
    changes: usize,
    completed: bool,
}

fn animate(window: &mut Window) {
    window.on_next_frame(|window, _| {
        window.refresh();
        animate(window);
    });
}

impl Trial {
    pub(super) fn step(&mut self, ui: &mut Desktop, win: &mut Window) -> Result<bool> {
        let Some(id) = ui.pane else { return Ok(false) };
        let Some(frame) = ui.frames.get(&id) else {
            return Ok(false);
        };
        let now = Instant::now();
        let Some(started) = self.started else {
            win.activate_window();
            animate(win);
            // The shell echoes the command. Only the writer emits the complete marker.
            let command = concat!(
                "python3 -c 'import time; time.sleep(5); t=time.monotonic(); i=0\n",
                "while time.monotonic()-t<6:\n",
                " print((\"frame\"+\"-load-%d\\n\"%i)*20,end=\"\",flush=True); i+=1; time.sleep(.02)\n",
                "print(\"frame\"+\"-load-complete\",flush=True)'\r"
            );
            ui.connection
                .client
                .input(SessionId(id), command.as_bytes())?;
            self.started = Some(now);
            eprintln!(
                "Frame trial started {:?}, bounds {:?}, scale {}",
                std::time::SystemTime::now(),
                win.bounds(),
                win.scale_factor()
            );
            return Ok(false);
        };
        let elapsed = now - started;
        anyhow::ensure!(elapsed < Duration::from_secs(25), "Frame trial timed out");
        let old_phase = self.phase();
        for row in frame.lines.iter().rev() {
            let line: String = row.iter().map(|cell| cell.2.as_str()).collect();
            let Some(marker) = line.trim().strip_prefix("frame-load-") else {
                continue;
            };
            if marker == "complete" {
                self.completed = true;
                break;
            }
            if let Ok(counter) = marker.parse::<u32>() {
                if self.last_counter != Some(counter) {
                    self.last_counter = Some(counter);
                    self.changes += 1;
                }
                break;
            }
        }
        let phase = self.phase();
        if let Some(previous) = self.previous_poll.replace(now) {
            if phase == old_phase && elapsed.as_secs() >= 1 {
                self.gaps[phase].push(now - previous);
            }
        }
        if !self.completed || self.gaps[2].len() < 50 {
            return Ok(false);
        }
        anyhow::ensure!(
            self.changes > 20,
            "Only {} distinct terminal counters rendered",
            self.changes
        );
        for (label, gaps) in ["idle", "busy", "recovered"]
            .into_iter()
            .zip(&mut self.gaps)
        {
            anyhow::ensure!(!gaps.is_empty(), "Missing {label} samples");
            gaps.sort_unstable();
            eprintln!(
                "{label} poll interval (50 ms timer), n={}, median={:?}, p95={:?}, max={:?}",
                gaps.len(),
                gaps[gaps.len() / 2],
                gaps[(95 * gaps.len()).div_ceil(100) - 1],
                gaps.last().unwrap()
            );
        }
        eprintln!(
            "Frame trial completed with {} distinct terminal counters",
            self.changes
        );
        Ok(true)
    }

    fn phase(&self) -> usize {
        if self.completed {
            2
        } else if self.last_counter.is_some() {
            1
        } else {
            0
        }
    }
}
