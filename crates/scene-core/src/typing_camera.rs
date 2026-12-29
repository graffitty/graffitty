//! Pixel-space controller and spatial framing from TerminalCameraController and
//! CameraMotion. Angles are radians; viewport/cell/pane sizes are pixels.
use crate::Pose;
use crate::camera_motion::Frame;
use glam::{Vec2, Vec3};

#[derive(Clone, Debug)]
pub struct TypingCamera {
    pub zoom: f32,
    pub target_zoom: f32,
    pub pan: Vec2,
    pub render_pan: Vec2,
    pub animated_cursor: Vec2,
    pub cursor_initialized: bool,
    pub tilt: Vec2,
    pub drift_radius: f32,
    pub drift_phase: f32,
    pub drift: Vec2,
    pub shake: Vec2,
    pub shake_left: f32,
    pub shake_amplitude: f32,
    pub rng: u32,
    pub cursor_anchor_pending: bool,
    pub cursor_anchor_set: bool,
    pub cursor_anchor_y: f32,
    pub cursor_anchor_grid_y: f32,
    pub framing_returning: bool,
    pub was_typing: bool,
    pub initialized: bool,
    pub follow_threshold: Vec2,
    pub overscroll: f32,
    pub follow_rect: Option<[f32; 4]>,
    pub unbounded_pan: bool,
    pub follow_top_inset: f32,
    /// Unobstructed screen rectangle in full-viewport logical pixels.
    pub visible_rect: Option<[f32; 4]>,
    owner: Option<u64>,
    easing_owner: bool,
    viewport_size: Vec2,
}

impl Default for TypingCamera {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            target_zoom: 1.0,
            pan: Vec2::ZERO,
            render_pan: Vec2::ZERO,
            animated_cursor: Vec2::ZERO,
            cursor_initialized: false,
            tilt: Vec2::ZERO,
            drift_radius: 0.0,
            drift_phase: 0.0,
            drift: Vec2::ZERO,
            shake: Vec2::ZERO,
            shake_left: 0.0,
            shake_amplitude: 0.0,
            rng: 0x9e3779b9,
            cursor_anchor_pending: false,
            cursor_anchor_set: false,
            cursor_anchor_y: 0.0,
            cursor_anchor_grid_y: 0.0,
            framing_returning: false,
            was_typing: false,
            initialized: false,
            follow_threshold: Vec2::splat(0.5),
            overscroll: 0.5,
            follow_rect: None,
            unbounded_pan: false,
            follow_top_inset: 0.0,
            visible_rect: None,
            owner: None,
            easing_owner: false,
            viewport_size: Vec2::ZERO,
        }
    }
}

impl TypingCamera {
    pub fn configure(&mut self, follow_threshold: Vec2, overscroll: f32) {
        self.follow_threshold = follow_threshold.clamp(Vec2::ZERO, Vec2::ONE);
        self.overscroll = overscroll.max(0.0);
    }

    pub fn reset(&mut self, viewport: Vec2) {
        self.viewport_size = viewport;
        self.zoom = 1.0;
        self.target_zoom = 1.0;
        self.pan = viewport * 0.5;
        self.render_pan = self.pan;
        self.animated_cursor = self.pan;
        self.cursor_initialized = false;
        self.tilt = Vec2::ZERO;
        self.drift_radius = 0.0;
        self.drift_phase = 0.0;
        self.drift = Vec2::ZERO;
        self.shake = Vec2::ZERO;
        self.shake_left = 0.0;
        self.shake_amplitude = 0.0;
        self.cursor_anchor_pending = false;
        self.cursor_anchor_set = false;
        self.framing_returning = false;
        self.was_typing = false;
        self.initialized = true;
    }

    /// Fixed zoom eases containment across pane changes only. A navigated
    /// view follows the live cursor and restores its manual pan on idle.
    pub fn follow_owner(&mut self, pane: u64, navigated: bool) {
        self.unbounded_pan = navigated;
        let next = (!navigated).then_some(pane);
        if self.owner != next {
            self.easing_owner = self.owner.is_some() && next.is_some() && self.cursor_initialized;
            self.owner = next;
        }
    }

    /// A keyboard can pin the rendered pan away from center indefinitely.
    /// Once the underlying pan rests, wait for a keyboard or viewport event.
    pub fn resting_pan(&self, full: Vec2, keyboard: bool) -> bool {
        let pan = if keyboard { self.pan } else { self.render_pan };
        pan.distance(full * 0.5) < 0.01
    }

    pub fn typed(&mut self, amplitude: f32, seconds: f32) {
        if self.shake_left <= 0.0 && amplitude > 0.0 && seconds > 0.0 {
            self.shake_left = seconds;
            self.shake_amplitude = amplitude;
        }
    }

    fn frand(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (f64::from(self.rng) / 4294967295.0 * 2.0 - 1.0) as f32
    }

    /// Cursor, pane and viewport share the same coordinates. Zoom is relative
    /// to that view, including any manual navigation already applied.
    pub fn framing_tilt(&self, cursor: Vec2, viewport: Vec2, zoom: f32, limit: f32) -> Vec2 {
        let framed = self.follow_target(cursor, viewport, zoom, self.cursor_anchor_set, Vec2::ZERO);
        let lean = ((cursor - framed) * 2.0 * zoom / viewport).clamp(Vec2::splat(-1.0), Vec2::ONE);
        -lean * limit
    }

