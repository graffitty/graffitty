//! The shared layout already owns the final grid. Animate only the sheet edges.
use super::*;
use graffitty_workspace_core::{motion::ExpansionClock, tiling::expansion_fade};
use std::time::Instant;

#[derive(Default)]
pub(super) struct Expansion {
    tab: Option<u64>,
    target: Option<u64>,
    motion: Option<Motion>,
    pub blur: f32,
}

struct Motion {
    start: Instant,
    clock: ExpansionClock,
    initial_blur: f32,
    /// The moving sheets, bottom to top. The last is the raised one.
    sheets: Vec<Sheet>,
    /// Each sheet's frame from before the server resized its grid, shown
    /// while a smaller grid would expose blank space at the moving edge.
    held: BTreeMap<u64, Kept>,
}

pub(super) type Decorations = Rc<graffitty_terminal_core::screen::Decorations>;
/// A terminal frame and its cell decorations, as drawn.
pub(super) type Kept = (Rc<Frame>, Option<Decorations>);

/// Each pane's frame from before its grid last changed size, kept until the
/// next render. The server lays an expanded terminal out on its final grid
/// at once, and its reflow can land with the Expand itself: a shell's
/// primary screen then rewraps into fewer rows while its sheet still has the
/// old width. Match the resize to a moving sheet even if the layout
/// already arrived on an earlier draw.
pub(super) struct Reflows<F = Kept> {
    /// Each pane's grid and resize count as last refreshed.
    seen: BTreeMap<u64, ([u16; 2], u64)>,
    /// The frame each pane replaced on its first refresh after a resize,
    /// and the grid it shows.
    before: BTreeMap<u64, (F, [u16; 2])>,
}

impl<F> Default for Reflows<F> {
    fn default() -> Self {
        Self { seen: BTreeMap::new(), before: BTreeMap::new() }
    }
}

impl<F> Reflows<F> {
    /// Pane `id` refreshes at `grid` (columns, rows) after `resizes` grid
    /// changes, replacing `shown`. Two resizes before a render keep the
    /// frame from before the first: that is what the screen showed.
    pub fn refresh(&mut self, id: u64, grid: [u16; 2], resizes: u64, shown: impl FnOnce() -> Option<F>) {
        let previous = self.seen.insert(id, (grid, resizes));
        if let Some((before, counted)) = previous
            && counted != resizes
            && !self.before.contains_key(&id)
            && let Some(shown) = shown()
        {
            self.before.insert(id, (shown, before));
        }
    }

    /// The frames kept since the last render whose grid differs from the
    /// pane's `live` grid now. Forgets the rest.
    fn take(&mut self, live: impl Fn(u64) -> Option<[u16; 2]>) -> BTreeMap<u64, F> {
        std::mem::take(&mut self.before)
            .into_iter()
            .filter(|(id, (_, before))| live(*id).is_some_and(|now| now != *before))
            .map(|(id, (frame, _))| (id, frame))
            .collect()
    }

    /// Forgets the panes this window no longer shows.
    pub fn retain(&mut self, keep: impl Fn(u64) -> bool) {
        self.seen.retain(|&id, _| keep(id));
        self.before.retain(|&id, _| keep(id));
    }
}

fn update_held<F>(
    held: &mut BTreeMap<u64, F>,
    sheets: &[Sheet],
    mut reflowed: BTreeMap<u64, F>,
    elapsed: f32,
    mut should_keep: impl FnMut(u64, &F, f32) -> bool,
) {
    for sheet in sheets {
        if let Some(frame) = reflowed.remove(&sheet.id) {
            held.entry(sheet.id).or_insert(frame);
        }
    }
    held.retain(|&id, frame| should_keep(id, frame, elapsed));
}

/// A pane whose edges move: the raised sheet, and while Expand moves between
/// tiles, the sheets it leaves. Each lands at its own depth on the shared edge
/// progress, starting from the depth it showed.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sheet {
    id: u64,
    from: [f32; 4],
    to: [f32; 4],
    last: [f32; 4],
    start: f32,
    end: f32,
    depth: f32,
}

