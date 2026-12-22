//! What the world shows behind the panes (Godot's TerminalWorld world_mode,
//! _build_backdrop and _load_background_config): configured via world settings
//! (`[worlds.<id>.backdrop]`) and overridden by launch flags `--world=color|
//! wallpaper|transparent`, `--wallpaper=<image>`, `--opacity=<0..1>` and
//! `--bg=<color>`.
use gpui::{AnyElement, IntoElement, ObjectFit, ParentElement, Styled, StyledImage, div, img};
use graffitty_client_config::config::BackgroundSection;
use std::path::PathBuf;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Backdrop {
    /// `--world=` or `[worlds.<id>.backdrop].mode`; `--wallpaper=` implies "wallpaper".
    mode: Option<String>,
    wallpaper: Option<PathBuf>,
    /// `--opacity=` or `[worlds.<id>.backdrop].opacity`, clamped to 0..1.
    opacity: Option<f64>,
    /// `--bg=` or `[worlds.<id>.backdrop].color`.
    color: Option<String>,
}

/// TerminalWorld._ready's world arguments; a later argument wins.
pub(crate) fn parse(args: &[String]) -> Backdrop {
    let mut backdrop = Backdrop::default();
    for arg in args {
        if let Some(mode) = arg.strip_prefix("--world=") {
            backdrop.mode = Some(mode.to_owned());
        } else if let Some(path) = arg.strip_prefix("--wallpaper=") {
            backdrop.mode = Some("wallpaper".into());
            backdrop.wallpaper = Some(expand_home(path));
        } else if let Some(opacity) = arg.strip_prefix("--opacity=") {
            backdrop.opacity = Some(opacity.parse::<f64>().unwrap_or(0.).clamp(0., 1.));
        } else if let Some(color) = arg.strip_prefix("--bg=") {
            backdrop.color = Some(color.to_owned());
        }
    }
    backdrop
}

/// UserConfig.expand_home.
fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), crate::commands::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => path.into(),
    }
}

impl Backdrop {
    /// Builds a backdrop from `[worlds.<id>.backdrop]` settings (matching
    /// Godot's `TerminalWorld._fx_apply_scene` `scene.world` table).
    /// `"3d"` leaves the backdrop unset so 3D scenery is untouched.
    pub(crate) fn from_settings(
        mode: Option<String>,
        wallpaper: Option<String>,
        color: Option<String>,
        opacity: Option<f64>,
    ) -> Self {
        if mode.as_deref() == Some("3d") {
            return Self::default();
        }
        let wallpaper = wallpaper
            .filter(|p| !p.is_empty())
            .map(|p| expand_home(&p));
        let mode = mode.or_else(|| wallpaper.as_ref().map(|_| "wallpaper".into()));
        let color = color.filter(|c| !c.is_empty());
        let opacity = opacity.filter(|o| o.is_finite()).map(|o| o.clamp(0., 1.));
        Self {
            mode,
            wallpaper,
            opacity,
            color,
        }
    }

    /// Combines configured `settings` with explicit launch `cli` flags:
    /// `--world=` or `--wallpaper=` overrides settings' mode, wallpaper, and
    /// color (mirroring `TerminalWorld.gd:2779-2789`), while `--bg=` and
    /// `--opacity=` override their individual fields.
    pub(crate) fn merge(settings: &Self, cli: &Self) -> Self {
        let cli_mode = cli.mode.is_some() || cli.wallpaper.is_some();
        Self {
            mode: if cli_mode { cli.mode.clone() } else { settings.mode.clone() },
            wallpaper: if cli_mode {
                cli.wallpaper.clone()
            } else {
                settings.wallpaper.clone()
            },
            // A transparent or 3D override must start with its own default alpha.
            opacity: cli.opacity.or_else(|| match cli.mode.as_deref() {
                Some("transparent" | "3d") => None,
                _ => settings.opacity,
            }),
            color: cli
                .color
                .clone()
                .or_else(|| (!cli_mode).then(|| settings.color.clone()).flatten()),
        }
    }

    #[cfg(any(test, all(feature = "world-preview", wgpu_renderer)))]
    pub(crate) fn replaces_scenery(&self, has_wallpaper: bool) -> bool {
        has_wallpaper
            || self.translucent()
            || matches!(self.mode.as_deref(), Some("color" | "wallpaper" | "transparent"))
    }

