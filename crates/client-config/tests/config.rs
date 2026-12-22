use graffitty_client_config::bindings::{Action, Platform, Shortcut};
use graffitty_client_config::config::*;
use std::path::{Path, PathBuf};

fn doc(source: &str) -> toml::Table {
    parse(
        source,
        Path::new("/cfg/client.toml"),
        &Dirs::home("/home/u"),
    )
    .unwrap()
}
fn error(source: &str) -> String {
    parse(source, Path::new("/cfg/client.toml"), &Dirs::default()).unwrap_err()
}

#[test]
fn blank_font_paths_stay_unset_when_resolving_relative_paths() {
    let base = doc("[terminal]\nfont_regular_path = 'Regular.ttf'\nfont_bold_path = 'Bold.ttf'");
    let clear = doc("[terminal]\nfont_regular_path = '   '");
    assert!(
        resolve_documents(vec![base, clear], Platform::Linux)
            .unwrap_err()
            .contains("font_regular_path")
    );
    let blank_style = doc("[terminal]\nfont_bold_path = '   '");
    resolve_documents(vec![blank_style], Platform::Linux).unwrap();
}

#[test]
fn desktop_ui_scale_accepts_auto_or_a_fixed_factor() {
    for (value, expected) in [("'auto'", UiScale::Auto), ("2", UiScale::Fixed(2.0)), ("1.25", UiScale::Fixed(1.25))] {
        let document = doc(&format!("[window]\nui_scale = {value}"));
        let resolved = resolve_documents(vec![document], Platform::Windows).unwrap();
        assert_eq!(resolved.settings.window.unwrap().ui_scale, Some(expected));
    }
    for value in ["0", "-1", "nan", "inf", "1e100", "1e-100", "'1.5'", "'automatic'", "true"] {
        error(&format!("[window]\nui_scale = {value}"));
    }
}

#[test]
fn linux_window_decorations() {
    for (value, expected) in [("client", WindowDecorations::Client), ("system", WindowDecorations::System)] {
        let resolved = resolve_documents(vec![doc(&format!("[window]\ndecorations = '{value}'"))], Platform::Linux).unwrap();
        assert_eq!(resolved.settings.window.unwrap().decorations, Some(expected));
    }
    error("[window]\ndecorations = 'auto'");
    error("[window]\ndecorations = 'borderless'");
}

