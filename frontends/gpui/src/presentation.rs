//! Keep Chromium and its owning PTY in their server workspace while presenting their tabs in separate windows.
use super::*;
use std::cell::RefCell;

#[derive(Default)]
struct Group {
    workspace: String,
    primary: u64,
    members: BTreeMap<u64, WeakEntity<Desktop>>,
    tabs: BTreeMap<u64, u64>,
}

#[derive(Clone)]
pub struct Presentation {
    group: Rc<RefCell<Group>>,
    window: u64,
}

impl Desktop {
    pub fn visible_tabs(&self) -> Cow<'_, [u64]> {
        if let Some(member) = &self.monitor {
            if let Some(layout) = &self.state.subtabs {
                return Cow::Owned(layout.families.iter().filter_map(|row| row.get(member.slot).copied().flatten()).collect());
            }
            if member.slot != 0 { return Cow::Borrowed(&[]); }
        }
        let Some(view) = &self.presentation else {
            return Cow::Borrowed(&self.state.order);
        };
        let group = view.group.borrow();
        if group.workspace != self.workspace || group.members.len() == 1 {
            return Cow::Borrowed(&self.state.order);
        }
        Cow::Owned(
            self.state
                .order
                .iter()
                .copied()
                .filter(|t| group.tabs.get(t).copied().unwrap_or(group.primary) == view.window)
                .collect(),
        )
    }

    pub fn linked_chromium(&self, tab: u64) -> bool {
        self.metadata.iter().any(|(&id, browser)| {
            if id <= pane_id::CHROMIUM_BASE {
                return false;
            }
            let Some(owner_tab) = browser["owner"]
                .as_u64()
                .and_then(|owner| self.metadata.get(&owner))
                .and_then(|m| m["tab"].as_u64())
            else {
                return false;
            };
            (browser["tab"].as_u64() == Some(tab)) != (owner_tab == tab)
        })
    }

    pub fn split_presentation(
        &mut self,
        tab: u64,
        child: WindowHandle<Desktop>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let primary = cx.entity_id().as_u64();
        let view = self
            .presentation
            .get_or_insert_with(|| Presentation {
                group: Rc::new(RefCell::new(Group {
                    workspace: self.workspace.clone(),
                    primary,
                    ..Default::default()
                })),
                window: primary,
            })
            .clone();
        view.group
            .borrow_mut()
            .members
            .insert(view.window, cx.weak_entity());
        child.update(cx, |ui, _, cx| {
            let id = cx.entity_id().as_u64();
            let mut group = view.group.borrow_mut();
            group.members.insert(id, cx.weak_entity());
            group.tabs.insert(tab, id);
            drop(group);
            ui.presentation = Some(Presentation {
                group: view.group.clone(),
                window: id,
            });
            ui.tab = Some(tab);
            if ui.state.tabs.contains_key(&tab) {
                ui.select(Some(tab))?;
            }
            cx.notify();
            Ok::<_, anyhow::Error>(())
        })??;
        self.select(self.tab)?;
        self.refresh_tab_menu(false);
        cx.notify();
        Ok(())
    }

    /// TerminalApplication.move_workspace between presentations of one
    /// session: `tab` now shows in this window.
    pub fn claim_tab(&self, tab: u64, cx: &mut Context<Self>) {
        let Some(view) = &self.presentation else { return };
        let mut group = view.group.borrow_mut();
        if group.workspace != self.workspace {
            return;
        }
        let changed = if group.primary == view.window {
            group.tabs.remove(&tab).is_some()
        } else {
            group.tabs.insert(tab, view.window) != Some(view.window)
        };
        drop(group);
        if changed {
            view.refresh_others(cx);
        }
    }

    pub fn claim_created_tab(&self, tab: u64, cx: &mut Context<Self>) {
        if let Some(view) = &self.presentation {
            let mut group = view.group.borrow_mut();
            if group.workspace == self.workspace
                && group.primary != view.window
                && group.tabs.insert(tab, view.window) != Some(view.window)
            {
                drop(group);
                view.refresh_others(cx);
            }
        }
    }
}

impl Presentation {
    fn refresh_others(&self, cx: &mut App) {
        for (&id, member) in &self.group.borrow().members {
            if id == self.window {
                continue;
            }
            let member = member.clone();
            cx.defer(move |cx| {
                let _ = member.update(cx, |ui, cx| {
                    let result = ui.select(ui.tab);
                    ui.result(result, cx);
                    ui.refresh_tab_menu(false);
                    cx.notify();
                });
            });
        }
    }
    pub fn release(self, cx: &mut App) {
        let mut group = self.group.borrow_mut();
        group.members.remove(&self.window);
        group.tabs.retain(|_, v| *v != self.window);
        if group.primary == self.window {
            if let Some(&id) = group.members.keys().next() {
                group.primary = id;
            }
        }
        drop(group);
        self.refresh_others(cx);
    }
}