    /// The wallpaper that replaces the fill: a still image that exists.
    fn image(&self) -> Option<&PathBuf> {
        self.wallpaper.as_ref().filter(|path| self.mode.as_deref() == Some("wallpaper") && path.is_file())
    }

    /// `background` as this window's active backdrop changes it.
    pub(crate) fn section<'a>(&self, background: &'a BackgroundSection) -> std::borrow::Cow<'a, BackgroundSection> {
        if *self == Self::default() {
            std::borrow::Cow::Borrowed(background)
        } else {
            std::borrow::Cow::Owned(self.apply_section(background))
        }
    }

    /// The world's fill: `--bg=` replaces the colour, `--opacity=` the alpha;
    /// "transparent" (without `--opacity=`) and a shown wallpaper clear it.
    fn apply_section(&self, background: &BackgroundSection) -> BackgroundSection {
        let mut section = background.clone();
        if let Some(color) = self.color.as_deref().and_then(|c| serde_json::from_value(serde_json::json!(c)).ok()) {
            section.color = Some(color);
        }
        if let Some(opacity) = self.opacity {
            section.alpha = Some(opacity);
        }
        if (self.mode.as_deref() == Some("transparent") && self.opacity.is_none()) || self.image().is_some() {
            section.alpha = Some(0.);
        }
        section
    }

    /// Whether the window must let the desktop through: the backdrop is
    /// translucent (set_window_transparent when background_opacity < 1).
    pub(crate) fn translucent(&self) -> bool {
        self.opacity.is_some_and(|o| o < 1.)
            || (self.mode.as_deref() == Some("transparent") && self.opacity.is_none())
    }

    /// background_2d.modulate.a: `--opacity=`, else the world's alpha.
    fn image_opacity(&self, background: &BackgroundSection) -> f32 {
        self.opacity.or(background.alpha).unwrap_or(0.85).clamp(0., 1.) as f32
    }

    /// Flat2DWorld's background_2d: the wallpaper over the whole window,
    /// aspect-covered, below everything else.
    pub(crate) fn wallpaper(&self, background: &BackgroundSection) -> Option<AnyElement> {
        let path = self.image()?.clone();
        Some(
            div()
                .absolute()
                .inset_0()
                .overflow_hidden()
                .opacity(self.image_opacity(background))
                .child(img(path).size_full().object_fit(ObjectFit::Cover))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Backdrop, BackgroundSection, parse};

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    fn background() -> BackgroundSection {
        serde_json::from_value(serde_json::json!({"color": "#282c34", "alpha": 0.85})).unwrap()
    }

    #[test]
    fn world_arguments_follow_terminal_world() {
        assert_eq!(parse(&[]), Backdrop::default());
        let backdrop = parse(&strings(&["--wallpaper=/no/such.png", "--opacity=2"]));
        assert_eq!(backdrop.mode.as_deref(), Some("wallpaper"));
        assert_eq!(backdrop.opacity, Some(1.));
        // An unloadable wallpaper keeps the colour.
        assert_eq!(backdrop.section(&background()).alpha, Some(1.));
        let bg = background();
        let transparent = parse(&strings(&["--world=transparent", "--bg=#102030"]));
        let section = transparent.section(&bg);
        assert_eq!(section.alpha, Some(0.));
        assert_eq!(section.color.as_ref().unwrap().as_str(), "#102030");
        // --opacity= wins over transparent's clear fill.
        assert_eq!(parse(&strings(&["--world=transparent", "--opacity=0.4"])).section(&bg).alpha, Some(0.4));
        assert_eq!(parse(&strings(&["--bg=nonsense"])).section(&bg).color.as_ref().unwrap().as_str(), "#282c34");
    }

    #[test]
    fn a_loadable_wallpaper_replaces_the_fill() {
        let directory = tempfile::tempdir().unwrap();
        let image = directory.path().join("wall.png");
        std::fs::write(&image, b"png").unwrap();
        let backdrop = parse(&[format!("--wallpaper={}", image.display()), "--opacity=0.5".into()]);
        assert_eq!(backdrop.section(&background()).alpha, Some(0.));
        assert_eq!(backdrop.image_opacity(&background()), 0.5);
        assert_eq!(parse(&[format!("--wallpaper={}", image.display())]).image_opacity(&background()), 0.85);
    }

    #[test]
    fn settings_select_backdrop_and_cli_flags_override() {
        let directory = tempfile::tempdir().unwrap();
        let settings_img = directory.path().join("settings.png");
        let cli_img = directory.path().join("cli.png");
        std::fs::write(&settings_img, b"png").unwrap();
        std::fs::write(&cli_img, b"png").unwrap();

        // Settings alone apply mode, wallpaper, color, and opacity.
        let from_settings = Backdrop::from_settings(
            Some("wallpaper".into()),
            Some(settings_img.display().to_string()),
            Some("#07111a".into()),
            Some(0.6),
        );
        let merged = Backdrop::merge(&from_settings, &Backdrop::default());
        assert_eq!(merged.image(), Some(&settings_img));
        assert_eq!(merged.section(&background()).alpha, Some(0.));
        assert_eq!(merged.section(&background()).color.as_ref().unwrap().as_str(), "#07111a");
        assert_eq!(merged.image_opacity(&background()), 0.6);

        // Settings color-only mode works without any CLI flags.
        let color_only = Backdrop::from_settings(
            Some("color".into()),
            None,
            Some("#112233".into()),
            None,
        );
        let merged_color = Backdrop::merge(&color_only, &Backdrop::default());
        assert_eq!(merged_color.image(), None);
        assert_eq!(merged_color.section(&background()).color.as_ref().unwrap().as_str(), "#112233");
        assert_eq!(merged_color.section(&background()).alpha, Some(0.85));

        // Settings transparent mode clears fill alpha.
        let transparent = Backdrop::from_settings(Some("transparent".into()), None, None, None);
        assert_eq!(Backdrop::merge(&transparent, &Backdrop::default()).section(&background()).alpha, Some(0.));

        // "3d" leaves backdrop unset.
        assert_eq!(
            Backdrop::from_settings(Some("3d".into()), Some(settings_img.display().to_string()), Some("#112233".into()), None),
            Backdrop::default(),
        );

        // Explicit --world= overrides settings' wallpaper and color.
        let cli_transparent = parse(&strings(&["--world=transparent"]));
        let overridden = Backdrop::merge(&from_settings, &cli_transparent);
        assert_eq!(overridden.image(), None);
        assert_eq!(overridden.color, None);
        assert_eq!(overridden.mode.as_deref(), Some("transparent"));

        // Explicit --wallpaper= replaces settings' wallpaper.
        let cli_wall = parse(&[format!("--wallpaper={}", cli_img.display())]);
        assert_eq!(Backdrop::merge(&from_settings, &cli_wall).image(), Some(&cli_img));

        // Partial --bg= / --opacity= keeps settings' wallpaper while overriding color/opacity.
        let cli_partial = parse(&strings(&["--bg=#abcdef", "--opacity=0.25"]));
        let partial = Backdrop::merge(&from_settings, &cli_partial);
        assert_eq!(partial.image(), Some(&settings_img));
        assert_eq!(partial.color.as_deref(), Some("#abcdef"));
        assert_eq!(partial.image_opacity(&background()), 0.25);
    }

    #[test]
    fn windows_keep_independent_world_and_cli_backdrops() {
        let directory = tempfile::tempdir().unwrap();
        let wall = directory.path().join("flat.png");
        std::fs::write(&wall, b"png").unwrap();

        let flat_settings = Backdrop::from_settings(
            Some("wallpaper".into()),
            Some(wall.display().to_string()),
            Some("#07111a".into()),
            Some(0.6),
        );
        let scenery_settings = Backdrop::from_settings(Some("3d".into()), None, None, None);

        // Window A: flat-2d with wallpaper + no CLI override.
        // Window B: 3D scenery with no CLI override; Window C: handed over with --world=transparent.
        let win_a = Backdrop::merge(&flat_settings, &parse(&[]));
        let win_b = Backdrop::merge(&scenery_settings, &parse(&[]));
        let win_c = Backdrop::merge(&flat_settings, &parse(&strings(&["--world=transparent"])));

        assert_eq!(win_a.image(), Some(&wall));
        assert!(win_a.translucent());
        assert_eq!(win_a.section(&background()).alpha, Some(0.));

        assert_eq!(win_b.image(), None);
        assert!(!win_b.translucent());
        assert_eq!(win_b.section(&background()).alpha, Some(0.85));

        assert_eq!(win_c.image(), None);
        assert!(win_c.translucent());
        assert_eq!(win_c.section(&background()).alpha, Some(0.));
        let scene = Backdrop::merge(&flat_settings, &parse(&strings(&["--world=3d"])));
        assert!(!scene.replaces_scenery(false));
        let explicit = parse(&strings(&["--world=transparent", "--opacity=0.3"]));
        assert_eq!(Backdrop::merge(&flat_settings, &explicit).section(&background()).alpha, Some(0.3));
    }

    /// Mirrors `rendering_defaults_smoke.gd` L24-64: default #282c34 at 0.85,
    /// alpha 0.35, custom #123456, platform world_background tinting, and
    /// native window transparency toggling when background_blur is off.
    #[test]
    fn rendering_defaults_background_alpha_custom_color_and_native_window_transparency() {
        use gpui::WindowBackgroundAppearance;
        use graffitty_client_config::config::WindowSection;

        let decode_straight_rgb = |fill: gpui::Rgba| -> [u8; 3] {
            let alpha = fill.a;
            let channel = |c: f32| {
                let s = if alpha > 0. && alpha < 1. {
                    let premul = crate::framing::srgb_decode(c * alpha);
                    crate::framing::srgb_encode(premul / alpha)
                } else {
                    c
                };
                (s * 255.).round() as u8
            };
            [channel(fill.r), channel(fill.g), channel(fill.b)]
        };

        // Default terminal background: #282c34 at alpha 0.85.
        let default_bg = BackgroundSection::default();
        let default_fill = crate::terminal_background(&default_bg);
        assert!((default_fill.a - 0.85).abs() < 1e-5);
        for (actual, want) in decode_straight_rgb(default_fill).into_iter().zip([0x28, 0x2c, 0x34]) {
            assert!(actual.abs_diff(want) <= 1, "default RGB {actual} vs {want}");
        }

        // Alpha 0.35 preserves #282c34 base color while updating opacity.
        let low_alpha: BackgroundSection = serde_json::from_value(serde_json::json!({"alpha": 0.35})).unwrap();
        let low_fill = crate::terminal_background(&low_alpha);
        assert!((low_fill.a - 0.35).abs() < 1e-5);
        for (actual, want) in decode_straight_rgb(low_fill).into_iter().zip([0x28, 0x2c, 0x34]) {
            assert!(actual.abs_diff(want) <= 1, "0.35 alpha RGB {actual} vs {want}");
        }

        // Custom user color #123456 overrides default at both default 0.85 and opaque 1.0 alpha.
        let custom_bg: BackgroundSection = serde_json::from_value(serde_json::json!({"color": "#123456"})).unwrap();
        let custom_fill = crate::terminal_background(&custom_bg);
        assert!((custom_fill.a - 0.85).abs() < 1e-5);
        for (actual, want) in decode_straight_rgb(custom_fill).into_iter().zip([0x12, 0x34, 0x56]) {
            assert!(actual.abs_diff(want) <= 1, "custom RGB {actual} vs {want}");
        }
        let custom_opaque: BackgroundSection =
            serde_json::from_value(serde_json::json!({"color": "#123456", "alpha": 1.0})).unwrap();
        assert_eq!(crate::terminal_background(&custom_opaque), gpui::rgb(0x123456));

        // world_background matches terminal_background on desktop and tints #3b4452 on mobile.
        for bg in [&default_bg, &low_alpha, &custom_bg] {
            let world = crate::world_background(bg, &Backdrop::default());
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            assert_eq!(world, crate::terminal_background(bg));
            #[cfg(any(target_os = "ios", target_os = "android"))]
            {
                let mut mobile = bg.clone();
                mobile.color = Some(serde_json::from_value(serde_json::json!("#3b4452")).unwrap());
                let expected = crate::terminal_background(&mobile);
                #[cfg(target_os = "android")]
                assert_eq!(world, crate::android_world_fill(expected));
                #[cfg(target_os = "ios")]
                assert_eq!(world, expected);
            }
        }

        // With background_blur = false, native window appearance switches between Transparent and Opaque.
        let no_blur = WindowSection { background_blur: Some(false), ..Default::default() };
        assert!(!crate::window_blur(Some(&no_blur)));
        assert_eq!(
            crate::background_appearance(0.85, false, Some(&no_blur), &Backdrop::default()),
            WindowBackgroundAppearance::Transparent,
        );
        assert_eq!(
            crate::background_appearance(0.35, false, Some(&no_blur), &Backdrop::default()),
            WindowBackgroundAppearance::Transparent,
        );
        assert_eq!(
            crate::background_appearance(1.0, false, Some(&no_blur), &parse(&strings(&["--world=transparent"]))),
            WindowBackgroundAppearance::Transparent,
        );
        assert_eq!(
            crate::background_appearance(1.0, false, Some(&no_blur), &Backdrop::default()),
            WindowBackgroundAppearance::Opaque,
        );
    }

    /// Mirrors `world_background_smoke.gd` opacity/color and wallpaper alpha
    /// configuration contracts: `opacity = 0.0` and `1.0` match exact sRGB/alpha
    /// and window transparency, and a wallpaper with `--opacity=0.4` clears the
    /// world fill so opacity applies once on the wallpaper element.
    #[test]
    fn world_background_opacity_endpoints_and_single_wallpaper_opacity() {
        use gpui::WindowBackgroundAppearance;
        use graffitty_client_config::config::WindowSection;

        let bg = background();
        let no_blur = WindowSection { background_blur: Some(false), ..Default::default() };

        for (opacity_arg, opacity) in [("0.0", 0.0_f32), ("1.0", 1.0)] {
            let backdrop = parse(&strings(&[
                "--world=color",
                "--bg=#4d80cc",
                &format!("--opacity={opacity_arg}"),
            ]));
            let fill = crate::world_background(&bg, &backdrop);
            let appearance = crate::background_appearance(fill.a, false, Some(&no_blur), &backdrop);
            assert_eq!(backdrop.translucent(), opacity < 1.0, "opacity={opacity}");
            assert_eq!(
                appearance,
                if opacity < 1.0 {
                    WindowBackgroundAppearance::Transparent
                } else {
                    WindowBackgroundAppearance::Opaque
                },
                "opacity={opacity}",
            );
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            {
                let src_srgb = [0x4d_u8 as f32 / 255., 0x80_u8 as f32 / 255., 0xcc_u8 as f32 / 255.];
                assert!((fill.a - opacity).abs() < 1e-5, "opacity={opacity} alpha={}", fill.a);
                for (actual_ch, src_ch) in [fill.r, fill.g, fill.b].into_iter().zip(src_srgb) {
                    let premul_srgb = actual_ch * fill.a;
                    let expected =
                        crate::framing::srgb_encode(crate::framing::srgb_decode(src_ch) * opacity);
                    assert!(
                        (premul_srgb - expected).abs() < 0.012,
                        "opacity={opacity}: premul sRGB {premul_srgb} vs expected {expected}",
                    );
                }
            }
        }

        // Translucent wallpaper with window opacity 0.4 clears the world fill
        // (alpha 0) so window opacity multiplies the image alpha once.
        let directory = tempfile::tempdir().unwrap();
        let image = directory.path().join("translucent.png");
        std::fs::write(&image, b"png").unwrap();
        let wallpaper = parse(&[format!("--wallpaper={}", image.display()), "--opacity=0.4".into()]);
        assert!(wallpaper.translucent());
        assert_eq!(wallpaper.section(&bg).alpha, Some(0.));
        assert_eq!(crate::world_background(&bg, &wallpaper).a, 0.);
        assert!((wallpaper.image_opacity(&bg) - 0.4).abs() < 1e-6);
        assert!(wallpaper.wallpaper(&bg).is_some());
        assert_eq!(
            crate::background_appearance(0., false, Some(&no_blur), &wallpaper),
            WindowBackgroundAppearance::Transparent,
        );
    }
}
