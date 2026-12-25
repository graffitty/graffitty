//! Merge user menu paths into the native menu tree, after translating each component.
use super::*;
use graffitty_client_config::{
    bindings::Action,
    config::{MenuAction, MenuItem as Entry, MenuSpecial},
};

pub(crate) struct ConfiguredMenus(pub Vec<Entry>);
impl Global for ConfiguredMenus {}

#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(namespace = shell, no_json)]
pub(crate) enum MenuCommand {
    SendText(String),
    OpenPanel(String),
    NewChromium { url: Option<String>, profile: Option<String> },
}

impl MenuCommand {
    /// The action the entry configures.
    pub(crate) fn action(&self) -> Action {
        match self {
            Self::SendText(_) => Action::SendText,
            Self::OpenPanel(_) => Action::OpenPanel,
            Self::NewChromium { .. } => Action::NewChromium,
        }
    }
}

impl Desktop {
    pub(crate) fn configured_menu_command(
        &mut self,
        command: &MenuCommand,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        match command {
            MenuCommand::NewChromium { url, profile } => self.create_chromium(url.as_deref(), profile.as_deref())?,
            MenuCommand::SendText(text) => {
                if let Some(id) = self.pane {
                    self.send_pane_input(id, text.as_bytes())?;
                }
            }
            MenuCommand::OpenPanel(name) => {
                if name.is_empty() {
                    // Empty name warns in Messages.
                    self.messages.warn("OpenPanel needs a mod name".into());
                } else if name == "status-line" && self.settings.mods.get(name).is_some_and(|m| m.enabled != Some(false)) {
                    self.toggle_status_line(cx);
                } else if let Some(index) = self.docks.panel_id(name) {
                    self.toggle_panel(index, cx);
                } else {
                    // Non-panel/disabled mod warns in Messages.
                    self.messages.warn(format!("Mod {name} is not a dockable panel"));
                }
            }
        }
        Ok(())
    }
}

fn replace_or_append(items: &mut Vec<MenuItem>, title: &str, item: MenuItem) {
    let target = match &item {
        MenuItem::Action { action, .. } => action.as_any().downcast_ref::<framing::World>(),
        _ => None,
    };
    if let Some(world) = target {
        for entry in items.iter_mut() {
            if let MenuItem::Submenu(menu) = entry
                && let Some(row) = menu.items.iter_mut().find(|row| {
                    matches!(row, MenuItem::Action { action, .. } if action.partial_eq(world))
                })
            {
                *row = item;
                return;
            }
        }
    }
    let existing = items.iter_mut().find(|entry| {
        matches!(entry, MenuItem::Action { name, action, .. }
            if name.as_ref() == title || target.is_some_and(|world| action.partial_eq(world)))
    });
    if let Some(existing) = existing {
        *existing = item;
    } else {
        items.push(item);
    }
}

