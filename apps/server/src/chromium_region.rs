//! Draw only the part of a page its viewer sees, sharper.
//!
//! A pane zoomed past its window shows a small part of its page. Spending the
//! same pixels on that part alone keeps its text sharp. Device emulation moves
//! what Chromium draws; the page keeps its layout, scroll position and input.
use graffitty_protocol::ChromiumRegion;
use serde_json::Value;
use std::collections::HashMap;

/// Longest side of a drawn part; captures and encoders accept no more.
const MAX_SIDE: f64 = 4096.0;
/// Enough for the largest text magnification a pane reaches.
const MAX_SCALE: f64 = 12.0;
/// The most pixels worth drawing and encoding for one part.
pub const PIXELS: f64 = 3_840_000.0;
/// Drawing the whole page is simpler; a part must be this much sharper.
const WORTHWHILE: f64 = 1.15;
/// Consecutive frame sizes and shapes differ by this many pixels, which tells
/// their frames apart, even if Chromium fits one into the size of the next.
const STEP: u32 = 4;

/// Whether a frame of one size could pass for one of the other.
fn alike(a: (u32, u32), b: (u32, u32)) -> bool {
    let near = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < f64::from(STEP) && (a.1 - b.1).abs() < f64::from(STEP);
    let [a, b] = [a, b].map(|size| (f64::from(size.0), f64::from(size.1)));
    let fit = (b.0 / a.0).min(b.1 / a.1);
    near(a, b) || near((a.0 * fit, a.1 * fit), b)
}

/// The part a client shows, as fractions of the page (left, top, width,
/// height), and how many lines of pixels it covers on the client's screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wanted {
    pub part: [f64; 4],
    pub height: u32,
}

/// Reads `{"pane": [left, top, width, height, lines]}`. Absent means none.
pub fn parse(value: &Value, mut visible: impl FnMut(u64) -> bool) -> Result<HashMap<u64, Wanted>, String> {
    if value.is_null() { return Ok(HashMap::new()); }
    let regions = value.as_object().ok_or("Expected chromium regions")?;
    if regions.len() > 32 { return Err("Too many chromium regions".into()); }
    let mut result = HashMap::new();
    for (id, region) in regions {
        let id = id.parse::<u64>().map_err(|_| "Invalid chromium region session")?;
        let numbers: Vec<f64> = region.as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
        let [left, top, width, height, lines] = numbers[..] else { return Err("Invalid chromium region".into()) };
        let within = |start: f64, length: f64| start >= 0.0 && length > 0.0 && start + length <= 1.0 + 1e-6;
        if !within(left, width) || !within(top, height) || !(1.0..=65536.0).contains(&lines) {
            return Err("Invalid chromium region".into());
        }
        if visible(id) { result.insert(id, Wanted { part: [left, top, width, height], height: lines as u32 }); }
    }
    Ok(result)
}

/// Everything that decides which part is drawn, and how.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Request {
    pub wanted: Wanted,
    /// CSS size of the page.
    pub page: (u32, u32),
    /// Pixels per CSS pixel, and the rendered size, when drawing the whole page.
    pub whole: f64,
    pub whole_pixels: (u32, u32),
    /// Captured pixels per rendered pixel.
    pub density: f64,
    /// Captured pixels allowed.
    pub pixels: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Region {
    pub css: ChromiumRegion,
    /// Rendered pixels per CSS pixel.
    pub scale: f64,
    /// Rendered pixels.
    pub pixels: (u32, u32),
}

impl Request {
    /// The part to draw, or `None` when the whole page is about as sharp.
    /// Its shape differs from both the previous frames' and the whole page's.
    pub fn region(&self, previous: Option<(u32, u32)>) -> Option<Region> {
        let page = [f64::from(self.page.0), f64::from(self.page.1)];
        let [left, top, width, height] = self.wanted.part;
        let (width, height) = (width * page[0], height * page[1]);
        let captured = (f64::from(self.wanted.height) / height)
            .min((self.pixels / (width * height)).sqrt())
            .min(MAX_SIDE / width.max(height))
            .min(MAX_SCALE * self.density);
        let scale = captured / self.density;
        if scale < self.whole * WORTHWHILE { return None; }
        let side = |css: f64| (css * scale) as u32 / STEP * STEP;
        let mut pixels = (side(width), side(height));
        while alike(self.whole_pixels, pixels) || previous.is_some_and(|previous| alike(previous, pixels)) {
            pixels.1 = pixels.1.checked_sub(STEP).filter(|height| *height > 0)?;
        }
        if pixels.0 < 64 || pixels.1 < 64 { return None; }
        let (width, height) = (f64::from(pixels.0) / scale, f64::from(pixels.1) / scale);
        // Start at a whole pixel, so still text looks the same in every part.
        let start = |fraction: f64, page: f64, length: f64| {
            ((fraction * page).min(page - length).max(0.0) * scale).floor() / scale
        };
        Some(Region {
            css: ChromiumRegion {
                x: start(left, page[0], width), y: start(top, page[1], height), width, height,
                page_width: self.page.0, page_height: self.page.1,
            },
            scale, pixels,
        })
    }
}