    pub fn follow_target(
        &self,
        cursor: Vec2,
        viewport: Vec2,
        camera_zoom: f32,
        anchored: bool,
        cell: Vec2,
    ) -> Vec2 {
        let [origin, extent] = visible_area(viewport, self.visible_rect);
        let offset = origin + extent * 0.5 - viewport * 0.5;
        let mut bias = ((self.follow_threshold - Vec2::splat(0.5)) * extent + offset) / camera_zoom;
        if anchored {
            bias.y = bias.y.max(self.cursor_anchor_y * viewport.y / camera_zoom);
        }
        let [low, high] = cell_bounds(cursor, viewport, cell, camera_zoom, self.visible_rect);
        let want = (cursor - bias).clamp(low, high);
        if let Some([x, y, w, h]) = self.follow_rect.filter(|r| r[2] > 0.0 && r[3] > 0.0)
            && (camera_zoom > 1.0 || (self.unbounded_pan && self.was_typing))
        {
            let mut focused = Vec2::new(
                pane_follow(want.x, x, w, viewport.x, origin.x, extent.x, camera_zoom),
                pane_follow(want.y, y, h, viewport.y, origin.y, extent.y, camera_zoom),
            );
            focused.y = focused
                .y
                .min(y + (viewport.y * 0.5 - origin.y - self.follow_top_inset) / camera_zoom);
            return focused.clamp(low, high);
        }
        Vec2::new(
            follow_pan(want.x, viewport.x, camera_zoom),
            follow_pan(want.y, viewport.y, camera_zoom),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn advance(
        &mut self,
        dt: f32,
        cursor: Vec2,
        viewport: Vec2,
        cell: Vec2,
        new_target_zoom: f32,
        tilt_limit: f32,
        drift_target: f32,
        drift_speed: f32,
        typing: bool,
        transition_decay: f32,
        constrain_cursor: bool,
    ) {
        let dt = dt.clamp(0.0, 0.25);
        if !self.initialized {
            self.reset(viewport);
        }
        if viewport.x <= 0.0 || viewport.y <= 0.0 {
            return;
        }
        if self.viewport_size != viewport {
            if self.viewport_size.x > 0.0 && self.viewport_size.y > 0.0 {
                let scale = viewport / self.viewport_size;
                self.pan *= scale;
                self.render_pan *= scale;
                self.animated_cursor *= scale;
                self.cursor_anchor_grid_y *= scale.y;
            }
            self.viewport_size = viewport;
        }
        if typing && !self.was_typing {
            self.cursor_anchor_pending = true;
            self.framing_returning = false;
        } else if !typing && self.was_typing {
            self.framing_returning = self.cursor_anchor_set;
        }
        self.was_typing = typing;
        if self.cursor_anchor_pending {
            self.cursor_anchor_y = (cursor.y - self.pan.y) * self.zoom / viewport.y;
            self.cursor_anchor_grid_y = cursor.y;
            self.cursor_anchor_pending = false;
            self.cursor_anchor_set = true;
        }
        if !self.unbounded_pan {
            self.pan = clamp_pan_vec(self.pan, viewport, self.zoom, self.overscroll);
        }
        self.target_zoom = new_target_zoom.max(0.25);
        let old_zoom = self.zoom;
        self.zoom = decay_step(self.zoom, self.target_zoom, dt, transition_decay);
        if self.cursor_anchor_set
            && cell.y > 0.0
            && (cursor.y - self.cursor_anchor_grid_y).abs() > cell.y * 1.5
        {
            self.cursor_anchor_set = false;
            self.framing_returning = false;
        }
        let visible_cell = if constrain_cursor { cell } else { Vec2::ZERO };
        let destination = self.follow_target(
            cursor,
            viewport,
            self.target_zoom,
            self.cursor_anchor_set && !self.framing_returning,
            visible_cell,
        );
        let old_pan = self.pan;
        let old_shift = (viewport * 0.5 - self.pan) * old_zoom;
        let target_shift = (viewport * 0.5 - destination) * self.target_zoom;
        let shift = decay_vec(old_shift, target_shift, dt, transition_decay);
        self.pan = viewport * 0.5 - shift / self.zoom;
        if !self.unbounded_pan {
            self.pan = clamp_pan_vec(self.pan, viewport, self.zoom, self.overscroll);
        }
        if !self.cursor_initialized {
            self.animated_cursor = cursor;
            self.cursor_initialized = true;
        } else {
            self.animated_cursor = decay_vec(self.animated_cursor, cursor, dt, transition_decay);
        }
        if self.framing_returning
            && (self.zoom - self.target_zoom).abs() < 1e-5
            && (self.pan.distance(destination) < 1e-4
                || (dt > 0. && self.pan == old_pan && self.zoom == old_zoom))
        {
            // At native pixel coordinates, f32 rounding can stop exponential
            // steps before the absolute epsilon is reached.
            //
            // Finish that stationary return exactly instead of keeping a
            // permanent frame deadline for a camera which can no longer move.
            self.pan = destination;
            self.zoom = self.target_zoom;
            self.cursor_anchor_set = false;
            self.framing_returning = false;
        }
        if self.shake_left > 0.0 {
            self.shake_left -= dt;
            self.shake = if self.shake_left <= 0.0 {
                Vec2::ZERO
            } else {
                Vec2::new(self.frand(), self.frand()) * (self.shake_amplitude / self.zoom)
            };
        } else {
            self.shake = Vec2::ZERO;
        }
        self.drift_radius = decay_step(
            self.drift_radius,
            if typing { drift_target } else { 0.0 },
            dt,
            transition_decay,
        );
        if self.drift_radius > 0.01 {
            self.drift_phase += dt * drift_speed;
            self.drift = Vec2::new(self.drift_phase.sin(), self.drift_phase.cos())
                * (self.drift_radius / self.zoom);
        } else {
            self.drift = Vec2::ZERO;
        }
        if self.animated_cursor.distance(cursor) < 0.5 {
            self.easing_owner = false;
        }
        let anchor = if self.easing_owner { self.animated_cursor } else { cursor };
        let [low, high] = cell_bounds(anchor, viewport, visible_cell, self.zoom, self.visible_rect);
        let decorated = Vec2::new(
            decorated_pan(self.pan.x, self.shake.x + self.drift.x, low.x, high.x),
            decorated_pan(self.pan.y, self.shake.y + self.drift.y, low.y, high.y),
        );
        self.render_pan = if !self.unbounded_pan && (self.zoom - 1.0).abs() > 1e-6 {
            clamp_pan_vec(decorated, viewport, self.zoom, self.overscroll)
        } else {
            decorated
        };
        // Bounds constrain the rendered pose, not just the destination or decoration.
        // A dock resize/cursor jump can invalidate the eased base pan immediately.
        if self.visible_rect.is_some() {
            self.render_pan = self.render_pan.clamp(low, high);
        }
        let tilt = self.framing_tilt(cursor, viewport, self.target_zoom, tilt_limit);
        self.tilt = decay_vec(self.tilt, tilt, dt, transition_decay);
        if !typing && self.tilt.length_squared() < 1e-10 {
            // Residual exponential tilt changes the exact camera transform
            // indefinitely, keeping the scenery cache dirty after motion is
            // far below a pixel. Retire it at the visible rest pose.
            self.tilt = Vec2::ZERO;
        }
    }
}

/// The projection keeps full-window coordinates; only this region is usable.
/// Owns the offset/extent conversion so camera framing never treats docks as content.
#[derive(Clone, Copy, Debug)]
pub struct CameraViewport {
    full: Vec2,
    origin: Vec2,
    extent: Vec2,
}
impl CameraViewport {
    pub fn new(full: Vec2, rect: Option<[f32; 4]>) -> Self {
        let (origin, extent) = match rect {
            Some([x, y, w, h]) if w > 0.0 && h > 0.0 => (Vec2::new(x, y), Vec2::new(w, h)),
            _ => (Vec2::ZERO, full),
        };
        Self {
            full,
            origin,
            extent,
        }
    }

    fn offset(self, zoom: f32) -> Vec2 {
        (self.origin + self.extent * 0.5 - self.full * 0.5) / zoom
    }

    pub fn cell_bounds(self, cursor: Vec2, cell: Vec2, zoom: f32) -> [Vec2; 2] {
        if cell.x <= 0.0 || cell.y <= 0.0 || zoom <= 0.0 {
            return [Vec2::splat(f32::NEG_INFINITY), Vec2::splat(f32::INFINITY)];
        }
        let progress = (zoom - 1.0).clamp(0.0, 1.0);
        let margin = (self.extent * 0.1).min((cell * zoom).max(Vec2::splat(16.0))) * progress;
        let reach = (cell * 0.5).max((self.extent * 0.5 - margin) / zoom);
        let offset = self.offset(zoom);
        [
            cursor + cell * 0.5 - reach - offset,
            cursor - cell * 0.5 + reach - offset,
        ]
    }
}

pub fn visible_area(viewport: Vec2, rect: Option<[f32; 4]>) -> [Vec2; 2] {
    let area = CameraViewport::new(viewport, rect);
    [area.origin, area.extent]
}

fn pane_follow(
    want: f32,
    origin: f32,
    extent: f32,
    viewport: f32,
    visible_origin: f32,
    visible_extent: f32,
    zoom: f32,
) -> f32 {
    let offset = (visible_origin + visible_extent * 0.5 - viewport * 0.5) / zoom;
    let half = visible_extent / (2.0 * zoom);
    if extent <= half * 2.0 {
        (viewport * 0.5).clamp(origin + extent - half - offset, origin + half - offset)
    } else {
        want.clamp(origin + half - offset, origin + extent - half - offset)
    }
}

/// How much of a camera step of `step` seconds, taken `since` seconds after
/// the last key, is typing and how much idles past `idle_after`:
/// `(typing, idle)`, summing to `step`. A step that crosses `idle_after`
/// has both, so the camera eases toward the typing frame until the crossing
/// and toward rest after it, the same at any frame rate. Counting the whole
/// crossing step as idle moved a 20 ms frame's camera like 39 ms of rest.
pub fn typing_portions(since: f64, step: f64, idle_after: f64) -> (f64, f64) {
    let step = if step.is_finite() { step.max(0.0) } else { 0.0 };
    let typing = if since < idle_after { (idle_after - since).min(step) } else { 0.0 };
    (typing, step - typing)
}

/// The camera steps a frame takes, `(seconds, typing)`: its
/// [`typing_portions`], typing first, without empty ones. A frame with no
/// time (a redraw on the same clock tick) still takes one step, typing
/// while `since` is before `idle_after`: it keeps the camera as it is, a
/// typing frame hold included, instead of ending typing for a moment.
pub fn typing_steps(since: f64, step: f64, idle_after: f64) -> impl Iterator<Item = (f64, bool)> {
    let (typing, idle) = typing_portions(since, step, idle_after);
    let still = typing == 0.0 && idle == 0.0;
    let typing_now = since < idle_after;
    [(typing, true), (idle, false)]
        .into_iter()
        .filter(move |&(seconds, typing)| seconds > 0.0 || (still && typing == typing_now))
}

pub fn cell_bounds(
    cursor: Vec2,
    viewport: Vec2,
    cell: Vec2,
    zoom: f32,
    visible: Option<[f32; 4]>,
) -> [Vec2; 2] {
    CameraViewport::new(viewport, visible).cell_bounds(cursor, cell, zoom)
}
pub fn decay_step(current: f32, target: f32, dt: f32, decay: f32) -> f32 {
    if dt <= 0.0 || decay <= 0.0 {
        current
    } else {
        let next = current + (target - current) * (1.0 - (-10.0 * dt / decay).exp2());
        // Use the controller's rest tolerance. A slow f32 ease can round back
        // to the same value outside that band. Advance one float in that case.
        if (target - next).abs() <= 1e-6 * target.abs().max(1.0) {
            target
        } else if next == current {
            if target > current { current.next_up() } else { current.next_down() }
        } else {
            next
        }
    }
}
fn decay_vec(current: Vec2, target: Vec2, dt: f32, decay: f32) -> Vec2 {
    Vec2::new(
        decay_step(current.x, target.x, dt, decay),
        decay_step(current.y, target.y, dt, decay),
    )
}
pub fn clamp_pan(value: f32, extent: f32, zoom: f32, overscroll: f32) -> f32 {
    if extent <= 0.0 {
        return 0.0;
    }
    let half = extent / (2.0 * zoom.max(1e-4));
    let slack = if overscroll > 0.0 {
        overscroll * half.min(extent * 0.5)
    } else {
        0.0
    };
    let low = if zoom < 1.0 { extent - half } else { half } - slack;
    let high = if zoom < 1.0 { half } else { extent - half } + slack;
    if low >= high {
        extent * 0.5
    } else {
        value.clamp(low, high)
    }
}
fn clamp_pan_vec(value: Vec2, extent: Vec2, zoom: f32, overscroll: f32) -> Vec2 {
    Vec2::new(
        clamp_pan(value.x, extent.x, zoom, overscroll),
        clamp_pan(value.y, extent.y, zoom, overscroll),
    )
}
/// Fit occupied terminal content with two columns/four rows of breathing room.
/// Coordinates already include manual navigation; max_zoom compensates that
/// scale so an overview can approach a tiny pane without editing saved navigation.
pub fn adaptive_fit(full: Vec2, visible: [f32; 4], content: [f32; 4], cell: Vec2, max_zoom: f32) -> (Vec2, f32) {
    let viewport = CameraViewport::new(full, Some(visible));
    let size = Vec2::new(content[2], content[3]).max(cell);
    let padding = cell * Vec2::new(2.0, 4.0);
    let padded = (size + padding * 2.0).max(Vec2::splat(0.001));
    // This is a typing approach, not a replacement for manual Fit. Padding
    // around a full terminal must not shrink an already comfortable view.
    //
    // Coordinates include manual navigation, so 1 means preserve that view;
    // even an existing manual scale above the automatic cap wins over the
    // cap.
    let zoom = (viewport.extent * 0.9 / padded).min_element().min(max_zoom).max(1.0);
    let center = Vec2::new(content[0], content[1]) + size * 0.5;
    (center - viewport.offset(zoom), zoom)
}

/// Whether the typing camera keeps the inputs of its last typing frame
/// (cursor, pane bounds, visible area, content, fit) instead of the live ones.
///
/// Showing or hiding the docks while typing changes the visible area at once,
/// then slides the focused pane and reflows its grid. Each moves what the
/// typing camera frames, so it would re-aim mid-ease. It keeps the frame from
/// before the toggle instead, until the next key, the end of typing, or another
/// pane or sheet (`same_context` false). Toggling back keeps the first hold.
///
/// - `typing`: the typing camera frames this pulse.
/// - `same_context`: a kept frame exists and has this frame's key, pane and
///   sheet.
/// - `held`: the previous frame kept it.
/// - `sliding`: a dock slide is moving the panes.
/// - `docks_changed`: the dock insets differ from the kept frame's.
/// - `cursor_hidden`: the live cursor is outside the live visible area. Once
///   no slide moves it, the camera must frame it: no hold.
pub fn hold_typing_frame(
    typing: bool,
    same_context: bool,
    held: bool,
    sliding: bool,
    docks_changed: bool,
    cursor_hidden: bool,
) -> bool {
    if !typing || !same_context || (cursor_hidden && !sliding) {
        return false;
    }
    held || sliding || docks_changed
}

/// The share of a frame around both rectangles that would be empty gap
/// between them: the separation along each axis divided by the union's extent
/// on that axis, the larger of the two.
///
/// Overlapping or touching rectangles score 0. Zoom- and font-size-invariant,
/// so one threshold fits every pane scale.
pub fn gap_fraction(a: [f32; 4], b: [f32; 4]) -> f32 {
    let mut worst = 0.0f32;
    for axis in 0..2 {
        let (a0, a1) = (a[axis], a[axis] + a[axis + 2]);
        let (b0, b1) = (b[axis], b[axis] + b[axis + 2]);
        let gap = (b0 - a1).max(a0 - b1).max(0.0);
        let extent = a1.max(b1) - a0.min(b0);
        if extent > 0.0 {
            worst = worst.max(gap / extent);
        }
    }
    worst
}

/// Frame a companion pane together with the focused content when the gap
/// between them would waste at most `max_gap` of the frame (see
/// [`gap_fraction`]).
///
/// Returns the union to fit, or `None` to keep the focused content alone.
/// `max_gap >= 1` accepts any distance.
pub fn group_fit(content: [f32; 4], companion: [f32; 4], max_gap: f32) -> Option<[f32; 4]> {
    if companion[2] <= 0.0 || companion[3] <= 0.0 || !max_gap.is_finite() || max_gap < 0.0 {
        return None;
    }
    (gap_fraction(content, companion) <= max_gap).then(|| {
        let left = content[0].min(companion[0]);
        let top = content[1].min(companion[1]);
        let right = (content[0] + content[2]).max(companion[0] + companion[2]);
        let bottom = (content[1] + content[3]).max(companion[1] + companion[3]);
        [left, top, right - left, bottom - top]
    })
}

/// How long a smaller content footprint must persist before adaptive framing
/// shrinks (zooms in) to it. Growth is never delayed.
pub const FRAMING_SHRINK_SETTLE_MS: u64 = 600;

/// Stabilize the rectangle adaptive zoom fits, in cells
/// (`[left, top, width, height]`). Programs such as Neovim clear and repaint
/// the alternate screen in stages. Fitting each frame makes zoom jump.
///
/// - Grow immediately to the union of the observed and current rectangles.
/// - Shrink only after the smaller rectangle stays unchanged for
///   [`FRAMING_SHRINK_SETTLE_MS`]. A real change such as `clear` can still retarget.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FramingSettle {
    pub accepted: Option<[i32; 4]>,
    pub pending: Option<[i32; 4]>,
    pub pending_since_ms: u64,
}

fn rect_union(a: [i32; 4], b: [i32; 4]) -> [i32; 4] {
    let left = a[0].min(b[0]);
    let top = a[1].min(b[1]);
    let right = (a[0] + a[2]).max(b[0] + b[2]);
    let bottom = (a[1] + a[3]).max(b[1] + b[3]);
    [left, top, right - left, bottom - top]
}

impl FramingSettle {
    pub fn observe(&mut self, observed: [i32; 4], now_ms: u64) -> [i32; 4] {
        let Some(mut accepted) = self.accepted else {
            *self = Self { accepted: Some(observed), pending: None, pending_since_ms: now_ms };
            return observed;
        };
        let grown = rect_union(accepted, observed);
        if grown != accepted {
            accepted = grown;
        }
        if observed == accepted {
            self.pending = None;
        } else if self.pending != Some(observed) {
            self.pending = Some(observed);
            self.pending_since_ms = now_ms;
        } else if now_ms.saturating_sub(self.pending_since_ms) >= FRAMING_SHRINK_SETTLE_MS {
            accepted = observed;
            self.pending = None;
        }
        self.accepted = Some(accepted);
        accepted
    }
}

/// Final presentation safety pass. Fit actual projected geometry, not an
/// untransformed text box. No padding is added and an already-fitting frame is
/// unchanged. `visible` is normalized screen space (top-left origin).
pub fn contain_projected(mut frame: Frame, points: &[Vec3], visible: [f32; 4], near: f32) -> Frame {
    if points.is_empty() || points.iter().any(|p| !p.is_finite()) { return frame; }
    let (forward, right, up) = axes(frame);
    let depth = points.iter().map(|p| (*p - frame.transform.translation).dot(forward)).fold(f32::INFINITY, f32::min);
    let safe_depth = near.max(0.001) * 2.0;
    if depth < safe_depth { frame.transform.translation -= forward * (safe_depth - depth); }
    let mut low = Vec2::splat(f32::INFINITY);
    let mut high = Vec2::splat(f32::NEG_INFINITY);
    for point in points {
        let relative = *point - frame.transform.translation;
        let z = relative.dot(forward).max(safe_depth);
        let projected = Vec2::new(relative.dot(right), relative.dot(up)) / z;
        low = low.min(projected);
        high = high.max(projected);
    }
    let safe_origin = Vec2::new(visible[0], 1.0 - visible[1] - visible[3]);
    let safe_size = Vec2::new(visible[2], visible[3]).clamp(Vec2::splat(0.001), Vec2::ONE);
    let size = Vec2::new(frame.rect[2], frame.rect[3]);
    let factor = ((high - low) / (size * safe_size)).max_element().max(1.0);
    let expanded = size * factor;
    let origin = Vec2::new(frame.rect[0], frame.rect[1]) - (expanded - size) * 0.5;
    let lower = high - (safe_origin + safe_size) * expanded;
    let upper = low - safe_origin * expanded;
    // Roundoff can invert an exactly fitted interval by a few ulps.
    let origin = origin.clamp(lower.min(upper), lower.max(upper));
    frame.rect = [origin.x, origin.y, expanded.x, expanded.y];
    frame
}

const ADAPTIVE_CONTAINMENT_WIDTH_TOLERANCE: f32 = 1.00001;
const ADAPTIVE_CONTAINMENT_ITERATIONS: usize = 8;

/// Result of [`contain_adaptive_frame`]: the contained [`Frame`] and the share
/// of automatic tilt (`0.0..=1.0`) kept without sacrificing magnification.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AdaptiveContainment {
    pub frame: Frame,
    pub tilt_weight: f32,
}

