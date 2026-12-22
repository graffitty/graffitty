//! Rasterize pane titles, strip text, and metric icons on the workspace grid before the two viewport filters.
use super::*;

#[derive(Clone, Copy)]
pub(crate) struct Workspace {
    pub(crate) navigating: bool,
    screen_origin: [f32; 2],
    region: [f32; 2],
    raster: [f32; 2],
    oversampling: f32,
    zoom: f32,
    /// The workspace viewport's top edge in window points, below the tab bar.
    top: f32,
}

impl Workspace {
    pub fn new(win: &Window, zoom: f32, screen_origin: [f32; 2], top: f32) -> Self {
        let view = win.viewport_size();
        let extent = [f32::from(view.width).max(1.), f32::from(view.height).max(1.)];
        let zoom = if zoom.is_finite() && zoom > 0. { zoom } else { 1. };
        // WorkspaceView grows the visible sheet by 48 units and allocates 32-unit tiles.
        let region = screen_origin.map(|v| ((-v / zoom - 48.) / 32.).floor() * 32.);
        let span: [f32; 2] = std::array::from_fn(|i| {
            (((extent[i] - screen_origin[i]) / zoom + 48.) / 32.).ceil() * 32. - region[i]
        });
        let density = ((win.scale_factor().max(1.) * zoom * 2.).ceil() / 2.)
            .min(8192. / span[0].max(span[1]))
            .min((20_000_000. / (span[0] * span[1])).sqrt());
        let size = span.map(|v| (v * density).floor().max(1.));
        let raster = std::array::from_fn(|i| size[i] / span[i]);
        let oversampling = (size[0] / extent[0]).max(size[1] / extent[1]);
        Self {
            navigating: false,
            screen_origin,
            region,
            raster,
            oversampling,
            zoom,
            top,
        }
    }

    pub fn top(&self) -> f32 {
        self.top
    }

    pub fn oversampling(&self) -> f32 {
        self.oversampling
    }

    pub fn raster_origin(&self) -> [f32; 2] {
        std::array::from_fn(|i| self.screen_origin[i] + self.region[i] * self.zoom)
    }

    pub fn raster_per_window_point(&self) -> [f32; 2] {
        self.raster.map(|r| r / self.zoom)
    }

    fn font_density(&self) -> f32 {
        (self.oversampling * 64.).floor() / 64.
    }

    pub fn label(
        &self,
        win: &Window,
        card: [f32; 2],
        draw: &Draw,
        target: Rect,
        trace: bool,
    ) -> Option<AnyElement> {
        let Draw::Text {
            rect,
            text,
            color,
            font: spec,
            align: graffitty_mods::TextAlign::Left,
            nowrap: true,
            truncate: false,
            frames: None,
            ..
        } = draw
        else {
            return None;
        };
        if *rect != target || text.contains('\n') {
            return None;
        }
        self.text(
            win,
            card,
            *rect,
            text.clone().into(),
            spec.size,
            spec.weight,
            *color,
            1.,
            false,
            trace.then_some("strip-ink"),
        )
    }

    pub fn title(
        &self,
        win: &Window,
        origin: [f32; 2],
        text: SharedString,
        width: f32,
        scale: f32,
        trace: bool,
    ) -> Option<AnyElement> {
        self.text(
            win,
            origin,
            Rect::new(0., 0., width, 28. * scale),
            text,
            20.,
            600,
            Color::rgba(1., 1., 1., 1.),
            scale,
            true,
            trace.then_some("title-ink"),
        )
    }

