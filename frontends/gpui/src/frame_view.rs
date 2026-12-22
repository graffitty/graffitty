//! What a terminal frame was drawn with besides its cells: its image
//! placements, the cursor text composes at, and its sub-row scroll. Taken
//! with the frame (`Desktop::refresh`), so content kept from an earlier
//! frame (a Cmd+B slide's held panes, `dock_slide::HeldPanes`) draws with
//! its own state, never the live terminal's resized grid.
//!
//! Costs nothing GPU-side in ordinary traffic: a view only points at its
//! frame's image layers, which the live terminal owns. A frame something
//! else still keeps when its pane draws a new one has its layers pinned,
//! and they go with it (`prune`, before unused textures are released).
use std::collections::HashMap;
use std::rc::{Rc, Weak};

/// A frame's own view state, as drawn.
pub(crate) struct FrameView<G> {
    /// The image layers placed for this frame's grid and scroll.
    pub graphics: Option<Rc<G>>,
    /// The terminal's logical cursor as the frame was taken (`Mirror::logical_cursor`).
    pub cursor: Option<[u16; 2]>,
    /// The scroll's fraction of a row the frame was taken at (`mirror.scroll - mirror.scroll.ceil()`).
    pub scroll_fraction: f32,
}

impl<G> Default for FrameView<G> {
    fn default() -> Self {
        Self { graphics: None, cursor: None, scroll_fraction: 0. }
    }
}

/// A frame's images: the live terminal's (only pointed at), or pinned once
/// the pane drew a newer frame while this one was still kept.
enum Images<G> {
    None,
    Live(Weak<G>),
    Pinned(Rc<G>),
}

struct Entry<T, G> {
    frame: Weak<T>,
    images: Images<G>,
    cursor: Option<[u16; 2]>,
    scroll_fraction: f32,
}

impl<T, G> Entry<T, G> {
    fn alive(&self) -> bool {
        self.frame.strong_count() > 0
    }

    fn pinned(&self) -> bool {
        matches!(self.images, Images::Pinned(_))
    }
}

/// Each pane's views of the frames still alive, by frame identity: a newer
/// frame never changes an older one's view.
pub(crate) struct Kept<T, G> {
    panes: HashMap<u64, Vec<Entry<T, G>>>,
    /// Entries holding their images: `prune` has work only then.
    pinned: usize,
}

impl<T, G> Default for Kept<T, G> {
    fn default() -> Self {
        Self { panes: HashMap::new(), pinned: 0 }
    }
}

impl<T, G> Kept<T, G> {
    /// `pane` is about to place images for a new frame: views of its older
    /// frames that something still keeps hold their images from now, and
    /// views of frames gone are forgotten. Call before the new layers
    /// replace the live ones.
    pub fn keep_older(&mut self, pane: u64) {
        let Some(entries) = self.panes.get_mut(&pane) else { return };
        let before = entries.iter().filter(|e| e.pinned()).count();
        entries.retain(Entry::alive);
        for entry in entries.iter_mut() {
            if let Images::Live(weak) = &entry.images {
                entry.images = weak.upgrade().map_or(Images::None, Images::Pinned);
            }
        }
        let after = entries.iter().filter(|e| e.pinned()).count();
        self.pinned = self.pinned + after - before;
    }

    /// `frame`, `pane`'s newest, and its view. Its images stay the live
    /// terminal's until `keep_older`.
    pub fn record(&mut self, pane: u64, frame: &Rc<T>, view: FrameView<G>) {
        let images = view.graphics.as_ref().map_or(Images::None, |g| Images::Live(Rc::downgrade(g)));
        self.panes.entry(pane).or_default().push(Entry {
            frame: Rc::downgrade(frame),
            images,
            cursor: view.cursor,
            scroll_fraction: view.scroll_fraction,
        });
    }

    /// The view recorded for this very `frame` of `pane`, if any.
    pub fn of(&self, pane: u64, frame: &Rc<T>) -> Option<FrameView<G>> {
        let entry = self.panes.get(&pane)?.iter().find(|e| e.alive() && std::ptr::eq(e.frame.as_ptr(), Rc::as_ptr(frame)))?;
        let graphics = match &entry.images {
            Images::None => None,
            Images::Live(weak) => weak.upgrade(),
            Images::Pinned(rc) => Some(rc.clone()),
        };
        Some(FrameView { graphics, cursor: entry.cursor, scroll_fraction: entry.scroll_fraction })
    }

    /// Lets pinned images go with their frames. Free unless something pins.
    pub fn prune(&mut self) {
        if self.pinned == 0 {
            return;
        }
        let mut pinned = 0;
        self.panes.retain(|_, entries| {
            entries.retain(Entry::alive);
            pinned += entries.iter().filter(|e| e.pinned()).count();
            !entries.is_empty()
        });
        self.pinned = pinned;
    }

    /// Forgets the panes this window no longer shows.
    pub fn retain(&mut self, keep: impl Fn(u64) -> bool) {
        self.panes.retain(|&pane, _| keep(pane));
        self.pinned = self.panes.values().flatten().filter(|e| e.pinned()).count();
    }