#[test]
fn documented_example_resolves() {
    let resolved = resolve_documents(
        vec![doc(r##"
        language = "ko"
        [world]
        path = "~/worlds/bistro"
        [window]
        max_fps = 120
        macos.blur_radius = 30
        windows.blur_material = "mica"
        [tiling]
        enabled = false
        gap = 4
        [terminal]
        font_size = 18
        font_regular_path = "fonts/Mono.ttf"
        foreground = "#eeeeee"
        selection_foreground = "none"
        palette_overrides = { "17" = "#123456" }
        symbol_maps = [{ first = 0xE000, last = 0xF8FF, family = "Symbols Nerd Font" }]
        [terminal.background]
        alpha = 0.9
        [effects.terminal.cursor_trail]
        style = "smear"
        decay = [0.1, 0.5]
        [prefix]
        key = { macos = "Cmd+A", linux = "Ctrl+Shift+A" }
        [bindings]
        NewTab = ["CmdOrCtrl+T", "Prefix+C"]
        [[menu.items]]
        label = "View::World::Bistro"
        action = "SwitchWorld"
        path = "~/worlds/bistro"
        os = ["macos"]
        [[menu.items]]
        label = "Shell::Work Browser"
        action = "NewChromium"
        profile = "work"
        [[rules]]
        event = "app_changed"
        app = ["nvim"]
        action = "SettleEffects"
        include = ["typing"]
    "##)],
        Platform::Linux,
    )
    .unwrap();
    let terminal = resolved.settings.terminal.as_ref().unwrap();
    assert_eq!(
        terminal.font_regular_path.as_deref(),
        Some("/cfg/fonts/Mono.ttf")
    );
    assert_eq!(
        resolved.settings.world.unwrap().path.as_deref(),
        Some("/home/u/worlds/bistro")
    );
    assert_eq!(
        resolved.menu.as_ref().unwrap().len(),
        1,
        "macOS-only entries are filtered out"
    );
    assert_eq!(resolved.rules.unwrap().len(), 1);
    assert_eq!(
        resolved.bindings.prefix,
        Shortcut::parse("Ctrl+Shift+A", Platform::Linux)
            .unwrap()
            .chord
    );
    assert_eq!(
        resolved
            .bindings
            .action_for(&Shortcut::parse("Ctrl+T", Platform::Linux).unwrap()),
        Some(Action::NewTab)
    );
    let mac = resolve_documents(vec![doc("[[menu.items]]\nlabel='View::World::Bistro'\naction='SwitchWorld'\npath='~/c'\nos=['macos']")], Platform::Macos).unwrap();
    assert_eq!(mac.menu.unwrap()[0].path.as_deref(), Some("/home/u/c"));
}

#[test]
fn stdpath_placeholders_expand_in_path_fields() {
    let dirs = Dirs {
        home: Some("/home/u".into()),
        config: Some("/xdg/config/graffitty".into()),
        data: Some("/xdg/data/graffitty".into()),
        cache: Some("/xdg/cache/graffitty".into()),
        state: Some("/xdg/state/graffitty".into()),
    };
    let table = parse(
        "[world]\npath = '%(data)/worlds/bistro'\n\
         [power]\nbattery_world = 'bistro'\nexternal_world = '%(cache)/w'\n\
         [sounds]\ndone = '%(config)/done.ogg'\nblocked = '%(state)'\n\
         [terminal]\nfont_regular_path = '%(data)/fonts/Mono.ttf'\n\
         [[menu.items]]\nlabel = 'View::World::Bistro'\naction = 'SwitchWorld'\npath = '%(data)/worlds/bistro'",
        Path::new("/cfg/client.toml"),
        &dirs,
    )
    .unwrap();
    assert_eq!(table["world"]["path"].as_str(), Some("/xdg/data/graffitty/worlds/bistro"));
    assert_eq!(table["power"]["battery_world"].as_str(), Some("bistro"), "a world id is not a path");
    assert_eq!(table["power"]["external_world"].as_str(), Some("/xdg/cache/graffitty/w"));
    assert_eq!(table["sounds"]["done"].as_str(), Some("/xdg/config/graffitty/done.ogg"));
    assert_eq!(table["sounds"]["blocked"].as_str(), Some("/xdg/state/graffitty"));
    assert_eq!(table["terminal"]["font_regular_path"].as_str(), Some("/xdg/data/graffitty/fonts/Mono.ttf"));
    assert_eq!(table["menu"]["items"][0]["path"].as_str(), Some("/xdg/data/graffitty/worlds/bistro"));
    for (path, message) in [
        ("%(temp)/w", "unknown placeholder %(temp)"),
        ("%(data", "unterminated"),
        ("%(data)worlds", "followed by /"),
        ("%(data)/", "followed by /"),
    ] {
        let error = parse(&format!("[world]\npath = '{path}'"), Path::new("/cfg/client.toml"), &dirs).unwrap_err();
        assert!(error.contains(message), "{path}: {error}");
    }
    let error = parse("[world]\npath = '%(data)/w'", Path::new("/cfg/client.toml"), &Dirs::home("/home/u")).unwrap_err();
    assert!(error.contains("data directory is unknown"), "{error}");
    assert_eq!(
        Dirs::home("/home/u").expand("~user/w").unwrap(),
        "~user/w",
        "only ~ and ~/ name the home directory"
    );
    assert_eq!(
        Dirs::home("C:/Users/u").expand("~/worlds/w").unwrap(),
        "C:/Users/u/worlds/w",
        "the path keeps its / on Windows too"
    );
}

#[test]
fn rejects_unknown_keys_types_colors_and_enumerations() {
    for source in [
        "[chromium]\nenabled = true",
        "[filetree]\nenabled = true",
        "[remote]\nenabled = true",
        "unknown = 1",
        "[terminal]\nfont_size = '18'",
        "[terminal]\nfont_sise = 18",
        "[terminal]\nforeground = 'white'",
        "[terminal]\nforeground = '#12345'",
        "[terminal]\ncursor_shape = 'triangle'",
        "[terminal]\npalette = ['#000000']",
        "[terminal]\npalette_overrides = { '256' = '#000000' }",
        "[terminal]\nkey_bindings = []",
        "[window]\nwindows.blur_material = 'glass'",
        "[[menu.items]]\nlabel = 'Shell::X'\naction = 'new_tab'",
        "[[menu.items]]\nlabel = 'Shell'\naction = 'NewTab'",
        "[[menu.items]]\nlabel = 'Shell::X'\naction = 'SwitchWorld'",
        "[[menu.items]]\nlabel = 'Shell::X'\naction = 'NewTab'\npath = 'x'",
        "[[menu.items]]\nlabel = 'Shell::X'\naction = 'NewTab'\nshortcut = 'Ctrl+T'",
        "[[menu.items]]\nlabel = 'Shell::X'\naction = 'NewTab'\nos = ['darwin']",
        "[[menu.items]]\nlabel = 'Shell::X'\naction = 'NewTab'\nos = []",
        "[[menu.items]]\nlabel='A::B'\naction='NewTab'\n[[menu.items]]\nlabel='A::B::C'\naction='NewTab'",
        "[[rules]]\nevent = 'app_changed'\naction = 'DisableEffects'",
        "[[rules]]\nevent = 'active'\naction = 'SettleEffects'",
        "[[rules]]\nevent = 'app_changed'\naction = 'settle'",
        "[[rules]]\nevent = 'active'\naction = 'DisableEffects'\nexclude = ['spark']",
        "[bindings]\nNewTab = 'Primary+T'",
        "[[menu.items]]\nlabel = 'Shell::X'\naction = 'SendText'",
        "[[menu.items]]\nlabel = 'Shell::X'\naction = 'NewTab'\ntext = 'x'",
        "[[menu.items]]\nlabel = 'Shell::X'\naction = 'Ignore'",
        "[[menu.items]]\nlabel = 'View::Snow'\naction = 'SetWorldSetting'\nsetting = 'weather.kind'\nvalue = 'none'",
        "[[menu.items]]\nlabel = 'View::Snow'\naction = 'SetWorldSetting'\nworld = 'my-world'\nvalue = 'none'",
        "[[menu.items]]\nlabel = 'View::Snow'\naction = 'SetWorldSetting'\nworld = 'my-world'\nsetting = 'weather.kind'",
        "[[menu.items]]\nlabel = 'View::Snow'\naction = 'SetWorldSetting'\nworld = 'my-world'\nsetting = 'Weather.Kind'\nvalue = 'none'",
        "[[menu.items]]\nlabel = 'View::Snow'\naction = 'SetWorldSetting'\nworld = 'my-world'\nsetting = 'weather..kind'\nvalue = 'none'",
        "[[menu.items]]\nlabel = 'View::Snow'\naction = 'SetWorldSetting'\nworld = 'my-world'\nsetting = 'terminal.font_size'\nvalue = 20",
        "[[menu.items]]\nlabel = 'View::Snow'\naction = 'SetWorldSetting'\nworld = 'my-world'\nsetting = 'weather'\nvalue = { kind = 'none' }",
        "[[menu.items]]\nlabel = 'View::Snow'\naction = 'NewTab'\nsetting = 'weather.kind'",
        "[[menu.items]]\nlabel = 'View::Snow'\naction = 'NewTab'\nworld = ' '",
        "[[menu.items]]\nlabel='View::Snow'\naction='NewTab'\nworld='my-world'\n[[menu.items]]\nlabel='View::Snow'\naction='NewTab'",
    ] {
        let message = error(source);
        assert!(
            message.starts_with("/cfg/client.toml: "),
            "{source}: {message}"
        );
    }
}

#[test]
fn platform_scoped_duplicate_labels_are_allowed() {
    doc(
        "[[menu.items]]\nlabel='A::B'\naction='NewTab'\nos=['macos']\n[[menu.items]]\nlabel='A::B'\naction='NewWindow'\nos=['linux','windows']",
    );
}

#[test]
fn overlays_merge_tables_and_replace_bindings_per_action() {
    let first = doc(
        "[terminal]\nfont_size = 18\nligatures = false\n[bindings]\nNewTab = { macos = 'Cmd+T', linux = 'Ctrl+T' }\nFocusLeft = 'Alt+H'",
    );
    let second = doc("[terminal]\nfont_size = 20\n[bindings]\nNewTab = { macos = 'Cmd+Y' }");
    let linux = resolve_documents(vec![first.clone(), second.clone()], Platform::Linux).unwrap();
    let terminal = linux.settings.terminal.unwrap();
    assert_eq!(
        (terminal.font_size, terminal.ligatures),
        (Some(20), Some(false))
    );
    let key = |text| Shortcut::parse(text, Platform::Linux).unwrap();
    assert_eq!(
        linux.bindings.action_for(&key("Ctrl+T")),
        None,
        "the later NewTab value replaced the earlier OS map"
    );
    assert_eq!(
        linux.bindings.action_for(&key("Ctrl+Shift+T")),
        Some(Action::NewTab),
        "Linux falls back to defaults"
    );
    assert_eq!(
        linux.bindings.action_for(&key("Alt+H")),
        Some(Action::FocusLeft)
    );
}

#[test]
fn missing_and_unreadable_files_report_their_path() {
    let missing = PathBuf::from("/nonexistent/graffitty/client.toml");
    assert!(
        load(&[missing], Platform::Linux, &Dirs::default())
            .unwrap_err()
            .contains("/nonexistent/graffitty/client.toml")
    );
}

#[test]
fn defaults_resolve_without_conflicts_on_every_platform() {
    for platform in Platform::ALL {
        let resolved = resolve_documents(vec![], platform).unwrap();
        assert!(resolved.menu.is_none() && resolved.rules.is_none());
        assert!(!resolved.bindings.shortcuts_for(Action::NewTab).is_empty());
    }
}

#[test]
fn world_tables_are_opaque_and_layer() {
    let first = doc(
        "[worlds.flat-3d.terminal_window]\nblur_radius = 8\npadding = [1, 2, 3, 4]\n[worlds.some-plugin]\nanything = { nested = true }\nlevels = 3",
    );
    let second = doc("[worlds.flat-3d.terminal_window]\nblur_radius = 4");
    let resolved = resolve_documents(vec![first, second], Platform::Linux).unwrap();
    let worlds = resolved.settings.worlds.unwrap();
    let window = &worlds["flat-3d"]["terminal_window"];
    assert_eq!(window["blur_radius"].as_integer(), Some(4));
    assert_eq!(
        window["padding"].as_array().unwrap().len(),
        4,
        "later files merge key by key"
    );
    assert_eq!(
        worlds["some-plugin"]["levels"].as_integer(),
        Some(3),
        "unknown worlds' tables pass through"
    );
    for source in ["[worlds]\nflat = 1", "[worlds.'../x']\na = 1"] {
        parse(source, Path::new("/c.toml"), &Dirs::default()).unwrap();
    }
    assert!(parse("worlds = 1", Path::new("/c.toml"), &Dirs::default()).is_err());
}

#[test]
fn send_text_menu_entries_keep_their_text() {
    let resolved = resolve_documents(
        vec![doc(
            "[[menu.items]]\nlabel = 'Edit::Home'\naction = 'SendText'\ntext = \"\\u0001\"",
        )],
        Platform::Linux,
    )
    .unwrap();
    assert_eq!(resolved.menu.unwrap()[0].text.as_deref(), Some("\u{1}"));
}

#[test]
fn effect_profiles_use_inline_settings_and_validate_names() {
    let resolved = resolve_documents(
        vec![
            doc("[effects]\nprofile = 'calm'"),
            doc("[effects.profiles.calm.camera]\ndrift_px = 7.0\n[effects.profiles.home.camera]\nzoom = 1.2"),
        ],
        Platform::Macos,
    )
    .unwrap();
    let effects = resolved.settings.effects.unwrap();
    assert_eq!(effects.profile.as_deref(), Some("calm"));
    let profiles = effects.profiles.unwrap();
    assert_eq!(profiles["calm"].camera.as_ref().unwrap().drift_px, Some(7.0));
    assert_eq!(profiles["home"].camera.as_ref().unwrap().zoom, Some(1.2));
    for builtin in BUILTIN_EFFECT_PROFILES {
        let source = format!("[effects]\nprofile = '{builtin}'");
        resolve_documents(vec![doc(&source)], Platform::Linux).unwrap();
    }
    for source in [
        "[effects.profiles.mild.camera]\nzoom = 1.2",
        "[effects.profiles.My.camera]\nzoom = 1.2",
        "[effects.profiles]\ncalm = ''",
        "[effects]\nprofiles = { calm = 1 }",
        "[effects]\nunknown = 1",
    ] {
        assert!(error(source).starts_with("/cfg/client.toml: "), "{source}");
    }
    let missing = resolve_documents(vec![doc("[effects]\nprofile = 'nope'")], Platform::Linux);
    assert!(missing.unwrap_err().contains("effects.profile"));
}

#[test]
fn touch_defaults_keep_the_shipped_strip_and_buttons() {
    let touch = resolve_documents(vec![], Platform::Android).unwrap().settings.touch;
    assert_eq!(touch.keys.unwrap(), DEFAULT_TOUCH_KEYS.map(TouchKey::Key).to_vec());
    assert_eq!(touch.buttons.unwrap(), DEFAULT_TOUCH_BUTTONS.to_vec());
    assert_eq!(touch.scroll_fingers, Some(1), "One finger scrolls a terminal");
}

#[test]
fn touch_strip_ends_in_forward_delete_then_backspace() {
    assert!(DEFAULT_TOUCH_KEYS.ends_with(&[TouchKeyName::PageDown, TouchKeyName::Delete, TouchKeyName::Backspace]));
    let touch = resolve_documents(vec![doc("[touch]\nkeys = [\"backspace\", \"delete\"]\n")], Platform::Android)
        .unwrap()
        .settings
        .touch;
    assert_eq!(touch.keys.unwrap(), vec![TouchKey::Key(TouchKeyName::Backspace), TouchKey::Key(TouchKeyName::Delete)]);
}

#[test]
fn touch_lists_choose_order_and_action_keys() {
    let touch = resolve_documents(
        vec![doc(r#"
[touch]
keys = ["ctrl", "escape", { label = "⌃A", action = "TogglePrefix" }, { label = "|", action = "SendText", text = "|" }]
buttons = ["microphone"]
"#)],
        Platform::Android,
    )
    .unwrap()
    .settings
    .touch;
    let keys = touch.keys.unwrap();
    assert_eq!(keys[0], TouchKey::Key(TouchKeyName::Ctrl));
    assert_eq!(keys[1], TouchKey::Key(TouchKeyName::Escape));
    assert!(matches!(&keys[2], TouchKey::Action(a) if a.action == Action::TogglePrefix && a.label == "⌃A" && a.text.is_none()));
    assert!(matches!(&keys[3], TouchKey::Action(a) if a.action == Action::SendText && a.text.as_deref() == Some("|")));
    assert_eq!(touch.buttons.unwrap(), vec![TouchButton::Microphone]);
    // One list omitted keeps that list's defaults; an empty list removes everything.
    let touch = resolve_documents(vec![doc("[touch]\nbuttons = []\n")], Platform::Android).unwrap().settings.touch;
    assert_eq!(touch.keys.unwrap().len(), DEFAULT_TOUCH_KEYS.len());
    assert!(touch.buttons.unwrap().is_empty());
}

#[test]
fn touch_rejects_unknown_duplicate_and_unsupported_entries() {
    // Schema errors surface while parsing a document; list rules while resolving.
    let reject = |source: &str| match parse(source, Path::new("/cfg/client.toml"), &Dirs::default()) {
        Err(error) => error,
        Ok(table) => resolve_documents(vec![table], Platform::Android).unwrap_err(),
    };
    assert!(reject("[touch]\nkeys = [\"meta\"]\n").contains("unknown touch key \"meta\""), "{}", reject("[touch]\nkeys = [\"meta\"]\n"));
    assert!(reject("[touch]\nkeys = [\"ctrl\", \"ctrl\"]\n").contains("touch.keys lists ctrl twice"));
    assert!(reject("[touch]\nbuttons = [\"keyboard\", \"keyboard\"]\n").contains("touch.buttons lists keyboard twice"));
    assert!(reject("[touch]\nbuttons = [\"monitor\"]\n").contains("monitor"));
    assert!(reject("[touch]\nscroll_fingers = 2\n").contains("use 1 or 3"));
    assert!(reject("[touch]\nkeys = [{ label = \"x\", action = \"SendText\" }]\n").contains("SendText requires a nonempty text"));
    assert!(reject("[touch]\nkeys = [{ label = \"x\", action = \"Agents\", text = \"a\" }]\n").contains("only SendText has one"));
    assert!(reject("[touch]\nkeys = [{ label = \" \", action = \"Agents\" }]\n").contains("nonempty label"));
    assert!(reject("[touch]\nkeys = [{ label = \"x\", action = \"OpenPanel\" }]\n").contains("cannot be a touch key"));
    assert!(reject("[touch]\nkeys = [{ label = \"x\", action = \"Nope\" }]\n").contains("touch key"));
    assert!(reject("[touch]\nhold = true\n").contains("hold"));
}

#[test]
fn adaptive_group_overlays_preserve_other_relations_and_validate_each_limit() {
    let base = doc("[effects.camera.adaptive_group]\nmain_view = true\nfiletree = 0.25");
    let overlay = doc("[effects.camera.adaptive_group]\ngraph = 0.4\nchromium = true");
    let disable = doc("[effects.camera.adaptive_group]\nfiletree = false");
    for (layers, expected) in [
        (vec![base.clone(), overlay.clone()], EffectGroupLimit::Gap(0.25)),
        (vec![base, overlay, disable], EffectGroupLimit::Enabled(false)),
    ] {
        let settings = resolve_documents(layers, Platform::Linux).unwrap().settings;
        let groups = settings.effects.unwrap().tuning().camera.unwrap().adaptive_group.unwrap();
        assert_eq!(groups["filetree"], expected);
        assert_eq!(groups["graph"], EffectGroupLimit::Gap(0.4));
        assert_eq!(groups["chromium"], EffectGroupLimit::Enabled(true));
        assert_eq!(groups["main_view"], EffectGroupLimit::Enabled(true));
    }
    for invalid in ["hologram = 0.3", "filetree = 'near'", "filetree = -0.1", "filetree = nan"] {
        assert!(!error(&format!("[effects.camera.adaptive_group]\ngraph = 0.4\n{invalid}")).is_empty());
    }
}

#[test]
fn effect_tuning_normalizes_and_rejects_invalid_settings() {
    let source = "[effects.camera]\nzoom = 1.8\nzoom_mode = 'typing'\n[effects.sheet]\nripple = 1.5\n[effects.splash]\nscale = 2.5";
    let resolved = resolve_documents(vec![doc(source)], Platform::Linux).unwrap();
    let effects = resolved.settings.effects.unwrap();
    let options = effects.tuning().options();
    assert!(options.iter().any(|(section, key, value)| section == "state.typing" && key == "camera.zoom" && value == &serde_json::json!(1.8)));
    assert!(options.iter().any(|(section, key, value)| section == "scene.typing" && key == "splash_scale" && value == &serde_json::json!(2.5)));
    for source in [
        "[effects.weather]\nkind = 'snow'",
        "[effects.camera]\nzoom = -1.0",
        "[effects.camera]\nzoom_mode = 'wrong'",
        "[effects.camera.adaptive_group]\nmain_view = 0.5",
        "[effects.camera.adaptive_group]\nfiletree = 2.0",
        "[effects.profiles.calm.camera]\ndrift_px = -3.0",
        "[effects.profiles]\ncalm = 'calm.conf'",
    ] { assert!(!error(source).is_empty(), "{source}"); }
    for options in effects.profile_options().values() { assert!(!options.is_empty()); }
}

#[test]
fn world_setting_entries_are_scoped_to_their_world() {
    let resolved = resolve_documents(
        vec![doc(r#"
        [[menu.items]]
        label = "View::Weather::Off"
        action = "SetWorldSetting"
        world = "my-world"
        setting = "weather.kind"
        value = "none"

        [[menu.items]]
        label = "View::Weather::Off"
        action = "SetWorldSetting"
        world = "other-world"
        setting = "rain.enabled"
        value = false

        [[menu.items]]
        label = "View::Weather::Heavy"
        action = "SetWorldSetting"
        world = "my-world"
        setting = "weather.intensity"
        value = 3.5
        "#)],
        Platform::Macos,
    )
    .unwrap();
    let menu = resolved.menu.unwrap();
    assert_eq!(menu.len(), 3);
    assert_eq!(menu[0].world.as_deref(), Some("my-world"));
    assert_eq!(menu[0].setting.as_deref(), Some("weather.kind"));
    assert_eq!(menu[0].value, Some(toml::Value::String("none".into())));
    assert_eq!(menu[1].value, Some(toml::Value::Boolean(false)));
    assert_eq!(menu[2].value, Some(toml::Value::Float(3.5)));
    let item = serde_json::to_value(&menu[0]).unwrap();
    assert_eq!(item["action"], "SetWorldSetting");
    assert_eq!(item["world"], "my-world");
    assert_eq!(item["value"], "none");
}

#[test]
fn switching_builtin_profiles_restores_authored_light_and_removes_unauthored_zoom() {
    use graffitty_client_config::config::{EffectProfilesSection as Effects, ProfileOverlay as Overlay};
    let mut world: Effects = toml::from_str("[lighting]\nstrength = 0.9").unwrap();
    let mut applied = Overlay::default();
    let presets = world.named_profiles();
    for (name, strength, zoom) in [("exaggerated", 1.8, 2.), ("mild", 0.6, 1.15)] {
        world.select_profile(&mut applied, Some(&presets[name]));
        assert_eq!(world.lighting.as_ref().unwrap().strength, Some(strength));
        assert_eq!(world.camera.as_ref().unwrap().zoom, Some(zoom));
    }
    world.select_profile(&mut applied, None);
    assert_eq!(world.lighting.as_ref().unwrap().strength, Some(0.9));
    assert_eq!(world.camera.as_ref().and_then(|camera| camera.zoom), None);
}

#[test]
fn choosing_a_profile_restores_only_the_keys_the_last_one_replaced() {
    use graffitty_client_config::config::{EffectProfilesSection, ProfileOverlay};
    let mut fx: EffectProfilesSection = toml::from_str("[camera]\nzoom = 1.3\ndecay = 4.0").unwrap();
    let mut overlay = ProfileOverlay::default();
    let profiles = fx.named_profiles();
    fx.select_profile(&mut overlay, profiles.get("mild"));
    assert_eq!(fx.camera.as_ref().unwrap().zoom, Some(1.15));
    // An Effects… edit to a key mild left alone, then World Default.
    fx.camera.as_mut().unwrap().overscroll = Some(0.5);
    fx.select_profile(&mut overlay, None);
    let camera = fx.camera.as_ref().unwrap();
    assert_eq!((camera.zoom, camera.decay, camera.overscroll), (Some(1.3), Some(4.0), Some(0.5)));
    assert_eq!(camera.drift_px, None, "a key the profile added is removed again");
}

#[test]
fn world_folder_id_names_the_last_folder() {
    use graffitty_client_config::world_folder_id;
    for path in ["/w/bistro", "~/worlds/bistro/", "C:\\w\\bistro\\", "a\\b/bistro", "%(data)/worlds/bistro"] {
        assert_eq!(world_folder_id(path), Some("bistro"), "{path}");
    }
    for path in ["bistro", "flat-2d", "", "/w/bistro.pck", "/w/Bistro.PCK/", "/w/../bistro", "/w/bistro/..", "/w/.", "/", "\\"] {
        assert_eq!(world_folder_id(path), None, "{path}");
    }
}

#[test]
fn world_inputs_reject_pck_files_and_keep_ids() {
    for (source, key) in [
        ("[world]\npath = '~/worlds/bistro.pck'", "world.path"),
        ("[world]\npath = 'C:\\\\w\\\\Bistro.PCK'", "world.path"),
        ("[power]\nbattery_world = 'bistro.pck'", "power.battery_world"),
        ("[power]\nexternal_world = '%(data)/w.pck/'", "power.external_world"),
        (
            "[[menu.items]]\nlabel = 'View::World::Bistro'\naction = 'SwitchWorld'\npath = '~/w/bistro.pck'",
            "menu item \"View::World::Bistro\": path",
        ),
    ] {
        let message = error(source);
        assert!(message.contains(key) && message.contains("not a .pck file"), "{source}: {message}");
    }
    let table = doc(
        "[world]\npath = 'flat-2d'\n\
         [power]\nbattery_world = 'bistro'\nexternal_world = '~/worlds/harbor-town/'\n\
         [[menu.items]]\nlabel = 'View::World::Bistro'\naction = 'SwitchWorld'\npath = 'bistro'",
    );
    assert_eq!(table["world"]["path"].as_str(), Some("flat-2d"));
    assert_eq!(table["power"]["battery_world"].as_str(), Some("bistro"));
    assert_eq!(table["power"]["external_world"].as_str(), Some("/home/u/worlds/harbor-town/"));
    assert_eq!(table["menu"]["items"][0]["path"].as_str(), Some("bistro"));
}

#[test]
fn layered_world_paths_resolve_beside_the_file_that_sets_them() {
    let dirs = Dirs::home("/home/u");
    let first = parse(
        "[world]\npath = './worlds/garden'\nruntime_dirs = ['old', '~/keep']\n\
         [power]\nbattery_world = 'bistro'\nexternal_world = '../shared/moon/'\n\
         [[menu.items]]\nlabel = 'View::World::Ocean'\naction = 'SwitchWorld'\npath = 'menu worlds/ocean'",
        Path::new("/first/client.toml"),
        &dirs,
    )
    .unwrap();
    let next = parse(
        "[world]\nruntime_dirs = ['local worlds']",
        Path::new("/next/extra.toml"),
        &dirs,
    )
    .unwrap();
    let resolved = resolve_documents(vec![first.clone(), next], Platform::Linux).unwrap();
    let world = resolved.settings.world.unwrap();
    assert_eq!(world.path.as_deref(), Some("/first/./worlds/garden"));
    // A later list replaces the earlier one; it is never appended.
    assert_eq!(world.runtime_dirs.unwrap(), ["/next/local worlds"]);
    let power = resolved.settings.power.unwrap();
    assert_eq!(power.battery_world.as_deref(), Some("bistro"), "ids stay ids");
    assert_eq!(power.external_world.as_deref(), Some("/first/../shared/moon/"));
    assert_eq!(resolved.menu.unwrap()[0].path.as_deref(), Some("/first/menu worlds/ocean"));

    // A later file without runtime_dirs keeps the earlier roots.
    let id_only = parse("[world]\npath = 'bistro'", Path::new("/third/client.toml"), &dirs).unwrap();
    let world = resolve_documents(vec![first, id_only], Platform::Linux).unwrap().settings.world.unwrap();
    assert_eq!(world.path.as_deref(), Some("bistro"));
    assert_eq!(world.runtime_dirs.unwrap(), ["/first/old", "/home/u/keep"]);
}

#[test]
fn a_bare_config_file_name_resolves_paths_in_the_working_directory() {
    let cwd = std::env::current_dir().unwrap();
    let folder = |path: PathBuf| path.display().to_string().trim_end_matches(['/', '\\']).to_owned();
    let source = "[world]\npath = './w/garden'\nruntime_dirs = ['local']\n\
                  [terminal]\nfont_regular_path = 'Mono.ttf'";
    for (file, folder) in [("client.toml", folder(cwd.clone())), ("sub/client.toml", folder(cwd.join("sub")))] {
        let table = parse(source, Path::new(file), &Dirs::home("/home/u")).unwrap();
        assert_eq!(table["world"]["path"].as_str(), Some(format!("{folder}/./w/garden").as_str()), "{file}");
        assert_eq!(table["world"]["runtime_dirs"][0].as_str(), Some(format!("{folder}/local").as_str()), "{file}");
        assert_eq!(table["terminal"]["font_regular_path"].as_str(), Some(format!("{folder}/Mono.ttf").as_str()), "{file}");
    }
    #[cfg(windows)]
    {
        let table = parse("[world]\nruntime_dirs = ['D:worlds']", Path::new("/cfg/client.toml"), &Dirs::default()).unwrap();
        assert_eq!(table["world"]["runtime_dirs"][0].as_str(), Some("D:worlds"), "a drive is never placed under the file");
    }
}

#[test]
fn world_runtime_dirs_resolve_in_order_beside_their_own_file() {
    let dirs = Dirs {
        data: Some("/data".into()),
        ..Dirs::home("/home/u")
    };
    let first = doc("[world]\npath = 'garden'\nruntime_dirs = ['old']");
    let next = parse(
        "[world]\nruntime_dirs = ['~/art', '%(data)/worlds', 'local worlds']",
        Path::new("/next/client.toml"),
        &dirs,
    )
    .unwrap();
    let resolved = resolve_documents(vec![first, next], Platform::Linux).unwrap();
    let world = resolved.settings.world.unwrap();
    assert_eq!(world.path.as_deref(), Some("garden"));
    assert_eq!(
        world.runtime_dirs.unwrap(),
        ["/home/u/art", "/data/worlds", "/next/local worlds"]
    );
    let empty = doc("[world]\nruntime_dirs = []");
    let resolved = resolve_documents(vec![empty], Platform::Linux).unwrap();
    assert_eq!(resolved.settings.world.unwrap().runtime_dirs, Some(vec![]));
    for bad in [
        "42",
        "'one'",
        "['ok', 2]",
        "[' ']",
        "['folder.PCK/']",
        "['%(missing)/worlds']",
    ] {
        error(&format!("[world]\nruntime_dirs = {bad}"));
    }
}

#[test]
fn world_discovery_lists_direct_children_and_prefers_the_first_entry() {
    use graffitty_client_config::discover_worlds;
    use std::fs;
    let temp = std::env::temp_dir().join(format!(
        "graffitty-worlds-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&temp).unwrap();
    let first = temp.join("first root");
    let last = temp.join("last");
    for id in [
        "zoo",
        "garden",
        ".staging",
        "flat-2d",
        "flat-3d",
        "old.pck",
        "nested/child",
    ] {
        fs::create_dir_all(first.join(id)).unwrap();
        fs::write(first.join(id).join("init.lua"), "error('must never run')").unwrap();
    }
    fs::create_dir_all(first.join("orchard/init.lua")).unwrap();
    for id in ["garden", "orchard", "beach"] {
        fs::create_dir_all(last.join(id)).unwrap();
        fs::write(last.join(id).join("init.lua"), "").unwrap();
    }
    let roots = [
        first.clone(),
        temp.join("missing"),
        last.clone(),
        first.clone(),
    ];
    assert_eq!(
        discover_worlds(&roots, "init.lua"),
        [
            ("garden".into(), first.join("garden")),
            ("zoo".into(), first.join("zoo")),
            ("beach".into(), last.join("beach")),
            ("orchard".into(), last.join("orchard")),
        ]
    );
    let mut inspected = Vec::new();
    let accepted = graffitty_client_config::discover_worlds_with(&roots, &[], |id, path| {
        if id != "garden" || !path.is_dir() {
            return None;
        }
        inspected.push(path.to_owned());
        path.starts_with(&last).then_some("valid manifest")
    }, |_| {});
    assert_eq!(inspected, [first.join("garden"), last.join("garden")]);
    assert_eq!(accepted, [("garden".into(), last.join("garden"), "valid manifest")]);
    assert!(discover_worlds(&roots, "other.lua").is_empty());
    assert!(discover_worlds(&roots, "child/init.lua").is_empty());
    fs::remove_dir_all(temp).unwrap();
}

#[test]
fn stale_world_paths_leave_installed_and_bundled_copies_available() {
    use graffitty_client_config::world_folders;
    use std::fs;
    let temp = std::env::temp_dir().join(format!(
        "graffitty-world-fallback-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    let explicit = temp.join("custom/bistro");
    let installed = temp.join("installed");
    fs::create_dir_all(installed.join("bistro")).unwrap();
    fs::write(installed.join("bistro/init.lua"), "").unwrap();
    let mut config = resolve_documents(Vec::new(), Platform::Macos).unwrap();
    config.settings.world.get_or_insert_default().path = Some(explicit.display().to_string());
    let mut warnings = Vec::new();
    let folders = world_folders(&config, None, "init.lua", |w| warnings.push(w)).unwrap();
    assert!(!folders.contains_key("bistro"));
    assert_eq!(warnings.len(), 1);
    fs::create_dir_all(&explicit).unwrap();
    let folders = world_folders(&config, Some(installed.clone()), "init.lua", |_| {}).unwrap();
    assert_eq!(folders["bistro"], installed.join("bistro"));

    fs::write(explicit.join("init.lua"), "").unwrap();
    config.settings.power.get_or_insert_default().external_world =
        Some(installed.join("bistro").display().to_string());
    warnings.clear();
    let folders = world_folders(&config, None, "init.lua", |w| warnings.push(w)).unwrap();
    assert_eq!(folders["bistro"], explicit);
    assert_eq!(warnings.len(), 1);
    fs::remove_dir_all(temp).unwrap();
}

#[test]
fn configured_world_path_pins_only_its_own_world_without_exposing_siblings() {
    use graffitty_client_config::world_folders;
    use std::fs;
    let temp = std::env::temp_dir().join(format!(
        "graffitty-pinned-world-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let local = temp.join("local");
    let installed = temp.join("installed");
    for dir in [local.join("moon"), local.join("sibling"), installed.join("moon")] {
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("init.lua"), "").unwrap();
    }
    let mut config = resolve_documents(Vec::new(), Platform::Macos).unwrap();
    config.settings.world.get_or_insert_default().path =
        Some(format!("{}/", local.join("moon").display()));
    let mut warnings = Vec::new();
    let folders = world_folders(&config, Some(installed.clone()), "init.lua", |w| {
        warnings.push(w);
    })
    .unwrap();
    assert_eq!(folders.keys().cloned().collect::<Vec<_>>(), ["moon"]);
    assert_eq!(folders["moon"], local.join("moon"));
    assert!(!folders.contains_key("sibling"));
    assert!(warnings.is_empty());

    fs::remove_file(local.join("moon/init.lua")).unwrap();
    let folders = world_folders(&config, Some(installed.clone()), "init.lua", |w| {
        warnings.push(w);
    })
    .unwrap();
    assert_eq!(folders.keys().cloned().collect::<Vec<_>>(), ["moon"]);
    assert_eq!(folders["moon"], installed.join("moon"));
    assert_eq!(warnings.len(), 1);
    fs::remove_dir_all(temp).unwrap();
}

#[test]
fn preset_selection_paths_stay_intact_and_skip_explicit_world_folders() {
    use graffitty_client_config::{explicit_world_folders, world_folders, world_selection_base};
    use std::fs;
    for path in ["bistro/night", "harbor/dawn", "my-world/rain-2"] {
        assert!(world_selection_base(path).is_some(), "{path}");
    }
    for path in [
        "bistro",
        "/worlds/night",
        "./worlds/night",
        "../worlds/night",
        "~/night",
        "~user/night",
        ".worlds/night",
        "bistro/.night",
        "Worlds/Garden",
        "my_worlds/garden",
        "worlds/v1.0",
        "-bistro/night",
        "bistro/night-",
        "bistro/night.pck",
        "bistro/night\0",
        "worlds/night/",
        "a/b/night",
        "menu worlds/ocean",
        "C:\\w\\night",
    ] {
        assert_eq!(world_selection_base(path), None, "{path}");
    }
    let too_long = format!("bistro/{}", "a".repeat(49));
    assert_eq!(world_selection_base(&too_long), None);

    // Relative folder paths that cannot be valid manifest/preset IDs resolve beside client.toml.
    let non_preset = parse(
        "[world]\npath = 'Worlds/Garden'\n\
         [power]\nbattery_world = '.worlds/night'\nexternal_world = 'my_worlds/garden'\n\
         [[menu.items]]\nlabel = 'View::World::Custom'\naction = 'SwitchWorld'\npath = '%(data)/night'",
        Path::new("/nonexistent/client.toml"),
        &Dirs {
            data: Some(PathBuf::from("data")),
            ..Dirs::home("/home/u")
        },
    )
    .unwrap();
    let non_preset = resolve_documents(vec![non_preset], Platform::Linux).unwrap();
    assert_eq!(non_preset.settings.world.as_ref().and_then(|w| w.path.as_deref()), Some("/nonexistent/Worlds/Garden"));
    let non_preset_power = non_preset.settings.power.as_ref().unwrap();
    assert_eq!(non_preset_power.battery_world.as_deref(), Some("/nonexistent/.worlds/night"));
    assert_eq!(non_preset_power.external_world.as_deref(), Some("/nonexistent/my_worlds/garden"));
    assert_eq!(
        non_preset.menu.as_ref().unwrap()[0].path.as_deref(),
        Some("/nonexistent/data/night"),
        "expanded placeholders never turn into preset selections"
    );

    // Preset selections never probe CWD in explicit_world_folders or when config base is empty.
    let cwd_shaped = parse(
        "[world]\npath = 'crates/client-config'",
        Path::new("/"),
        &Dirs::default(),
    )
    .unwrap();
    let cwd_resolved = resolve_documents(vec![cwd_shaped], Platform::Linux).unwrap();
    assert_eq!(
        cwd_resolved.settings.world.as_ref().and_then(|w| w.path.as_deref()),
        Some("crates/client-config")
    );
    assert!(
        explicit_world_folders(&cwd_resolved).unwrap().is_empty(),
        "explicit_world_folders must never treat a preset selection as a CWD directory"
    );

    let table = parse(
        "[world]\npath = 'bistro/night'\n\
         [power]\nenabled = true\nbattery_world = 'harbor/dawn'\nexternal_world = 'bistro/night'\n\
         [[menu.items]]\nlabel = 'View::World::Bistro Night'\naction = 'SwitchWorld'\npath = 'bistro/night'",
        Path::new("/nonexistent/client.toml"),
        &Dirs::home("/home/u"),
    )
    .unwrap();
    let resolved = resolve_documents(vec![table], Platform::Linux).unwrap();
    assert_eq!(resolved.settings.world.as_ref().and_then(|w| w.path.as_deref()), Some("bistro/night"));
    let power = resolved.settings.power.as_ref().unwrap();
    assert_eq!(power.battery_world.as_deref(), Some("harbor/dawn"));
    assert_eq!(power.external_world.as_deref(), Some("bistro/night"));
    assert_eq!(resolved.menu.as_ref().unwrap()[0].path.as_deref(), Some("bistro/night"));
    assert!(explicit_world_folders(&resolved).unwrap().is_empty());
    let mut warnings = Vec::new();
    let folders = world_folders(&resolved, None, "init.lua", |w| warnings.push(w)).unwrap();
    assert!(folders.is_empty());
    assert!(warnings.is_empty(), "preset selections must not warn as incomplete folders: {warnings:?}");

    // An existing relative folder beside client.toml still resolves as a world folder.
    let temp = std::env::temp_dir().join(format!(
        "graffitty-world-preset-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    let garden = temp.join("worlds/garden");
    fs::create_dir_all(&garden).unwrap();
    fs::write(garden.join("init.lua"), "").unwrap();
    let table = parse(
        "[world]\npath = 'worlds/garden'",
        &temp.join("client.toml"),
        &Dirs::default(),
    )
    .unwrap();
    let resolved = resolve_documents(vec![table], Platform::Linux).unwrap();
    let expected = format!("{}/worlds/garden", temp.display().to_string().trim_end_matches(['/', '\\']));
    assert_eq!(resolved.settings.world.as_ref().and_then(|w| w.path.as_deref()), Some(expected.as_str()));
    assert_eq!(explicit_world_folders(&resolved).unwrap(), vec![PathBuf::from(&expected)]);
    fs::remove_dir_all(temp).unwrap();
}

#[test]
fn desktop_mic_and_dictation_shortcut_are_independent() {
    for platform in Platform::ALL {
        let defaults = resolve_documents(vec![], platform).unwrap();
        assert!(defaults.settings.dictation.desktop_mic);
        let keys = defaults.bindings.shortcuts_for(Action::ToggleDictation);
        match platform {
            Platform::Android | Platform::Ios => assert!(keys.is_empty()),
            _ => {
                let key = if platform == Platform::Macos { "Cmd+D" } else { "Ctrl+Shift+D" };
                assert_eq!(keys, &[Shortcut::parse(key, platform).unwrap()]);
            }
        }
        let hidden = resolve_documents(vec![doc("[dictation]\ndesktop_mic = false\n[bindings]\nToggleDictation = 'Alt+J'")], platform).unwrap();
        assert!(!hidden.settings.dictation.desktop_mic);
        assert_eq!(hidden.settings.touch, defaults.settings.touch);
        assert_eq!(hidden.bindings.shortcuts_for(Action::ToggleDictation), &[Shortcut::parse("Alt+J", platform).unwrap()]);
        let unbound = resolve_documents(vec![doc("[bindings]\nToggleDictation = []")], platform).unwrap();
        assert!(unbound.settings.dictation.desktop_mic);
        assert!(unbound.bindings.shortcuts_for(Action::ToggleDictation).is_empty());
    }
    error("[dictation]\ndesktop_mic = 'false'");
    error("[dictation]\ndesktop_mix = false");
}

#[test]
fn terminal_leader_sequences_key_tables_and_modal_bindings_validate_and_resolve() {
    let resolved = resolve_documents(
        vec![doc(
            r#"
            [terminal]
            leader = "Space"
            sequence_timeout_ms = 800
            key_sequences = [
              { keys = ["Leader", "F"], action = "search" },
              { keys = ["G", "G"], action = "scroll_top" },
              { keys = ["Leader", "T"], action = "activate_key_table:nav" },
            ]
            [terminal.key_tables.nav]
            one_shot = false
            timeout_ms = 2000
            bindings = [
              { key = "J", action = "scroll_page_down" },
              { key = "Escape", action = "pop_key_table" },
            ]
            sequences = [
              { keys = ["G", "G"], action = "scroll_top" },
            ]
            [terminal.modal_key_bindings]
            search = [{ key = "Ctrl+J", action = "next" }]
            copy_mode = [
              { key = "Ctrl+J", action = "down" },
              { key = "CmdOrCtrlShift+C", action = "unbound" },
            ]
            quick_select = [{ key = "Q", action = "cancel" }]
            "#,
        )],
        Platform::Linux,
    )
    .unwrap();
    let terminal = resolved.settings.terminal.unwrap();
    assert_eq!(terminal.leader.as_deref(), Some("Space"));
    assert_eq!(terminal.sequence_timeout_ms, Some(800));
    assert_eq!(terminal.key_sequences.as_ref().unwrap().len(), 3);
    assert!(!terminal.key_tables.as_ref().unwrap()["nav"].one_shot);
    assert_eq!(terminal.modal_key_bindings.as_ref().unwrap()["copy_mode"].len(), 2);

    // Overlays can define leader/table in one layer and reference them in a later layer.
    let layered = resolve_documents(
        vec![
            doc("[terminal]\nleader = 'Space'\n[terminal.key_tables.nav]\nbindings = [{ key = 'Escape', action = 'pop_key_table' }]"),
            doc("[terminal]\nkey_sequences = [{ keys = ['Leader', 'N'], action = 'activate_key_table:nav' }]"),
        ],
        Platform::Macos,
    )
    .unwrap();
    assert_eq!(layered.settings.terminal.unwrap().key_sequences.unwrap().len(), 1);

    // Per-layer syntax/range/duplicate validation rejects malformed entries.
    for bad in [
        "[terminal]\nleader = 'Prefix+A'",
        "[terminal]\nsequence_timeout_ms = 0",
        "[terminal]\nsequence_timeout_ms = 60001",
        "[terminal]\nkey_sequences = [{ keys = [], action = 'search' }]",
        "[terminal]\nkey_sequences = [{ keys = ['G', 'Leader'], action = 'search' }]",
        "[terminal]\nkey_sequences = [{ keys = ['G'], action = 'bogus' }]",
        "[terminal.key_tables.nav]\ntimeout_ms = 0",
        "[terminal.key_tables.nav]\nbindings = [{ key = 'J', action = 'copy' }, { key = 'J', action = 'paste' }]",
        "[terminal.modal_key_bindings]\nunknown_mode = [{ key = 'Q', action = 'cancel' }]",
        "[terminal.modal_key_bindings]\nsearch = [{ key = 'Q', action = 'bogus' }]",
        "[terminal.modal_key_bindings]\nsearch = [{ key = 'Q', action = 'cancel' }, { key = 'Q', action = 'next' }]",
    ] {
        error(bad);
    }

    // Merged reference checks reject missing leader or unknown key tables.
    let missing_leader = resolve_documents(
        vec![doc("[terminal]\nkey_sequences = [{ keys = ['Leader', 'F'], action = 'search' }]")],
        Platform::Linux,
    );
    assert!(missing_leader.unwrap_err().contains("terminal.leader"));
    let missing_table = resolve_documents(
        vec![doc("[terminal]\nkey_sequences = [{ keys = ['G'], action = 'activate_key_table:missing' }]")],
        Platform::Linux,
    );
    assert!(missing_table.unwrap_err().contains("missing"));
}

#[test]
fn layered_config_files_precede_overlays_omit_base_cleanly_and_never_modify_inputs() {
    use graffitty_client_config::remembered;
    use std::fs;

    let temp = std::env::temp_dir().join(format!(
        "graffitty-config-flags-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let config_dir = temp.join("config/graffitty");
    let state_dir = temp.join("state/graffitty");
    fs::create_dir_all(&config_dir).unwrap();
    fs::create_dir_all(&state_dir).unwrap();

    let base = config_dir.join("client.toml");
    let first = temp.join("first.toml");
    let second = temp.join("second.toml");
    let remembered_path = state_dir.join("remembered.toml");

    fs::write(&base, "[window]\nmax_fps = 73\n[terminal]\nfont_size = 17\n").unwrap();
    fs::write(&first, "[window]\ninactive_max_fps = 19\n[terminal]\nfont_size = 21\n").unwrap();
    fs::write(&second, "[terminal]\nfont_size = 23\n").unwrap();
    fs::write(&remembered_path, "[effects]\nprofile = \"off\"\n").unwrap();

    let snapshots: Vec<(PathBuf, Vec<u8>)> = [&base, &first, &second, &remembered_path]
        .into_iter()
        .map(|p| (p.clone(), fs::read(p).unwrap()))
        .collect();

    let dirs = Dirs {
        home: Some(temp.clone()),
        config: Some(config_dir),
        data: Some(temp.join("data/graffitty")),
        cache: Some(temp.join("cache/graffitty")),
        state: Some(state_dir),
    };

    // Automatic client.toml + remembered.toml precede explicit overlays; later overlay wins.
    let with_base = remembered::load(
        &[base.clone(), first.clone(), second.clone()],
        Some(remembered_path.as_path()),
        Platform::Macos,
        &dirs,
    )
    .unwrap();
    let window = with_base.settings.window.as_ref().unwrap();
    assert_eq!(window.max_fps, Some(73));
    assert_eq!(window.inactive_max_fps, Some(19));
    assert_eq!(with_base.settings.terminal.as_ref().unwrap().font_size, Some(23));
    assert_eq!(
        with_base.settings.effects.as_ref().and_then(|fx| fx.profile.as_deref()),
        Some("off")
    );

    // Omitting automatic client.toml and remembered.toml (--no-config) restores default max_fps
    // while keeping explicit overlays in order.
    let without_base = remembered::load(
        &[first.clone(), second.clone()],
        None,
        Platform::Macos,
        &dirs,
    )
    .unwrap();
    let window = without_base.settings.window.as_ref().unwrap();
    assert_eq!(window.max_fps, None);
    assert_eq!(window.inactive_max_fps, Some(19));
    assert_eq!(without_base.settings.terminal.as_ref().unwrap().font_size, Some(23));
    assert!(without_base.settings.effects.is_none());

    // Reversing overlay order flips the winning font_size, proving order sensitivity.
    let reversed = remembered::load(
        &[second.clone(), first.clone()],
        None,
        Platform::Macos,
        &dirs,
    )
    .unwrap();
    assert_eq!(reversed.settings.terminal.as_ref().unwrap().font_size, Some(21));

    // Loading configuration never alters any input file on disk.
    for (path, original) in snapshots {
        assert_eq!(fs::read(&path).unwrap(), original, "configuration load mutated {}", path.display());
    }
    fs::remove_dir_all(&temp).unwrap();
}

#[test]
fn terminal_iskeyword_resolves_and_overlays_without_mutating_earlier_layers() {
    let base = doc(r#"
        [terminal]
        iskeyword = ["@", "48-57", "_", "192-255", "-"]
    "#);
    let base_before = base.clone();
    let resolved_base = resolve_documents(vec![base.clone()], Platform::Macos).unwrap();
    let expected_base = vec!["@", "48-57", "_", "192-255", "-"]
        .into_iter()
        .map(String::from)
        .collect::<Vec<_>>();
    assert_eq!(
        resolved_base.settings.terminal.as_ref().and_then(|t| t.iskeyword.as_ref()),
        Some(&expected_base),
    );

    let overlay = doc(r#"
        [terminal]
        iskeyword = ["@", "48-57", "_", "192-255", "-", "^-"]
    "#);
    let resolved_overlay = resolve_documents(vec![base.clone(), overlay], Platform::Macos).unwrap();
    let expected_overlay = vec!["@", "48-57", "_", "192-255", "-", "^-"]
        .into_iter()
        .map(String::from)
        .collect::<Vec<_>>();
    assert_eq!(
        resolved_overlay.settings.terminal.as_ref().and_then(|t| t.iskeyword.as_ref()),
        Some(&expected_overlay),
    );
    assert_eq!(base, base_before, "overlay resolution must not mutate earlier document layers");

    let mut cloned = resolved_base.settings.terminal.clone().unwrap();
    cloned.iskeyword.as_mut().unwrap().push("^_".into());
    assert_eq!(
        resolved_base.settings.terminal.as_ref().and_then(|t| t.iskeyword.as_ref()),
        Some(&expected_base),
        "cloned terminal config keeps iskeyword isolated",
    );
}

#[test]
fn typing_pane_zoom_scale_round_trips_clones_and_validates() {
    let resolved = resolve_documents(
        vec![doc("[effects.terminal.typing_pane_zoom]\nscale = 1.15")],
        Platform::Macos,
    )
    .unwrap();
    let mut copy = resolved.settings.clone();
    copy.effects
        .as_mut()
        .unwrap()
        .terminal
        .as_mut()
        .unwrap()
        .typing_pane_zoom
        .as_mut()
        .unwrap()
        .scale = Some(1.25);
    assert_eq!(
        resolved
            .settings
            .effects
            .as_ref()
            .and_then(|t| t.terminal.as_ref()?.typing_pane_zoom.as_ref()?.scale),
        Some(1.15),
        "cloning settings must not mutate the original typing_pane_zoom scale",
    );

    let serialized = toml::to_string(&resolved.settings).unwrap();
    let restored = resolve_documents(vec![doc(&serialized)], Platform::Macos).unwrap();
    assert_eq!(
        restored
            .settings
            .effects
            .as_ref()
            .and_then(|t| t.terminal.as_ref()?.typing_pane_zoom.as_ref()?.scale),
        Some(1.15),
    );

    let identity = resolve_documents(
        vec![doc("[effects.terminal.typing_pane_zoom]\nscale = 1.0")],
        Platform::Macos,
    )
    .unwrap();
    assert_eq!(
        identity
            .settings
            .effects
            .as_ref()
            .and_then(|t| t.terminal.as_ref()?.typing_pane_zoom.as_ref()?.scale),
        Some(1.0),
    );

    for invalid in ["nan", "inf", "-inf", "0.99", "2.01"] {
        error(&format!("[effects.terminal.typing_pane_zoom]\nscale = {invalid}"));
    }
}

#[test]
fn rules_default_empty_override_validation_and_active_scope() {
    assert!(resolve_documents(vec![], Platform::Linux).unwrap().rules.is_none());

    let empty = resolve_documents(vec![doc("rules = []\n")], Platform::Linux).unwrap();
    assert_eq!(empty.rules, Some(vec![]));

    let configured_doc = doc(
        "[[rules]]\nevent = 'app_changed'\napp = ['vim']\naction = 'SettleEffects'\ninclude = ['pane_zoom']\n\
         [[rules]]\nevent = 'active'\napp = 'htop'\naction = 'DisableEffects'\n",
    );
    let configured = resolve_documents(vec![configured_doc.clone()], Platform::Linux).unwrap();
    let rules = configured.rules.unwrap();
    assert_eq!(rules.len(), 2);
    assert_eq!(rules[0].event, RuleEvent::AppChanged);
    assert_eq!(rules[0].app, Some(Names::Many(vec!["vim".into()])));
    assert_eq!(rules[0].action, RuleAction::SettleEffects);
    assert_eq!(rules[0].include, Some(vec!["pane_zoom".into()]));
    assert_eq!(rules[1].event, RuleEvent::Active);
    assert_eq!(rules[1].app, Some(Names::One("htop".into())));
    assert_eq!(rules[1].action, RuleAction::DisableEffects);

    // An explicit empty rules array in an overlay clears earlier rules.
    let cleared = resolve_documents(vec![configured_doc, doc("rules = []\n")], Platform::Linux).unwrap();
    assert_eq!(cleared.rules, Some(vec![]));

    for bad in [
        "[[rules]]\nevent = 'app_changed'\napp = 12\naction = 'SettleEffects'",
        "[[rules]]\nevent = 'typo'\naction = 'SettleEffects'",
    ] {
        let message = error(bad);
        assert!(message.starts_with("/cfg/client.toml: "), "{bad}: {message}");
    }

    for platform in [Platform::Macos, Platform::Linux, Platform::Windows] {
        let defaults = resolve_documents(vec![], platform).unwrap();
        assert_eq!(
            defaults.bindings.shortcuts_for(Action::SettleEffects),
            &[Shortcut::parse("Prefix+R", platform).unwrap()],
            "{platform:?} default SettleEffects binding",
        );
    }
}

#[test]
fn frontend_terminal_config_rejects_server_spawn_options() {
    for line in [
        "shell = '/bin/sh'",
        "login_shell = true",
        "environment = {}",
        "working_directory = '/tmp'",
        "shell_integration = true",
        "scrollback = 1000",
        "kitty_apc_max_mb = 8",
        "kitty_image_storage_mb = 64",
    ] {
        let message = error(&format!("[terminal]\n{line}"));
        assert!(
            message.starts_with("/cfg/client.toml: "),
            "server-only terminal option {line} must be rejected: {message}"
        );
    }
}

#[test]
fn cursor_trail_style_settings_round_trip_clone_isolate_and_reject_unknown_style() {
    let base = doc(r##"
        [effects.terminal.typing_particles]
        preset = "glitter"
        [effects.terminal.cursor_trail]
        style = "lightning"
        delay_ms = 3
        decay = [0.2, 0.8]
        [effects.terminal.cursor_trail.lightning]
        duration = 0.8
        glow_width = 12.0
        [effects.terminal.cursor_trail.blaze]
        accent_color = "#0000ff"
    "##);
    let explicit_off = doc("[effects.terminal.cursor_trail]\ndelay_ms = 0");
    let resolved = resolve_documents(vec![base, explicit_off], Platform::Macos).unwrap();
    let serialized = toml::to_string(&resolved.settings).unwrap();
    let restored = resolve_documents(vec![doc(&serialized)], Platform::Macos).unwrap();
    let fx = restored.settings.effects.as_ref().unwrap().terminal.as_ref().unwrap();
    assert_eq!(fx.typing_particles.as_ref().unwrap().preset, Some(ParticlePreset::Glitter));
    let trail = fx.cursor_trail.as_ref().unwrap();
    assert_eq!(trail.style, Some(TrailStyle::Lightning));
    assert_eq!(trail.delay_ms, Some(0));
    assert_eq!(trail.decay, Some([0.2, 0.8]));
    assert_eq!(trail.lightning.as_ref().unwrap().duration, Some(0.8));
    assert_eq!(trail.lightning.as_ref().unwrap().glow_width, Some(12.0));
    assert_eq!(trail.blaze.as_ref().unwrap().accent_color.as_ref().unwrap().as_str(), "#0000ff");

    let mut cloned = restored.settings.clone();
    cloned
        .effects
        .as_mut()
        .unwrap()
        .terminal
        .as_mut()
        .unwrap()
        .cursor_trail
        .as_mut()
        .unwrap()
        .lightning
        .as_mut()
        .unwrap()
        .glow_width = Some(2.0);
    assert_eq!(trail.lightning.as_ref().unwrap().glow_width, Some(12.0));
    assert!(error("[effects.terminal.cursor_trail]\nstyle = 'invalid'").starts_with("/cfg/client.toml: "));
}

#[test]
fn mild_profile_keeps_dof_blur_tint_and_rejects_removed_dof_and_shadow_keys() {
    let profiles = EffectProfilesSection::default().named_profiles();
    let mild_cam = profiles["mild"].camera.as_ref().unwrap();
    assert_eq!(mild_cam.dof_blur_tint.as_ref().unwrap().as_str(), "#6f5fa8");
    assert_eq!(mild_cam.dof_blur_tint_strength, Some(0.85));
    let exaggerated_cam = profiles["exaggerated"].camera.as_ref().unwrap();
    assert_eq!(exaggerated_cam.dof_blur_tint.as_ref().unwrap().as_str(), "#6f5fa8");
    assert_eq!(exaggerated_cam.dof_blur_tint_strength, Some(0.35));

    for removed in [
        "[effects.lighting]\nshadow_color = '#112233'",
        "[effects.camera]\ndof_blur_radius = 16",
    ] {
        assert!(error(removed).starts_with("/cfg/client.toml: "), "{removed}");
    }
}

#[test]
fn overlays_allow_cross_layer_bindings_prefix_and_style_font_paths() {
    let base = doc(
        "[prefix]\nkey = 'Ctrl+B'\n\
         [bindings]\nSendPrefix = 'Prefix+B'\nNewTab = []\n\
         [terminal]\nfont_regular_path = 'fonts/Regular.ttf'",
    );
    let overlay = doc(
        "[bindings]\nCopy = 'Ctrl+A'\nNewWindow = 'CmdOrCtrlShift+T'\nFocusLeft = 'Prefix+A'\n\
         [terminal]\nfont_bold_path = 'fonts/Bold.ttf'",
    );
    let resolved = resolve_documents(vec![base, overlay], Platform::Linux).unwrap();
    assert_eq!(
        resolved.bindings.prefix,
        Shortcut::parse("Ctrl+B", Platform::Linux).unwrap().chord
    );
    assert_eq!(
        resolved
            .bindings
            .action_for(&Shortcut::parse("Ctrl+A", Platform::Linux).unwrap()),
        Some(Action::Copy)
    );
    assert_eq!(
        resolved
            .bindings
            .action_for(&Shortcut::parse("Ctrl+Shift+T", Platform::Linux).unwrap()),
        Some(Action::NewWindow)
    );
    assert_eq!(
        resolved
            .bindings
            .action_for(&Shortcut::parse("Prefix+A", Platform::Linux).unwrap()),
        Some(Action::FocusLeft)
    );
    let terminal = resolved.settings.terminal.as_ref().unwrap();
    assert_eq!(
        terminal.font_regular_path.as_deref(),
        Some("/cfg/fonts/Regular.ttf")
    );
    assert_eq!(
        terminal.font_bold_path.as_deref(),
        Some("/cfg/fonts/Bold.ttf")
    );

    // Merged validation still rejects missing regular font and binding/prefix conflicts across all platforms.
    assert!(
        resolve_documents(vec![doc("[terminal]\nfont_bold_path = 'Bold.ttf'")], Platform::Linux)
            .unwrap_err()
            .contains("font_regular_path")
    );
    assert!(
        resolve_documents(vec![doc("[bindings]\nCopy = 'Ctrl+A'")], Platform::Linux)
            .unwrap_err()
            .contains("prefix.key")
    );
    assert!(
        resolve_documents(
            vec![doc("[bindings]\nNewTab = { linux = 'Ctrl+A' }")],
            Platform::Macos
        )
        .unwrap_err()
        .contains("linux")
    );
    assert!(
        resolve_documents(
            vec![
                doc("[bindings]\nNewTab = 'Alt+N'"),
                doc("[bindings]\nFocusLeft = 'Alt+N'"),
            ],
            Platform::Macos
        )
        .unwrap_err()
        .contains("conflict")
    );

    // Single-layer syntax and same-action duplicate errors still fail during parse.
    for bad in [
        "[prefix]\nkey = 'Prefix+A'",
        "[bindings]\nNewTab = ['Ctrl+T', 'Ctrl+T']",
        "[bindings]\nNewTab = { android = 'Typo+C' }",
    ] {
        assert!(error(bad).starts_with("/cfg/client.toml: "), "{bad}");
    }
}
