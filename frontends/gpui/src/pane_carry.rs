//! Panes shown away from their own workspace while a drag carries them: in
//! the window they would land in, and in the preview that follows the
//! pointer. Their window draws them with the workspace's own graph, header,
//! status strip and Chromium code, so a carried pane looks as it does at home.
use super::*;
use graph::diagram::CarriedGraph;

/// Carried panes and where they show, in canvas units of the workspace they
/// are drawn on.
#[derive(Clone)]
pub(crate) struct Carried {
    /// The tab they come from.
    pub tab: u64,
    /// Back to front.
    pub panes: Vec<(String, [f32; 4])>,
    /// The layout whose Main View tiles they still are, if any: a tile has no
    /// border on Main View's edge.
    pub tiles: Option<graffitty_workspace_core::tiling::TabLayout>,
    pub area: [f32; 4],
    /// Scale and screen offset, below the tab bar.
    pub projection: (f32, f32, f32),
    /// The projection's scale without typing magnification.
    pub navigation_zoom: f32,
    pub graph: Rc<CarriedGraph>,
    /// Shown on a 3D wall, which decodes text as one ink.
    pub wall: bool,
    /// How far the reroutes moved from where the graph stores them.
    pub shift: [f32; 2],
}

impl Carried {
    fn screen(&self, [x, y, w, h]: [f32; 4]) -> [f32; 4] {
        let (scale, ox, oy) = self.projection;
        [ox + (x - self.area[0]) * scale, oy + (y - self.area[1]) * scale, w * scale, h * scale]
    }

    fn borders(&self, key: &str, rect: [f32; 4]) -> [bool; 4] {
        self.tiles.as_ref().map_or([true; 4], |layout| {
            let tiled = layout.enabled && layout.window(key).is_some_and(|w| w.in_main());
            layout.borders(tiled, rect, self.area)
        })
    }
}

/// What a dropped pane last showed. Its window forgets it when the server
/// moves it; the preview stays until the new window draws it.
#[derive(Default)]
pub(crate) struct Held {
    panes: BTreeMap<u64, HeldPane>,
}

#[derive(Default)]
struct HeldPane {
    meta: Value,
    frame: Option<Rc<Frame>>,
    graphics: Option<Rc<Vec<graphics::Layer>>>,
    decorations: Option<Rc<graffitty_terminal_core::screen::Decorations>>,
    picture: Option<video::Picture>,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    surface: Option<chromium_gpu::SurfaceSnapshot>,
    strip: Option<graffitty_mods::Frame>,
}

/// The entries of `kept` that `live` lacks, put there until [`reclaim`].
fn lend<K: Ord + Copy, V>(live: &mut impl Extend<(K, V)>, has: &[K], kept: impl Iterator<Item = (K, V)>) -> Vec<K> {
    let missing: Vec<(K, V)> = kept.filter(|(key, _)| !has.contains(key)).collect();
    let keys = missing.iter().map(|(key, _)| *key).collect();
    live.extend(missing);
    keys
}

impl Desktop {
    /// The wires, links and reroutes among `keys` of this session.
    pub(crate) fn carried_graph(&self, keys: &[String], visual: &graffitty_workspace_core::tiling::GraphVisual) -> CarriedGraph {
        let (nodes, edges) = self.connection.client.graph().map_or((&[][..], &[][..]), |g| (&g.nodes[..], &g.edges[..]));
        CarriedGraph::among(keys, nodes, edges, &self.metadata, visual)
    }

    /// What `panes` show now, for a preview that outlives them here.
    pub(crate) fn hold_carried(&self, panes: &[(String, [f32; 4])]) -> Held {
        let strips = self.strip_frames(panes.iter().filter_map(|(key, _)| pane_id::parse(key)));
        let panes = panes.iter().filter_map(|(key, _)| {
            let id = pane_id::parse(key)?;
            Some((id, HeldPane {
                meta: self.pane_meta(id).clone(),
                frame: self.carried_picture(id),
                graphics: self.graphics.layers.get(&id).cloned(),
                decorations: self.terminal_decorations.get(&id).cloned(),
                picture: self.browsers.get(&id).cloned(),
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                surface: self.gpu.snapshot(id),
                strip: strips.get(&id).cloned(),
            }))
        }).collect();
        Held { panes }
    }

