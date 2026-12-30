//! A frontend's VT replica. Query responses belong exclusively to the server.
use crate::{
    effects,
    images::ImageMirror,
    input::{MouseEncoder, MouseInput},
    tools,
};
use anyhow::{Result, anyhow, ensure};
use graffitty_terminal_core::{
    TerminalLimits,
    progress::Progress,
    repaint::{self, ResizeRepaint},
    screen,
    vt::{
        Terminal,
        render::{CursorVisualStyle, RenderState},
        screen::Screen,
        style::RgbColor,
        selection::gesture::Gesture,
        terminal::ScrollViewport,
    },
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Update {
    pub columns: u16,
    pub rows: u16,
    #[serde(default)]
    pub reset: bool,
    #[serde(default)]
    pub exited: bool,
    pub limits: TerminalLimits,
}

/// Owner output that arrived while copy mode froze the screen.
enum Held {
    Stream(Update, Vec<u8>),
    Scene(crate::scene::Commit),
}

/// HELD_LIMIT: past this, held output applies even while frozen.
const HELD_LIMIT: usize = 64 * 1024 * 1024;

struct LiveFrame {
    // Resetting an OSC color to an unset default can leave the previous
    // value in a retained render state even when all rows are rebuilt.
    colors: [Option<RgbColor>; 3],
    state: RenderState<'static>,
    rows: screen::SnapshotRows,
}

pub struct Mirror {
    live: Option<LiveFrame>,
    spare: Option<screen::Frame>,
    // Tracked references must be retired before the VT they belong to.
    pub tools: tools::Controller,
    held: Vec<Held>,
    held_bytes: usize,
    pub selection_gesture: Option<Gesture<'static>>,
    /// A Shift+press resizing the selection, until its release.
    pub selection_extend: Option<graffitty_terminal_core::selection_extend::Extend>,
    /// Persistent mouse encoder so motion events deduplicate within a cell.
    pub mouse_encoder: MouseEncoder,
    /// Per-cell underline style, SGR 58 color, and SGR 53 overline from the last frame.
    pub decorations: screen::Decorations,
    pub vt: Terminal<'static, 'static>,
    pub images: ImageMirror,
    pub events: effects::Events,
    pub progress: Progress,
    pub columns: u16,
    pub rows: u16,
    pub limits: TerminalLimits,
    /// Viewport cell under the hardware cursor, including when DECTCEM hides it.
    pub logical_cursor: Option<[u16; 2]>,
    pub scroll: f32,
    pub revision: u64,
    pub exited: bool,
    cell: (u32, u32),
    /// Whether the program has drawn since the grid last changed size.
    repaint: ResizeRepaint,
}

impl Mirror {
    /// Copy mode reads a still screen, as tmux copy mode does: owner output
    /// waits, then applies in order on refresh (`r`) or exit.
    fn hold(&mut self, update: Held) -> Result<bool> {
        let bytes = match &update {
            Held::Stream(_, bytes) => bytes.len(),
            Held::Scene(commit) => commit.held_bytes(),
        };
        self.held_bytes = self.held_bytes.saturating_add(256).saturating_add(bytes);
        self.held.push(update);
        self.tools.held_output = true;
        self.revision = self.revision.wrapping_add(1);
        if self.held_bytes > HELD_LIMIT {
            return self.catch_up_now();
        }
        Ok(false)
    }

    /// Apply held output once copy mode closed or asked for a refresh.
    /// Returns true when the caller must reapply its frontend appearance.
    pub fn catch_up(&mut self) -> Result<bool> {
        let refresh = self.tools.take_refresh();
        if self.held.is_empty() || (self.tools.frozen() && !refresh) {
            self.tools.held_output = !self.held.is_empty();
            return Ok(false);
        }
        self.catch_up_now()
    }

    fn catch_up_now(&mut self) -> Result<bool> {
        self.vt.scroll_viewport(ScrollViewport::Bottom);
        let mut reset = false;
        let held = std::mem::take(&mut self.held);
        self.held_bytes = 0;
        self.tools.held_output = false;
        for update in held {
            reset |= match update {
                Held::Stream(update, bytes) => self.apply_now(&update, &bytes)?,
                Held::Scene(commit) => self.apply_scene_now(commit)?,
            };
        }
        if self.tools.frozen() {
            // A refresh keeps copy mode or Quick Select open on the viewport it shows.
            self.vt.scroll_viewport(ScrollViewport::Bottom);
            self.vt
                .scroll_viewport(ScrollViewport::Delta(-(self.scroll.ceil() as isize)));
            self.tools.refresh_frozen(&mut self.vt);
            let bar = self.vt.scrollbar()?;
            self.scroll = bar.total.saturating_sub(bar.len).saturating_sub(bar.offset) as f32;
            self.vt.scroll_viewport(ScrollViewport::Bottom);
        }
        self.revision = self.revision.wrapping_add(1);
        Ok(reset)
    }

    pub fn apply_scene(&mut self, commit: crate::scene::Commit) -> Result<bool> {
        if self.tools.frozen() {
            return self.hold(Held::Scene(commit));
        }
        let reset = self.catch_up()?;
        Ok(self.apply_scene_now(commit)? || reset)
    }

    fn apply_scene_now(&mut self, mut commit: crate::scene::Commit) -> Result<bool> {
        let reset = commit.terminal.is_some();
        self.prepare_update(&commit.update, reset);
        let before = self.vt.active_screen().ok();
        // Let the VT track the visible row while new output advances the live bottom.
        let reading_history = self.scroll > 0.;
        let fraction = self.scroll.ceil() - self.scroll;
        let mut top = 0;
        if reading_history {
            self.vt.scroll_viewport(ScrollViewport::Bottom);
            self.vt.scroll_viewport(ScrollViewport::Delta(-(self.scroll.ceil() as isize)));
            if reset {
                top = self.vt.scrollbar()?.offset;
            }
        }
        // Before a snapshot replaces the screen: whether the old one showed content.
        self.repaint.note_size((self.columns, self.rows), (commit.update.columns, commit.update.rows), &self.vt);
        if let Some(terminal) = commit.terminal.take() {
            self.tools.cancel();
            if let Some(mut gesture) = self.selection_gesture.take() { gesture.reset(&self.vt); }
            self.selection_extend = None;
            self.mouse_encoder.reset();
            self.decorations.clear();
            self.images.reset_stream();
            self.progress = Progress::new();
            self.vt = terminal.adopt();
            self.events = effects::Events::attach(&mut self.vt)?;
        }
        if self.limits != commit.update.limits {
            self.images = ImageMirror::new_with_limits(&mut self.vt, self.cell, commit.update.limits)?;
            self.vt.set_kitty_image_storage_limit(0)?;
            self.limits = commit.update.limits;
        }
        self.columns = commit.update.columns;
        self.rows = commit.update.rows;
        self.exited = commit.update.exited;
        self.vt.resize(self.columns, self.rows, self.cell.0, self.cell.1)?;
        if reset && reading_history {
            self.vt.scroll_viewport(ScrollViewport::Row(top as usize));
        }
        if let Some(graphics) = commit.graphics { self.images.scene = Some(graphics); }
        self.progress.feed(&commit.text);
        let painted = self.events.feed(&mut self.images, &mut self.vt, &commit.text);
        self.repaint.note_output(painted, &self.vt, self.columns, self.rows);
        // Returning from a full-screen app must reveal the restored shell,
        // rather than a previously scrolled primary viewport.
        if before == Some(Screen::Alternate) && self.vt.active_screen().ok() == Some(Screen::Primary) {
            self.scroll = 0.;
            self.vt.scroll_viewport(ScrollViewport::Bottom);
        } else if reading_history {
            let bar = self.vt.scrollbar()?;
            self.scroll = (bar.total.saturating_sub(bar.len).saturating_sub(bar.offset) as f32
                - fraction).max(0.);
            self.vt.scroll_viewport(ScrollViewport::Bottom);
        }
        self.revision = self.revision.wrapping_add(1);
        self.capture_damage();
        Ok(reset)
    }
    /// Grid size changes this mirror has applied.
    pub fn resizes(&self) -> u64 {
        self.repaint.resizes()
    }

    /// The program has drawn since the grid last changed size: after a
    /// resize, its repaint for the new size has started to show. On the
    /// alternate screen, a repaint that so far only cleared it is not drawn.
    pub fn drawn_since_resize(&self) -> bool {
        self.repaint.drawn_since_resize()
    }

    /// A full-screen program (the alternate screen) shows: it redraws
    /// itself for a new size, where the primary screen's reflow is final.
    pub fn full_screen(&self) -> bool {
        repaint::full_screen(&self.vt)
    }

    /// Only the program's own repaint shows the new size: a full-screen
    /// program, or a primary screen the resize emptied (`ResizeRepaint`).
    pub fn needs_repaint(&self) -> bool {
        self.repaint.needs_repaint(&self.vt)
    }

    pub fn new(columns: u16, rows: u16, cell: (u32, u32), limits: TerminalLimits) -> Result<Self> {
        let (vt, images, events) = Self::create(columns, rows, cell, limits)?;
        Ok(Self {
            live: None,
            spare: None,
            tools: Default::default(),
            held: Vec::new(),
            held_bytes: 0,
            selection_gesture: None,
            selection_extend: None,
            mouse_encoder: MouseEncoder::new()?,
            decorations: screen::Decorations::new(),
            vt,
            images,
            events,
            progress: Progress::new(),
            columns,
            rows,
            limits,
            logical_cursor: None,
            scroll: 0.,
            revision: 0,
            exited: false,
            cell,
            repaint: ResizeRepaint::default(),
        })
    }

    fn create(
        columns: u16,
        rows: u16,
        cell: (u32, u32),
        limits: TerminalLimits,
    ) -> Result<(Terminal<'static, 'static>, ImageMirror, effects::Events)> {
        ensure!(
            columns > 0 && rows > 0,
            "Terminal grid dimensions must be nonzero"
        );
        limits.validate().map_err(anyhow::Error::msg)?;
        let mut vt = graffitty_terminal_core::new_vt(columns, rows, limits.scrollback_bytes as usize)?;
        let images = ImageMirror::new_with_limits(&mut vt, cell, limits)?;
        let events = effects::Events::attach(&mut vt)?;
        // Deliberately no on_pty_write, bell, or notification callback: replay
        // cannot answer the application's queries or deliver notifications twice.
        Ok((vt, images, events))
    }

    /// Replace VT state while retaining the viewer's scroll preference. Adapters
    /// may explicitly set scroll to zero for their own checkpoint UX policy.
    /// Callers must reapply their appearance defaults after a successful reset.
    pub fn reset(&mut self, columns: u16, rows: u16, limits: TerminalLimits) -> Result<()> {
        self.invalidate_frame_cache();
        let (vt, images, events) = Self::create(columns, rows, self.cell, limits)?;
        self.tools.cancel();
        self.held.clear();
        self.held_bytes = 0;
        self.tools.held_output = false;
        if let Some(mut gesture) = self.selection_gesture.take() {
            gesture.reset(&self.vt);
        }
        self.selection_extend = None;
        self.mouse_encoder.reset();
        self.decorations.clear();
        self.vt = vt;
        self.images = images;
        self.events = events;
        self.progress = Progress::new();
        self.columns = columns;
        self.rows = rows;
        self.limits = limits;
        self.revision = self.revision.wrapping_add(1);
        Ok(())
    }

    pub fn cell_size(&self) -> (u32, u32) {
        self.cell
    }

    pub fn set_cell_size(&mut self, cell: (u32, u32)) -> Result<()> {
        if cell != self.cell {
            self.invalidate_frame_cache();
        }
        self.images.set_cell_size(&mut self.vt, cell)?;
        self.cell = cell;
        self.revision = self.revision.wrapping_add(1);
        Ok(())
    }

    /// Returns true when the caller must reapply its frontend appearance.
    pub fn apply(&mut self, update: &Update, bytes: &[u8]) -> Result<bool> {
        ensure!(
            update.columns > 0 && update.rows > 0,
            "Terminal grid dimensions must be nonzero"
        );
        if update.reset {
            return self.apply_now(update, bytes);
        }
        if self.tools.frozen() {
            return self.hold(Held::Stream(update.clone(), bytes.to_vec()));
        }
        let reset = self.catch_up()?;
        Ok(self.apply_now(update, bytes)? || reset)
    }

    fn apply_now(&mut self, update: &Update, bytes: &[u8]) -> Result<bool> {
        self.prepare_update(update, update.reset);
        let before = self.vt.active_screen().ok();
        self.repaint.note_size((self.columns, self.rows), (update.columns, update.rows), &self.vt);
        if update.reset {
            self.reset(
                update.columns,
                update.rows,
                update.limits,
            )?;
        } else if (update.columns, update.rows) != (self.columns, self.rows) {
            self.vt
                .resize(update.columns, update.rows, self.cell.0, self.cell.1)?;
        }
        self.progress.feed(bytes);
        let painted = self.events.feed(&mut self.images, &mut self.vt, bytes);
        if before == Some(Screen::Alternate) && self.vt.active_screen().ok() == Some(Screen::Primary) {
            self.scroll = 0.;
            self.vt.scroll_viewport(ScrollViewport::Bottom);
        }
        self.columns = update.columns;
        self.rows = update.rows;
        self.exited = update.exited;
        self.repaint.note_output(painted, &self.vt, self.columns, self.rows);
        self.revision = self.revision.wrapping_add(1);
        self.capture_damage();
        Ok(update.reset)
    }

    fn prepare_update(&mut self, update: &Update, reset: bool) {
        if reset || self.scroll != 0. || self.columns != update.columns
            || self.rows != update.rows || self.exited != update.exited
        {
            self.invalidate_frame_cache();
        }
    }

    fn live_colors(&self) -> Result<[Option<RgbColor>; 3]> {
        Ok([self.vt.fg_color()?, self.vt.bg_color()?, self.vt.cursor_color()?])
    }

    // A selection reader can consume the VT's dirty flags. Transfer them to
    // our own state before returning to the caller, even for batched writes.
    fn capture_damage(&mut self) {
        let Some(mut live) = self.live.take() else { return };
        if self.live_colors().ok() == Some(live.colors) && live.state.update(&self.vt).is_ok() {
            self.live = Some(live);
        } else {
            self.spare = None;
        }
    }

    pub fn invalidate_frame_cache(&mut self) {
        self.live = None;
        self.spare = None;
    }

    /// Donate a uniquely owned frame after the frontend has replaced it.
    pub fn recycle_frame(&mut self, frame: screen::Frame) {
        if self.live.is_some() {
            self.spare = Some(frame);
        }
    }

    /// Encode a mouse event with this pane's persistent encoder so drag and
    /// hover (`DECSET 1002/1003`) motions deduplicate within the same cell.
    pub fn encode_mouse(&mut self, input: &MouseInput) -> Result<Vec<u8>> {
        self.mouse_encoder.encode_tracked(&self.vt, input)
    }

    pub fn text(&self, scrollback: bool) -> Result<String> {
        graffitty_terminal_core::terminal_text::capture(&self.vt, self.columns, scrollback)
            .map_err(anyhow::Error::msg)
    }

    /// Run a terminal tool at the displayed scroll position and retain its new
    /// viewport for both the next frame and the next key.
    ///
    /// A tool that moves the viewport (a prompt jump, a page, a key that
    /// returns to the bottom) bumps `revision`, so an animation still easing
    /// toward an older scroll (`prompt_selection::Motion`) stops instead of
    /// overwriting it on its next tick.
    pub fn with_tool_viewport<T>(
        &mut self,
        run: impl FnOnce(&mut tools::Controller, &mut Terminal<'static, 'static>) -> Result<T>,
    ) -> Result<T> {
        self.invalidate_frame_cache();
        let before = self.scroll;
        self.vt.scroll_viewport(ScrollViewport::Delta(-(self.scroll.ceil() as isize)));
        self.tools.viewport_requested = false;
        self.tools.viewport_clipped = before.fract() > 0.;
        let result = run(&mut self.tools, &mut self.vt);
        self.tools.viewport_clipped = false;
        let bar = self.vt.scrollbar();
        self.vt.scroll_viewport(ScrollViewport::Bottom);
        let bar = bar?;
        let after = bar.total.saturating_sub(bar.len).saturating_sub(bar.offset) as f32;
        // Ordinary edits see a whole-row VT but must preserve the sub-row offset.
        if after != before.ceil() || self.tools.viewport_requested {
            self.scroll = after;
            self.revision = self.revision.wrapping_add(1);
        }
        result
    }

    /// Start a terminal tool at the displayed viewport. Non-freezing commands
    /// exit any frozen overlay and catch up held output before acting on the
    /// live screen; the returned bool is true when the caller must reapply its
    /// frontend appearance.
    pub fn start_tool(&mut self, command: &str, query: &str) -> Result<(tools::Effect, bool)> {
        let unfreezes = matches!(
            command,
            "copy_last_output"
                | "previous_prompt"
                | "next_prompt"
                | "scroll_page_up"
                | "scroll_page_down"
                | "scroll_top"
                | "scroll_bottom"
                | "cancel"
        ) || (command == "search" && !query.is_empty());
        let mut reset = false;
        if unfreezes && self.tools.frozen() {
            self.with_tool_viewport(|tools, vt| tools.start(vt, "cancel", ""))?;
            reset = self.catch_up()?;
        }
        let effect = self.with_tool_viewport(|tools, vt| tools.start(vt, command, query))?;
        if !self.tools.frozen() {
            reset |= self.catch_up()?;
        }
        Ok((effect, reset))
    }

    /// Snapshot the fractional viewport; glyph shaping and pixels stay outside.
    pub fn frame(&mut self, font_size: u16) -> Result<(screen::Frame, f32)> {
        let rows = f32::from(self.rows);
        self.frame_visible(font_size, rows)
    }

    /// Like `frame`, for a text area `visible_rows` cells tall: rows below the
    /// grid that the area's remainder or the scroll translation reveals are
    /// appended (see `extra_rows`).
    pub fn frame_visible(&mut self, font_size: u16, visible_rows: f32) -> Result<(screen::Frame, f32)> {
        let live = self.live.take();
        let spare = self.spare.take();
        self.scroll = self.scroll.clamp(0., self.vt.scrollback_rows()? as f32);
        self.vt.scroll_viewport(ScrollViewport::Bottom);
        self.vt
            .scroll_viewport(ScrollViewport::Delta(-(self.scroll.ceil() as isize)));
        let result = (|| {
            let colors = self.live_colors()?;
            let live = live.filter(|live| self.scroll == 0. && live.colors == colors);
            let incremental = live.is_some();
            let mut live = match live {
                Some(live) => live,
                None => LiveFrame { colors, state: RenderState::new()?, rows: Default::default() },
            };
            let view = live.state.update(&self.vt)?;
            let (mut frame, mut decorations) = if incremental {
                live.rows.snapshot(&self.vt, &view, self.columns, self.rows, self.exited, spare)
            } else {
                screen::snapshot_from_view(&self.vt, &view, self.columns, self.rows, self.exited)
            }.map_err(|e| anyhow!(e.to_string()))?;
            self.logical_cursor = view
                .cursor_viewport()?
                .map(|p| [p.x.saturating_sub(u16::from(p.at_wide_tail)), p.y]);
            if view.cursor_visual_style()? == CursorVisualStyle::BlockHollow {
                frame.cursor_style = 8 - u8::from(view.cursor_blinking()?);
            }
            frame.font_size = font_size;
            self.tools.decorate(&self.vt, &mut frame, self.rows);
            let fraction = self.scroll.ceil() - self.scroll;
            let extra = extra_rows(visible_rows, self.rows, self.scroll);
            if extra > 0 {
                self.vt.scroll_viewport(ScrollViewport::Delta(extra as isize));
                let (next, next_dec) =
                    screen::snapshot_with_decorations(&self.vt, self.columns, self.rows, self.exited)
                        .map_err(|e| anyhow!(e.to_string()))?;
                let skip = next.lines.len().saturating_sub(extra);
                let base_row = frame.lines.len();
                frame.lines.extend(next.lines.into_iter().skip(skip));
                for ((row, col), dec) in next_dec {
                    if usize::from(row) >= skip {
                        decorations.insert(((base_row + usize::from(row) - skip) as u16, col), dec);
                    }
                }
            }
            if self.scroll == 0. {
                view.clean()?;
                self.live = Some(live);
            }
            self.decorations = decorations;
            Ok((frame, fraction))
        })();
        self.vt.scroll_viewport(ScrollViewport::Bottom);
        result
    }
}

/// Rows drawn below the grid: the text area's sub-row remainder plus the
/// fractional scroll translation, limited to the history rows below the
/// viewport. A live bottom reveals nothing.
pub fn extra_rows(visible_rows: f32, rows: u16, scroll: f32) -> usize {
    let fraction = scroll.ceil() - scroll;
    ((visible_rows + fraction - f32::from(rows)).ceil().max(0.) as usize)
        .min(scroll.max(0.).ceil() as usize)
        .min(usize::from(rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_rows_move_from_the_spare_without_copying_text() {
        let mut m = Mirror::new(20, 4, (10, 20), Default::default()).unwrap();
        let update = Update { columns: 20, rows: 4, reset: false, exited: false, limits: Default::default() };
        m.apply(&update, b"first\r\n\x1b[4msecond\x1b[0m\r\nthird").unwrap();
        m.frame(16).unwrap();
        let (mut spare, _) = m.frame(16).unwrap();
        let text = spare.lines[0][0].2.as_ptr();
        spare.lines[2][0].2 = "label".into();
        m.recycle_frame(spare);
        m.apply(&update, b"\x1b[2;1H\x1b[2K").unwrap();
        let (next, _) = m.frame(16).unwrap();
        assert_eq!(text, next.lines[0][0].2.as_ptr());
        assert!(next.lines[1].is_empty());
        assert!(m.decorations.is_empty());
        assert_eq!(next.lines[2][0].2, "t");
    }

    #[test]
    fn retained_colors_and_cursor_match_fresh_state_after_each_control() {
        let mut m = Mirror::new(20, 5, (10, 20), Default::default()).unwrap();
        let update = Update { columns: 20, rows: 5, reset: false, exited: false, limits: Default::default() };
        for control in [
            "abc\x1b[31mred\x1b[0m", "\x1b]10;#123456\x07", "\x1b]11;#654321\x07",
            "\x1b]110\x07", "\x1b]111\x07", "\x1b]12;#aabbcc\x07", "\x1b]112\x07",
            "\x1b]4;1;#234567\x07", "\x1b]104;1\x07", "\x1b]4;1;#345678\x07", "\x1b]104\x07",
            "\x1b[?5h", "\x1b[?5l", "\x1b[1 q", "\x1b[2 q", "\x1b[3 q", "\x1b[4 q",
            "\x1b[5 q", "\x1b[6 q", "\x1b[?25l", "\x1b[?25h", "\x1b[?12l", "\x1b[?12h",
        ] {
            m.apply(&update, control.as_bytes()).unwrap();
            let (actual, _) = m.frame(18).unwrap();
            let fresh = screen::snapshot(&m.vt, 20, 5, false).unwrap();
            assert!(actual == fresh, "control {control:?}");
            m.recycle_frame(actual);
        }
        // No hand-out between the override and reset.
        m.apply(&update, b"\x1b]10;#fabcde\x07").unwrap();
        m.apply(&update, b"\x1b]110\x07").unwrap();
        assert!(m.frame(18).unwrap().0 == screen::snapshot(&m.vt, 20, 5, false).unwrap());
    }

    #[test]
    fn incremental_frames_match_fresh_snapshots() {
        for seed in 1..=8 {
            for grid in [(16, 6), (48, 12)] {
                compare_frames(seed * 0x19ab_3571, grid);
            }
        }
    }

    fn compare_frames(mut seed: u32, (columns, rows): (u16, u16)) {
        use graffitty_terminal_core::{theme, vt::{selection::Selection, terminal::{Point, PointCoordinate}}};
        let mut m = Mirror::new(columns, rows, (10, 20), Default::default()).unwrap();
        let mut random = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let mut donor = None;
        for step in 0..400 {
            let mut update = Update {
                columns: m.columns, rows: m.rows, exited: false, reset: false, limits: m.limits,
            };
            let action = random() % 52;
            let y = random() % u32::from(m.rows) + 1;
            let x = random() % u32::from(m.columns) + 1;
            let write = format!("\x1b[{y};{x}H{step}");
            let page;
            let bytes = match action {
                0 => { update.columns = 12 + (random() % 32) as u16; update.rows = 4 + (random() % 8) as u16; "" }
                1 => { update.reset = true; "reset" }
                2 => { update.exited = true; "" }
                3 => "\x1b[?1049h\x1b[2Jalt",
                4 => "\x1b[?1049l",
                5 => "\x1b[4:3;58;5;1;31m한글e\u{301}🐈\x1b[0m",
                6 => "\x1b[2K",
                7 => "\x1b[2J",
                8 => "\x1b]4;1;#0102fa\x07",
                9 => "\x1b]104\x07",
                10 => "\x1b[?5h",
                11 => "\x1b[?5l",
                12 => "\x1b[?25l\x1b[6 q",
                13 => "\x1b[?25h\x1b[1 q",
                14 => "\x1b[999;1H\r\nrow\r\nrow\r\nrow",
                15 => { m.scroll = 1.25; "" }
                16 | 17 => { m.scroll = 0.; "" }
                18 => {
                    let mut t = theme::defaults(&m.vt).unwrap();
                    t.foreground[1] = random() as u8;
                    t.palette[1][0] = random() as u8;
                    theme::apply(&mut m.vt, &t).unwrap();
                    ""
                }
                19 => {
                    let cell = |x| m.vt.grid_ref(Point::Screen(PointCoordinate { x, y: 0 })).unwrap();
                    let sel = Selection::new(cell(0), cell(3), false);
                    m.vt.set_selection(Some(&sel)).unwrap();
                    ""
                }
                20 => { m.vt.set_selection(None).unwrap(); "" }
                21 => {
                    m.with_tool_viewport(|tools, vt| tools.start(vt, "scroll_bottom", "")).unwrap();
                    ""
                }
                22 => "\x1b[7;48;2;0;1;2;53mtest\x1b[0m",
                23 => "\x1b]2;title\x07\x1b[?2004h",
                25 => "\x1b[2;1H\x1b[2L",
                26 => "\x1b[2;1H\x1b[M",
                27 => "\x1b[2S",
                28 => "\x1b[T",
                29 => "\x1b[2;5r\x1b[2;1H\x1bM\x1b[r",
                30 => "\x1b[2;5r\x1b[5;1H\n\x1b[r",
                31 => "\x1b[3@",
                32 => "\x1b[2P",
                33 => "\x1b[4X",
                34 => "\x1b[0J",
                35 => "\x1b[1J",
                36 => "\x1b[3J",
                37 => "a\tb\tabcdefghijklmnopqrstuvwxyz0123456789abcdefghijklmnopqrstuvwxyz",
                38 => {
                    page = format!("\x1b[2J\x1b[H{}", vec!["page"; usize::from(m.rows)].join("\r\n"));
                    &page
                }
                39 => { m.set_cell_size((8 + random() % 5, 18 + random() % 5)).unwrap(); "" }
                40 => {
                    m.tools.start(&mut m.vt, "copy_mode", "").unwrap();
                    m.vt.scroll_viewport(ScrollViewport::Bottom);
                    m.apply(&update, b"held").unwrap();
                    m.tools.key(&mut m.vt, &serde_json::json!({"action":"key","key":"Escape"})).unwrap();
                    m.catch_up().unwrap();
                    ""
                }
                41 => "\x1b]10;#112233\x07",
                42 => "\x1b]11;#445566\x07",
                43 => "\x1b]12;#abcdef\x07",
                44 => "\x1b]110\x07",
                45 => "\x1b]111\x07",
                46 => "\x1b]112\x07",
                47 => "\x1b]104;1\x07",
                _ => &write,
            };
            if step % 3 == 0 && !update.reset {
                m.apply_scene(crate::scene::Commit {
                    update, revision: step, payload_bytes: bytes.len(), graphics: None,
                    terminal: None, text: bytes.as_bytes().to_vec(),
                }).unwrap();
            } else if action != 24 {
                m.apply(&update, bytes.as_bytes()).unwrap();
            }
            if random() % 4 == 0 {
                // A second reader consumes VT damage between two batched writes.
                screen::snapshot(&m.vt, m.columns, m.rows, m.exited).unwrap();
                m.apply(&Update { columns: m.columns, rows: m.rows, reset: false,
                    exited: m.exited, limits: m.limits }, b"\x1b[H!").unwrap();
            }
            if random() % 3 != 0 && let Some(old) = donor.take() {
                m.recycle_frame(old);
            }
            let height = f32::from(m.rows) + 0.5;
            let (mut actual, fraction) = m.frame_visible(15, height).unwrap();
            let cursor = m.logical_cursor;
            let decorations = m.decorations.clone();
            let (without_spare, repeated_fraction) = m.frame_visible(15, height).unwrap();
            assert!(actual == without_spare, "repeat step {step}, action {action}");
            assert_eq!(fraction, repeated_fraction);
            assert_eq!(cursor, m.logical_cursor);
            assert_eq!(decorations, m.decorations);

            // A new state reads the whole grid independently. Restore the
            // incremental state so the next edit builds on the tested frame.
            let live = m.live.take();
            let (fresh, expected_fraction) = m.frame_visible(15, height).unwrap();
            m.live = live;
            assert_eq!(fraction, expected_fraction);
            assert_eq!(cursor, m.logical_cursor, "step {step}");
            assert_eq!(decorations, m.decorations, "step {step}");
            if actual != fresh {
                assert_eq!(serde_json::to_value(&actual).unwrap(), serde_json::to_value(&fresh).unwrap(),
                    "step {step}, action {action}");
            }
            match random() % 5 {
                0 => actual.lines.clear(),
                1 => actual.lines[0].push(screen::Cell(0, 1, "label".into(), "".into(), "".into(), 0)),
                2 => continue,
                _ => {}
            }
            donor = Some(actual);
        }
    }

    #[test]
    fn fresh_full_screen_snapshot_is_not_evidence_of_new_pty_output() {
        use crate::scene::Replica;
        use graffitty_protocol::terminal_scene::Transaction;

        let mut owner = graffitty_terminal_core::new_vt(42, 11, 1024 * 1024).unwrap();
        owner.vt_write(b"\x1b[?1049hGRID42x11");
        owner.resize(119, 29, 10, 20).unwrap();
        let snapshot = graffitty_terminal_core::checkpoint::capture_frontend(&mut owner).unwrap();
        let mut replica = Replica::default();
        let mut mirror = Mirror::new(119, 29, (10, 20), Default::default()).unwrap();
        let mut apply = |revision: u64, bytes: &[u8]| {
            let initial = revision == 1;
            let update = Update {
                columns: 119, rows: 29, reset: initial, exited: false, limits: Default::default(),
            };
            let tx = Transaction {
                revision, base: revision - 1, snapshot: initial, replace: false,
                offset: 0, total: bytes.len(), commit: true, graphics_bytes: 0,
            };
            let commit = replica.push(update, tx, bytes).unwrap().unwrap();
            mirror.apply_scene(commit).unwrap();
            assert!(mirror.full_screen());
            assert_eq!(mirror.resizes(), 0);
            mirror.text(false).unwrap()
        };
        assert!(apply(1, &snapshot).contains("GRID42x11"));
        assert!(apply(2, b"\x1b[?25l").contains("GRID42x11"));
        assert!(apply(3, b"\x1b[HGRID119x29").contains("GRID119x29"));
    }

    #[test]
    fn a_resize_waits_for_output_at_the_new_size() {
        let mut mirror = Mirror::new(24, 8, (10, 22), Default::default()).unwrap();
        let at = |columns, rows| Update { columns, rows, reset: false, exited: false, limits: Default::default() };
        mirror.apply(&at(24, 8), b"prompt").unwrap();
        assert_eq!((mirror.resizes(), mirror.drawn_since_resize()), (0, true));
        mirror.apply(&at(16, 8), b"").unwrap();
        assert_eq!(mirror.resizes(), 1);
        assert!(!mirror.drawn_since_resize(), "the resize alone is not the program's repaint");
        mirror.apply(&at(16, 8), b"").unwrap();
        assert!(!mirror.drawn_since_resize(), "an empty update at the same size is not a repaint");
        mirror.apply(&at(16, 8), b"\x1b[H\x1b[2Jrepaint").unwrap();
        assert!(mirror.drawn_since_resize());
        // Output that arrives with the resize is already at the new size.
        mirror.apply(&at(24, 6), b"repaint").unwrap();
        assert_eq!((mirror.resizes(), mirror.drawn_since_resize()), (2, true));
    }

    #[test]
    fn cursor_output_over_old_cells_does_not_release_a_resized_program() {
        let mut mirror = Mirror::new(24, 8, (10, 22), Default::default()).unwrap();
        let at = |columns| Update { columns, rows: 8, reset: false, exited: false, limits: Default::default() };
        mirror.apply(&at(24), b"\x1b[?1049hold frame").unwrap();
        for columns in [30, 16] {
            for part in [b"\x1b[?25".as_slice(), b"l\x1b[H\x1b(", b"B\x1b[m", b"\x1b[3J", b"\x1b[03J", b"\x1b]2;title\x07\x1b[31m",
                         b"\x1b[?2026h\x1b[2J", b"first", b"second"] {
                mirror.apply(&at(columns), part).unwrap();
                assert!(!mirror.drawn_since_resize(), "still waiting after {part:?}");
            }
            mirror.apply(&at(columns), b"\x1b[?2026l").unwrap();
            assert!(mirror.drawn_since_resize());
        }
    }

    #[test]
    fn a_full_screen_clear_alone_is_not_the_repaint() {
        let mut mirror = Mirror::new(24, 8, (10, 22), Default::default()).unwrap();
        let at = |columns, rows| Update { columns, rows, reset: false, exited: false, limits: Default::default() };
        mirror.apply(&at(24, 8), b"\x1b[?1049h\x1b[?25lold frame").unwrap();
        assert!(mirror.full_screen() && mirror.drawn_since_resize());
        // A slow TUI clears for its new size, then draws a moment later.
        mirror.apply(&at(30, 8), b"\x1b[H\x1b[2J").unwrap();
        assert!(!mirror.drawn_since_resize(), "a blank alternate screen is not the repaint yet");
        mirror.apply(&at(30, 8), b"\x1b[6;1H").unwrap();
        assert!(!mirror.drawn_since_resize(), "cursor moves draw nothing");
        mirror.apply(&at(30, 8), b"\x1b[6;1H\x1b[48;2;255;128;0m  \x1b[0m").unwrap();
        assert!(mirror.drawn_since_resize(), "coloured cells are its repaint");
        // Clearing with the size, then drawing in the same write, counts at once.
        mirror.apply(&at(24, 8), b"\x1b[H\x1b[2Jnew frame").unwrap();
        assert_eq!((mirror.resizes(), mirror.drawn_since_resize()), (2, true));
        // A cleared shell (primary screen) is final: its reflow shows.
        mirror.apply(&at(24, 8), b"\x1b[?1049l").unwrap();
        mirror.apply(&at(20, 8), b"\x1b[H\x1b[2J").unwrap();
        assert!(!mirror.full_screen() && mirror.drawn_since_resize());
    }

    #[test]
    fn logical_cursor_tracks_movement_while_hidden() {
        let mut mirror = Mirror::new(24, 8, (10, 22), Default::default()).unwrap();
        mirror.vt.vt_write(b"\x1b[2;3H");
        assert_eq!(mirror.frame(16).unwrap().0.cursor, [2, 1]);
        mirror.vt.vt_write(b"\x1b[?25l\x1b[4;5H");
        assert!(mirror.frame(16).unwrap().0.cursor.is_empty());
        assert_eq!(mirror.logical_cursor, Some([4, 3]));
        mirror.vt.vt_write(b"\x1b[?25h");
        assert_eq!(mirror.frame(16).unwrap().0.cursor, [4, 3]);
    }

    #[test]
    fn extra_rows_cover_remainder_and_fraction_within_history() {
        assert_eq!(extra_rows(30., 30, 0.), 0);
        assert_eq!(extra_rows(30.7, 30, 0.), 0, "the live bottom has no rows below");
        assert_eq!(extra_rows(30.7, 30, 5.), 1);
        assert_eq!(extra_rows(30.7, 30, 4.5), 2, "remainder plus half a row");
        assert_eq!(extra_rows(30., 30, 4.25), 1);
        assert_eq!(extra_rows(30.7, 30, 0.5), 1, "limited to the history below");
    }

    #[test]
    fn coalesced_rich_clipboard_transfer_keeps_final_commit_after_64_packets() {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        use graffitty_terminal_core::clipboard_core::{Action, Transfer};
        let payload = vec![0xa5; 200 * 1024];
        let encoded = STANDARD.encode(&payload);
        let mut wire = b"before\r\n\x1b]5522;type=write\x1b\\".to_vec();
        for part in encoded.as_bytes().chunks(4096) {
            wire.extend_from_slice(b"\x1b]5522;type=wdata:mime=aW1hZ2UvcG5n;");
            wire.extend_from_slice(part);
            wire.extend_from_slice(b"\x1b\\");
        }
        wire.extend_from_slice(b"\x1b]5522;type=wdata\x1b\\after");
        // One coalesced IPC payload and arbitrary transport fragment boundaries
        // must complete the same transfer and leave surrounding terminal text.
        for chunk_size in [wire.len(), 37] {
            let mut mirror = Mirror::new(24, 4, (10, 22), Default::default()).unwrap();
            let update = Update {
                columns: 24,
                rows: 4,
                reset: false,
                exited: false,
                limits: Default::default(),
            };
            for part in wire.chunks(chunk_size) {
                mirror.apply(&update, part).unwrap();
            }
            let mut transfer = Transfer::default();
            let mut committed = None;
            for event in mirror.events.drain() {
                if let effects::Event::Rich(packet) = event {
                    if let Action::Write { data, .. } = transfer.feed(&packet, true, true) {
                        assert!(committed.replace(data).is_none(), "exactly one commit");
                    }
                }
            }
            assert_eq!(
                committed.expect("final commit must survive coalescing")["image/png"].as_slice(),
                payload
            );
            let text = mirror.text(false).unwrap();
            assert!(text.contains("before") && text.contains("after"));
        }
    }

    #[test]
    fn checkpoint_keeps_limits_retires_modal_refs_and_allows_fresh_output() {
        let limits = TerminalLimits {
            kitty_image_storage_mb: 0,
            ..Default::default()
        };
        let mut mirror = Mirror::new(24, 4, (10, 22), limits).unwrap();
        mirror.vt.vt_write(b"https://example.test\r\n");
        mirror
            .tools
            .start(&mut mirror.vt, "quick_select", "")
            .unwrap();
        assert!(mirror.tools.active());
        let epoch = mirror.events.epoch;
        let update = Update {
            columns: 24,
            rows: 4,
            reset: true,
            exited: false,
            limits,
        };
        mirror
            .apply(
                &update,
                b"\x1bc\x1b_Ga=T,f=24,s=1,v=1,i=7,q=2;/wAA\x1b\\AFTER",
            )
            .unwrap();
        assert!(!mirror.tools.active());
        assert_ne!(mirror.events.epoch, epoch);
        assert_eq!(mirror.limits, limits);
        assert!(mirror.vt.kitty_graphics().unwrap().is_none_or(|graphics| graphics.image(7).is_none()));
        assert_ne!(mirror.vt.is_kitty_image_from_file_allowed().unwrap(), Some(true));
        assert!(mirror.text(true).unwrap().contains("AFTER"));
    }

    #[test]
    fn tiny_font_cells_stay_positive_and_restore_the_terminal_geometry() {
        let metrics = crate::metrics::CellMetrics::default();
        let normal = metrics.cell_size(16.);
        let mut mirror = Mirror::new(80, 24, normal, Default::default()).unwrap();
        mirror.vt.vt_write(b"TINY_FONT_CHECK");
        let mut previous = (0, 0);
        let mut previous_size = 16;
        for size in [16, 5, 3, 2, 1, 2, 16] {
            mirror.set_cell_size(metrics.cell_size(size as f32)).unwrap();
            let (width, height) = mirror.cell_size();
            assert!(width > 0 && height > 0);
            let grid = (800 / width, 480 / height);
            if size <= previous_size {
                assert!(grid.0 >= previous.0 && grid.1 >= previous.1);
            }
            let update = Update {
                columns: grid.0 as u16,
                rows: grid.1 as u16,
                reset: false,
                exited: false,
                limits: Default::default(),
            };
            mirror.apply(&update, b"").unwrap();
            let frame = mirror.frame(size).unwrap().0;
            assert_eq!((frame.columns, frame.rows, frame.font_size), (update.columns, update.rows, size));
            previous_size = size;
            previous = grid;
            assert_eq!(mirror.images.cell_size(), (width, height));
        }
        assert_eq!(mirror.cell_size(), normal);
        assert!(mirror.text(false).unwrap().contains("TINY_FONT_CHECK"));
    }

    #[test]
    fn terminal_updates_preserve_fractional_history_and_reset_exit_and_progress() {
        let mut mirror = Mirror::new(80, 20, (10, 20), Default::default()).unwrap();
        let mut update = Update { columns: 80, rows: 20, reset: false, exited: false, limits: Default::default() };
        let lines = (0..60).map(|n| format!("line {n}")).collect::<Vec<_>>().join("\r\n");
        mirror.apply(&update, lines.as_bytes()).unwrap();
        let scrollbar = mirror.vt.scrollbar().unwrap();
        assert_eq!(scrollbar.len, 20);
        assert!(scrollbar.total > scrollbar.len);
        mirror.apply(&update, b"\x1b]0;build\x07\x1b]9;4;1;42\x07").unwrap();
        assert_eq!(mirror.vt.title().unwrap(), b"build");
        assert_eq!((mirror.progress.state, mirror.progress.value), (1, 42));
        mirror.scroll = 2.25;
        assert_eq!(mirror.frame(16).unwrap().1, 0.75);
        assert_eq!(mirror.scroll, 2.25);
        mirror.start_tool("scroll_bottom", "").unwrap();
        assert_eq!(mirror.scroll, 0.);
        mirror.apply(&update, b"\x1b[?1049h").unwrap();
        assert!(mirror.full_screen());
        update.columns = 100;
        update.rows = 24;
        update.exited = true;
        mirror.apply(&update, b"\x1b[?1049l").unwrap();
        assert_eq!((mirror.columns, mirror.rows), (100, 24));
        assert_eq!(mirror.vt.scrollbar().unwrap().len, 24);
        assert!(!mirror.full_screen());
        assert!(mirror.exited);
        update.reset = true;
        update.exited = false;
        update.columns = 80;
        update.rows = 20;
        mirror.apply(&update, b"").unwrap();
        assert!(!mirror.exited);
        assert_eq!((mirror.progress.state, mirror.progress.value), (0, -1));
    }

    #[test]
    fn fractional_frame_is_a_view_and_preserves_retained_history() {
        let mut mirror = Mirror::new(24, 4, (10, 22), Default::default()).unwrap();
        let update = Update {
            columns: 24,
            rows: 4,
            reset: false,
            exited: false,
            limits: Default::default(),
        };
        mirror
            .apply(&update, b"one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nsix")
            .unwrap();
        let text = mirror.text(true).unwrap();
        mirror.scroll = 1.5;
        let (frame, fraction) = mirror.frame(16).unwrap();
        assert_eq!(fraction, 0.5);
        assert_eq!(frame.lines.len(), 5);
        assert_eq!(mirror.text(true).unwrap(), text);
        let scrollbar = mirror.vt.scrollbar().unwrap();
        assert_eq!(scrollbar.offset, scrollbar.total - scrollbar.len);
    }

    #[test]
    fn previous_prompt_reveals_the_partial_top_row_before_stepping_back() {
        let mut m = Mirror::new(20, 3, (10, 20), Default::default()).unwrap();
        for _ in 0..5 {
            m.vt.vt_write(b"\x1b]133;A\x07$ \x1b]133;B\x07cmd\r\n\x1b]133;C\x07out\r\n\x1b]133;D;0\x07");
        }
        let rows = graffitty_terminal_core::protocol::prompt_rows(&m.vt);
        let bottom = m.vt.scrollback_rows().unwrap() as usize;
        m.scroll = (bottom - rows[2]) as f32 - 0.5;
        for expected in [rows[2], rows[1]] {
            m.with_tool_viewport(|tools, vt| tools.start(vt, "previous_prompt", "")).unwrap();
            assert_eq!(m.scroll, (bottom - expected) as f32);
        }
    }

    /// A prompt jump or scroll command during a prompt-selection motion
    /// ends the motion: its next tick must not pull the viewport back.
    #[test]
    fn a_tool_scroll_ends_a_running_prompt_motion() {
        use crate::tools::prompt_selection::Prompts;
        use graffitty_terminal_core::vt::{selection::Selection, terminal::{Point, PointCoordinate}};
        use std::time::Duration;
        let mut m = Mirror::new(20, 3, (10, 20), Default::default()).unwrap();
        for i in 0..5 {
            m.vt.vt_write(format!("\x1b]133;A\x07$ \x1b]133;B\x07cmd{i}\r\n\x1b]133;C\x07out{i}\r\n\x1b]133;D;0\x07").as_bytes());
        }
        let start_motion = |m: &mut Mirror| {
            let cell = |x, y| m.vt.grid_ref(Point::Screen(PointCoordinate { x, y })).unwrap();
            let selection = Selection::new(cell(2, 5), cell(1, 3), false);
            m.vt.set_selection(Some(&selection)).unwrap();
            Prompts::default().jump(1, m, false, false).unwrap().unwrap()
        };
        let pending = start_motion(&mut m);
        m.with_tool_viewport(|tools, vt| tools.start(vt, "scroll_bottom", "")).unwrap();
        assert!(!pending.advance(&mut m, Duration::from_millis(16)));
        assert_eq!(m.scroll, 0.);
        let motion = start_motion(&mut m);
        assert!(motion.advance(&mut m, Duration::from_millis(16)), "the motion is running");
        assert!(m.scroll > 0.);
        m.with_tool_viewport(|tools, vt| tools.start(vt, "scroll_bottom", "")).unwrap();
        assert_eq!(m.scroll, 0.);
        assert!(!motion.advance(&mut m, Duration::from_millis(32)), "the jump ended the motion");
        assert_eq!(m.scroll, 0., "the old motion no longer moves the viewport");
    }

    /// A tool that leaves the viewport where it was keeps the revision, so
    /// per-revision caches (prompt stops) survive ordinary keys.
    #[test]
    fn a_tool_that_does_not_scroll_keeps_the_revision() {
        let mut m = Mirror::new(20, 3, (10, 20), Default::default()).unwrap();
        m.vt.vt_write(b"one\r\ntwo\r\nthree\r\nfour\r\nfive");
        let revision = m.revision;
        m.with_tool_viewport(|_, _| Ok(())).unwrap();
        assert_eq!((m.scroll, m.revision), (0., revision));
        m.scroll = 0.5;
        m.with_tool_viewport(|_, _| Ok(())).unwrap();
        assert_eq!((m.scroll, m.revision), (0.5, revision));
        m.with_tool_viewport(|tools, vt| tools.start(vt, "scroll_top", "")).unwrap();
        assert!(m.scroll > 0.);
        assert_ne!(m.revision, revision);
    }

    #[test]
    fn copy_motion_retains_the_viewport_across_frames() {
        let mut mirror = Mirror::new(76, 18, (10, 22), Default::default()).unwrap();
        for row in 1..=120 {
            mirror.vt.vt_write(format!("row-{row:03}\r\n").as_bytes());
        }
        mirror.with_tool_viewport(|tools, vt| tools.start(vt, "copy_mode", "")).unwrap();
        for key in ["g", "g", "3", "0", "j", "1", "1", "k", "0"] {
            mirror.with_tool_viewport(|tools, vt| {
                tools.key(vt, &serde_json::json!({"action": "key_press", "key": key}))
            }).unwrap();
            mirror.frame(16).unwrap();
        }
        let (frame, _) = mirror.frame(16).unwrap();
        let text = |row: usize| frame.lines[row].iter().map(|cell| cell.2.as_str()).collect::<String>();
        assert_eq!(text(0), "row-014");
        assert_eq!(text(6), "row-020");
    }

    #[test]
    fn frozen_snapshot_counts_resident_scrollback_toward_refresh() {
        use crate::scene::Replica;
        use graffitty_protocol::terminal_scene::Transaction;

        let mut mirror = Mirror::new(400, 24, (10, 22), Default::default()).unwrap();
        mirror.tools.start(&mut mirror.vt, "copy_mode", "").unwrap();
        // Exercise the threshold without allocating 64 MiB of earlier updates.
        mirror.held_bytes = HELD_LIMIT - (2 << 20);
        let mut bytes = b"line\r\n".repeat(1_024);
        bytes.extend_from_slice(b"latest");
        let tx = Transaction {
            revision: 1, base: 0, snapshot: true, replace: true, offset: 0,
            total: bytes.len(), commit: true, graphics_bytes: 0,
        };
        let update = Update { columns: 400, rows: 24, reset: true, exited: false, limits: Default::default() };
        let snapshot = Replica::default().push(update, tx, &bytes).unwrap().unwrap();
        assert!(snapshot.text.is_empty());
        assert!(mirror.apply_scene(snapshot).unwrap(), "snapshot must refresh the held screen");
        assert!(mirror.held.is_empty());
        assert!(mirror.text(false).unwrap().contains("latest"));
    }

    #[test]
    fn copy_mode_freezes_output_until_refresh_or_exit() {
        let mut mirror = Mirror::new(24, 4, (10, 22), Default::default()).unwrap();
        let update = Update {
            columns: 24,
            rows: 4,
            reset: false,
            exited: false,
            limits: Default::default(),
        };
        mirror.apply(&update, b"BEFORE\r\n").unwrap();
        mirror.tools.start(&mut mirror.vt, "copy_mode", "").unwrap();
        mirror.vt.scroll_viewport(ScrollViewport::Bottom);
        mirror.apply(&update, b"DURING\r\n").unwrap();
        assert!(!mirror.text(true).unwrap().contains("DURING"), "Copy mode holds owner output");
        assert!(mirror.tools.status().ends_with("[frozen: new output, r refreshes]"));
        assert_eq!(mirror.tools.snapshot()["copy"]["held_output"], true);
        let key = |mirror: &mut Mirror, key: &str| {
            mirror
                .tools
                .key(&mut mirror.vt, &serde_json::json!({"action":"key","key":key}))
                .unwrap();
            mirror.vt.scroll_viewport(ScrollViewport::Bottom);
            mirror.catch_up().unwrap();
        };
        key(&mut mirror, "r");
        assert!(mirror.text(true).unwrap().contains("DURING"), "r applies held output");
        assert_eq!(mirror.tools.mode(), Some("copy_mode"), "r keeps copy mode open");
        mirror.apply(&update, b"FIRST ").unwrap();
        mirror.apply(&update, b"SECOND\r\n").unwrap();
        assert!(!mirror.text(true).unwrap().contains("FIRST"));
        key(&mut mirror, "Escape");
        assert!(!mirror.tools.active());
        assert!(mirror.text(true).unwrap().contains("FIRST SECOND"), "Held output applies in order on exit");
        assert!(!mirror.tools.status().contains("frozen"));
    }

    #[test]
    fn quick_select_freezes_output_until_exit_and_refreshes_at_held_limit() {
        let mut mirror = Mirror::new(40, 6, (10, 22), Default::default()).unwrap();
        let update = Update {
            columns: 40,
            rows: 6,
            reset: false,
            exited: false,
            limits: Default::default(),
        };
        let commit = |text: &[u8]| crate::scene::Commit {
            update: update.clone(),
            revision: 1,
            payload_bytes: text.len(),
            graphics: None,
            terminal: None,
            text: text.to_vec(),
        };
        mirror.apply(&update, b"https://before.test\r\n").unwrap();
        mirror.tools.start(&mut mirror.vt, "quick_select", "").unwrap();
        assert!(mirror.tools.frozen());
        assert!(!mirror.tools.copy_active());
        assert_eq!(mirror.tools.mode(), Some("quick_select"));

        mirror.apply(&update, b"QUICK_LATER\r\n").unwrap();
        mirror.apply_scene(commit(b"SCENE_LATER\r\n")).unwrap();
        let frozen_text = mirror.text(true).unwrap();
        assert!(!frozen_text.contains("QUICK_LATER"), "Quick Select holds stream output");
        assert!(!frozen_text.contains("SCENE_LATER"), "Quick Select holds scene output");
        assert!(mirror.tools.held_output);

        mirror
            .tools
            .key(&mut mirror.vt, &serde_json::json!({"action":"key","key":"Escape"}))
            .unwrap();
        mirror.catch_up().unwrap();
        assert!(!mirror.tools.active());
        assert!(!mirror.tools.frozen());
        assert!(!mirror.tools.held_output);
        let caught_up = mirror.text(true).unwrap();
        assert!(caught_up.contains("QUICK_LATER") && caught_up.contains("SCENE_LATER"));
        assert!(
            caught_up.find("QUICK_LATER") < caught_up.find("SCENE_LATER"),
            "Held output applies in order on exit",
        );

        // Reaching HELD_LIMIT drains output and rescans Quick Select matches.
        mirror.tools.start(&mut mirror.vt, "quick_select", "").unwrap();
        mirror.held_bytes = HELD_LIMIT;
        mirror
            .apply(&update, b"https://after-limit.test\r\n")
            .unwrap();
        assert!(mirror.held.is_empty());
        assert!(!mirror.tools.held_output);
        assert_eq!(mirror.tools.mode(), Some("quick_select"));
        assert!(mirror.text(true).unwrap().contains("https://after-limit.test"));
        let snap = mirror.tools.snapshot();
        assert!(
            snap["quick"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["text"] == "https://after-limit.test"),
            "Forced drain refreshes Quick Select matches: {snap}",
        );

        // Switching screens during a forced drain closes Quick Select.
        mirror.held_bytes = HELD_LIMIT;
        mirror.apply(&update, b"\x1b[?1049halt").unwrap();
        assert_eq!(mirror.tools.mode(), None);
        assert!(!mirror.tools.frozen());
    }

    #[test]
    fn quick_select_refresh_modal_action_applies_held_output_and_rescans() {
        let mut mirror = Mirror::new(40, 6, (10, 22), Default::default()).unwrap();
        let update = Update {
            columns: 40,
            rows: 6,
            reset: false,
            exited: false,
            limits: Default::default(),
        };
        mirror.apply(&update, b"https://before.test\r\n").unwrap();
        mirror.start_tool("quick_select", "").unwrap();
        assert_eq!(mirror.tools.mode(), Some("quick_select"));

        mirror.apply(&update, b"https://refreshed.test\r\n").unwrap();
        assert!(mirror.tools.held_output);
        assert!(!mirror.text(true).unwrap().contains("https://refreshed.test"));

        let (consumed, _) = mirror
            .with_tool_viewport(|tools, vt| {
                tools.key(
                    vt,
                    &serde_json::json!({
                        "action": "key_press",
                        "key": "r",
                        "ctrl": true,
                        "modal_action": "refresh"
                    }),
                )
            })
            .unwrap();
        assert!(consumed);
        assert!(!mirror.catch_up().unwrap());
        assert!(mirror.held.is_empty());
        assert!(!mirror.tools.held_output);
        assert_eq!(mirror.tools.mode(), Some("quick_select"));
        assert!(mirror.text(true).unwrap().contains("https://refreshed.test"));
        let snap = mirror.tools.snapshot();
        assert!(
            snap["quick"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["text"] == "https://refreshed.test"),
            "Quick Select refresh rescans matches: {snap}",
        );

        // Refreshing held output that switches screens closes Quick Select.
        mirror.apply(&update, b"\x1b[?1049halt").unwrap();
        assert!(mirror.tools.held_output);
        let (consumed, _) = mirror
            .with_tool_viewport(|tools, vt| {
                tools.key(
                    vt,
                    &serde_json::json!({
                        "action": "key_press",
                        "key": "r",
                        "ctrl": true,
                        "modal_action": "refresh"
                    }),
                )
            })
            .unwrap();
        assert!(consumed);
        assert!(!mirror.catch_up().unwrap());
        assert_eq!(mirror.tools.mode(), None);
        assert!(!mirror.tools.frozen());
        assert!(!mirror.tools.held_output);
    }

    #[test]
    fn reset_while_frozen_discards_stale_held_output() {
        for mode in ["quick_select", "copy_mode"] {
            let mut mirror = Mirror::new(40, 6, (10, 22), Default::default()).unwrap();
            let stream = Update {
                columns: 40,
                rows: 6,
                reset: false,
                exited: false,
                limits: Default::default(),
            };
            mirror.apply(&stream, b"https://before.test\r\n").unwrap();
            mirror.tools.start(&mut mirror.vt, mode, "").unwrap();
            assert!(mirror.tools.frozen());
            mirror.apply(&stream, b"STALE_HELD\r\n").unwrap();
            assert!(mirror.tools.held_output);

            let reset = Update { reset: true, ..stream.clone() };
            assert!(mirror.apply(&reset, b"FRESH_RESET\r\n").unwrap());
            assert!(!mirror.tools.active());
            assert!(!mirror.tools.frozen());
            assert!(!mirror.tools.held_output);
            assert!(mirror.held.is_empty());
            let text = mirror.text(true).unwrap();
            assert!(text.contains("FRESH_RESET"), "{mode}: fresh reset applied");
            assert!(!text.contains("STALE_HELD"), "{mode}: pre-reset held output discarded");

            mirror.apply(&stream, b"AFTER_RESET\r\n").unwrap();
            let next = mirror.text(true).unwrap();
            assert!(next.contains("AFTER_RESET"));
            assert!(!next.contains("STALE_HELD"), "{mode}: stale held output never replays");
        }
    }

    #[test]
    fn non_freezing_tool_commands_catch_up_held_output_before_acting() {
        use crate::scene::Replica;
        use graffitty_protocol::terminal_scene::Transaction;

        let mut mirror = Mirror::new(40, 6, (10, 22), Default::default()).unwrap();
        let update = Update {
            columns: 40,
            rows: 6,
            reset: false,
            exited: false,
            limits: Default::default(),
        };
        let commit = |text: &[u8]| crate::scene::Commit {
            update: update.clone(),
            revision: 1,
            payload_bytes: text.len(),
            graphics: None,
            terminal: None,
            text: text.to_vec(),
        };
        mirror
            .apply_scene(commit(
                b"\x1b]133;A\x07$ \x1b]133;B\x07c1\r\n\x1b]133;C\x07OLD_OUT\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07",
            ))
            .unwrap();
        mirror.start_tool("quick_select", "").unwrap();
        assert!(mirror.tools.frozen());

        mirror
            .apply_scene(commit(
                b"c2\r\n\x1b]133;C\x07NEW_OUT\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07",
            ))
            .unwrap();
        assert!(!mirror.text(true).unwrap().contains("NEW_OUT"));

        let (effect, reset) = mirror.start_tool("copy_last_output", "").unwrap();
        assert!(!reset);
        assert!(!mirror.tools.active());
        assert!(!mirror.tools.frozen());
        assert!(mirror.held.is_empty());
        assert!(!mirror.tools.held_output);
        assert_eq!(effect.copy.as_deref(), Some("NEW_OUT"));
        assert!(mirror.text(true).unwrap().contains("NEW_OUT"));

        // Held scene snapshot returns reset=true when scroll_bottom exits Quick Select.
        mirror.start_tool("quick_select", "").unwrap();
        let snap_bytes = b"1\r\n2\r\n3\r\n4\r\n5\r\n6\r\nSNAP_BOTTOM";
        let snapshot = Replica::default()
            .push(
                Update { reset: true, ..update.clone() },
                Transaction {
                    revision: 1,
                    base: 0,
                    snapshot: true,
                    replace: true,
                    offset: 0,
                    total: snap_bytes.len(),
                    commit: true,
                    graphics_bytes: 0,
                },
                snap_bytes,
            )
            .unwrap()
            .unwrap();
        assert!(!mirror.apply_scene(snapshot).unwrap());
        assert!(!mirror.held.is_empty());
        let (_, reset) = mirror.start_tool("scroll_bottom", "").unwrap();
        assert!(reset, "held snapshot catch-up must signal appearance reapply");
        assert!(!mirror.tools.frozen());
        assert!(mirror.held.is_empty());
        assert_eq!(mirror.scroll, 0.);
        assert!(mirror.text(true).unwrap().contains("SNAP_BOTTOM"));
    }

    #[test]
    fn exiting_alternate_screen_snaps_scroll_to_bottom() {
        let mut mirror = Mirror::new(24, 4, (10, 22), Default::default()).unwrap();
        let update = Update {
            columns: 24,
            rows: 4,
            reset: false,
            exited: false,
            limits: Default::default(),
        };
        let commit = |text: &[u8]| crate::scene::Commit {
            update: update.clone(),
            revision: 1,
            payload_bytes: text.len(),
            graphics: None,
            terminal: None,
            text: text.to_vec(),
        };
        mirror.apply_scene(commit(b"1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n")).unwrap();
        mirror.apply_scene(commit(b"\x1b[?1049halt")).unwrap();
        mirror.scroll = 2.0;
        mirror.apply_scene(commit(b"\x1b[?1049l")).unwrap();
        assert_eq!(mirror.scroll, 0.0);
    }

    #[test]
    fn mirror_encode_mouse_deduplicates_same_cell_motion() {
        use crate::input::{MouseAction, MouseButton, MouseGeometry, MouseInput};
        let mut mirror = Mirror::new(80, 24, (10, 20), Default::default()).unwrap();
        mirror.vt.vt_write(b"\x1b[?1003h\x1b[?1006h");
        let mut input = MouseInput {
            action: MouseAction::Motion,
            button: None,
            position: (25., 45.),
            geometry: MouseGeometry {
                screen_width: 800,
                screen_height: 480,
                cell_width: 10,
                cell_height: 20,
                padding_top: 0,
                padding_bottom: 0,
                padding_left: 0,
                padding_right: 0,
            },
            ctrl: false,
            alt: false,
            shift: false,
            meta: false,
        };
        assert_eq!(mirror.encode_mouse(&input).unwrap(), b"\x1b[<35;3;3M");
        input.position.0 = 28.;
        assert!(mirror.encode_mouse(&input).unwrap().is_empty());
        input.position.0 = 35.;
        assert_eq!(mirror.encode_mouse(&input).unwrap(), b"\x1b[<35;4;3M");
        // Press in a cell resets/tracks cell cleanly.
        input.action = MouseAction::Press;
        input.button = Some(MouseButton::Left);
        assert_eq!(mirror.encode_mouse(&input).unwrap(), b"\x1b[<0;4;3M");
    }

    #[test]
    fn scene_snapshot_and_delta_retain_soft_wraps_for_multiline_hyperlinks() {
        use crate::scene::Replica;
        use graffitty_protocol::terminal_scene::Transaction;
        use graffitty_terminal_core::{checkpoint, protocol::hyperlink_match};

        let patterns =
            effects::compile_links(&effects::Preferences::default().hyperlink_patterns).unwrap();
        let mut owner = graffitty_terminal_core::new_vt(20, 6, 1024 * 1024).unwrap();
        owner.vt_write(
            b"https://example.test/very/long/path\r\nhttps://hard.example\r\n/separate-line\r\n\x1b]8;;https://osc8.example/doc\x1b\\12345678901234567890tail\x1b]8;;\x1b\\",
        );
        let snapshot_bytes = checkpoint::capture_frontend(&mut owner).unwrap();
        let update = Update {
            columns: 20,
            rows: 6,
            reset: true,
            exited: false,
            limits: Default::default(),
        };
        let mut replica = Replica::default();
        let commit = replica
            .push(
                update.clone(),
                Transaction {
                    revision: 1,
                    base: 0,
                    snapshot: true,
                    replace: false,
                    offset: 0,
                    total: snapshot_bytes.len(),
                    commit: true,
                    graphics_bytes: 0,
                },
                &snapshot_bytes,
            )
            .unwrap()
            .unwrap();
        let mut mirror = Mirror::new(20, 6, (10, 20), Default::default()).unwrap();
        mirror.apply_scene(commit).unwrap();
        mirror.frame_visible(16, 6.0).unwrap();

        let row0 = hyperlink_match(&mirror.vt, 4, 0, &patterns).unwrap();
        let row1 = hyperlink_match(&mirror.vt, 4, 1, &patterns).unwrap();
        assert_eq!(row0.uri, "https://example.test/very/long/path");
        assert_eq!(row1, row0);

        let hard = hyperlink_match(&mirror.vt, 4, 2, &patterns).unwrap();
        assert_eq!(hard.uri, "https://hard.example");
        assert!(hyperlink_match(&mirror.vt, 4, 3, &patterns).is_none());

        let osc0 = hyperlink_match(&mirror.vt, 4, 4, &patterns).unwrap();
        let osc1 = hyperlink_match(&mirror.vt, 1, 5, &patterns).unwrap();
        assert_eq!(osc0.uri, "https://osc8.example/doc");
        assert_eq!(osc1, osc0);

        let delta_bytes = b"\r\nhttps://delta.example/wrapped/url";
        let delta = replica
            .push(
                Update { reset: false, ..update },
                Transaction {
                    revision: 2,
                    base: 1,
                    snapshot: false,
                    replace: false,
                    offset: 0,
                    total: delta_bytes.len(),
                    commit: true,
                    graphics_bytes: 0,
                },
                delta_bytes,
            )
            .unwrap()
            .unwrap();
        mirror.apply_scene(delta).unwrap();
        let d0 = hyperlink_match(&mirror.vt, 4, 4, &patterns).unwrap();
        let d1 = hyperlink_match(&mirror.vt, 4, 5, &patterns).unwrap();
        assert_eq!(d0.uri, "https://delta.example/wrapped/url");
        assert_eq!(d1, d0);
    }

    #[test]
    fn remote_ansi_color_unicode_cell_widths_and_combining_graphemes_survive_scene_commit() {
        use crate::scene::Replica;
        use graffitty_protocol::terminal_scene::Transaction;

        let bytes = "\x1b[31mREMOTE_\x1b[0mOK 한글 e\u{0301} 😀\r\n".as_bytes();
        let update = Update {
            columns: 40,
            rows: 6,
            reset: true,
            exited: false,
            limits: Default::default(),
        };
        let commit = Replica::default()
            .push(
                update,
                Transaction {
                    revision: 1,
                    base: 0,
                    snapshot: true,
                    replace: false,
                    offset: 0,
                    total: bytes.len(),
                    commit: true,
                    graphics_bytes: 0,
                },
                bytes,
            )
            .unwrap()
            .unwrap();
        let mut mirror = Mirror::new(40, 6, (10, 20), Default::default()).unwrap();
        mirror.apply_scene(commit).unwrap();
        assert!(mirror.text(false).unwrap().contains("REMOTE_OK 한글 e\u{0301} 😀"));

        let (frame, fraction) = mirror.frame(16).unwrap();
        assert_eq!(fraction, 0.0);
        let (mut styled, mut wide, mut emoji, mut combining) = (false, false, false, false);
        for row in &frame.lines {
            for cell in row {
                if cell.2 == "R" && cell.3 != frame.foreground {
                    styled = true;
                }
                if cell.2 == "한" && cell.1 == 2 {
                    wide = true;
                }
                if cell.2 == "😀" && cell.1 == 2 {
                    emoji = true;
                }
                if cell.2 == "e\u{0301}" && cell.1 == 1 {
                    combining = true;
                }
            }
        }
        assert!(styled, "SGR foreground color must survive scene replication");
        assert!(wide && emoji && combining, "Hangul/emoji width=2 and combining mark width=1");
    }

    #[test]
    fn remote_osc9_and_osc99_notifications_traverse_mirror_without_error_or_corruption() {
        use crate::scene::Replica;
        use graffitty_protocol::terminal_scene::Transaction;

        let update = Update {
            columns: 40,
            rows: 6,
            reset: true,
            exited: false,
            limits: Default::default(),
        };
        let mut replica = Replica::default();
        let snap = replica
            .push(
                update.clone(),
                Transaction {
                    revision: 1,
                    base: 0,
                    snapshot: true,
                    replace: false,
                    offset: 0,
                    total: 0,
                    commit: true,
                    graphics_bytes: 0,
                },
                b"",
            )
            .unwrap()
            .unwrap();
        let mut mirror = Mirror::new(40, 6, (10, 20), Default::default()).unwrap();
        mirror.apply_scene(snap).unwrap();

        let first = "\x1b]9;Android remote notification\x07\x1b]99;i=android-e2e;Remote Unicode 한글\x1b\\\r\nNOTIFICATION_DONE\r\n".as_bytes();
        let notify = replica
            .push(
                Update { reset: false, ..update.clone() },
                Transaction {
                    revision: 2,
                    base: 1,
                    snapshot: false,
                    replace: false,
                    offset: 0,
                    total: first.len(),
                    commit: true,
                    graphics_bytes: 0,
                },
                first,
            )
            .unwrap()
            .unwrap();
        assert_eq!(notify.text, first);
        mirror.apply_scene(notify).unwrap();

        let follow = b"NOTIFICATION_RECOVERED\r\n";
        let delta = replica
            .push(
                Update { reset: false, ..update },
                Transaction {
                    revision: 3,
                    base: 2,
                    snapshot: false,
                    replace: false,
                    offset: 0,
                    total: follow.len(),
                    commit: true,
                    graphics_bytes: 0,
                },
                follow,
            )
            .unwrap()
            .unwrap();
        mirror.apply_scene(delta).unwrap();

        let text = mirror.text(false).unwrap();
        assert!(text.contains("NOTIFICATION_DONE"));
        assert!(text.contains("NOTIFICATION_RECOVERED"));
        assert!(!text.contains("Android remote notification"));
        assert!(!text.contains("Remote Unicode"));
        assert!(mirror.events.drain().is_empty());
        assert_eq!(mirror.progress.state, 0);
    }

    #[test]
    fn reconnect_snapshot_waits_for_copy_mode_escape_then_live_output_resumes() {
        use crate::scene::Replica;
        use graffitty_protocol::terminal_scene::Transaction;

        let mut replica = Replica::default();
        let mut mirror = Mirror::new(40, 6, (10, 20), Default::default()).unwrap();
        let send = |replica: &mut Replica, mirror: &mut Mirror, revision: u64, bytes: &[u8]| {
            let snapshot = revision == 1;
            let update = Update {
                columns: 40, rows: 6, reset: snapshot, exited: false, limits: Default::default(),
            };
            let tx = Transaction {
                revision, base: revision - 1, snapshot, replace: false,
                offset: 0, total: bytes.len(), commit: true, graphics_bytes: 0,
            };
            mirror.apply_scene(replica.push(update, tx, bytes).unwrap().unwrap()).unwrap();
        };
        send(&mut replica, &mut mirror, 1, b"READY\r\n");
        mirror.start_tool("copy_mode", "").unwrap();
        send(&mut replica, &mut mirror, 2, b"OLD_DELTA\r\n");
        assert!(mirror.tools.held_output);
        let held = mirror.text(false).unwrap();
        assert!(held.contains("READY") && !held.contains("OLD_DELTA"));
        replica.reset();
        send(&mut replica, &mut mirror, 1, b"READY\r\nDURING\r\n");
        assert_eq!(mirror.tools.mode(), Some("copy_mode"));
        assert!(mirror.tools.held_output);
        let frozen = mirror.text(false).unwrap();
        assert!(frozen.contains("READY") && !frozen.contains("DURING") && !frozen.contains("OLD_DELTA"));
        mirror.with_tool_viewport(|tools, vt| {
            tools.key(vt, &serde_json::json!({"action": "key", "key": "Escape"}))
        }).unwrap();
        mirror.catch_up().unwrap();
        assert!(!mirror.tools.active() && !mirror.tools.held_output);
        let restored = mirror.text(false).unwrap();
        assert!(restored.contains("DURING") && !restored.contains("OLD_DELTA"));
        send(&mut replica, &mut mirror, 2, b"AFTER");
        let live = mirror.text(false).unwrap();
        assert!(live.contains("DURING") && live.contains("AFTER"));
    }

    #[test]
    fn copy_mode_holds_scene_deltas_until_escape_and_retains_output_on_frame() {
        use crate::scene::Replica;
        use graffitty_protocol::terminal_scene::Transaction;

        let update = Update {
            columns: 40,
            rows: 6,
            reset: false,
            exited: false,
            limits: Default::default(),
        };
        let mut replica = Replica::default();
        let before = b"REMOTE_BEFORE\r\n";
        let snap = replica
            .push(
                Update { reset: true, ..update.clone() },
                Transaction {
                    revision: 1,
                    base: 0,
                    snapshot: true,
                    replace: false,
                    offset: 0,
                    total: before.len(),
                    commit: true,
                    graphics_bytes: 0,
                },
                before,
            )
            .unwrap()
            .unwrap();
        let mut mirror = Mirror::new(40, 6, (10, 20), Default::default()).unwrap();
        mirror.apply_scene(snap).unwrap();
        assert!(mirror.text(false).unwrap().contains("REMOTE_BEFORE"));

        mirror.start_tool("copy_mode", "").unwrap();
        assert_eq!(mirror.tools.mode(), Some("copy_mode"));

        for (revision, payload) in [(2, b"REMOTE_DURING\r\n".as_slice()), (3, b"REMOTE_AFTER\r\n".as_slice())] {
            let delta = replica
                .push(
                    update.clone(),
                    Transaction {
                        revision,
                        base: revision - 1,
                        snapshot: false,
                        replace: false,
                        offset: 0,
                        total: payload.len(),
                        commit: true,
                        graphics_bytes: 0,
                    },
                    payload,
                )
                .unwrap()
                .unwrap();
            mirror.apply_scene(delta).unwrap();
        }
        assert!(mirror.tools.held_output);
        let frozen = mirror.text(false).unwrap();
        assert!(frozen.contains("REMOTE_BEFORE"));
        assert!(!frozen.contains("REMOTE_DURING"));
        assert!(!frozen.contains("REMOTE_AFTER"));

        mirror
            .with_tool_viewport(|tools, vt| {
                tools.key(vt, &serde_json::json!({"action": "key", "key": "Escape"}))
            })
            .unwrap();
        mirror.catch_up().unwrap();
        assert!(!mirror.tools.active());
        assert!(!mirror.tools.held_output);
        let caught_up = mirror.text(false).unwrap();
        assert!(caught_up.contains("REMOTE_DURING") && caught_up.contains("REMOTE_AFTER"));
        assert!(caught_up.find("REMOTE_DURING") < caught_up.find("REMOTE_AFTER"));

        let (frame, _) = mirror.frame(16).unwrap();
        let rendered: String = frame
            .lines
            .iter()
            .map(|row| row.iter().map(|cell| cell.2.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(rendered.contains("REMOTE_AFTER"));
    }

    #[test]
    fn scrollback_search_matches_copies_and_jumps_top_and_bottom() {
        let mut mirror = Mirror::new(40, 10, (10, 20), Default::default()).unwrap();
        let update = Update {
            columns: 40,
            rows: 10,
            reset: false,
            exited: false,
            limits: Default::default(),
        };
        let mut stream = String::new();
        for i in 0..180 {
            stream.push_str(&format!("SCROLL_{i:03} 한글\r\n"));
        }
        mirror.apply(&update, stream.as_bytes()).unwrap();
        assert!(mirror.text(false).unwrap().contains("SCROLL_179"));

        mirror.start_tool("search", "SCROLL_015").unwrap();
        assert_eq!(mirror.tools.mode(), Some("search"));
        assert_eq!(mirror.tools.snapshot()["matches"], 1);
        let copied = mirror
            .with_tool_viewport(|tools, vt| tools.modal_action(vt, "copy"))
            .unwrap();
        assert_eq!(copied.copy.as_deref(), Some("SCROLL_015"));

        mirror.start_tool("scroll_top", "").unwrap();
        let (top_frame, _) = mirror.frame(16).unwrap();
        let top_text: String = top_frame
            .lines
            .iter()
            .map(|row| row.iter().map(|cell| cell.2.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(top_text.contains("SCROLL_000"), "top frame should reveal SCROLL_000: {top_text}");

        mirror.start_tool("scroll_bottom", "").unwrap();
        assert_eq!(mirror.scroll, 0.0);
        let (bottom_frame, _) = mirror.frame(16).unwrap();
        let bottom_text: String = bottom_frame
            .lines
            .iter()
            .map(|row| row.iter().map(|cell| cell.2.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(bottom_text.contains("SCROLL_179"), "bottom frame should reveal SCROLL_179: {bottom_text}");
    }

    #[test]
    fn copy_mode_holds_exit_alt_screen_search_prompt_and_stream_limit() {
        let mut mirror = Mirror::new(40, 6, (10, 20), Default::default()).unwrap();
        let update = Update {
            columns: 40,
            rows: 6,
            reset: false,
            exited: false,
            limits: Default::default(),
        };
        let press = |mirror: &mut Mirror, key: &str| {
            let (consumed, _) = mirror
                .with_tool_viewport(|tools, vt| {
                    tools.key(vt, &serde_json::json!({"action": "key_press", "key": key}))
                })
                .unwrap();
            assert!(consumed, "modal key {key:?} must be consumed and not leak to PTY");
            mirror.catch_up().unwrap();
        };

        mirror.apply(&update, b"BEFORE\r\n").unwrap();
        mirror.start_tool("copy_mode", "").unwrap();
        mirror.apply(&update, b"DURING\r\n").unwrap();
        assert!(mirror.tools.held_output);
        assert!(!mirror.text(true).unwrap().contains("DURING"));

        // r refreshes held output, clears held_output, and keeps copy_mode open.
        press(&mut mirror, "r");
        assert!(mirror.text(true).unwrap().contains("DURING"));
        assert_eq!(mirror.tools.mode(), Some("copy_mode"));
        assert!(!mirror.tools.held_output, "r must clear held_output");
        assert_eq!(mirror.tools.snapshot()["copy"]["held_output"], false);

        // Exited state and alternate screen switch are held until copy_mode exits.
        mirror.apply(&update, b"FIRST ").unwrap();
        mirror
            .apply(
                &Update { exited: true, ..update.clone() },
                b"SECOND\r\n\x1b[?1049h",
            )
            .unwrap();
        assert!(!mirror.exited, "copy_mode must defer exited state");
        assert_eq!(
            mirror.vt.active_screen().unwrap(),
            Screen::Primary,
            "copy_mode must defer alternate screen switch",
        );
        assert!(mirror.tools.held_output);

        press(&mut mirror, "Escape");
        assert_eq!(mirror.tools.mode(), None);
        assert!(!mirror.tools.held_output);
        assert!(mirror.exited, "deferred exited state must apply on exit");
        assert_eq!(
            mirror.vt.active_screen().unwrap(),
            Screen::Alternate,
            "deferred alternate screen switch must apply on exit",
        );

        mirror.apply(&update, b"\x1b[?1049l").unwrap();
        assert_eq!(mirror.vt.active_screen().unwrap(), Screen::Primary);
        assert!(
            mirror.text(true).unwrap().contains("FIRST SECOND"),
            "held primary-screen output must apply in order",
        );

        // Interactive search prompt (empty query) freezes output and catches up on Escape.
        mirror.start_tool("search", "").unwrap();
        assert_eq!(mirror.tools.mode(), Some("search"));
        assert!(mirror.tools.frozen());
        mirror.apply(&update, b"SEARCH_LATER\r\n").unwrap();
        assert!(mirror.tools.held_output);
        assert!(!mirror.text(true).unwrap().contains("SEARCH_LATER"));
        press(&mut mirror, "Escape");
        assert_eq!(mirror.tools.mode(), None);
        assert!(!mirror.tools.held_output);
        assert!(mirror.text(true).unwrap().contains("SEARCH_LATER"));

        // Exceeding HELD_LIMIT via stream updates drains immediately while keeping copy_mode open.
        mirror.start_tool("copy_mode", "").unwrap();
        mirror.apply(&update, b"HIDDEN_LIMIT\r\n").unwrap();
        assert!(!mirror.text(true).unwrap().contains("HIDDEN_LIMIT"));
        assert!(mirror.tools.held_output);
        mirror.held_bytes = HELD_LIMIT;
        mirror.apply(&update, b"AFTER_LIMIT\r\n").unwrap();
        assert!(mirror.held.is_empty());
        assert!(!mirror.tools.held_output);
        assert_eq!(mirror.tools.mode(), Some("copy_mode"));
        let drained = mirror.text(true).unwrap();
        assert!(drained.contains("HIDDEN_LIMIT") && drained.contains("AFTER_LIMIT"));
    }

    #[test]
    fn exited_state_clears_on_restart_without_reset_in_stream_and_scene_updates() {
        use crate::scene::Replica;
        use graffitty_protocol::terminal_scene::Transaction;

        // Stream path: exited true -> false with reset=false clears exit state and keeps history.
        let mut mirror = Mirror::new(80, 20, (10, 20), Default::default()).unwrap();
        let mut update = Update {
            columns: 80,
            rows: 20,
            reset: false,
            exited: false,
            limits: Default::default(),
        };
        mirror.apply(&update, b"before exit\r\n").unwrap();
        assert!(!mirror.exited && !mirror.frame(16).unwrap().0.exited);

        update.exited = true;
        mirror.apply(&update, b"").unwrap();
        assert!(mirror.exited && mirror.frame(16).unwrap().0.exited);

        update.exited = false;
        assert!(!mirror.apply(&update, b"restarted\r\n").unwrap());
        assert!(!mirror.exited && !mirror.frame(16).unwrap().0.exited);
        let text = mirror.text(true).unwrap();
        assert!(text.contains("before exit") && text.contains("restarted"));

        // Scene delta path: non-snapshot updates clear exited without resetting the VT.
        let mut replica = Replica::default();
        let mut scene_mirror = Mirror::new(80, 20, (10, 20), Default::default()).unwrap();
        let snap = replica
            .push(
                Update { columns: 80, rows: 20, reset: true, exited: false, limits: Default::default() },
                Transaction {
                    revision: 1, base: 0, snapshot: true, replace: false,
                    offset: 0, total: b"scene start\r\n".len(), commit: true, graphics_bytes: 0,
                },
                b"scene start\r\n",
            )
            .unwrap()
            .unwrap();
        assert!(scene_mirror.apply_scene(snap).unwrap());
        assert!(!scene_mirror.exited);

        let exited_commit = replica
            .push(
                Update { columns: 80, rows: 20, reset: false, exited: true, limits: Default::default() },
                Transaction {
                    revision: 2, base: 1, snapshot: false, replace: false,
                    offset: 0, total: 0, commit: true, graphics_bytes: 0,
                },
                b"",
            )
            .unwrap()
            .unwrap();
        assert!(!scene_mirror.apply_scene(exited_commit).unwrap());
        assert!(scene_mirror.exited && scene_mirror.frame(16).unwrap().0.exited);

        let restarted_commit = replica
            .push(
                Update { columns: 80, rows: 20, reset: false, exited: false, limits: Default::default() },
                Transaction {
                    revision: 3, base: 2, snapshot: false, replace: false,
                    offset: 0, total: b"scene resumed\r\n".len(), commit: true, graphics_bytes: 0,
                },
                b"scene resumed\r\n",
            )
            .unwrap()
            .unwrap();
        assert!(!scene_mirror.apply_scene(restarted_commit).unwrap());
        assert!(!scene_mirror.exited && !scene_mirror.frame(16).unwrap().0.exited);
        let scene_text = scene_mirror.text(true).unwrap();
        assert!(scene_text.contains("scene start") && scene_text.contains("scene resumed"));
    }
}