impl Motion {
    /// A moved Expand gives its sheets depths of their own; a plain one keeps
    /// its raised sheet clear.
    fn layered(&self) -> bool {
        self.sheets.len() > 1 || self.sheets.iter().any(|s| s.start > 0.)
    }
}

impl Expansion {
    /// The frame pane `id` shows this frame instead of its live grid: its
    /// server reflow landed with the Expand, before the sheet moved.
    pub(super) fn held(&self, id: u64) -> Option<(&Rc<Frame>, Option<&Decorations>)> {
        self.motion.as_ref()?.held.get(&id).map(|(frame, decorations)| (frame, decorations.as_ref()))
    }

    pub fn destination(&self, id: u64, frame: [f32; 4]) -> [f32; 4] {
        self.motion.as_ref().and_then(|m| m.sheets.iter().find(|s| s.id == id)).map_or(frame, |s| s.to)
    }

    pub fn raised(&self) -> Option<u64> {
        self.target.or_else(|| self.motion.as_ref()?.sheets.last().map(|s| s.id))
    }

    /// The panes drawn above the covered tiles, bottom to top.
    pub fn sheets(&self) -> Vec<u64> {
        match &self.motion {
            Some(m) if m.layered() => m.sheets.iter().map(|s| s.id).collect(),
            _ => self.raised().into_iter().collect(),
        }
    }

    /// A sheet's own glass depth while Expand moves between tiles. None draws
    /// it like any raised or covered pane.
    pub fn sheet_depth(&self, id: u64) -> Option<f32> {
        let m = self.motion.as_ref().filter(|m| m.layered())?;
        m.sheets.iter().find(|s| s.id == id).map(|s| s.depth)
    }

    /// The sheets whose frames bound the glass on `id`: those above a leaving
    /// sheet, those below the raised one (the glass it clears from), and every
    /// sheet over a covered tile.
    pub fn covering(&self, id: u64) -> Vec<u64> {
        let sheets = self.sheets();
        match sheets.iter().position(|&sheet| sheet == id) {
            Some(index) if index + 1 == sheets.len() => sheets[..index].to_vec(),
            Some(index) => sheets[index + 1..].to_vec(),
            None => sheets,
        }
    }

    /// Fit the widest frame once and reveal it through the moving title slot.
    pub fn widest_width(&self, id: u64) -> Option<f32> {
        let sheet = self.motion.as_ref()?.sheets.iter().find(|s| s.id == id)?;
        Some(sheet.from[2].max(sheet.to[2]))
    }

    #[cfg(any(target_os = "macos", test))]
    pub fn animating(&self) -> bool {
        self.motion.is_some()
    }
}

impl Desktop {
    pub(super) fn background_depth(&self) -> f32 {
        if self.expansion.raised().is_some() {
            self.expansion.blur
        } else {
            self.typing_pane.depth()
        }
    }

    pub(super) fn covered_tile(&self, key: &str) -> bool {
        self.expansion
            .raised()
            .is_some_and(|id| pane_id::parse(key) != Some(id))
            && self
                .tab
                .and_then(|tab| self.state.layout.tabs.get(&tab))
                .is_some_and(|l| l.enabled && l.window(key).is_some_and(|w| w.in_main()))
    }