    fn text(
        &self,
        win: &Window,
        card: [f32; 2],
        mut rect: Rect,
        text: SharedString,
        font_size: f32,
        weight: u16,
        color: Color,
        magnification: f32,
        fit_ink: bool,
        trace: Option<&str>,
    ) -> Option<AnyElement> {
        if !font_size.is_finite() || font_size <= 0. || !magnification.is_finite() || magnification <= 0. {
            return None;
        }
        if cfg!(target_os = "macos") && let Some(sprite) = super::moving_labels::text(
            win, card, rect, text.clone(), font_size, weight, color, magnification, fit_ink,
        ) {
            return Some(sprite);
        }
        let native = (font_size * self.font_density()).round() / font_size;
        if !native.is_finite() || native <= 0. { return None; }
        let system = win.text_system();
        let mut face = font(STRIP_FONT);
        face.weight = FontWeight(weight as f32);
        let run = TextRun {
            len: text.len(),
            font: face,
            color: ink(color).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = system.shape_line(text, px(font_size), &[run], None);
        let width = f32::from(line.width) * magnification;
        if fit_ink {
            if width > rect.w {
                return None;
            }
            rect.w = width.ceil() + 1.;
        }
        let baseline = f32::from(line.ascent).ceil();
        let mut glyphs = Vec::new();
        let mut pen = 0.;
        let mut previous = 0.;
        for run in &line.runs {
            for glyph in &run.glyphs {
                let pos = f32::from(glyph.position.x);
                pen += ((pos - previous) * 64.).round() / 64.;
                previous = pos;
                let (bounds, mask) = system.grid_glyph_mask(
                    run.font_id,
                    glyph.id,
                    px(font_size),
                    self.font_density(),
                )?;
                #[cfg(debug_assertions)]
                if trace == Some("title-ink")
                    && glyph.index == 0
                    && std::env::var_os("GRAFFITTY_TEST_STRIP_LABEL").is_some()
                    && let Some(dir) = std::env::var_os("GRAFFITTY_TEST_EVIDENCE")
                {
                    let dir = std::path::PathBuf::from(dir);
                    std::fs::write(dir.join("title-first-glyph.alpha8"), &mask).ok()?;
                    let metrics = [
                        bounds.origin.x.0,
                        bounds.origin.y.0,
                        bounds.size.width.0,
                        bounds.size.height.0,
                    ];
                    std::fs::write(
                        dir.join("title-first-glyph.json"),
                        serde_json::to_vec(&metrics).ok()?,
                    )
                    .ok()?;
                }
                if !mask.is_empty() {
                    glyphs.push((
                        [
                            rect.x + (pen + bounds.origin.x.0 as f32 / native) * magnification,
                            rect.y
                                + (baseline
                                    + f32::from(glyph.position.y)
                                    + bounds.origin.y.0 as f32 / native)
                                    * magnification,
                        ],
                        bounds.size.width.0 as usize,
                        mask,
                    ));
                }
            }
        }
        self.paint_masks(
            card,
            rect,
            color,
            native / magnification,
            glyphs,
            None,
            trace,
        )
    }

    pub fn metric_icon(
        &self,
        cx: &App,
        card: [f32; 2],
        draw: &Draw,
        trace: bool,
    ) -> Option<AnyElement> {
        let Draw::Svg {
            rect,
            path,
            color,
            spin_ms: None,
            grayscale: false,
        } = draw
        else {
            return None;
        };
        let bytes: &[u8] = match path.as_str() {
            "cpu.svg" => include_bytes!("../../../godot/project/assets/icons/cpu.svg"),
            "ram.svg" => include_bytes!("../../../godot/project/assets/icons/ram.svg"),
            _ => return None,
        };
        if !rect.w.is_finite() || rect.w <= 0. || rect.w != rect.h {
            return None;
        }
        let density = (self.raster[0].max(self.raster[1]) / self.zoom)
            .max(2.)
            .log2()
            .ceil()
            .exp2()
            .min(16.);
        // The largest built-in metric texture is 256 px; scale it for larger slots.
        let side = (rect.w * density).round().clamp(1., 256.) as i32;
        // The built-in 16-point slots use the same four raster densities as Godot.
        // Retain straight RGBA, including zero RGB in transparent edge texels.
        type Texture = std::rc::Rc<image::RgbaImage>;
        thread_local! {
            static ICONS: std::cell::RefCell<std::collections::HashMap<(usize, i32), Texture>> = Default::default();
        }
        let texture = ICONS.with_borrow_mut(|cache| {
            let key = (bytes.as_ptr() as usize, side);
            if let Some(texture) = cache.get(&key) {
                return Some(texture.clone());
            }
            let texture = if matches!(side, 32 | 64 | 128 | 256) {
                static ATLAS: std::sync::LazyLock<image::RgbaImage> =
                    std::sync::LazyLock::new(|| {
                        image::load_from_memory(include_bytes!("../../assets/metric_icons.png"))
                            .expect("embedded metric icon atlas")
                            .into_rgba8()
                    });
                let side = side as u32;
                let x = if path == "ram.svg" { side } else { 0 };
                image::imageops::crop_imm(&*ATLAS, x, side - 32, side, side).to_image()
            } else {
                let pixmap = cx
                    .svg_renderer()
                    .render_pixmap(bytes, gpui::SvgSize::ExactSize(size(side.into(), side.into())))
                    .ok()?;
                image::RgbaImage::from_fn(pixmap.width(), pixmap.height(), |x, y| {
                    let p = pixmap.pixels()[(y * pixmap.width() + x) as usize].demultiply();
                    image::Rgba([p.red(), p.green(), p.blue(), p.alpha()])
                })
            };
            #[cfg(debug_assertions)]
            let texture = if side == 64 && std::env::var_os("GRAFFITTY_TEST_ICON_REPLAY").is_some()
            {
                let dir = std::path::PathBuf::from(std::env::var_os("GRAFFITTY_TEST_EVIDENCE")?);
                let stem = path.strip_suffix(".svg")?;
                let saved = image::open(dir.join(format!("{stem}-{side}.png")))
                    .ok()?
                    .into_rgba8();
                assert_eq!(saved.dimensions(), texture.dimensions());
                saved
            } else {
                texture
            };
            let texture = Texture::new(texture);
            cache.insert(key, texture.clone());
            Some(texture)
        })?;
        let side = texture.width() as usize;
        let mask: Vec<_> = texture.pixels().map(|p| p[3]).collect();
        self.paint_masks(
            card,
            *rect,
            *color,
            side as f32 / rect.w,
            [([rect.x, rect.y], side, mask)],
            Some(&texture),
            trace.then_some(if path == "cpu.svg" {
                "cpu-ink"
            } else {
                "memory-ink"
            }),
        )
    }

    fn paint_masks<M: AsRef<[u8]>>(
        &self,
        card: [f32; 2],
        rect: Rect,
        color: Color,
        native: f32,
        masks: impl IntoIterator<Item = ([f32; 2], usize, M)>,
        texture: Option<&image::RgbaImage>,
        trace: Option<&str>,
    ) -> Option<AnyElement> {
        let zoom = self.zoom;
        let source = self.raster_per_window_point();
        let sheet: [f32; 2] = std::array::from_fn(|i| (card[i] - self.screen_origin[i]) / zoom);
        let origin: [f32; 2] =
            std::array::from_fn(|i| ((sheet[i] + 0.5).floor() - self.region[i]) * self.raster[i]);
        let anchor = self.raster_origin();
        let lo: [i32; 2] = std::array::from_fn(|i| {
            ((origin[i] + [rect.x, rect.y][i] * source[i]).floor() as i32).saturating_sub(2)
        });
        let width = ((rect.w * source[0]).ceil() as usize).checked_add(5)?;
        let height = ((rect.h * source[1]).ceil() as usize).checked_add(5)?;
        if width.checked_mul(height)? > 4_000_000 {
            return None;
        }
        let mut coverage = vec![0u8; width * height];
        let mut rgb = texture.map(|_| vec![[0f32; 3]; width * height]);
        for (at, stride, mask) in masks {
            let mask = mask.as_ref();
            let pos: [f32; 2] =
                std::array::from_fn(|i| origin[i] - lo[i] as f32 + at[i] * source[i]);
            let size = [stride, mask.len() / stride];
            let end: [usize; 2] = std::array::from_fn(|i| {
                (pos[i] + (size[i] as f32 + 1.) * source[i] / native).ceil() as usize
            });
            for y in (pos[1] - 1.).floor() as usize..end[1].min(height) {
                for x in (pos[0] - 1.).floor() as usize..end[0].min(width) {
                    let p = [
                        (x as f32 + 0.5 - pos[0]) * native / source[0],
                        (y as f32 + 0.5 - pos[1]) * native / source[1],
                    ];
                    let alpha = framing::bilinear(p, |p| {
                        if p[0] < 0. || p[1] < 0. || p[0] >= stride as f32 {
                            return 0.;
                        }
                        mask.get(p[1] as usize * stride + p[0] as usize)
                            .copied()
                            .unwrap_or(0) as f32
                            / 255.
                    });
                    if let (Some(texture), Some(rgb)) = (texture, &mut rgb) {
                        rgb[y * width + x] = std::array::from_fn(|channel| {
                            alpha
                                * framing::bilinear(p, |uv| {
                                    if uv[0] < 0. || uv[1] < 0. {
                                        return 0.;
                                    }
                                    texture
                                        .get_pixel_checked(uv[0] as u32, uv[1] as u32)
                                        .map_or(0., |pixel| {
                                            framing::srgb_decode(pixel[channel] as f32 / 255.)
                                        })
                                })
                        });
                    }
                    let value = &mut coverage[y * width + x];
                    *value = (*value as f32 + alpha * (255. - *value as f32)).round() as u8;
                }
            }
        }
        #[cfg(debug_assertions)]
        if trace == Some("title-ink")
            && let Some(path) = std::env::var_os("GRAFFITTY_TEST_REPLAY_TITLE")
        {
            let dir = std::path::PathBuf::from(path);
            let info: Value =
                serde_json::from_slice(&std::fs::read(dir.join("godot-title.json")).ok()?).ok()?;
            let [left, top, w, h]: [i32; 4] = serde_json::from_value(info["crop"].clone()).ok()?;
            if (left..left + w).contains(&lo[0]) && (top..top + h).contains(&lo[1]) {
                let saved = std::fs::read(dir.join("title-control.alpha8")).ok()?;
                for (index, alpha) in coverage.iter_mut().enumerate() {
                    let x = lo[0] + (index % width) as i32 - left;
                    let y = lo[1] + (index / width) as i32 - top;
                    *alpha = if (0..w).contains(&x) && (0..h).contains(&y) {
                        saved[(y * w + x) as usize]
                    } else {
                        0
                    };
                }
                std::fs::write(
                    dir.join("title-control-applied.json"),
                    serde_json::to_vec(&lo).ok()?,
                )
                .ok()?;
            }
        }
        #[cfg(debug_assertions)]
        if let Some(name) = trace
            && std::env::var_os("GRAFFITTY_TEST_STRIP_LABEL").is_some()
        {
            let dir = std::path::PathBuf::from(std::env::var_os("GRAFFITTY_TEST_EVIDENCE")?);
            std::fs::write(dir.join(format!("{name}.alpha8")), &coverage).ok()?;
            std::fs::write(
                dir.join(format!("{name}.json")),
                json!({"origin":lo,"size":[width,height],
                "card":card,"region":self.region,"source":source,"density":self.font_density()})
                .to_string(),
            )
            .ok()?;
        }
        let _ = trace;
        Some(
            canvas(
                |_, _, _| (),
                move |_, _, win, cx| {
                    let grid = framing::SheetGrid::new(win, zoom, anchor);
                    // One quad per device pixel, as Godot draws the title.
                    let step = 1. / win.scale_factor().max(1.);
                    let density = win.scale_factor().max(1.);
                    let left = (card[0] + rect.x - 2.).floor();
                    let top = (card[1] + rect.y - 2.).floor();
                    let right = (card[0] + rect.x + rect.w + 2.).ceil();
                    let bottom = (card[1] + rect.y + rect.h + 2.).ceil();
                    // The pixels never overlap, so they share one draw order
                    // instead of each entering the scene's bounds tree.
                    let layer = Bounds::from_corners(
                        point(px(left), px(top)),
                        point(px(right), px(bottom)),
                    );
                    // Sampling is the costly part: reuse it while the title,
                    // its placement and the zoom are unchanged.
                    let image_key = raster_key(&coverage, rgb.as_deref(), color, [width, height]);
                    let key = {
                        use std::hash::{Hash, Hasher};
                        let mut h = std::collections::hash_map::DefaultHasher::new();
                        image_key.hash(&mut h);
                        [zoom, anchor[0], anchor[1], card[0], card[1],
                         rect.x, rect.y, rect.w, rect.h, source[0], source[1], step]
                            .map(f32::to_bits)
                            .hash(&mut h);
                        lo.hash(&mut h);
                        h.finish()
                    };
                    use graffitty_workspace_renderer::Cache;
                    use std::{cell::{Cell, RefCell}, sync::Arc, time::{Duration, Instant}};
                    type Samples = Rc<Vec<([i32; 2], Rgba)>>;
                    type Image = Arc<gpui::RenderImage>;
                    thread_local! {
                        static LAST_SWEEP: Cell<Option<Instant>> = const { Cell::new(None) };
                        static SAMPLED: RefCell<Cache<u64, (Instant, Samples)>> =
                            RefCell::new(Cache::new(4096, 64 << 20));
                        static IMAGES: RefCell<Cache<u64, (Instant, Image)>> =
                            RefCell::new(Cache::new(512, 32 << 20));
                    }
                    let now = std::time::Instant::now();
                    let sweep = LAST_SWEEP.with(|last| sweep_due(last, now));
                    let cached = SAMPLED.with_borrow_mut(|cache| {
                        if sweep {
                            cache.remove_if(|(used, _)| now.duration_since(*used) >= Duration::from_secs(2));
                        }
                        cache.get_mut(&key).map(|(used, pixels)| {
                            *used = now;
                            pixels.clone()
                        })
                    });
                    // While a title moves (zoom, pan, pinch, tab switch) its key
                    // changes every frame and exact sampling costs tens of
                    // milliseconds. Draw the coverage as one GPU-scaled image
                    // then, and the exact pixels once it has held still.
                    thread_local! {
                        static MOTION: std::cell::RefCell<std::collections::HashMap<u64, Placements>> =
                            Default::default();
                    }
                    let identity = {
                        use std::hash::{Hash, Hasher};
                        let mut h = std::collections::hash_map::DefaultHasher::new();
                        [color.r, color.g, color.b, color.a, rect.w, rect.h].map(f32::to_bits).hash(&mut h);
                        h.finish()
                    };
                    let moving = MOTION.with_borrow_mut(|motion| {
                        if sweep {
                            motion.retain(|_, placements| placements.prune(now));
                        }
                        moving(motion.entry(identity).or_default(), key, now)
                    });
                    let mut retired = Vec::new();
                    let image = IMAGES.with_borrow_mut(|images| {
                        if sweep {
                            retired = images.remove_if(|(used, _)| {
                                now.duration_since(*used) >= Duration::from_millis(500)
                            });
                        }
                        if cached.is_some() || !moving {
                            return None;
                        }
                        if let Some((used, image)) = images.get_mut(&image_key) {
                            *used = now;
                            return Some(image.clone());
                        }
                        let mut raster = image::RgbaImage::new(width as u32, height as u32);
                        for (i, out) in raster.pixels_mut().enumerate() {
                            let alpha = coverage[i] as f32 / 255.;
                            if alpha <= 0. {
                                continue;
                            }
                            let mut tint = ink(color);
                            if let Some(rgb) = &rgb {
                                let channel = |c: usize, modulation: f32| {
                                    framing::srgb_encode(
                                        (rgb[i][c] / alpha).clamp(0., 1.) * framing::srgb_decode(modulation),
                                    )
                                };
                                tint.r = channel(0, tint.r);
                                tint.g = channel(1, tint.g);
                                tint.b = channel(2, tint.b);
                            }
                            let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
                            // RenderImage uploads BGRA.
                            out.0 = [byte(tint.b), byte(tint.g), byte(tint.r), byte(tint.a * alpha)];
                        }
                        let image = Arc::new(gpui::RenderImage::new(vec![image::Frame::new(raster)]));
                        retired.extend(images.insert(image_key, (now, image.clone()), width * height * 4));
                        Some(image)
                    });
                    if !retired.is_empty() {
                        cx.defer(move |cx| {
                            for (_, image) in retired { cx.drop_image(image, None); }
                        });
                    }
                    if let Some(image) = image {
                        // Source texel i covers window points anchor + (lo + i) / source.
                        let bounds = Bounds::new(
                            point(
                                px(anchor[0] + lo[0] as f32 / source[0]),
                                px(anchor[1] + lo[1] as f32 / source[1]),
                            ),
                            size(px(width as f32 / source[0]), px(height as f32 / source[1])),
                        );
                        // Follow the card at fractional positions. Snapping both
                        // edges here can change the width as the camera pans.
                        let _ = win.paint_transformed_image(bounds, bounds, image);
                        // Come back once it has held still, for the exact pixels.
                        win.request_animation_frame();
                        return;
                    }
                    let pixels = cached.unwrap_or_else(|| {
                        let mut pixels = Vec::new();
                        for y in device_pixels(top, bottom, density) {
                            for x in device_pixels(left, right, density) {
                                let center = [(x as f32 + 0.5) * step, (y as f32 + 0.5) * step];
                                let index = |p: [f32; 2]| {
                                    let x = p[0].floor() as i32 - lo[0];
                                    let y = p[1].floor() as i32 - lo[1];
                                    (x >= 0 && x < width as i32 && y >= 0 && y < height as i32)
                                        .then(|| y as usize * width + x as usize)
                                };
                                let alpha = grid.sample_point(center, source, |p| {
                                    index(p).map_or(0., |i| coverage[i] as f32 / 255.)
                                });
                                if alpha > 0. {
                                    let mut tint = ink(color);
                                    if let Some(rgb) = &rgb {
                                        let component = |c: usize, modulation: f32| {
                                            let light = grid.sample_point(center, source, |p| {
                                                index(p).map_or(0., |i| rgb[i][c])
                                            });
                                            framing::srgb_encode(
                                                (light / alpha).clamp(0., 1.)
                                                    * framing::srgb_decode(modulation),
                                            )
                                        };
                                        tint.r = component(0, tint.r);
                                        tint.g = component(1, tint.g);
                                        tint.b = component(2, tint.b);
                                    }
                                    tint.a *= alpha;
                                    pixels.push(([x, y], tint));
                                }
                            }
                        }
                        let pixels = Rc::new(pixels);
                        let bytes = pixels.capacity() * std::mem::size_of::<([i32; 2], Rgba)>();
                        SAMPLED.with_borrow_mut(|cache| cache.insert(key, (now, pixels.clone()), bytes));
                        pixels
                    });
                    win.paint_layer(layer, |win| {
                        for &([x, y], tint) in pixels.iter() {
                            win.paint_quad(fill(
                                Bounds::new(
                                    point(px(x as f32 * step), px(y as f32 * step)),
                                    size(px(step), px(step)),
                                ),
                                gpui::linear_light_fill(tint),
                            ));
                        }
                    });
                },
            )
            .absolute()
            .size_full()
            .into_any_element(),
        )
    }
}

fn device_pixels(start: f32, end: f32, density: f32) -> std::ops::Range<i32> {
    (start * density).floor() as i32..(end * density).ceil() as i32
}

// The GPU moves the image. Only changes to its texels require another upload.
fn raster_key(coverage: &[u8], rgb: Option<&[[f32; 3]]>, color: Color, size: [usize; 2]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    size.hash(&mut h);
    [color.r, color.g, color.b, color.a].map(f32::to_bits).hash(&mut h);
    coverage.hash(&mut h);
    rgb.is_some().hash(&mut h);
    if let Some(rgb) = rgb {
        for pixel in rgb {
            pixel.map(f32::to_bits).hash(&mut h);
        }
    }
    h.finish()
}

#[cfg(test)]
mod raster_tests {
    use super::{Color, device_pixels, raster_key};

