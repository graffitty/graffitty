//! The flat workspace status bar shares its prefix and camera state with keyboard input.
use super::*;

pub(super) struct Hint(pub(super) String);
impl Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .bg(rgba(0x00000080))
            .text_color(rgb(0xdfdfdf))
            .rounded(px(4.))
            .px(px(8.))
            .py(px(3.))
            .text_size(px(16.))
            .child(self.0.clone())
    }
}

impl Desktop {
    pub fn zoom_enabled(&self) -> bool {
        effects::allowed(&self.settings.settings, "camera.zoom")
    }
    pub fn toggle_effect(&mut self, name: &str, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(graffitty_protocol::osc::EFFECTS.contains(&name), "{}",
            self.label("Unknown effect: %s").replacen("%s", name, 1));
        let effects = self.settings.settings.effects.get_or_insert_default();
        let mut disabled = effects.disabled.clone().unwrap_or_default();
        if disabled.iter().any(|s| s == name) {
            disabled.retain(|s| s != name);
        } else {
            disabled.push(name.to_owned());
        }
        if let Some(path) = &cx.global::<commands::RememberedFile>().0 {
            graffitty_client_config::remembered::remember_effect_settings(
                path, None, None, None, None, None, Some(&disabled), None,
            ).map_err(anyhow::Error::msg)?;
        }
        effects.disabled = Some(disabled);
        Ok(())
    }
    pub fn prefix_label(&self) -> String {
        let chord = &self.settings.bindings.prefix;
        let mac = cfg!(target_os = "macos");
        let mods = chord.modifiers;
        let mut labels = Vec::new();
        for (on, symbol, name) in [
            (mods.ctrl, "⌃", "Ctrl"),
            (mods.alt, "⌥", "Alt"),
            (mods.shift, "⇧", "Shift"),
            (mods.meta, "⌘", if cfg!(windows) { "Win" } else { "Super" }),
        ] {
            if on {
                labels.push(if mac { symbol } else { name });
            }
        }
        let key = match chord.key.as_str() {
            "Backslash" => "\\",
            "Minus" => "-",
            "Equal" => "=",
            "Comma" => ",",
            "Period" => ".",
            "Slash" => "/",
            "Semicolon" => ";",
            "Apostrophe" => "'",
            "BracketLeft" => "[",
            "BracketRight" => "]",
            "Plus" => "+",
            "Bar" => "|",
            "Underscore" => "_",
            "QuoteLeft" => "`",
            "Enter" if mac => "↩",
            "Escape" if mac => "⎋",
            "Tab" if mac => "⇥",
            "Backspace" if mac => "⌫",
            "Delete" if mac => "⌦",
            "Left" if mac => "←",
            "Right" if mac => "→",
            "Up" if mac => "↑",
            "Down" if mac => "↓",
            "Home" if mac => "↖",
            "End" if mac => "↘",
            "PageUp" if mac => "⇞",
            "PageDown" if mac => "⇟",
            name => name,
        };
        labels.push(key);
        labels.join(if mac { "" } else { "+" })
    }
}