/// Preserve magnification by reducing automatic tilt before letting
/// [`contain_projected`] widen the frustum.
///
/// `build_frame(weight)` builds the candidate frame at `weight` in `0.0..=1.0`.
/// Returns the contained [`Frame`] together with the accepted `tilt_weight`:
/// - `1.0` when the full-tilt frame fits without widening `rect[2]`.
/// - `0.0` when even the zero-tilt frame widens `rect[2]` (returning the
///   contained zero-tilt frame directly).
/// - Otherwise the largest weight found across 8 binary-search iterations whose
///   [`contain_projected`] result does not widen `rect[2]`.
pub fn contain_adaptive_frame(
    points: &[Vec3],
    visible: [f32; 4],
    near: f32,
    mut build_frame: impl FnMut(f32) -> Frame,
) -> AdaptiveContainment {
    let fits = |trial: Frame, adjusted: Frame| {
        adjusted.rect[2] <= trial.rect[2] * ADAPTIVE_CONTAINMENT_WIDTH_TOLERANCE
    };
    let candidate = build_frame(1.0);
    let fitted = contain_projected(candidate, points, visible, near);
    if fits(candidate, fitted) {
        return AdaptiveContainment {
            frame: fitted,
            tilt_weight: 1.0,
        };
    }
    let flat = build_frame(0.0);
    let mut safe = contain_projected(flat, points, visible, near);
    if !fits(flat, safe) {
        return AdaptiveContainment {
            frame: safe,
            tilt_weight: 0.0,
        };
    }
    let (mut low, mut high) = (0.0f32, 1.0f32);
    for _ in 0..ADAPTIVE_CONTAINMENT_ITERATIONS {
        let weight = (low + high) * 0.5;
        let trial = build_frame(weight);
        let adjusted = contain_projected(trial, points, visible, near);
        if fits(trial, adjusted) {
            low = weight;
            safe = adjusted;
        } else {
            high = weight;
        }
    }
    AdaptiveContainment {
        frame: safe,
        tilt_weight: low,
    }
}

/// Contain `points` inside `visible` (normalized, top-left origin) for a
/// [`frame_sheet`] camera, reducing `tilt` first to preserve magnification.
#[allow(clippy::too_many_arguments)]
pub fn contain_adaptive_sheet(
    base: Frame,
    zoom: f32,
    pan: Vec2,
    tilt: Vec2,
    center: Vec3,
    axis_u: Vec3,
    axis_v: Vec3,
    points: &[Vec3],
    visible: [f32; 4],
    near: f32,
) -> AdaptiveContainment {
    contain_adaptive_frame(points, visible, near, |weight| {
        frame_sheet(base, zoom, pan, tilt * weight, center, axis_u, axis_v)
    })
}