    #[test]
    fn moving_images_distinguish_coverage_tint_size_and_texture() {
        let white = Color::rgba(1., 1., 1., 1.);
        let dim = Color::rgba(1., 1., 1., 0.5);
        let mask = [0, 255];
        let key = raster_key(&mask, None, white, [2, 1]);
        assert_ne!(key, raster_key(&[0, 254], None, white, [2, 1]));
        assert_ne!(key, raster_key(&mask, None, dim, [2, 1]));
        assert_ne!(key, raster_key(&mask, None, white, [1, 2]));
        let black = raster_key(&mask, Some(&[[0.; 3]; 2]), white, [2, 1]);
        assert_ne!(key, black);
        assert_ne!(black, raster_key(&mask, Some(&[[1.; 3]; 2]), white, [2, 1]));
    }

    #[test]
    fn fractional_density_covers_the_label_at_its_projected_position() {
        assert_eq!(device_pixels(400., 420., 2.625), 1050..1103);
        assert_eq!(device_pixels(-0.5, 1.5, 1.25), -1..2);
        assert_eq!(device_pixels(400., 420., 2.), 800..840);
    }
}

/// Where one title was drawn, by sampling key.
#[derive(Clone, Copy)]
struct Placement {
    first: std::time::Instant,
    last: std::time::Instant,
    /// The title arrived here from another placement instead of appearing.
    arrived: bool,
}

// Prune the three caches together. Looking up each visible title used to
// scan every placement recorded during the preceding second.
fn sweep_due(last: &std::cell::Cell<Option<std::time::Instant>>, now: std::time::Instant) -> bool {
    if last.get().is_some_and(|at| now.duration_since(at).as_millis() < 100) {
        return false;
    }
    last.set(Some(now));
    true
}

#[derive(Default)]
struct Placements {
    keys: std::collections::HashMap<u64, Placement>,
    latest: Option<std::time::Instant>,
}

impl Placements {
    fn prune(&mut self, now: std::time::Instant) -> bool {
        self.keys.retain(|_, seen| now.duration_since(seen.last).as_secs_f32() < 1.);
        !self.keys.is_empty()
    }
}

/// Alike titles keep separate settling times. Only a new placement needs
/// to know if a different position was seen in the last 120 ms. For a new
/// key the most recent position necessarily belongs to a different key.
fn moving(placements: &mut Placements, key: u64, now: std::time::Instant) -> bool {
    let recent = std::time::Duration::from_millis(120);
    let latest = placements.latest.replace(now);
    let seen = placements.keys.entry(key).or_insert_with(|| Placement {
        first: now,
        last: now,
        arrived: latest.is_some_and(|at| now.duration_since(at) < recent),
    });
    // An expired placement may still be present between sweeps.
    if now.duration_since(seen.last).as_secs_f32() >= 1. {
        seen.first = now;
        seen.arrived = latest.is_some_and(|at| now.duration_since(at) < recent);
    }
    seen.last = now;
    seen.arrived && now.duration_since(seen.first) < recent
}

#[cfg(test)]
mod motion_tests {
    use super::moving;
    use std::time::{Duration, Instant};