    pub(super) fn advance_expansion(&mut self, window: &mut Window) {
        let reflowed = self.reflows.take(|id| self.mirrors.get(&id).map(|m| [m.columns, m.rows]));
        let layout = self.tab.and_then(|t| self.state.layout.tabs.get(&t));
        let target = layout
            .and_then(|l| l.expanded_tile())
            .and_then(pane_id::parse);
        let finish = if target.is_some() { 1. } else { 0. };
        if self.expansion.tab != self.tab || self.geometry.is_some() {
            self.expansion = Expansion {
                tab: self.tab,
                target,
                motion: None,
                blur: finish,
            };
            return;
        }
        let now = crate::session_transition::frame_instant();
        if target != self.expansion.target {
            let main = |id: u64| -> Option<([f32; 4], [f32; 4])> {
                let key = pane_id::address(id);
                if !layout?.enabled || !layout?.window(&key)?.in_main() {
                    return None;
                }
                // A covered tile has no sample; it starts from its covered frame.
                Some((self.pane_scene.shown(id)?, *self.pane_rects.get(&key)?))
            };
            let state = &self.expansion;
            let moving = state.motion.as_ref().map_or(&[][..], |m| &m.sheets[..]);
            let sheets = plan(moving, state.raised(), target, state.blur, finish, main);
            let initial_blur = state.blur;
            let held = BTreeMap::new();
            self.expansion.motion = (!sheets.is_empty()).then_some(Motion { start: now, clock: Default::default(), initial_blur, sheets, held });
            self.expansion.target = target;
        }
        let state = &mut self.expansion;
        let Some(m) = &mut state.motion else {
            state.blur = finish;
            return;
        };
        let elapsed = now.saturating_duration_since(m.start).as_secs_f32();
        let mut waiting = false;
        update_held(&mut m.held, &m.sheets, reflowed, elapsed, |id, (frame, _), elapsed| {
            use graffitty_workspace_core::slide_content::{content, Content, Grid};
            let Some(mirror) = self.mirrors.get(&id) else { return false };
            let before = Grid { columns: frame.columns, rows: frame.rows };
            let now = Grid { columns: mirror.columns, rows: mirror.rows };
            // Like a dock slide, clip the wider grid until the narrowing sheet lands.
            if content(before, now) == Content::Held {
                return true;
            }
            // A program may move its cursor before it draws any cells.
            let lost_rows = self.frames.get(&id).is_some_and(|live| {
                let bottom = |f: &Frame| f.lines.iter().rposition(|line| !line.is_empty());
                bottom(live) < bottom(frame)
            });
            let keep = graffitty_workspace_core::motion::hold_expansion_reflow(elapsed, lost_rows);
            waiting |= keep && lost_rows;
            keep
        });
        let t = m.clock.progress(elapsed, waiting);
        let rects = &mut self.pane_rects;
        m.sheets.retain_mut(|sheet| match rects.get_mut(&pane_id::address(sheet.id)) {
            Some(rect) => {
                step_sheet(sheet, rect, t);
                true
            }
            None => false,
        });
        let (active, blur) = step_blur(m, finish, t);
        state.blur = blur;
        if active {
            window.request_animation_frame();
            return;
        }
        state.motion = None;
    }
}

/// The sheets a change of Expand moves, bottom to top: any still moving, the
/// sheet leaving the front, then the new raised sheet. `main` gives a main
/// tile's displayed and laid-out frames.
fn plan(
    moving: &[Sheet],
    front_before: Option<u64>,
    target: Option<u64>,
    covered_depth: f32,
    finish: f32,
    main: impl Fn(u64) -> Option<([f32; 4], [f32; 4])>,
) -> Vec<Sheet> {
    let front = target.or(front_before);
    let mut ids: Vec<u64> = moving.iter().map(|s| s.id).filter(|&id| Some(id) != front).collect();
    if let Some(before) = front_before.filter(|&id| Some(id) != front && !ids.contains(&id)) {
        ids.push(before);
    }
    ids.extend(front);
    ids.into_iter()
        .filter_map(|id| {
            let (from, to) = main(id)?;
            // The depth shown now: a moving sheet's own, a covered tile's, or a clear sheet.
            let start = moving.iter().find(|s| s.id == id).map_or_else(
                || if front_before.is_some_and(|before| before != id) { covered_depth } else { 0. },
                |s| s.depth,
            );
            let end = if Some(id) == front { 0. } else { finish };
            Some(Sheet { id, from, to, last: to, start, end, depth: start })
        })
        .collect()
}

fn step_sheet(sheet: &mut Sheet, rect: &mut [f32; 4], t: f32) {
    // A new arrangement can arrive mid-transition in either direction.
    if *rect != sheet.last {
        sheet.to = *rect;
    }
    *rect = if t == 1. {
        sheet.to
    } else {
        std::array::from_fn(|i| sheet.from[i] + (sheet.to[i] - sheet.from[i]) * t)
    };
    sheet.last = *rect;
    sheet.depth = if t == 1. { sheet.end } else { expansion_fade(t, sheet.start, sheet.end == 1.) };
}