/// Contain `points` inside `visible` (normalized, top-left origin) for a
/// [`compose`] camera, reducing `tilt` first to preserve magnification.
#[allow(clippy::too_many_arguments)]
pub fn contain_adaptive_compose(
    base: Frame,
    zoom: f32,
    pan: Vec2,
    tilt: Vec2,
    center: Vec3,
    axis_u: Vec3,
    axis_v: Vec3,
    cursor: Vec3,
    constrain_cursor: bool,
    points: &[Vec3],
    visible: [f32; 4],
    near: f32,
) -> AdaptiveContainment {
    contain_adaptive_frame(points, visible, near, |weight| {
        compose(
            base,
            zoom,
            pan,
            tilt * weight,
            center,
            axis_u,
            axis_v,
            cursor,
            near,
            constrain_cursor,
        )
    })
}

/// Orthographic adapter using the same projected-envelope solver as 3D.
pub fn contain_canvas(full: Vec2, visible: [f32; 4], content: [f32; 4], center: Vec2, zoom: f32) -> (Vec2, f32) {
    let base = pose(Vec3::new(center.x, -center.y, 1.0 / zoom.max(0.001)),
        -Vec3::Z, Vec3::Y, [-full.x * 0.5, -full.y * 0.5, full.x, full.y]);
    let points = [Vec3::new(content[0], -content[1], 0.0),
        Vec3::new(content[0] + content[2], -content[1] - content[3], 0.0)];
    let fitted = contain_projected(base, &points, visible, 0.00001);
    let r = fitted.rect;
    let depth = fitted.transform.translation.z;
    (Vec2::new(fitted.transform.translation.x + (r[0] + r[2] * 0.5) * depth,
        -fitted.transform.translation.y - (r[1] + r[3] * 0.5) * depth), full.x / (r[2] * depth))
}

pub fn follow_pan(cursor: f32, extent: f32, zoom: f32) -> f32 {
    if zoom <= 1.0 {
        extent * 0.5
    } else {
        clamp_pan(cursor, extent, zoom, 0.0)
    }
}
pub fn decorated_pan(value: f32, offset: f32, low: f32, high: f32) -> f32 {
    let decorated = value + offset;
    decorated
        .clamp(low, high)
        .clamp(value.min(decorated), value.max(decorated))
}

fn pose(eye: Vec3, forward: Vec3, up: Vec3, rect: [f32; 4]) -> Frame {
    Frame {
        transform: Pose::from_translation(eye).looking_to(forward, up),
        rect,
    }
}
fn axes(frame: Frame) -> (Vec3, Vec3, Vec3) {
    let q = frame.transform.rotation;
    (-(q * Vec3::Z), q * Vec3::X, q * Vec3::Y)
}
fn tilted_axes(forward: Vec3, right: Vec3, up: Vec3, tilt: Vec2) -> (Vec3, Vec3, Vec3) {
    let yawed = (forward * tilt.x.cos() + right * tilt.x.sin()).normalize();
    let nf = (yawed * (-tilt.y).cos() + up * (-tilt.y).sin()).normalize();
    let nu = (up * (-tilt.y).cos() - yawed * (-tilt.y).sin()).normalize();
    let nr = nf.cross(nu).normalize();
    (nf, nr, nr.cross(nf).normalize())
}

#[allow(clippy::too_many_arguments)]
pub fn compose(
    base: Frame,
    zoom: f32,
    pan: Vec2,
    tilt: Vec2,
    center: Vec3,
    axis_u: Vec3,
    axis_v: Vec3,
    cursor: Vec3,
    near: f32,
    constrain_cursor: bool,
) -> Frame {
    let (mut forward, mut right, mut up) = axes(base);
    let mut eye = base.transform.translation;
    eye += (center - eye) * (1.0 - 1.0 / zoom.max(0.25)) + (axis_u * pan.x + axis_v * pan.y) * 0.5;
    if tilt.length_squared() > 1e-8 {
        let (nf, nr, nu) = tilted_axes(forward, right, up, tilt);
        let relative = cursor - eye;
        let depth = relative.dot(forward);
        if depth > near {
            let x = relative.dot(right) / depth;
            let y = relative.dot(up) / depth;
            let ray = nf + nr * x + nu * y;
            let normal = axis_u.cross(axis_v).normalize();
            let before = normal.dot(forward + right * x + up * y).abs();
            let after = normal.dot(ray).abs();
            let mut approach = forward.dot(nf).clamp(0.25, 1.0);
            if before > 1e-6 {
                approach *= (after / before).sqrt().min(1.0);
            }
            eye = cursor - ray * (depth * approach).max(near * 2.0);
        }
        forward = nf;
        right = nr;
        up = nu;
    }
    if constrain_cursor {
        eye = keep_cursor_in_view(
            eye,
            forward,
            right,
            up,
            base.rect,
            cursor,
            near,
            0.15 * (zoom - 1.0).clamp(0.0, 1.0),
        );
    }
    pose(eye, forward, up, base.rect)
}

#[allow(clippy::too_many_arguments)]
pub fn keep_cursor_in_view(
    mut eye: Vec3,
    forward: Vec3,
    right: Vec3,
    up: Vec3,
    rect: [f32; 4],
    point: Vec3,
    near: f32,
    margin: f32,
) -> Vec3 {
    let mut relative = point - eye;
    let mut depth = relative.dot(forward);
    if depth <= near * 2.0 {
        eye -= forward * (near * 2.0 - depth);
        relative = point - eye;
        depth = relative.dot(forward);
    }
    let x = relative.dot(right) / depth;
    let y = relative.dot(up) / depth;
    eye + (right
        * (x - x.clamp(
            rect[0] + rect[2] * margin,
            rect[0] + rect[2] * (1.0 - margin),
        ))
        + up * (y - y.clamp(
            rect[1] + rect[3] * margin,
            rect[1] + rect[3] * (1.0 - margin),
        )))
        * depth
}