    fn carried_picture(&self, id: u64) -> Option<Rc<Frame>> {
        pane_drag::held_frame(&self.frames, &self.tab_previews,
            pane_drag::carried_frame(self.geometry.as_ref(), self.arriving.as_ref(), id), id)
    }

    /// `carried` as this workspace draws its own panes, for another window.
    /// Nothing in it takes the pointer. `held` stands in for panes this
    /// window has already let go.
    pub(crate) fn carried_layer(&mut self, carried: &Carried, held: Option<&Held>, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let Some(held) = held else { return self.draw_carried(carried, &Held::default(), window, cx) };
        let kept = || held.panes.iter().filter(|(id, _)| !self.metadata.contains_key(id));
        let metas: Vec<_> = kept().map(|(&id, pane)| (id, pane.meta.clone())).collect();
        let frames: Vec<_> = kept().filter_map(|(&id, pane)| Some((id, pane.frame.clone()?))).collect();
        let pictures: Vec<_> = kept().filter_map(|(&id, pane)| Some((id, pane.picture.clone()?))).collect();
        let layers: Vec<_> = kept().filter_map(|(&id, pane)| Some((id, pane.graphics.clone()?))).collect();
        let decorations: Vec<_> = kept().filter_map(|(&id, pane)| Some((id, pane.decorations.clone()?))).collect();
        fn has<V>(live: &BTreeMap<u64, V>) -> Vec<u64> { live.keys().copied().collect() }
        let own = has(&self.frames);
        let lent_frames = lend(&mut self.frames, &own, frames.into_iter());
        let own = has(&self.browsers);
        let lent_pictures = lend(&mut self.browsers, &own, pictures.into_iter());
        let own = has(&self.graphics.layers);
        let lent_layers = lend(&mut self.graphics.layers, &own, layers.into_iter());
        let own: Vec<u64> = self.terminal_decorations.keys().copied().collect();
        let lent_decorations = lend(&mut self.terminal_decorations, &own, decorations.into_iter());
        let lent_metas = lend(&mut self.metadata, &[], metas.into_iter());
        let layer = self.draw_carried(carried, held, window, cx);
        for id in lent_metas { self.metadata.remove(&id); }
        for id in lent_frames { self.frames.remove(&id); }
        for id in lent_pictures { self.browsers.remove(&id); }
        for id in lent_layers { self.graphics.layers.remove(&id); }
        for id in lent_decorations { self.terminal_decorations.remove(&id); }
        layer
    }