/// The covered tiles' depth, and whether the edges still move.
fn step_blur(m: &Motion, finish: f32, t: f32) -> (bool, f32) {
    let active = t < 1. && !m.sheets.is_empty();
    (active, if active { expansion_fade(t, m.initial_blur, finish == 1.) } else { finish })
}

/// The screen rectangle bounding `rects`, or None without any.
pub(super) fn bounds(rects: impl IntoIterator<Item = [f32; 4]>) -> Option<[f32; 4]> {
    rects.into_iter().reduce(|a, b| {
        let (x, y) = (a[0].min(b[0]), a[1].min(b[1]));
        [x, y, (a[0] + a[2]).max(b[0] + b[2]) - x, (a[1] + a[3]).max(b[1] + b[3]) - y]
    })
}

// Filter one transparent layer of covered tiles. The graph and expanded
// terminal are separate draws and never enter the filter's source texture.
pub(super) fn background(panes: Vec<AnyElement>, amount: f32, expanded: bool, center: [f32; 2], scale: f32, cover: Option<[f32; 4]>, tint: Rgba) -> AnyElement {
    let glass = graffitty_workspace_core::tiling::frosted_glass(amount, scale, expanded);
    session_transition::covered_tiles(
        session_transition::ArrivalZoom {
            ratio: 1.,
            opacity: glass.opacity,
            center: Some(center),
            blur: glass.radius,
        },
        cover,
        glass_tint(tint, amount),
        div().absolute().size_full().children(panes),
    )
}

/// The shaders recomposite the pane tint in linear light, which is not an
/// identity on the captured panes. Ramp the tint with the fade so covered
/// panes keep their colour on the first frame and change only as it advances.
fn glass_tint(tint: Rgba, amount: f32) -> [f32; 4] {
    let a = tint.a * amount.clamp(0., 1.);
    [tint.r * a, tint.g * a, tint.b * a, a]
}

#[cfg(test)]
mod tests {
    use super::{Expansion, Motion, Sheet, bounds, plan, step_blur, step_sheet};
    use graffitty_workspace_core::tiling::{expansion_fade, frosted_glass};
    use std::time::Instant;

    // Two tiles of an 1008x800 area and the expanded frame.
    const LEFT: [f32; 4] = [0., 0., 500., 800.];
    const RIGHT: [f32; 4] = [508., 0., 500., 800.];
    const FULL: [f32; 4] = [0., 0., 1008., 800.];

    fn motion(sheets: Vec<Sheet>, initial_blur: f32) -> Motion {
        Motion { start: Instant::now(), clock: Default::default(), initial_blur, sheets, held: Default::default() }
    }

    /// Step every sheet at edge progress `t` over its laid-out frame.
    fn step(m: &mut Motion, t: f32) -> Vec<[f32; 4]> {
        m.sheets.iter_mut().map(|sheet| {
            let mut rect = sheet.last;
            step_sheet(sheet, &mut rect, t);
            rect
        }).collect()
    }

    fn depths(m: &Motion) -> Vec<f32> {
        m.sheets.iter().map(|s| s.depth).collect()
    }