    #[cfg(test)]
    fn entries(&self) -> usize {
        self.panes.values().map(Vec::len).sum()
    }
}

pub(crate) type FrameViews = Kept<graffitty_protocol::Frame, Vec<crate::graphics::Layer>>;

/// Where text composes in `frame`: at the terminal's `logical` cursor (kept
/// while a TUI hides it), else the frame's drawn cursor.
pub(crate) fn caret(frame: &graffitty_protocol::Frame, logical: Option<[u16; 2]>) -> Option<[u16; 2]> {
    logical.or_else(|| match frame.cursor.as_slice() {
        [x, y] => Some([*x, *y]),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::{FrameView, Kept, caret};
    use std::rc::Rc;

    type Views = Kept<String, String>;

    fn view(images: Option<&Rc<String>>, row: u16) -> FrameView<String> {
        FrameView { graphics: images.cloned(), cursor: Some([0, row]), scroll_fraction: -0.25 }
    }

    /// `Desktop::refresh` for `pane`: the new frame replaces the live one,
    /// then its images replace the live layers.
    fn refresh(views: &mut Views, live: &mut Option<Rc<String>>, layers: &mut Option<Rc<String>>, frame: &str, row: u16) -> Rc<String> {
        let frame = Rc::new(frame.to_owned());
        *live = Some(frame.clone());
        views.keep_older(1);
        *layers = Some(Rc::new(format!("images of {frame}")));
        views.record(1, &frame, view(layers.as_ref(), row));
        frame
    }

    #[test]
    fn ordinary_output_keeps_one_view_and_pins_nothing() {
        let (mut views, mut live, mut layers) = (Views::default(), None, None);
        for i in 0..1000 {
            refresh(&mut views, &mut live, &mut layers, &format!("frame {i}"), 1);
        }
        assert_eq!(views.entries(), 1, "replaced frames take their views along");
        assert_eq!(views.pinned, 0, "nothing keeps an old frame: no images held");
    }

    #[test]
    fn a_kept_frame_draws_its_own_images_cursor_and_scroll() {
        let (mut views, mut live, mut layers) = (Views::default(), None, None);
        let held = refresh(&mut views, &mut live, &mut layers, "before the slide", 3);
        let old_images = Rc::downgrade(layers.as_ref().unwrap());
        let now = refresh(&mut views, &mut live, &mut layers, "after the resize", 9);
        assert!(old_images.upgrade().is_some(), "the kept frame's images outlive the live layers");
        let kept = views.of(1, &held).unwrap();
        assert_eq!(kept.graphics.as_deref().map(String::as_str), Some("images of before the slide"));
        assert_eq!(kept.cursor, Some([0, 3]));
        assert_eq!(kept.scroll_fraction, -0.25);
        assert_eq!(views.of(1, &now).unwrap().cursor, Some([0, 9]));
        assert!(views.of(1, &Rc::new("before the slide".to_owned())).is_none(), "by identity, not by value");
        assert!(views.of(2, &held).is_none(), "per pane");
    }

    #[test]
    fn a_released_frame_lets_its_images_go_on_prune() {
        let (mut views, mut live, mut layers) = (Views::default(), None, None);
        let held = refresh(&mut views, &mut live, &mut layers, "held", 3);
        let old_images = Rc::downgrade(layers.as_ref().unwrap());
        refresh(&mut views, &mut live, &mut layers, "live", 4);
        assert_eq!(views.pinned, 1);
        drop(held);
        assert!(old_images.upgrade().is_some(), "pinned until the next prune");
        views.prune();
        assert!(old_images.upgrade().is_none(), "the GPU images go with the frame");
        assert_eq!((views.pinned, views.entries()), (0, 1));
    }

    #[test]
    fn frames_without_images_and_unshown_panes_hold_nothing() {
        let mut views = Views::default();
        let frame = Rc::new("plain".to_owned());
        views.record(1, &frame, FrameView::default());
        views.keep_older(1);
        assert_eq!(views.pinned, 0);
        assert!(views.of(1, &frame).unwrap().graphics.is_none());
        let images = Rc::new("images".to_owned());
        let other = Rc::new("other".to_owned());
        views.record(2, &other, view(Some(&images), 0));
        views.keep_older(2);
        assert_eq!(views.pinned, 1);
        views.retain(|pane| pane == 1);
        assert_eq!((views.pinned, views.entries()), (0, 1), "an unsubscribed pane keeps no images");
        assert_eq!(Rc::strong_count(&images), 1);
    }

    #[test]
    fn the_caret_comes_from_the_cursor_given() {
        let frame: graffitty_protocol::Frame = serde_json::from_value(serde_json::json!({
            "columns": 124, "rows": 31, "foreground": "#ffffff", "background": "#000000", "title": "",
            "exited": false, "font_size": 18, "cursor": [10, 4], "cursor_color": null,
            "input_modes": [], "kitty_keys": 0, "lines": [],
        }))
        .unwrap();
        assert_eq!(caret(&frame, Some([3, 2])), Some([3, 2]), "the logical cursor taken with the frame");
        assert_eq!(caret(&frame, None), Some([10, 4]), "else the frame's own cursor, never another grid's");
    }
}