    fn draw_carried(&mut self, carried: &Carried, held: &Held, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let (scale, ox, oy) = carried.projection;
        let zoom = carried.navigation_zoom.max(0.01);
        let top = self.tab_bar_height();
        let view = window.viewport_size();
        let viewport = [f32::from(view.width).max(1.), (f32::from(view.height) - top).max(1.)];
        let owners: Vec<_> = carried.panes.iter().map(|(key, rect)| (key.clone(), carried.screen(*rect))).collect();
        let mut strips = if pane_header::show_status_strip(zoom) {
            let kept = held.panes.iter().filter_map(|(&id, pane)| Some((id, pane.strip.clone()?))).collect();
            self.carried_strips(window, &owners, [0., 0., viewport[0], viewport[1]], &kept)
        } else {
            Vec::new()
        };
        strips.retain(|(key, ..)| !pane_id::parse(key).is_some_and(|id| self.is_browser_presenting(id)));
        let [wires, reroutes] = self.carried_wires(carried, window);
        let mut layer = div().id("carried-panes").absolute().inset_0().child(wires);
        for ((key, rect), (_, screen)) in carried.panes.iter().zip(&owners) {
            let Some(id) = pane_id::parse(key) else { continue };
            // Culled like the workspace's own panes.
            if screen[0] >= viewport[0] || screen[1] >= viewport[1] || screen[0] + screen[2] <= 0. || screen[1] + screen[3] <= 0. {
                continue;
            }
            let strip = strips.iter().any(|(k, ..)| k == key);
            let surface = held.panes.get(&id);
            let pane = self.carried_pane(id, key, *rect, *screen, carried, strip, surface, window, cx);
            let [x, y, w, h] = *screen;
            layer = layer.children(self.pane_glass(*screen, self.pane_radius * scale)).child(pane)
                // The pane's own handlers stay with its window.
                .child(div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).occlude());
        }
        let rects: BTreeMap<_, _> = carried.panes.iter().cloned().collect();
        layer.child(reroutes)
            .child(self.pane_strips_layer(window, carried.area, (scale, ox, oy), &rects, strips, 1., false, 0., |_| false, cx))
    }

    #[allow(clippy::too_many_arguments)]
    fn carried_pane(
        &mut self,
        id: u64,
        key: &str,
        rect: [f32; 4],
        [left, up, width, height]: [f32; 4],
        carried: &Carried,
        status_strip: bool,
        held: Option<&HeldPane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (scale, ox, oy) = carried.projection;
        let zoom = carried.navigation_zoom.max(0.01);
        let top = self.tab_bar_height();
        let sheet_origin = [ox - carried.area[0] * scale, top + oy - carried.area[1] * scale];
        let workspace = mod_panel::Workspace::new(window, scale, sheet_origin, top);
        let header_scale = pane_header::header_scale(scale, zoom);
        let terminal = id < pane_id::CHROMIUM_BASE;
        let presenting = !terminal && self.is_browser_presenting(id);
        let focused = self.pane == Some(id);
        let borders = carried.borders(key, rect);
        let origin = point(px(left), px(top + up));
        let radius = px(self.pane_radius * scale);
        let mut pane = div()
            .absolute()
            .overflow_hidden()
            .left(px(left))
            .top(px(up))
            .w(px(width))
            .h(px(height))
            .rounded(radius)
            .bg(self.pane_fill)
            .when(borders[0], |d| d.border_l_1())
            .when(borders[1], |d| d.border_t_1())
            .when(borders[2], |d| d.border_r_1())
            .when(borders[3], |d| d.border_b_1())
            .border_color(rgb(0x384151));

        let meta = pane_drag::pane_meta(&self.metadata, self.geometry.as_ref(), self.arriving.as_ref(), id);
        let compact = framing::compact_header(self.touch.enabled, zoom, [f32::from(window.viewport_size().width), f32::from(window.viewport_size().height) - top], rect);
        let band = pane_header::title_band(scale, header_scale, rect[3], compact);
        if terminal {
            if let Some(frame) = self.carried_picture(id) {
                let insets = self.terminal_content_insets(meta);
                let inset = |i: usize| px(insets[i] * scale);
                // Absolute children start inside the border.
                let layout_inset = |i: usize| inset(i) - px(f32::from(borders[i]));
                let mut look = terminal::Look::new(self.settings.settings.terminal.as_ref()).0;
                look.linear_dim = !carried.wall;
                pane = pane.child(
                    div()
                        .absolute()
                        .left(layout_inset(0))
                        .top(layout_inset(1))
                        .right(layout_inset(2))
                        .bottom(layout_inset(3))
                        .overflow_hidden()
                        .child(terminal::surface_with_decorations(
                            workspace,
                            origin + point(inset(0), inset(1)),
                            self.mirrors.get(&id).map_or(0., |m| m.scroll - m.scroll.ceil()),
                            frame,
                            effects::Paint::default(),
                            self.graphics.layers.get(&id).cloned(),
                            None,
                            self.cell(id),
                            None,
                            self.pane_fill,
                            None,
                            meta["font_metrics"]["baseline"].as_f64().map(|b| b as f32),
                            meta["font_metrics"]["thickness"].as_f64().unwrap_or(1.) as f32,
                            self.fonts.clone(),
                            scale,
                            focused,
                            look,
                            self.terminal_decorations.get(&id).cloned(),
                        )),
                );
            }
            pane = pane.children(self.title_shade(id, band, f32::from(borders[1]), width, scale, window));
        } else {
            if !presenting {
                pane = pane.child(div().h(px(pane_header::HEIGHT * scale))).child(
                    div().flex_none().w(px(width)).ml(px(-f32::from(borders[0]))).child(self.browser_bar(id, width, scale, window, cx)),
                );
            }
            let (header, bar) = graffitty_client_core::chromium_presentation::effective_chrome_heights(
                presenting, pane_header::HEIGHT, self.browser_chrome_height(id));
            let chrome = (header + bar) * scale;
            let inset = graffitty_client_core::chromium_presentation::effective_page_inset(presenting, PAGE_INSET) * scale;
            let clip = (Bounds::new(origin, size(px(width), px(height))), radius);
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            let picture = self.gpu.preview_picture(id, clip).or_else(|| Some(held?.surface.as_ref()?.element(clip)));
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            let picture = { let _ = held; None };
            // Not `browsers`' own picture element: that one records where the
            // page is for this window's pointer.
            let picture = picture.or_else(|| {
                let picture = self.browsers.get(&id)?;
                Some((picture.source[0].max(1) as f32, picture.source[1].max(1) as f32, picture.preview()))
            });
            pane = pane.child(self.browser_surface(
                id, None, picture,
                origin + point(px(inset), px(chrome)),
                [(width - 2. * inset).max(1.), (height - chrome).max(1.)],
                inset - f32::from(borders[0]),
                clip, scale, cx,
            ));
            if !presenting {
                pane = pane.children(self.browser_info_line(id, chrome, width, scale, window));
            }
        }
        if presenting {
            return pane;
        }
        let [header_left, header_width] = pane_header::row(rect[2], scale, zoom);
        let layout = self.pane_header_layout(id, key, pane_header::Header {
            width: header_width,
            terminal,
            compact,
            focused,
            hovered: self.geometry.as_ref().and_then(pane_drag::Drag::moving_pane) == Some(id),
            status_strip,
            covered: false,
        }, zoom, window);
        let slot = layout.as_ref().map_or(header_width, pane_header::HeaderLayout::title_width).max(0.);
        let budget = (slot - 2. * zoom).max(0.);
        let title_left = header_left + layout.as_ref().and_then(|l| l.title).map_or(0., |r| r.x * header_scale);
        let meta = pane_drag::pane_meta(&self.metadata, self.geometry.as_ref(), self.arriving.as_ref(), id);
        let heading = self.pane_caption(meta, key);
        let (text, offset, clipped) = self.title_layouts.pane(id, &heading, budget, budget, window);
        let ink = pane_header::TitleInk {
            text,
            origin: [left + 2. * scale + title_left, top + up + scale],
            budget,
            wide: budget,
            offset,
            clipped,
            navigation_zoom: zoom,
        };
        let ink = self.header_title(id, ink, workspace, scale, header_scale, window, cx);
        self.mod_panels.borrow().header_display_scale.set(window.scale_factor());
        pane.child(self.pane_header(id, key, ink, layout, scale, header_scale, header_left, borders, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{Carried, CarriedGraph, lend};
    use graffitty_workspace_core::tiling::TabLayout;
    use std::{collections::BTreeMap, rc::Rc};

    fn carried(tiles: Option<TabLayout>) -> Carried {
        Carried {
            tab: 1,
            panes: vec![("t1".into(), [100., 50., 400., 300.])],
            tiles,
            area: [0., 34., 1280., 640.],
            projection: (0.5, 10., 20.),
            navigation_zoom: 0.5,
            graph: Rc::new(CarriedGraph::default()),
            wall: false,
            shift: [0., 0.],
        }
    }

    #[test]
    fn a_carried_pane_lies_where_the_workspace_would_draw_it() {
        assert_eq!(carried(None).screen([100., 50., 400., 300.]), [60., 28., 200., 150.]);
    }

    #[test]
    fn a_pane_carried_alone_has_every_border() {
        assert_eq!(carried(None).borders("t1", [0., 34., 1280., 640.]), [true; 4]);
        // A floating pane of a carried tab keeps them all too.
        assert_eq!(carried(Some(TabLayout::default())).borders("t1", [0., 34., 1280., 640.]), [true; 4]);
    }

    /// The window that let a pane go draws it from what it last showed, and
    /// forgets it again. A pane it still has shows live.
    #[test]
    fn held_content_fills_only_what_the_window_lost() {
        let mut live = BTreeMap::from([(1, "live")]);
        let own: Vec<_> = live.keys().copied().collect();
        let lent = lend(&mut live, &own, [(1, "held"), (2, "held")].into_iter());
        assert_eq!(live, BTreeMap::from([(1, "live"), (2, "held")]));
        for id in lent { live.remove(&id); }
        assert_eq!(live, BTreeMap::from([(1, "live")]));
    }
}