    #[test]
    fn batched_cleanup_matches_a_full_scan_at_every_placement() {
        use super::{Placement, Placements, sweep_due};
        let mut expected = std::collections::HashMap::<u64, Placement>::new();
        let mut actual = Placements::default();
        let sweep = std::cell::Cell::new(None);
        let mut now = Instant::now();
        for frame in 0..400 {
            now += Duration::from_millis([0, 16, 119, 120, 121, 1, 999, 1000][frame % 8]);
            for label in 0..24 {
                let key = ((label * 7 + frame * 13) % 91) as u64;
                expected.retain(|_, seen| now.duration_since(seen.last).as_secs_f32() < 1.);
                let recent = Duration::from_millis(120);
                let arrived = expected.iter().any(|(&other, seen)| {
                    other != key && now.duration_since(seen.last) < recent
                });
                let seen = expected.entry(key).or_insert(Placement { first: now, last: now, arrived });
                seen.last = now;
                let reference = seen.arrived && now.duration_since(seen.first) < recent;
                if sweep_due(&sweep, now) {
                    actual.prune(now);
                }
                assert_eq!(moving(&mut actual, key, now), reference, "frame {frame}, key {key}");
            }
        }
        assert!(!actual.prune(now + Duration::from_secs(1)));
    }

    #[test]
    fn alike_still_titles_settle_and_moving_titles_do_not() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut keys = Default::default();
        // Two alike titles appear together and stay put: they settle within
        // 120 ms and stay settled instead of taking turns looking moved.
        for frame in 0..40 {
            let first = moving(&mut keys, 1, at(frame * 16));
            let second = moving(&mut keys, 2, at(frame * 16));
            assert!(!first);
            assert_eq!(second, frame * 16 < 120, "frame {frame}");
        }
        // One title moves away: each new placement is moving until it holds still.
        let mut keys = Default::default();
        assert!(!moving(&mut keys, 1, at(0)));
        assert!(moving(&mut keys, 3, at(16)));
        assert!(moving(&mut keys, 4, at(32)));
        assert!(moving(&mut keys, 4, at(140)));
        assert!(!moving(&mut keys, 4, at(160)));
    }
}