    #[test]
    fn a_resize_after_the_first_expand_draw_keeps_the_tile_until_repaint() {
        use std::rc::Rc;
        const TILE: [u16; 2] = [69, 41];
        const WIDE: [u16; 2] = [142, 41];
        let mut reflows = super::Reflows::<Rc<&str>>::default();
        let tile = Rc::new("tile");
        reflows.refresh(1, TILE, 0, || None);
        reflows.refresh(1, TILE, 0, || Some(tile.clone()));
        reflows.refresh(2, TILE, 0, || None);
        assert!(reflows.take(|_| Some(WIDE)).is_empty(), "output without a resize keeps nothing");

        // The rewrapped frame, then the program's repaint, before one render.
        let rewrapped = Rc::new("rewrapped");
        reflows.refresh(1, WIDE, 1, || Some(tile.clone()));
        reflows.refresh(1, WIDE, 1, || Some(rewrapped.clone()));
        reflows.refresh(2, WIDE, 1, || Some(Rc::new("other")));
        let kept = reflows.take(|id| (id == 1).then_some(WIDE));
        assert_eq!(kept.keys().copied().collect::<Vec<_>>(), [1], "a pane this window no longer shows keeps nothing");
        assert!(Rc::ptr_eq(&kept[&1], &tile), "the frame drawn at the tile's grid, not the rewrap");
        assert!(reflows.take(|_| Some(WIDE)).is_empty(), "kept for one render");

        // A resize that did not change the grid the frame showed covers nothing.
        reflows.refresh(1, WIDE, 2, || Some(rewrapped.clone()));
        assert!(reflows.take(|_| Some(WIDE)).is_empty());

        let sheets = super::plan(&[], None, Some(1), 0., 1., |_| Some(([0.; 4], [1.; 4])));
        let mut held = Default::default();
        let keep = graffitty_workspace_core::motion::hold_expansion_reflow;
        super::update_held(&mut held, &sheets, Default::default(), 0., |_, _, t| keep(t, true));
        super::update_held(&mut held, &sheets, kept, 1. / 60., |_, _, t| keep(t, true));
        assert!(Rc::ptr_eq(&held[&1], &tile));
        super::update_held(&mut held, &sheets, Default::default(), 2. / 60., |_, _, t| keep(t, false));
        assert!(held.is_empty());
    }