/// A step between two scales of the whole page. Chromium stretches the last
/// frame over a new size of the same shape: a page already drawn at 1.8 would
/// appear at 1.8 x 1.8. A slightly lower view leaves bars around such frames,
/// which capturers recognise. `None` when `previous` already has another shape.
pub fn between_scales(page: (u32, u32), scale: f64, whole: (u32, u32), previous: (u32, u32)) -> Option<Region> {
    if whole == previous || !alike(previous, whole) { return None; }
    let mut pixels = whole;
    while alike(previous, pixels) || alike(whole, pixels) {
        pixels.1 = pixels.1.checked_sub(STEP).filter(|height| *height >= 64)?;
    }
    let (width, height) = (f64::from(page.0), f64::from(page.1) * f64::from(pixels.1) / f64::from(whole.1));
    Some(Region {
        css: ChromiumRegion { x: 0.0, y: 0.0, width, height, page_width: page.0, page_height: page.1 },
        scale, pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn request(part: [f64; 4], height: u32) -> Request {
        Request { wanted: Wanted { part, height }, page: (1200, 900), whole: 1.6, whole_pixels: (1920, 1440), density: 1.0, pixels: PIXELS }
    }

    #[test]
    fn a_magnified_part_is_drawn_sharper_inside_the_page() {
        let region = request([0.5, 0.5, 0.2, 0.25], 1350).region(None).unwrap();
        assert_eq!((region.scale, region.pixels), (6.0, (1440, 1348)));
        assert_eq!(region.css, ChromiumRegion { x: 600.0, y: 450.0, width: 240.0, height: 1348.0 / 6.0, page_width: 1200, page_height: 900 });
        let edge = request([0.75, 0.75, 0.25, 0.25], 1111).region(None).unwrap();
        assert!(edge.css.x + edge.css.width <= 1200.0 + 1e-6 && edge.css.y + edge.css.height <= 900.0 + 1e-6);
        assert!((edge.css.x * edge.scale).fract().min(1.0 - (edge.css.x * edge.scale).fract()) < 1e-6, "Parts start on a pixel");
    }

    #[test]
    fn a_part_no_sharper_than_the_page_draws_the_page() {
        assert!(request([0.1, 0.1, 0.5, 0.5], 800).region(None).is_none());
        assert!(request([0.0, 0.0, 1.0, 1.0], 1440).region(None).is_none());
        assert!(request([0.0, 0.0, 0.001, 0.001], 4000).region(None).is_none(), "Too few pixels to capture");
    }

    #[test]
    fn budgets_and_display_scale_limit_the_drawn_pixels() {
        let software = Request { pixels: 1920.0 * 1200.0, ..request([0.0, 0.0, 0.5, 0.5], 1440) }.region(None).unwrap();
        assert!(software.pixels.0 * software.pixels.1 <= 1920 * 1200);
        let scaled = Request { density: 1.5, whole: 1.2, ..request([0.0, 0.0, 0.2, 0.25], 1350) }.region(None).unwrap();
        assert_eq!(scaled.pixels, (960, 900), "A 150% display captures 1440x1350");
    }

    #[test]
    fn frames_of_consecutive_parts_have_different_shapes() {
        let request = request([0.5, 0.5, 0.2, 0.25], 1200);
        let first = request.region(None).unwrap().pixels;
        let second = request.region(Some(first)).unwrap().pixels;
        assert!(!alike(first, second));
        assert_eq!(request.region(Some(second)).unwrap().pixels, first);
        let whole = Request { whole_pixels: (first.0 * 2, first.1 * 2), ..request }.region(None).unwrap();
        assert!(!alike((first.0 * 2, first.1 * 2), whole.pixels), "Fitting the old frame into the new size leaves bars");
    }

    #[test]
    fn a_new_scale_passes_through_another_shape() {
        let step = between_scales((1200, 800), 1.8, (2160, 1440), (1200, 800)).unwrap();
        assert_eq!((step.scale, step.pixels.0), (1.8, 2160));
        assert!(!alike((1200, 800), step.pixels) && !alike(step.pixels, (2160, 1440)));
        assert!(step.pixels.1 >= 1424, "Nearly the whole page: {:?}", step.pixels);
        assert!(between_scales((1200, 800), 1.8, (2160, 1440), step.pixels).is_none(), "One step is enough");
        assert!(between_scales((1200, 800), 1.8, (2160, 1440), (1800, 1196)).is_none(), "Parts have their own shape");
        let mut previous = (1200, 800);
        for scale in [1.1, 1.2, 1.3, 1.8, 0.36, 1.0] {
            let whole = ((1200.0 * scale) as u32, (800.0 * scale) as u32);
            if let Some(step) = between_scales((1200, 800), scale, whole, previous) { previous = step.pixels; }
            assert!(!alike(previous, whole), "{scale}");
        }
    }

    #[test]
    fn requests_are_checked_and_limited_to_visible_panes() {
        let parsed = parse(&json!({"1": [0.0, 0.25, 0.5, 0.5, 900.0], "2": [0, 0, 1, 1, 10]}), |id| id == 1).unwrap();
        assert_eq!(parsed, HashMap::from([(1, Wanted { part: [0.0, 0.25, 0.5, 0.5], height: 900 })]));
        assert!(parse(&Value::Null, |_| true).unwrap().is_empty());
        for bad in [json!([]), json!({"x": [0, 0, 1, 1, 9]}), json!({"1": [0, 0, 1, 1]}), json!({"1": [0.6, 0, 0.5, 1, 9]}),
                    json!({"1": [0, 0, 0, 1, 9]}), json!({"1": [-0.1, 0, 0.5, 1, 9]}), json!({"1": [0, 0, 1, 1, 0]}), json!({"1": 4})] {
            assert!(parse(&bad, |_| true).is_err(), "{bad}");
        }
    }
}