pub(super) fn merge(menus: &mut Vec<Menu>, label: impl Fn(&str) -> String, cx: &App) {
    let Some(configured) = cx.try_global::<ConfiguredMenus>() else {
        return;
    };
    let world = cx
        .try_global::<commands::ViewMenuState>()
        .map_or(framing::World::Flat2D, |s| s.world);
    for entry in &configured.0 {
        if entry.world.as_deref().is_some_and(|w| w != world.path()) {
            continue;
        }
        let mut parts: Vec<_> = entry.label.split("::").collect();
        let leaf = parts.pop().expect("validated menu path");
        let title = label(leaf);
        let item = match entry.action {
            MenuAction::Action(Action::NewChromium) => MenuItem::action(
                title.clone(), MenuCommand::NewChromium { url: entry.url.clone(), profile: entry.profile.clone() },
            ),
            MenuAction::Action(Action::SendText) => MenuItem::action(
                title.clone(),
                MenuCommand::SendText(entry.text.clone().unwrap_or_default()),
            ),
            MenuAction::Action(Action::OpenPanel) => MenuItem::action(
                title.clone(),
                MenuCommand::OpenPanel(entry.name.clone().unwrap_or_default()),
            ),
            MenuAction::Action(Action::SetEffectsProfile) => MenuItem::action(
                title.clone(),
                effects::SetEffectsProfile(entry.profile.clone().unwrap_or_default()),
            ),
            MenuAction::Special(MenuSpecial::Separator) => MenuItem::separator(),
            MenuAction::Special(MenuSpecial::SwitchWorld) => {
                let Some(target) = entry.path.as_deref().and_then(framing::World::from_path) else { continue };
                MenuItem::checked_action(leaf.to_owned(), target, target == world)
            }
            // TerminalHost: a radio item, ticked while the setting has this value.
            MenuAction::Special(MenuSpecial::SetWorldSetting) => {
                let (Some(setting), Some(value)) = (entry.setting.clone(), entry.value.clone()) else { continue };
                let checked = cx.try_global::<commands::ViewMenuState>()
                    .is_some_and(|state| entry.world.as_deref() == Some(state.world.path())
                        && world_settings::setting_is(state.world_table.as_ref(), state.world.path(), &setting, &value));
                let world = entry.world.clone().unwrap_or_default();
                MenuItem::checked_action(title.clone(), world_settings::SetWorldSetting { world, setting, value }, checked)
            }
            MenuAction::Action(action) => {
                MenuItem::action(title.clone(), commands::ShellCommand(action))
            }
        };
        let top = label(parts[0]);
        let index = menus
            .iter()
            .position(|m| m.name.as_ref() == top)
            .unwrap_or_else(|| {
                menus.push(Menu {
                    name: top.into(),
                    disabled: false,
                    items: Vec::new(),
                });
                menus.len() - 1
            });
        let mut items = &mut menus[index].items;
        for part in &parts[1..] {
            let name = label(part);
            let index = items
                .iter()
                .position(|i| matches!(i, MenuItem::Submenu(m) if m.name.as_ref() == name))
                .unwrap_or_else(|| {
                    items.push(MenuItem::submenu(Menu {
                        name: name.into(),
                        disabled: false,
                        items: Vec::new(),
                    }));
                    items.len() - 1
                });
            let MenuItem::Submenu(menu) = &mut items[index] else {
                unreachable!()
            };
            items = &mut menu.items;
        }
        replace_or_append(items, &title, item);
    }
}

#[cfg(test)]
mod tests {
    use super::{MenuItem, framing::World, replace_or_append};

    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    #[test]
    fn a_configured_preset_label_replaces_the_nested_action() {
        let night = World::Preset("bistro", "night");
        let mut items = vec![MenuItem::submenu(super::Menu {
            name: "Bistro".into(),
            disabled: false,
            items: vec![MenuItem::checked_action("Night", night, false)],
        })];
        replace_or_append(&mut items, "Evening", MenuItem::checked_action("Evening", night, true));
        assert_eq!(items.len(), 1);
        let MenuItem::Submenu(menu) = &items[0] else { panic!() };
        assert!(matches!(&menu.items[0], MenuItem::Action { name, .. } if name.as_ref() == "Evening"));
    }

    #[test]
    fn a_custom_world_label_replaces_the_default_row_by_target() {
        let mut items = vec![
            MenuItem::checked_action("Flat 2D", World::Flat2D, false),
            MenuItem::checked_action("Flat 3D", World::Flat3D, true),
        ];
        replace_or_append(&mut items, "Desk", MenuItem::checked_action("Desk", World::Flat3D, true));
        assert_eq!(items.len(), 2);
        assert!(matches!(&items[1], MenuItem::Action { name, action, .. }
            if name.as_ref() == "Desk" && action.partial_eq(&World::Flat3D)));
    }

    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    #[test]
    fn a_configured_spaced_custom_world_replaces_its_default_row_with_checked_state() {
        let spaced = World::Custom("spaced-folder-packed");
        let choices = [World::Flat2D, World::Flat3D, spaced];
        let with_slash = super::framing::select_world(
            &choices,
            "/Worlds With Spaces/spaced-folder-packed/",
        )
        .expect("trailing-slash spaced path resolves to custom world");
        let without_slash = super::framing::select_world(
            &choices,
            "/Worlds With Spaces/spaced-folder-packed",
        )
        .expect("bare spaced path resolves to the same custom world");
        assert_eq!((with_slash, without_slash), (spaced, spaced));

        let mut items = vec![
            MenuItem::checked_action("Flat 3D", World::Flat3D, false),
            MenuItem::checked_action("spaced-folder-packed", spaced, false),
        ];
        replace_or_append(
            &mut items,
            "Mine",
            MenuItem::checked_action("Mine", with_slash, with_slash == spaced),
        );
        assert_eq!(items.len(), 2);
        assert!(matches!(
            &items[0],
            MenuItem::Action { name, action, checked: false, .. }
                if name.as_ref() == "Flat 3D" && action.partial_eq(&World::Flat3D)
        ));
        assert!(matches!(
            &items[1],
            MenuItem::Action { name, action, checked: true, .. }
                if name.as_ref() == "Mine" && action.partial_eq(&spaced)
        ));
    }
}