/// Dolly and pan a pane whose sheet fills the reference frustum at `distance`.
pub fn frame_pane(base: Frame, zoom: f32, pan: Vec2, tilt: Vec2, distance: f32) -> Frame {
    let (forward, right, up) = axes(base);
    let dolly = distance * (1. - 1. / zoom.max(0.25));
    let r = base.rect;
    let center = Vec2::new(r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
    let eye = base.transform.translation
        + forward * dolly
        + right * (distance * r[2] * pan.x * 0.5 + center.x * dolly)
        + up * (-distance * r[3] * pan.y * 0.5 + center.y * dolly);
    lean(pose(eye, forward, up, r), tilt, distance - dolly)
}

pub fn frame_sheet(
    base: Frame,
    zoom: f32,
    pan: Vec2,
    tilt: Vec2,
    center: Vec3,
    axis_u: Vec3,
    axis_v: Vec3,
) -> Frame {
    let (forward, _, up) = axes(base);
    let mut eye = base.transform.translation;
    eye += (center - eye) * (1.0 - 1.0 / zoom.max(0.01)) + (axis_u * pan.x + axis_v * pan.y) * 0.5;
    lean(
        pose(eye, forward, up, base.rect),
        tilt,
        (center - eye).dot(forward),
    )
}

pub fn lean(frame: Frame, mut tilt: Vec2, depth: f32) -> Frame {
    if tilt == Vec2::ZERO {
        return frame;
    }
    let [left, bottom, width, height] = frame.rect;
    let (forward, right, up) = axes(frame);
    let mut eye = frame.transform.translation;
    let center = Vec2::new(left + width * 0.5, bottom + height * 0.5);
    let span = width.max(height).max(0.0001);
    let reach = (span / 0.5).min(0.5 / span);
    tilt = Vec2::new(
        (tilt.x.sin() * reach).clamp(-1.0, 1.0).asin(),
        (tilt.y.sin() * reach).clamp(-1.0, 1.0).asin(),
    );
    let (nf, nr, nu) = tilted_axes(forward, right, up, tilt);
    let depth = depth.max(0.0001);
    let source = eye;
    let anchor = eye + (forward + right * left + up * center.y) * depth;
    let tilted = depth * (right.dot(nr) - (left + width) * right.dot(nf));
    eye = anchor - (nf + nr * left + nu * center.y) * tilted;
    let mut low = Vec2::splat(f32::INFINITY);
    let mut high = -low;
    for corner in 0..4 {
        let point = source
            + (forward
                + right * (left + if corner & 1 != 0 { width } else { 0.0 })
                + up * (bottom + if corner & 2 != 0 { height } else { 0.0 }))
                * depth;
        let delta = point - eye;
        let projected = Vec2::new(delta.dot(nr), delta.dot(nu)) / delta.dot(nf).max(0.0001);
        low = low.min(projected);
        high = high.max(projected);
    }
    let scale = 1.0_f32.max(((high.x - low.x) / width).max((high.y - low.y) / height));
    pose(
        eye,
        nf,
        nu,
        [
            low.x,
            (low.y + high.y - height * scale) * 0.5,
            width * scale,
            height * scale,
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_eases_finish_exactly_at_their_target() {
        // Graffitty camera_apply_test also requires the last frame to reach rest.
        for hz in [60., 120.] {
            let dt = 1. / hz;
            for (mut value, target, decay) in [
                (1., 3., 10.),
                (3., 1., 1.5),
                (0.0124, 0., 0.25),
                (812.5, -40.25, 0.4),
                (-0.000012, 0., 0.25),
            ] {
                for _ in 0..(hz as usize * 120) {
                    if value == target { break; }
                    let next = decay_step(value, target, dt, decay);
                    assert!((target - next).abs() <= (target - value).abs());
                    value = next;
                }
                assert_eq!(value, target, "camera stalled at {hz} Hz");
            }
        }
        let dt = 1. / 60.;
        assert_eq!(decay_step(1., 3., dt, 1.5), 1. + 2. * (1. - (-10. * dt / 1.5).exp2()));
        assert_eq!(decay_step(1., 3., 0., 1.5), 1.);
        assert_eq!(decay_step(1., 3., dt, 0.), 1.);
    }

    #[test]
    fn a_dock_change_while_typing_holds_the_typing_frame() {
        // A toggle changes the docks at once; its slide follows.
        assert!(hold_typing_frame(true, true, false, false, true, false));
        assert!(hold_typing_frame(true, true, false, true, false, false));
        // Held: kept through the slide, its landing and a toggle back.
        assert!(hold_typing_frame(true, true, true, true, false, false));
        assert!(hold_typing_frame(true, true, true, false, false, false));
        assert!(hold_typing_frame(true, true, true, false, true, false));
    }

    #[test]
    fn typing_without_a_dock_change_follows_the_live_frame() {
        assert!(!hold_typing_frame(true, true, false, false, false, false));
        assert!(!hold_typing_frame(true, true, false, false, false, true));
    }

    #[test]
    fn the_typing_frame_hold_ends_with_typing_or_its_context() {
        for held in [false, true] {
            for sliding in [false, true] {
                // The end of typing.
                assert!(!hold_typing_frame(false, true, held, sliding, true, false));
                // The next key, another pane or sheet, or no kept frame.
                assert!(!hold_typing_frame(true, false, held, sliding, true, false));
            }
        }
    }

    #[test]
    fn a_hidden_cursor_ends_the_hold_once_no_slide_moves_it() {
        // Mid-slide the pane rides the docks: the hold stays.
        assert!(hold_typing_frame(true, true, false, true, true, true));
        assert!(hold_typing_frame(true, true, true, true, false, true));
        // After the slide (or an instant toggle), the camera frames the cursor.
        assert!(!hold_typing_frame(true, true, true, false, false, true));
        assert!(!hold_typing_frame(true, true, false, false, true, true));
        assert!(!hold_typing_frame(true, true, true, false, true, true));
    }

    #[test]
    fn combined_pane_scale_tilt_curvature_and_docks_fit_projected_samples() {
        let visible = [0.2, 0.08, 0.7, 0.82];
        for scale in [1.0, 1.4, 2.0] {
            for tilt in [Vec2::ZERO, Vec2::new(0.3, -0.4), Vec2::new(-0.6, 0.5)] {
                for bend in [0.0, 0.4] {
                    let mut points = Vec::new();
                    for y in 0..=16 {
                        for x in 0..=16 {
                            let u = x as f32 / 8.0 - 1.0;
                            let v = y as f32 / 8.0 - 1.0;
                            points.push(Vec3::new(u * scale, v * scale, bend * (u*u-v*v)));
                        }
                    }
                    let base = pose(Vec3::new(0.0, 0.0, 4.0), -Vec3::Z, Vec3::Y, [-0.5, -0.4, 1.0, 0.8]);
                    let proposed = frame_sheet(base, 2.0, Vec2::new(0.1, -0.2), tilt, Vec3::ZERO, Vec3::X * 2.0, -Vec3::Y * 2.0);
                    let fitted = contain_projected(proposed, &points, visible, 0.01);
                    let (forward, right, up) = axes(fitted);
                    for p in &points {
                        let relative = *p - fitted.transform.translation;
                        let z = relative.dot(forward);
                        assert!(z >= 0.02 - 1e-5);
                        let x = (relative.dot(right) / z - fitted.rect[0]) / fitted.rect[2];
                        let y = 1.0 - (relative.dot(up) / z - fitted.rect[1]) / fitted.rect[3];
                        assert!((0.2-1e-5..=0.9+1e-5).contains(&x), "x={x}");
                        assert!((0.08-1e-5..=0.9+1e-5).contains(&y), "y={y}");
                    }
                    let again = contain_projected(fitted, &points, visible, 0.01);
                    for i in 0..4 { assert!((again.rect[i] - fitted.rect[i]).abs() < 1e-5); }
                }
            }
        }
    }

    #[test]
    fn canvas_safety_only_reduces_zoom_for_actual_overflow() {
        let full = Vec2::new(1200.0, 800.0);
        let (center, zoom) = contain_canvas(full, [0.0, 0.0, 1.0, 1.0], [0.0, 0.0, 1200.0, 800.0], full * 0.5, 1.0);
        assert_eq!(zoom, 1.0);
        assert_eq!(center, full * 0.5);
        let (center, zoom) = contain_canvas(full, [0.2, 0.0, 0.8, 0.9], [0.0, 0.0, 1440.0, 960.0], full * 0.5, 1.2);
        for p in [Vec2::ZERO, Vec2::new(1440.0, 960.0)] {
            let shown = full * 0.5 + (p-center) * zoom;
            assert!(shown.x >= 240.0-0.001 && shown.x <= 1200.001);
            assert!(shown.y >= -0.001 && shown.y <= 720.001);
        }
    }

    #[test]
    fn framing_settle_ignores_transient_alternate_screen_frames() {
        let prompt = [0, 0, 40, 6];
        let mut settle = FramingSettle::default();
        assert_eq!(settle.observe(prompt, 0), prompt);
        // nvim: clear to a lone cursor, partial paint, then the full screen.
        assert_eq!(settle.observe([0, 0, 1, 1], 16), prompt, "a transient clear does not zoom in");
        assert_eq!(settle.observe([0, 0, 80, 3], 32), [0, 0, 80, 6], "partial paint only expands");
        let full = [0, 0, 80, 24];
        assert_eq!(settle.observe(full, 48), full);
        for t in (64..2000).step_by(16) {
            assert_eq!(settle.observe(full, t), full, "stable full screen holds");
        }
        // A real `clear` retargets once it has persisted.
        let cleared = [0, 0, 20, 1];
        assert_eq!(settle.observe(cleared, 2000), full);
        assert_eq!(settle.observe(cleared, 2000 + FRAMING_SHRINK_SETTLE_MS - 1), full);
        assert_eq!(settle.observe(cleared, 2000 + FRAMING_SHRINK_SETTLE_MS), cleared);
        // A flickering shrink never settles.
        let mut flicker = FramingSettle::default();
        flicker.observe(full, 0);
        for i in 0..100u64 {
            let frame = if i % 2 == 0 { [0, 0, 5, 1] } else { [0, 0, 6, 1] };
            assert_eq!(flicker.observe(frame, i * 100), full);
        }
    }

    #[test]
    fn adaptive_content_fit_is_absolute_and_keeps_context() {
        let viewport = Vec2::new(1200.0, 800.0);
        let visible = [240.0, 40.0, 860.0, 700.0];
        let (pan, zoom) = adaptive_fit(viewport, visible, [400.0, 200.0, 160.0, 120.0], Vec2::new(10.0, 20.0), 3.0);
        for point in [Vec2::new(400.0, 200.0), Vec2::new(560.0, 320.0)] {
            let screen = viewport * 0.5 + (point - pan) * zoom;
            assert!(screen.x > 240.0 && screen.x < 1100.0);
            assert!(screen.y > 40.0 && screen.y < 740.0);
        }
        for scale in [0.02, 0.1, 1.0, 2.0] {
            let origin = (Vec2::new(400.0, 200.0) - viewport * 0.5) * scale + viewport * 0.5;
            let (_, scaled) = adaptive_fit(viewport, visible,
                [origin.x, origin.y, 160.0 * scale, 120.0 * scale], Vec2::new(10.0, 20.0) * scale, 3.0 / scale);
            assert!((scaled * scale - zoom).abs() < 0.0001);
        }
        let (_, dense) = adaptive_fit(viewport, visible, [0.0, 0.0, 1200.0, 800.0], Vec2::new(10.0, 20.0), 3.0);
        assert!(dense < zoom);
        assert_eq!(dense, 1.0);
        let (_, magnified) = adaptive_fit(viewport, visible, [0.0, 0.0, 100.0, 80.0], Vec2::new(40.0, 80.0), 0.75);
        assert_eq!(magnified, 1.0);
    }

    #[test]
    fn companions_join_the_frame_only_when_the_gap_is_a_small_share_of_it() {
        let content = [400.0, 200.0, 300.0, 400.0];
        // A filetree one gutter to the left: the gap is 8 of 608 framed pixels.
        let beside = [92.0, 200.0, 300.0, 400.0];
        assert!(gap_fraction(content, beside) < 0.02);
        assert_eq!(group_fit(content, beside, 0.25), Some([92.0, 200.0, 608.0, 400.0]));
        // The same pair at half the font size has the same fraction.
        let half = |r: [f32; 4]| r.map(|v| v * 0.5);
        assert!((gap_fraction(half(content), half(beside)) - gap_fraction(content, beside)).abs() < 1e-6);
        // Far away: 300 of the 900 framed pixels would be empty.
        let far = [1000.0, 200.0, 300.0, 400.0];
        assert!((gap_fraction(content, far) - 300.0 / 900.0).abs() < 1e-6);
        assert_eq!(group_fit(content, far, 0.25), None);
        assert!(group_fit(content, far, 1.0).is_some(), "a limit of one or more accepts any distance");
        // Diagonal separation takes the worse axis; overlap scores zero.
        let diagonal = [800.0, 700.0, 100.0, 100.0];
        assert!((gap_fraction(content, diagonal) - 100.0 / 500.0).abs() < 1e-6);
        assert_eq!(gap_fraction(content, [450.0, 250.0, 50.0, 50.0]), 0.0);
        assert_eq!(group_fit(content, [0.0, 0.0, 0.0, 10.0], 1.0), None, "empty companions never group");
        assert_eq!(group_fit(content, beside, -0.1), None);
    }

    #[test]
    fn matches_actual_reference_controller_and_spatial_framing_samples() {
        // Generated by the unmodified frozen Graffitty scripts, not by this port.
        // Reproducer: tests/typing-camera-reference in a private project with
        // TerminalCameraController and CameraMotion copied beside it.
        let expected: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/typing-camera.json"))
                .unwrap();
        let compare = |camera: &TypingCamera, name: &str| {
            let sample = &expected[name];
            assert!(
                (camera.zoom as f64 - sample["zoom"].as_f64().unwrap()).abs() < 2e-6,
                "{name} zoom"
            );
            for (field, value) in [
                ("pan", camera.pan),
                ("render_pan", camera.render_pan),
                ("animated_cursor", camera.animated_cursor),
                ("tilt", camera.tilt),
                ("drift", camera.drift),
                ("shake", camera.shake),
            ] {
                for (i, actual) in value.to_array().iter().enumerate() {
                    assert!(
                        (*actual as f64 - sample[field][i].as_f64().unwrap()).abs() < 0.003,
                        "{name} {field}[{i}]: {actual} vs {}",
                        sample[field][i]
                    );
                }
            }
            assert_eq!(
                camera.cursor_anchor_set,
                sample["anchor_set"].as_bool().unwrap()
            );
            assert_eq!(camera.rng as u64, sample["rng"].as_u64().unwrap());
        };
        let mut camera = TypingCamera::default();
        camera.configure(Vec2::splat(0.7), 1.0);
        camera.follow_rect = Some([8.0, 42.0, 1264.0, 750.0]);
        camera.follow_top_inset = 38.0;
        camera.reset(Vec2::new(1280.0, 800.0));
        for i in 0..30 {
            if i == 0 || i == 6 {
                camera.typed(4.0, 0.1);
            }
            camera.advance(
                1.0 / 60.0,
                Vec2::new(800.0, 400.0),
                Vec2::new(1280.0, 800.0),
                Vec2::new(10.0, 20.0),
                2.0,
                18_f32.to_radians(),
                20.0,
                2.0,
                true,
                0.8,
                true,
            );
        }
        compare(&camera, "typing");
        for _ in 0..20 {
            camera.advance(
                1.0 / 60.0,
                Vec2::new(1000.0, 700.0),
                Vec2::new(1280.0, 800.0),
                Vec2::new(10.0, 20.0),
                2.0,
                18_f32.to_radians(),
                20.0,
                2.0,
                true,
                0.8,
                true,
            );
        }
        compare(&camera, "newline");
        camera.follow_rect = Some([16.0, 84.0, 2528.0, 1500.0]);
        camera.follow_top_inset = 76.0;
        camera.advance(
            0.0,
            Vec2::new(2000.0, 1400.0),
            Vec2::new(2560.0, 1600.0),
            Vec2::new(20.0, 40.0),
            2.0,
            18_f32.to_radians(),
            20.0,
            2.0,
            true,
            0.8,
            true,
        );
        compare(&camera, "resize");
        for _ in 0..60 {
            camera.advance(
                1.0 / 60.0,
                Vec2::new(2000.0, 1400.0),
                Vec2::new(2560.0, 1600.0),
                Vec2::new(20.0, 40.0),
                1.0,
                0.0,
                20.0,
                2.0,
                false,
                2.5,
                true,
            );
        }
        compare(&camera, "rest");
        let base = Frame {
            transform: Pose::from_xyz(2.0, 3.0, 10.0),
            rect: [-0.3, -0.18, 0.55, 0.4],
        };
        for (name, frame) in [
            (
                "sheet",
                frame_sheet(
                    base,
                    1.7,
                    Vec2::new(0.2, -0.15),
                    Vec2::new(0.25, -0.18),
                    Vec3::new(1.0, 1.0, 0.0),
                    Vec3::X * 5.0,
                    Vec3::NEG_Y * 4.0,
                ),
            ),
            (
                "compose",
                compose(
                    base,
                    1.7,
                    Vec2::new(0.2, -0.15),
                    Vec2::new(0.25, -0.18),
                    Vec3::new(1.0, 1.0, 0.0),
                    Vec3::X * 5.0,
                    Vec3::NEG_Y * 4.0,
                    Vec3::new(2.0, 1.0, 0.0),
                    0.05,
                    true,
                ),
            ),
        ] {
            for (field, values) in [
                ("position", frame.transform.translation.to_array().to_vec()),
                ("rotation", frame.transform.rotation.to_array().to_vec()),
                ("rect", frame.rect.to_vec()),
            ] {
                for (i, actual) in values.iter().enumerate() {
                    assert!(
                        (*actual as f64 - expected[name][field][i].as_f64().unwrap()).abs() < 1e-5,
                        "{name} {field}[{i}]"
                    );
                }
            }
        }
    }
    #[test]
    fn easing_keeps_zoom_and_screen_translation_on_one_curve() {
        let mut camera = TypingCamera::default();
        camera.reset(Vec2::new(1000.0, 600.0));
        camera.configure(Vec2::splat(0.5), 0.0);
        camera.advance(
            0.05,
            Vec2::new(750.0, 300.0),
            Vec2::new(1000.0, 600.0),
            Vec2::ZERO,
            2.0,
            0.0,
            0.0,
            0.0,
            true,
            0.5,
            true,
        );
        assert!((camera.zoom - 1.5).abs() < 1e-6);
        assert!((camera.pan.x - 666.6667).abs() < 0.001);
        assert_eq!(camera.pan.y, 300.0);
    }
    #[test]
    fn asymmetric_docks_frame_cursor_in_unobstructed_screen() {
        let viewport = Vec2::new(1000.0, 700.0);
        let cell = Vec2::new(10.0, 20.0);
        for visible in [
            [300.0, 40.0, 700.0, 660.0],
            [0.0, 40.0, 650.0, 660.0],
            [220.0, 40.0, 500.0, 400.0],
        ] {
            let [x, y, w, h] = visible;
            for zoom in [1.15, 2.0, 3.5] {
                for cursor in [
                    Vec2::new(x + 10.0, y + 35.0),
                    Vec2::new(x + w - 10.0, y + h - 20.0),
                ] {
                    let mut camera = TypingCamera {
                        visible_rect: Some(visible),
                        follow_rect: Some(visible),
                        follow_top_inset: 4.0,
                        ..Default::default()
                    };
                    for _ in 0..180 {
                        camera.advance(
                            1.0 / 60.0,
                            cursor,
                            viewport,
                            cell,
                            zoom,
                            0.0,
                            0.0,
                            0.0,
                            true,
                            0.2,
                            true,
                        );
                    }
                    let shown = viewport * 0.5 + (cursor - camera.render_pan) * camera.zoom;
                    let half_cell = cell * camera.zoom * 0.5;
                    assert!(
                        shown.x - half_cell.x >= x - 0.1 && shown.x + half_cell.x <= x + w + 0.1,
                        "cursor {shown:?} behind horizontal dock {visible:?} at {zoom}"
                    );
                    assert!(
                        shown.y - half_cell.y >= y - 0.1 && shown.y + half_cell.y <= y + h + 0.1,
                        "cursor {shown:?} behind vertical chrome {visible:?} at {zoom}"
                    );
                }
            }
        }
    }

    #[test]
    fn dock_changes_keep_cursor_visible_during_every_zoom_frame() {
        let viewport = Vec2::new(1000.0, 700.0);
        let cell = Vec2::new(10.0, 20.0);
        let mut camera = TypingCamera::default();
        camera.reset(viewport);
        for visible in [
            [300.0, 40.0, 700.0, 660.0],
            [0.0, 40.0, 650.0, 660.0],
            [220.0, 40.0, 500.0, 400.0],
        ] {
            camera.visible_rect = Some(visible);
            camera.follow_rect = Some(visible);
            for cursor in [Vec2::new(30.0, 100.0), Vec2::new(970.0, 650.0)] {
                for target in [2.0, 1.15, 3.5] {
                    for frame in 0..30 {
                        camera.advance(
                            1.0 / 60.0,
                            cursor,
                            viewport,
                            cell,
                            target,
                            0.0,
                            4.0,
                            1.0,
                            true,
                            0.8,
                            true,
                        );
                        let shown = viewport * 0.5 + (cursor - camera.render_pan) * camera.zoom;
                        let half = cell * camera.zoom * 0.5;
                        let [x, y, w, h] = visible;
                        assert!(
                            shown.x - half.x >= x - 0.01
                                && shown.x + half.x <= x + w + 0.01
                                && shown.y - half.y >= y - 0.01
                                && shown.y + half.y <= y + h + 0.01,
                            "frame {frame}: {shown:?} outside {visible:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn mild_typing_zoom_keeps_early_lines_pinned_and_tracks_a_late_cursor() {
        let mut camera = TypingCamera::default();
        let viewport = Vec2::new(1600., 1000.);
        let cell = Vec2::new(10., 20.);
        camera.configure(Vec2::splat(0.7), 0.);
        camera.follow_rect = Some([0., 0., viewport.x, viewport.y]);
        camera.reset(viewport);
        let mut zoomed_partway = false;
        for _ in 0..180 {
            camera.advance(1. / 60., Vec2::new(400., 250.), viewport, cell, 1.15, 0., 0., 0., true, 0.8, true);
            zoomed_partway |= camera.zoom > 1. && camera.zoom < 1.15;
            let corner = viewport * 0.5 - camera.render_pan * camera.zoom;
            assert!(corner.abs().max_element() < 0.05, "{corner:?}");
        }
        assert!(zoomed_partway);
        assert!((camera.zoom - 1.15).abs() < 1e-6);
        let late = camera.follow_target(Vec2::new(1450., 950.), viewport, camera.zoom, false, cell);
        assert!(late.cmpgt(viewport / (2. * camera.zoom)).all());
    }

    #[test]
    fn same_line_keys_keep_the_anchor_and_an_idle_resize_stays_centered() {
        let mut camera = TypingCamera::default();
        let viewport = Vec2::new(1600., 969.);
        camera.reset(viewport);
        let cell = Vec2::new(9., 18.);
        let mut cursor = Vec2::new(150., 155.);
        camera.advance(1. / 60., cursor, viewport, cell, 2., 0.2, 0., 0., true, 0.8, true);
        let anchor = camera.cursor_anchor_y;
        for _ in 0..60 {
            cursor.x += cell.x;
            camera.typed(0., 0.);
            camera.advance(1. / 60., cursor, viewport, cell, 2., 0.2, 0., 0., true, 0.8, true);
            assert!(camera.cursor_anchor_set);
            assert_eq!(camera.cursor_anchor_y, anchor);
            assert!(camera.tilt.abs().max_element() <= 0.200001);
        }
        for _ in 0..600 {
            camera.advance(1. / 60., cursor, viewport, cell, 1., 0., 0., 0., false, 2.5, true);
        }
        assert!(camera.tilt.length() < 0.001 && (camera.zoom - 1.).abs() < 0.001);
        camera.reset(viewport);
        let resized = Vec2::new(560., 1074.);
        camera.advance(1. / 60., Vec2::new(150., 155.), resized, cell, 1., 0., 0., 1., false, 2.5, false);
        assert!(camera.pan.distance(resized * 0.5) < 0.001);
        assert!(camera.render_pan.distance(resized * 0.5) < 0.001);
    }

    #[test]
    fn resize_preserves_normalized_framing_and_typing_anchor() {
        let mut camera = TypingCamera::default();
        camera.reset(Vec2::new(1000.0, 600.0));
        camera.pan = Vec2::new(650.0, 350.0);
        camera.render_pan = camera.pan;
        camera.animated_cursor = Vec2::new(700.0, 400.0);
        camera.cursor_anchor_set = true;
        camera.cursor_anchor_grid_y = 400.0;
        camera.was_typing = true;
        camera.advance(
            0.0,
            Vec2::new(1400.0, 800.0),
            Vec2::new(2000.0, 1200.0),
            Vec2::splat(20.0),
            1.0,
            0.0,
            0.0,
            0.0,
            true,
            0.5,
            true,
        );
        assert_eq!(camera.pan, Vec2::new(1300.0, 700.0));
        assert_eq!(camera.cursor_anchor_grid_y, 800.0);
        assert!(camera.cursor_anchor_set);
    }
    #[test]
    fn repeating_keys_never_restart_an_existing_jolt() {
        let mut camera = TypingCamera::default();
        camera.reset(Vec2::new(1000.0, 600.0));
        camera.typed(8.0, 0.1);
        camera.typed(80.0, 1.0);
        assert_eq!(camera.shake_left, 0.1);
        assert_eq!(camera.shake_amplitude, 8.0);
        camera.advance(
            0.1,
            Vec2::new(500.0, 300.0),
            Vec2::new(1000.0, 600.0),
            Vec2::ZERO,
            1.0,
            0.0,
            0.0,
            0.0,
            true,
            0.5,
            true,
        );
        assert_eq!(camera.shake, Vec2::ZERO);
        camera.typed(4.0, 0.2);
        assert_eq!(camera.shake_amplitude, 4.0);
    }
    #[test]
    fn first_typed_frame_zooms_and_focus_change_unwinds_without_a_jump() {
        let viewport = Vec2::new(1000.0, 600.0);
        let cursor = Vec2::new(500.0, 300.0);
        let step = |camera: &mut TypingCamera, zoom: f32, typing: bool| {
            camera.advance(
                1.0 / 60.0,
                cursor,
                viewport,
                Vec2::new(10.0, 20.0),
                zoom,
                0.0,
                0.0,
                0.0,
                typing,
                0.5,
                true,
            );
        };
        let mut camera = TypingCamera::default();
        camera.reset(viewport);
        // The first typed character (or IME preedit) starts the zoom at once.
        step(&mut camera, 2.0, true);
        assert!(camera.zoom > 1.0);
        for _ in 0..120 {
            step(&mut camera, 2.0, true);
        }
        assert!(camera.zoom > 1.99);
        // Focus moves away: the camera eases back instead of snapping to rest.
        let mut previous = camera.zoom;
        step(&mut camera, 1.0, false);
        assert!(camera.zoom < previous && camera.zoom > 1.5);
        for _ in 0..240 {
            previous = camera.zoom;
            step(&mut camera, 1.0, false);
            assert!(camera.zoom <= previous && camera.zoom >= 1.0);
        }
        assert!((camera.zoom - 1.0).abs() < 1e-4);
        assert!(!camera.framing_returning);
    }
    #[test]
    fn decoration_damps_but_never_reverses_and_small_pane_remains_visible() {
        assert_eq!(decorated_pan(80.0, -5.0, 100.0, 200.0), 80.0);
        assert_eq!(decorated_pan(80.0, 30.0, 100.0, 200.0), 110.0);
        assert_eq!(
            pane_follow(100.0, 100.0, 200.0, 1000.0, 0.0, 1000.0, 2.0),
            350.0
        );
    }
    #[test]
    fn sheet_dolly_and_lean_preserve_base_corner_visibility() {
        let base = Frame {
            transform: Pose::from_xyz(0.0, 0.0, 10.0),
            rect: [-0.25, -0.2, 0.5, 0.4],
        };
        let frame = frame_sheet(
            base,
            2.0,
            Vec2::new(0.2, -0.1),
            Vec2::ZERO,
            Vec3::ZERO,
            Vec3::X * 5.0,
            Vec3::NEG_Y * 4.0,
        );
        assert!((frame.transform.translation - Vec3::new(0.5, 0.2, 5.0)).length() < 1e-5);
        let tilted = lean(base, Vec2::new(0.25, -0.2), 10.0);
        let (f, r, u) = axes(tilted);
        for x in [-2.5, 2.5] {
            for y in [-2.0, 2.0] {
                let d = Vec3::new(x, y, 0.0) - tilted.transform.translation;
                let p = Vec2::new(d.dot(r), d.dot(u)) / d.dot(f);
                assert!(
                    p.x >= tilted.rect[0] - 1e-5 && p.x <= tilted.rect[0] + tilted.rect[2] + 1e-5
                );
                assert!(
                    p.y >= tilted.rect[1] - 1e-5 && p.y <= tilted.rect[1] + tilted.rect[3] + 1e-5
                );
            }
        }
    }

    fn assert_points_contained(frame: Frame, points: &[Vec3], visible: [f32; 4], near: f32) {
        let (forward, right, up) = axes(frame);
        let min_depth = near.max(0.001) * 2.0;
        for p in points {
            let relative = *p - frame.transform.translation;
            let z = relative.dot(forward);
            assert!(z >= min_depth - 1e-4, "depth {z} below safe {min_depth}");
            let x = (relative.dot(right) / z - frame.rect[0]) / frame.rect[2];
            let y = 1.0 - (relative.dot(up) / z - frame.rect[1]) / frame.rect[3];
            assert!(
                x >= visible[0] - 1e-4 && x <= visible[0] + visible[2] + 1e-4,
                "x={x} outside [{}, {}]",
                visible[0],
                visible[0] + visible[2]
            );
            assert!(
                y >= visible[1] - 1e-4 && y <= visible[1] + visible[3] + 1e-4,
                "y={y} outside [{}, {}]",
                visible[1],
                visible[1] + visible[3]
            );
        }
    }

    #[test]
    fn adaptive_containment_handles_flat_fit_and_flat_overflow() {
        let size = Vec2::new(1600.0, 958.0);
        let sheet = crate::sheet_projection::Sheet::flat(size);
        let base = crate::sheet_projection::flat_base_frame(size, Vec2::ZERO);
        let visible = [0.1, 0.1, 0.8, 0.8];

        // Content inside visible at zero tilt keeps weight 1.0 and exact base width.
        let inside: Vec<Vec3> = [Vec2::new(320.0, 200.0), Vec2::new(1280.0, 760.0)]
            .into_iter()
            .map(|p| crate::sheet_projection::wall_point(size, p))
            .collect();
        let fit = contain_adaptive_sheet(
            base,
            1.0,
            Vec2::ZERO,
            Vec2::ZERO,
            Vec3::ZERO,
            sheet.u,
            sheet.v,
            &inside,
            visible,
            0.05,
        );
        assert_eq!(fit.tilt_weight, 1.0);
        assert!((fit.frame.rect[2] - base.rect[2]).abs() < 1e-6);
        assert_points_contained(fit.frame, &inside, visible, 0.05);

        // Content exceeding visible even at zero tilt returns weight 0.0 and widens to fit.
        let overflow: Vec<Vec3> = [Vec2::ZERO, size]
            .into_iter()
            .map(|p| crate::sheet_projection::wall_point(size, p))
            .collect();
        let tilt = Vec2::new(-12.0f32.to_radians(), 6.0f32.to_radians());
        let widened = contain_adaptive_sheet(
            base,
            1.0,
            Vec2::ZERO,
            tilt,
            Vec3::ZERO,
            sheet.u,
            sheet.v,
            &overflow,
            visible,
            0.05,
        );
        assert_eq!(widened.tilt_weight, 0.0);
        assert!(widened.frame.rect[2] > base.rect[2] * 1.00001);
        assert_points_contained(widened.frame, &overflow, visible, 0.05);
        let expected_flat = contain_projected(base, &overflow, visible, 0.05);
        assert_eq!(widened.frame, expected_flat);
    }

    #[test]
    fn adaptive_containment_reduces_tilt_before_widening_and_matches_reference_search() {
        let size = Vec2::new(1600.0, 958.0);
        let sheet = crate::sheet_projection::Sheet::flat(size);
        let dock_shift = Vec2::new(0.06, -0.03);
        let base = crate::sheet_projection::flat_base_frame(size, dock_shift);
        let tilt = Vec2::new(-18.0f32.to_radians(), 10.0f32.to_radians());
        let visible = [0.0, 0.1, 1.0, 0.9];
        let grid: Vec<Vec3> = (0..=8)
            .flat_map(|y| {
                (0..=8).map(move |x| {
                    let px = size * Vec2::new(x as f32 / 8.0, 0.1 + 0.9 * y as f32 / 8.0);
                    crate::sheet_projection::wall_point(size, px)
                })
            })
            .collect();

        // Full tilt fits a centered interior box without reducing tilt.
        let middle: Vec<Vec3> = [Vec2::new(600.0, 400.0), Vec2::new(1000.0, 560.0)]
            .into_iter()
            .map(|p| crate::sheet_projection::wall_point(size, p))
            .collect();
        let full = contain_adaptive_sheet(
            base,
            1.0,
            Vec2::ZERO,
            tilt,
            Vec3::ZERO,
            sheet.u,
            sheet.v,
            &middle,
            [0.0, 0.0, 1.0, 1.0],
            0.05,
        );
        assert_eq!(full.tilt_weight, 1.0);
        assert_points_contained(full.frame, &middle, [0.0, 0.0, 1.0, 1.0], 0.05);

        // Edge-hugging grid forces tilt attenuation while preserving magnification.
        let partial = contain_adaptive_sheet(
            base,
            1.0,
            Vec2::ZERO,
            tilt,
            Vec3::ZERO,
            sheet.u,
            sheet.v,
            &grid,
            visible,
            0.05,
        );
        assert!(
            partial.tilt_weight > 0.0 && partial.tilt_weight < 1.0,
            "weight={}",
            partial.tilt_weight
        );
        assert_points_contained(partial.frame, &grid, visible, 0.05);

        // The next binary-search step above `tilt_weight` must widen the frustum.
        let step = 1.0 / (1u32 << ADAPTIVE_CONTAINMENT_ITERATIONS) as f32;
        let slightly_more = frame_sheet(
            base,
            1.0,
            Vec2::ZERO,
            tilt * (partial.tilt_weight + step).min(1.0),
            Vec3::ZERO,
            sheet.u,
            sheet.v,
        );
        let more_contained = contain_projected(slightly_more, &grid, visible, 0.05);
        assert!(more_contained.rect[2] > slightly_more.rect[2] * 1.00001);
    }

    #[test]
    fn adaptive_containment_respects_near_plane_and_compose_path() {
        let base = pose(
            Vec3::new(0.0, 0.0, 4.0),
            -Vec3::Z,
            Vec3::Y,
            [-0.5, -0.4, 1.0, 0.8],
        );
        let near = 0.25;
        let visible = [0.1, 0.1, 0.8, 0.8];
        // Points very close to and behind the camera eye force a near-plane pullback.
        let close_points = [
            Vec3::new(-0.2, -0.1, 3.9),
            Vec3::new(0.2, 0.1, 4.2),
            Vec3::new(0.0, 0.0, 0.0),
        ];
        let sheet_res = contain_adaptive_sheet(
            base,
            1.5,
            Vec2::new(0.05, -0.05),
            Vec2::new(0.2, -0.15),
            Vec3::ZERO,
            Vec3::X * 2.0,
            -Vec3::Y * 1.6,
            &close_points,
            visible,
            near,
        );
        assert_points_contained(sheet_res.frame, &close_points, visible, near);

        // Zero/negative near clamps to 0.001 without NaN or panic.
        let clamped_near = contain_adaptive_sheet(
            base,
            1.5,
            Vec2::ZERO,
            Vec2::new(0.1, 0.0),
            Vec3::ZERO,
            Vec3::X * 2.0,
            -Vec3::Y * 1.6,
            &close_points,
            visible,
            0.0,
        );
        assert!(clamped_near.frame.transform.translation.is_finite());
        assert_points_contained(clamped_near.frame, &close_points, visible, 0.0);

        // Non-floating `compose` path uses the same containment decision.
        let compose_points = [
            Vec3::new(-0.9, -0.7, 0.0),
            Vec3::new(0.9, 0.7, 0.0),
            Vec3::new(0.0, 0.0, 0.2),
        ];
        let compose_res = contain_adaptive_compose(
            base,
            1.6,
            Vec2::new(0.1, -0.1),
            Vec2::new(0.3, -0.25),
            Vec3::ZERO,
            Vec3::X * 2.0,
            -Vec3::Y * 1.6,
            Vec3::new(0.3, 0.1, 0.0),
            false,
            &compose_points,
            visible,
            0.05,
        );
        assert_points_contained(compose_res.frame, &compose_points, visible, 0.05);
    }

    #[test]
    fn adaptive_containment_handles_edge_cases() {
        let base = pose(
            Vec3::new(0.0, 0.0, 10.0),
            -Vec3::Z,
            Vec3::Y,
            [-0.25, -0.2, 0.5, 0.4],
        );
        let tilt = Vec2::new(0.15, -0.1);
        let visible = [0.2, 0.1, 0.6, 0.8];

        // Empty points and non-finite points preserve the candidate frame unchanged.
        let expected_candidate = frame_sheet(
            base,
            1.2,
            Vec2::ZERO,
            tilt,
            Vec3::ZERO,
            Vec3::X * 5.0,
            -Vec3::Y * 4.0,
        );
        for pts in [&[][..], &[Vec3::NAN][..], &[Vec3::INFINITY][..]] {
            let res = contain_adaptive_sheet(
                base,
                1.2,
                Vec2::ZERO,
                tilt,
                Vec3::ZERO,
                Vec3::X * 5.0,
                -Vec3::Y * 4.0,
                pts,
                visible,
                0.05,
            );
            assert_eq!(res.tilt_weight, 1.0);
            assert_eq!(res.frame, expected_candidate);
        }

        // Single off-center point shifts frustum origin without widening or losing tilt.
        let single = [Vec3::new(2.2, 1.6, 0.0)];
        let single_candidate = frame_sheet(
            base,
            1.5,
            Vec2::ZERO,
            tilt,
            Vec3::ZERO,
            Vec3::X * 5.0,
            -Vec3::Y * 4.0,
        );
        let shifted = contain_adaptive_sheet(
            base,
            1.5,
            Vec2::ZERO,
            tilt,
            Vec3::ZERO,
            Vec3::X * 5.0,
            -Vec3::Y * 4.0,
            &single,
            visible,
            0.05,
        );
        assert_eq!(shifted.tilt_weight, 1.0);
        assert!((shifted.frame.rect[2] - single_candidate.rect[2]).abs() < 1e-4);
        assert!(
            (shifted.frame.rect[0] - single_candidate.rect[0]).abs() > 1e-4
                || (shifted.frame.rect[1] - single_candidate.rect[1]).abs() > 1e-4,
            "off-center point should shift frustum origin"
        );
        assert_points_contained(shifted.frame, &single, visible, 0.05);
    }
}

#[cfg(test)]
mod handoff_tests {
    use super::*;

    #[test]
    fn keyboard_hold_can_sleep_and_release_an_offscreen_cursor() {
        let mut camera = TypingCamera::default();
        let viewport = Vec2::new(1000., 600.);
        camera.visible_rect = Some([0., 0., 1000., 600.]);
        camera.follow_owner(1, true);
        let step = |camera: &mut TypingCamera, keyboard| {
            camera.advance(0.25, Vec2::new(-100., 300.), viewport, Vec2::new(10., 20.),
                1., 0., 0., 0., false, 0.01, keyboard);
        };
        step(&mut camera, true);
        assert_eq!(camera.render_pan.x, 395.);
        assert!(camera.resting_pan(viewport, true));
        assert!(!camera.resting_pan(viewport, false));
        step(&mut camera, false);
        assert_eq!(camera.render_pan.x, 500.);
        assert!(camera.resting_pan(viewport, false));
    }

    #[test]
    fn navigation_reveals_a_clipped_pane_at_unity_and_restores_manual_pan() {
        let mut camera = TypingCamera::default();
        let viewport = Vec2::new(1000., 600.);
        camera.follow_rect = Some([-100., 100., 400., 300.]);
        let step = |camera: &mut TypingCamera, typing| {
            camera.advance(0.25, Vec2::new(200., 300.), viewport, Vec2::new(10., 20.),
                1., 0., 0., 0., typing, 0.01, typing);
        };
        camera.follow_owner(1, true);
        step(&mut camera, true);
        assert_eq!(camera.render_pan.x, 400.);
        step(&mut camera, false);
        assert_eq!(camera.render_pan.x, 500.);
        camera.follow_owner(1, false);
        step(&mut camera, true);
        assert_eq!(camera.render_pan.x, 500.);
    }

    #[test]
    fn pane_handoff_eases_but_a_same_pane_cursor_jump_is_constrained_immediately() {
        let mut camera = TypingCamera::default();
        let viewport = Vec2::new(1000., 600.);
        camera.visible_rect = Some([80., 0., 920., 600.]);
        let step = |camera: &mut TypingCamera, dt, x| {
            camera.advance(dt, Vec2::new(x, 300.), viewport, Vec2::new(10., 20.),
                1.8, 0., 0., 0., true, 0.5, true);
        };
        camera.follow_owner(1, false);
        for _ in 0..120 { step(&mut camera, 0.05, 120.); }
        let before = camera.render_pan;
        camera.follow_owner(2, false);
        step(&mut camera, 0.001, 920.);
        assert!(camera.render_pan.distance(before) < 20., "first frame {:?}", camera.render_pan);
        for _ in 0..120 { step(&mut camera, 0.05, 920.); }
        assert!(camera.render_pan.x > 640.);
        step(&mut camera, 0.001, 120.);
        assert!(camera.render_pan.x < 360.);
    }
}