    #[test]
    fn glass_tint_ramps_from_identity_to_the_pane_fill() {
        let fill = gpui::Rgba { r: 0.1, g: 0.2, b: 0.3, a: 0.8 };
        assert_eq!(super::glass_tint(fill, 0.), [0.; 4]);
        let full = super::glass_tint(fill, 1.);
        let expected = [0.08, 0.16, 0.24, 0.8];
        assert!(full.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-6));
        let half = super::glass_tint(fill, 0.5);
        assert!((half[3] - 0.4).abs() < 1e-6 && (half[0] - 0.04).abs() < 1e-6);
    }

    #[test]
    fn frame_zero_keeps_background_and_rect_unshifted_until_expansion_advances() {
        let sheets = plan(&[], None, Some(2), 0., 1., |_| Some((RIGHT, FULL)));
        let mut m = motion(sheets, 0.);
        assert!(!m.layered(), "a plain Expand keeps its sheet clear");

        let rects = step(&mut m, 0.);
        let (active, blur) = step_blur(&m, 1., 0.);
        assert!(active);
        assert_eq!(rects, [RIGHT]);
        assert_eq!((blur, depths(&m)), (0., vec![0.]));
        let glass = frosted_glass(blur, 1., true);
        assert_eq!((glass.opacity, glass.radius), (1., 0.));

        let t = 0.4;
        let rects = step(&mut m, t);
        let (active, mid_blur) = step_blur(&m, 1., t);
        assert!(active);
        assert!(rects[0][0] < RIGHT[0] && rects[0][2] > RIGHT[2]);
        let covered = (rects[0][2] - RIGHT[2]) / (FULL[2] - RIGHT[2]);
        assert!((mid_blur - covered.powi(3)).abs() < 1e-5);

        let rects = step(&mut m, 1.);
        let (active, done_blur) = step_blur(&m, 1., 1.);
        assert!(!active);
        assert_eq!(rects, [FULL]);
        assert_eq!(done_blur, 1.);
    }

    #[test]
    fn a_moved_expand_frosts_the_old_sheet_and_clears_the_new_one_on_the_shared_edges() {
        // Tile 1 is expanded; Expand on the covered tile 2 moves it there.
        let frames = |id: u64| Some(if id == 1 { (FULL, LEFT) } else { (RIGHT, FULL) });
        let sheets = plan(&[], Some(1), Some(2), 1., 1., frames);
        assert_eq!(sheets.iter().map(|s| (s.id, s.start, s.end)).collect::<Vec<_>>(), [(1, 0., 1.), (2, 1., 0.)]);
        let mut m = motion(sheets, 1.);
        assert_eq!(step(&mut m, 0.), [FULL, RIGHT], "frame 0 keeps both frames");
        assert_eq!(depths(&m), [0., 1.], "frame 0 keeps both tints");

        let state = Expansion { tab: Some(1), target: Some(2), motion: Some(m), blur: 1. };
        assert_eq!((state.raised(), state.sheets()), (Some(2), vec![1, 2]));
        assert_eq!((state.sheet_depth(1), state.sheet_depth(2), state.sheet_depth(3)), (Some(0.), Some(1.), None));
        assert_eq!((state.covering(1), state.covering(2), state.covering(3)), (vec![2], vec![1], vec![1, 2]));
        let mut m = state.motion.unwrap();

        let mut last = depths(&m);
        for step_index in 1..20 {
            let t = step_index as f32 / 20.;
            let rects = step(&mut m, t);
            let now = depths(&m);
            assert!(now[0] > last[0] && now[1] < last[1], "the old sheet only frosts and the new one only clears");
            // Same depth for the same coverage as a plain Expand or restore.
            assert_eq!(now, [expansion_fade(t, 0., true), expansion_fade(t, 1., false)]);
            assert_eq!(step_blur(&m, 1., t), (true, 1.), "other covered tiles stay behind glass");
            assert!(rects[0][2] < FULL[2] && rects[1][2] > RIGHT[2]);
            last = now;
        }
        assert_eq!(step(&mut m, 1.), [LEFT, FULL]);
        assert_eq!((depths(&m), step_blur(&m, 1., 1.)), (vec![1., 0.], (false, 1.)), "the landing matches the resting depths");
    }

    /// The live capture keeps covered tiles out of the pointer stack. A moved
    /// Expand still finds the covered tile's frame there, so its sheet rises
    /// from the frosted tile it was instead of snapping clear and full.
    #[test]
    fn a_moved_expand_starts_the_covered_tile_from_its_captured_frame() {
        use graffitty_scene_core::{glam::{Affine2, Vec2}, pane_frame::PaneSample};
        let mut scene = crate::shared_move::LiveScene::default();
        scene.frame.update([PaneSample { key: 1u64, z: 0, size: Vec2::new(FULL[2], FULL[3]), transform: Affine2::IDENTITY }]);
        scene.covered.insert(2, RIGHT);
        assert!(scene.frame.sample(2).is_none() && scene.frame.stack().pick(Vec2::new(700., 400.)) == Some(&1),
            "a covered tile takes no pointer");
        assert_eq!((scene.shown(1), scene.shown(2), scene.shown(3)), (Some(FULL), Some(RIGHT), None));

        // Expand moves to tile 2: tile 1 is laid back out, tile 2 full.
        let laid = |id: u64| if id == 1 { LEFT } else { FULL };
        let sheets = plan(&[], Some(1), Some(2), 1., 1., |id| Some((scene.shown(id)?, laid(id))));
        assert_eq!(
            sheets.iter().map(|s| (s.id, s.from, s.start, s.end)).collect::<Vec<_>>(),
            [(1, FULL, 0., 1.), (2, RIGHT, 1., 0.)],
        );
        let mut m = motion(sheets, 1.);
        assert!(m.layered());
        assert_eq!(step(&mut m, 0.), [FULL, RIGHT], "frame 0 keeps both frames");
        assert_eq!(depths(&m), [0., 1.], "frame 0 keeps the covered tile frosted");
    }

    /// A moved Expand interrupted halfway, from depths `(old, new)`.
    fn halfway() -> (Vec<Sheet>, [f32; 2], [[f32; 4]; 2]) {
        let frames = |id: u64| Some(if id == 1 { (FULL, LEFT) } else { (RIGHT, FULL) });
        let mut m = motion(plan(&[], Some(1), Some(2), 1., 1., frames), 1.);
        let rects = step(&mut m, 0.5);
        let shown = [m.sheets[0].depth, m.sheets[1].depth];
        assert!(shown[0] > 0. && shown[0] < 1. && shown[1] > 0. && shown[1] < 1.);
        (m.sheets, shown, [rects[0], rects[1]])
    }

    #[test]
    fn an_interrupted_move_continues_every_sheet_from_what_it_shows() {
        // Restore: both sheets return to their tiles and clear.
        let (moving, [old, new], [old_rect, new_rect]) = halfway();
        let frames = |id: u64| Some(if id == 1 { (old_rect, LEFT) } else { (new_rect, RIGHT) });
        let mut m = motion(plan(&moving, Some(2), None, 1., 0., frames), 1.);
        assert_eq!(m.sheets.iter().map(|s| (s.id, s.end)).collect::<Vec<_>>(), [(1, 0.), (2, 0.)]);
        assert_eq!(step(&mut m, 0.), [old_rect, new_rect], "no sheet snaps");
        assert_eq!(depths(&m), [old, new], "no tint jumps");
        assert_eq!(step(&mut m, 1.), [LEFT, RIGHT]);
        assert_eq!((depths(&m), step_blur(&m, 0., 1.)), (vec![0., 0.], (false, 0.)));

        // Expand moves back to the first tile: it clears and the second frosts again.
        let (moving, [old, new], [old_rect, new_rect]) = halfway();
        let frames = |id: u64| Some(if id == 1 { (old_rect, FULL) } else { (new_rect, RIGHT) });
        let mut m = motion(plan(&moving, Some(2), Some(1), 1., 1., frames), 1.);
        assert_eq!(m.sheets.iter().map(|s| (s.id, s.end)).collect::<Vec<_>>(), [(2, 1.), (1, 0.)], "the first tile rises above the second");
        assert_eq!(step(&mut m, 0.), [new_rect, old_rect]);
        assert_eq!(depths(&m), [new, old]);
        assert_eq!(step(&mut m, 1.), [RIGHT, FULL]);
        assert_eq!(depths(&m), [1., 0.]);

        // A third tile takes Expand: both moving sheets keep moving under it.
        let (moving, [old, new], [old_rect, new_rect]) = halfway();
        let third = [0., 400., 500., 400.];
        let frames = |id: u64| Some(match id { 1 => (old_rect, LEFT), 2 => (new_rect, RIGHT), _ => (third, FULL) });
        let mut m = motion(plan(&moving, Some(2), Some(3), 1., 1., frames), 1.);
        assert_eq!(m.sheets.iter().map(|s| (s.id, s.start, s.end)).collect::<Vec<_>>(), [(1, old, 1.), (2, new, 1.), (3, 1., 0.)]);
        assert_eq!(step(&mut m, 0.), [old_rect, new_rect, third]);
        assert_eq!(depths(&m), [old, new, 1.]);
        assert_eq!(step(&mut m, 1.), [LEFT, RIGHT, FULL]);
        assert_eq!(depths(&m), [1., 1., 0.]);
    }

    #[test]
    fn a_plain_expand_draws_its_sheet_like_any_raised_pane() {
        let state = Expansion {
            tab: Some(1),
            target: Some(2),
            motion: Some(motion(plan(&[], None, Some(2), 0., 1., |_| Some((RIGHT, FULL))), 0.)),
            blur: 0.,
        };
        assert_eq!((state.sheets(), state.sheet_depth(2), state.covering(1)), (vec![2], None, vec![2]));
        assert_eq!(state.destination(2, RIGHT), FULL);
        assert_eq!(state.destination(1, LEFT), LEFT);
    }

    #[test]
    fn a_moving_sheet_titles_its_widest_frame_and_rest_frees_it() {
        let frames = |id: u64| Some(if id == 1 { (FULL, LEFT) } else { (RIGHT, FULL) });
        let state = Expansion {
            tab: Some(1),
            target: Some(2),
            motion: Some(motion(plan(&[], Some(1), Some(2), 1., 1., frames), 1.)),
            blur: 1.,
        };
        // The raised sheet grows from its tile; the leaving one shrinks to it.
        assert_eq!((state.widest_width(2), state.widest_width(1)), (Some(FULL[2]), Some(FULL[2])));
        assert_eq!(state.widest_width(3), None);
        let rest = Expansion { tab: Some(1), target: Some(2), motion: None, blur: 1. };
        assert_eq!(rest.widest_width(2), None, "a landed sheet fits its title as usual");
    }

    #[test]
    fn the_title_reveal_spans_every_width_a_moving_sheet_shows() {
        // A window resize mid-motion retargets the sheet, wider on Expand and
        // narrower on Restore. The title's wide fit must still cover the frame.
        let cases = [(RIGHT, FULL, [0., 0., 1200., 800.]), (FULL, RIGHT, [508., 0., 400., 800.])];
        for (from, to, resized) in cases {
            let sheets = plan(&[], None, Some(2), 0., 1., |_| Some((from, to)));
            let mut state = Expansion { tab: Some(1), target: Some(2), motion: Some(motion(sheets, 0.)), blur: 0. };
            for n in 0..=20 {
                let sheet = &mut state.motion.as_mut().unwrap().sheets[0];
                let mut rect = if n == 10 { resized } else { sheet.last };
                step_sheet(sheet, &mut rect, n as f32 / 20.);
                let widest = state.widest_width(2).unwrap();
                assert!(rect[2] <= widest, "frame {n} is {} wide past its {widest} title fit", rect[2]);
            }
        }
    }

    #[test]
    fn bounds_merges_the_sheet_frames() {
        assert_eq!(bounds([LEFT, RIGHT]), Some(FULL));
        assert_eq!(bounds([[10., 20., 5., 5.]]), Some([10., 20., 5., 5.]));
        assert_eq!(bounds(Vec::<[f32; 4]>::new()), None);
    }

    /// Mirrors `expanded_depth_smoke.gd`: restoring (or focus-driven collapse)
    /// eases the expanded sheet back to its tile, clears frosted glass at rest,
    /// and restores pointer hit-testing on the former background pane.
    #[test]
    fn restore_and_focus_collapse_clear_blur_and_return_sheet_to_its_tile() {
        use graffitty_scene_core::{glam::{Affine2, Vec2}, pane_frame::PaneSample};

        let sheets = plan(&[], Some(2), None, 1., 0., |_| Some((FULL, RIGHT)));
        let mut m = motion(sheets, 1.);

        assert_eq!(step(&mut m, 0.), [FULL], "frame 0 keeps the expanded sheet before moving");
        assert_eq!(step_blur(&m, 0., 0.), (true, 1.), "frame 0 keeps full blur until edges move");

        let mid_rect = step(&mut m, 0.5)[0];
        let (mid_active, mid_blur) = step_blur(&m, 0., 0.5);
        assert!(mid_active && mid_blur > 0. && mid_blur < 1.);
        assert!(mid_rect[0] > FULL[0] && mid_rect[0] < RIGHT[0]);
        assert!(mid_rect[2] < FULL[2] && mid_rect[2] > RIGHT[2]);

        assert_eq!(step(&mut m, 1.), [RIGHT]);
        let (done_active, done_blur) = step_blur(&m, 0., 1.);
        assert!(!done_active && done_blur == 0.);
        let glass = frosted_glass(done_blur, 1., true);
        assert_eq!((glass.opacity, glass.radius), (1., 0.));

        let mut scene = crate::shared_move::LiveScene::default();
        scene.frame.update([
            PaneSample { key: 1u64, z: 0, size: Vec2::new(LEFT[2], LEFT[3]), transform: Affine2::from_translation(Vec2::new(LEFT[0], LEFT[1])) },
            PaneSample { key: 2u64, z: 1, size: Vec2::new(RIGHT[2], RIGHT[3]), transform: Affine2::from_translation(Vec2::new(RIGHT[0], RIGHT[1])) },
        ]);
        assert_eq!(scene.frame.stack().pick(Vec2::new(250., 400.)), Some(&1));
        assert_eq!(scene.frame.stack().pick(Vec2::new(750., 400.)), Some(&2));
    }
}
